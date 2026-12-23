#pragma once

#include <algorithm>
#include <array>
#include <atomic>
#include <chrono>
#include <cstddef>
#include <cstdint>
#include <memory>
#include <mutex>

namespace iris::audio {

constexpr int rate = 48000;
constexpr int frame = rate / 50; // 20 ms, one channel
constexpr int max_packet = 512;
using Clock = std::chrono::steady_clock;

// Capture callbacks only copy samples. The session worker encodes one frame
// per poll. Drop whole old frames under backpressure and expire partial ones
// after silence (WASAPI may stop producing callbacks when the sink is idle).
class Samples {
    std::mutex lock;
    std::array<int16_t, frame * 3> data{};
    size_t used = 0;
    Clock::time_point last{};
    Clock::time_point deadline = Clock::now() + std::chrono::seconds(6);

    void expire(Clock::time_point now) {
        if (now - last > std::chrono::milliseconds(100)) used = 0;
    }

public:
    std::atomic<bool> ready{false};
    std::atomic<bool> stopped{false};

    void write(const int16_t* src, size_t count) {
        std::lock_guard<std::mutex> guard(lock);
        auto now = Clock::now();
        expire(now);
        last = now;
        if (count >= data.size()) {
            src += count - data.size();
            count = data.size();
            used = 0;
        } else if (used + count > data.size()) {
            size_t excess = used + count - data.size();
            size_t skip = std::min(used, (excess + frame - 1) / frame * frame);
            std::move(data.begin() + skip, data.begin() + used, data.begin());
            used -= skip;
        }
        std::copy_n(src, count, data.begin() + used);
        used += count;
    }

    int read(int16_t* dest) {
        std::lock_guard<std::mutex> guard(lock);
        auto now = Clock::now();
        if (stopped || (!ready && now > deadline)) return -1;
        expire(now);
        if (used < frame || !ready) return 0;
        std::copy_n(data.begin(), frame, dest);
        std::move(data.begin() + frame, data.begin() + used, data.begin());
        used -= frame;
        return frame;
    }
};

// One OS-specific output tap. Never open a default recording endpoint.
struct Source {
    const std::shared_ptr<Samples> samples = std::make_shared<Samples>();
    virtual ~Source() = default;
    static std::unique_ptr<Source> open();
};

} // namespace iris::audio
