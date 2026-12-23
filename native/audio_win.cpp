#if defined(_WIN32)

#include "audio.hpp"
#include <windows.h>
#include <mmdeviceapi.h>
#include <audioclient.h>
#include <wrl/client.h>
#include <thread>

namespace iris::audio {
namespace {
using Microsoft::WRL::ComPtr;

void loopback(Samples& samples) {
    ComPtr<IMMDeviceEnumerator> enumerator;
    ComPtr<IMMDevice> render;
    ComPtr<IAudioClient> client;
    ComPtr<IAudioCaptureClient> capture;
    if (FAILED(CoCreateInstance(__uuidof(MMDeviceEnumerator), nullptr, CLSCTX_ALL,
                                IID_PPV_ARGS(&enumerator))) ||
        FAILED(enumerator->GetDefaultAudioEndpoint(eRender, eMultimedia, &render)) ||
        FAILED(render->Activate(__uuidof(IAudioClient), CLSCTX_ALL, nullptr,
                                reinterpret_cast<void**>(client.GetAddressOf()))))
        return;

    // Shared-mode WASAPI performs rate and channel conversion for the
    // selected output's mix, including 44.1 kHz and multichannel devices.
    const WAVEFORMATEX pcm{WAVE_FORMAT_PCM, 1, rate, 2 * rate, 2, 16, 0};
    constexpr DWORD flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM |
                            AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    if (FAILED(client->Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 500000, 0, &pcm, nullptr)) ||
        FAILED(client->GetService(IID_PPV_ARGS(&capture))) || samples.stopped || FAILED(client->Start()))
        return;
    samples.ready = true;
    while (!samples.stopped) {
        BYTE* data = nullptr;
        UINT32 frames = 0;
        DWORD status = 0;
        auto hr = capture->GetBuffer(&data, &frames, &status, nullptr, nullptr);
        if (hr == AUDCLNT_S_BUFFER_EMPTY) {
            std::this_thread::sleep_for(std::chrono::milliseconds(5));
            continue;
        }
        if (FAILED(hr)) break;
        if (status & AUDCLNT_BUFFERFLAGS_SILENT) {
            constexpr int16_t silence[frame]{};
            UINT32 remaining = frames;
            while (remaining > 0) {
                const UINT32 count = remaining < frame ? remaining : frame;
                samples.write(silence, count);
                remaining -= count;
            }
        } else if (data) {
            samples.write(reinterpret_cast<const int16_t*>(data), frames);
        }
        if (FAILED(capture->ReleaseBuffer(frames))) break;
    }
    client->Stop();
}

struct WinSource final : Source {
    std::thread worker{[buffer = samples] {
        if (SUCCEEDED(CoInitializeEx(nullptr, COINIT_MULTITHREADED))) {
            loopback(*buffer);
            CoUninitialize();
        }
        buffer->stopped = true;
    }};

    ~WinSource() override {
        samples->stopped = true;
        worker.join();
    }
};
}

std::unique_ptr<Source> Source::open() {
    return std::make_unique<WinSource>();
}
} // namespace iris::audio
#endif
