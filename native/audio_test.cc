// Build with audio.cpp (without the OS tap), libopus and SDL3. Only silence
// is passed through Opus. No microphone, system tap or real playback device.
#ifdef NDEBUG
#undef NDEBUG
#endif
#include "audio.h"
#include "audio.hpp"
#include <SDL3/SDL.h>
#include <cassert>
#include <cstring>
#include <thread>

using namespace iris::audio;

namespace {
std::weak_ptr<Samples> input;
}

std::unique_ptr<Source> Source::open() {
    auto source = std::make_unique<Source>();
    input = source->samples;
    return source;
}

int main() {
    if (!SDL_SetHintWithPriority(SDL_HINT_AUDIO_DRIVER, "dummy", SDL_HINT_OVERRIDE)) return 1;
    iris_audio_init();
    const char* driver = SDL_GetCurrentAudioDriver();
    if (!driver || std::strcmp(driver, "dummy") != 0) return 1;
    auto* sender = iris_audio_sender();
    auto* player = iris_audio_player();
    assert(sender && player);
    unsigned char packet[max_packet]{};
    int16_t silence[frame * 5]{};
    auto poll = [&] { return iris_audio_poll(sender, packet, sizeof packet); };
    assert(poll() == 0);
    assert(iris_audio_poll(sender, packet, 1) < 0);
    assert(iris_audio_push(player, packet, 0) < 0);
    assert(iris_audio_push(player, packet, max_packet + 1) < 0);
    assert(iris_audio_push(player, packet, 1) < 0); // not a 20 ms Opus packet
    input.lock()->ready = true;
    input.lock()->write(silence, 1);
    assert(poll() == 0);
    input.lock()->write(silence, frame - 1);
    int bytes = poll();
    assert(bytes > 0 && bytes <= max_packet);
    for (int i = 0; i < 100; ++i)
        assert(iris_audio_push(player, packet, bytes) == 0);
    assert(poll() == 0);
    input.lock()->write(silence, frame * 5);
    for (int i = 0; i < 3; ++i) assert(poll() > 0);
    assert(poll() == 0); // at most three frames, even with a stalled consumer
    input.lock()->write(silence, frame);
    std::this_thread::sleep_for(std::chrono::milliseconds(110));
    assert(poll() == 0); // old audio must not play after an idle interval
    input.lock()->write(silence, frame);
    input.lock()->stopped = true;
    assert(poll() < 0);
    iris_audio_stop(sender);
    assert(input.expired());
    iris_audio_close(player);
    SDL_Quit();
}
