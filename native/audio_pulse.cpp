#if defined(__linux__) && !defined(__ANDROID__)

#include "audio.hpp"
#include <pulse/pulseaudio.h>

namespace iris::audio {
namespace {

// PulseAudio or pipewire-pulse. Start corked and check the actual source
// selected by the server before allowing a single sample to be captured.
struct Monitor final : Source {
    pa_threaded_mainloop* loop = pa_threaded_mainloop_new();
    pa_context* context = nullptr;
    pa_stream* stream = nullptr;
    bool running = false;
    uint32_t verified = PA_INVALID_INDEX;

    ~Monitor() override {
        if (running) pa_threaded_mainloop_stop(loop);
        if (stream) {
            pa_stream_set_state_callback(stream, nullptr, nullptr);
            pa_stream_set_read_callback(stream, nullptr, nullptr);
            pa_stream_disconnect(stream);
            pa_stream_unref(stream);
        }
        if (context) {
            pa_context_set_state_callback(context, nullptr, nullptr);
            pa_context_disconnect(context);
            pa_context_unref(context);
        }
        if (loop) pa_threaded_mainloop_free(loop);
    }

    bool start() {
        if (!loop) return false;
        context = pa_context_new(pa_threaded_mainloop_get_api(loop), "IrisDesk");
        if (!context) return false;
        pa_context_set_state_callback(context, connected, this);
        if (pa_context_connect(context, nullptr, PA_CONTEXT_NOAUTOSPAWN, nullptr) < 0) return false;
        running = pa_threaded_mainloop_start(loop) >= 0;
        return running;
    }

    static void connected(pa_context* context, void* data) {
        auto& self = *static_cast<Monitor*>(data);
        auto state = pa_context_get_state(context);
        if (!PA_CONTEXT_IS_GOOD(state)) self.samples->stopped = true;
        if (state != PA_CONTEXT_READY) return;
        if (pa_context_is_local(context) != 1) {
            self.samples->stopped = true;
            return;
        }

        const pa_sample_spec format{PA_SAMPLE_S16NE, rate, 1};
        self.stream = pa_stream_new(context, "System output", &format, nullptr);
        if (!self.stream) {
            self.samples->stopped = true;
            return;
        }
        pa_stream_set_state_callback(self.stream, opened, data);
        pa_stream_set_read_callback(self.stream, read, data);
        const auto flags = static_cast<pa_stream_flags_t>(
            PA_STREAM_START_CORKED | PA_STREAM_DONT_MOVE | PA_STREAM_ADJUST_LATENCY);
        const pa_buffer_attr attr{UINT32_MAX, UINT32_MAX, UINT32_MAX, UINT32_MAX, frame * 2};
        if (pa_stream_connect_record(self.stream, "@DEFAULT_MONITOR@", &attr, flags) < 0)
            self.samples->stopped = true;
    }

    static void opened(pa_stream* stream, void* data) {
        auto& self = *static_cast<Monitor*>(data);
        auto state = pa_stream_get_state(stream);
        if (!PA_STREAM_IS_GOOD(state)) self.samples->stopped = true;
        if (state != PA_STREAM_READY) return;
        auto* op = pa_context_get_source_info_by_index(
            self.context, pa_stream_get_device_index(stream), verify, data);
        if (op) pa_operation_unref(op);
        else self.samples->stopped = true;
    }

    static void verify(pa_context*, const pa_source_info* info, int end, void* data) {
        auto& self = *static_cast<Monitor*>(data);
        if (end > 0) return;
        if (!info || info->monitor_of_sink == PA_INVALID_INDEX ||
            info->index != pa_stream_get_device_index(self.stream)) {
            self.samples->stopped = true;
            return;
        }
        self.verified = info->index;
        auto* op = pa_stream_cork(self.stream, 0, [](pa_stream*, int ok, void* p) {
            auto& source = *static_cast<Monitor*>(p);
            if (ok) source.samples->ready = true;
            else source.samples->stopped = true;
        }, data);
        if (op) pa_operation_unref(op);
        else self.samples->stopped = true;
    }

    static void read(pa_stream* stream, size_t, void* data) {
        auto& self = *static_cast<Monitor*>(data);
        while (!self.samples->stopped) {
            const void* pcm = nullptr;
            size_t bytes = 0;
            if (self.verified == PA_INVALID_INDEX || self.verified != pa_stream_get_device_index(stream) ||
                pa_stream_peek(stream, &pcm, &bytes) < 0) {
                self.samples->stopped = true;
                return;
            }
            if (!bytes) return;
            if (pcm) self.samples->write(static_cast<const int16_t*>(pcm), bytes / sizeof(int16_t));
            if (pa_stream_drop(stream) < 0) self.samples->stopped = true;
        }
    }
};
}

std::unique_ptr<Source> Source::open() {
    auto monitor = std::make_unique<Monitor>();
    if (!monitor->start()) return nullptr;
    return monitor;
}

} // namespace iris::audio
#endif
