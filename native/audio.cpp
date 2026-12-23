#include "audio.h"
#include "audio.hpp"

#include <SDL3/SDL_audio.h>
#include <SDL3/SDL_hints.h>
#include <SDL3/SDL_init.h>
#include <opus/opus.h>
#include <new>

namespace {
using namespace iris::audio;
std::atomic<bool> playback_ready{false};

struct Sender {
    std::unique_ptr<OpusEncoder, decltype(&opus_encoder_destroy)> encoder{
        opus_encoder_create(rate, 1, OPUS_APPLICATION_AUDIO, nullptr), opus_encoder_destroy};
    std::unique_ptr<Source> source;
};

struct Player {
    std::unique_ptr<OpusDecoder, decltype(&opus_decoder_destroy)> decoder{
        opus_decoder_create(rate, 1, nullptr), opus_decoder_destroy};
    std::unique_ptr<SDL_AudioStream, decltype(&SDL_DestroyAudioStream)> stream{
        nullptr, SDL_DestroyAudioStream};
};
} // namespace

extern "C" {

// Only initialize SDL subsystems on the Tauri main thread. The output device
// itself opens on demand and closes with the active session or on mute.
void iris_audio_init() {
    if (playback_ready) return;
    SDL_SetHint(SDL_HINT_NO_SIGNAL_HANDLERS, "1");
    playback_ready = SDL_InitSubSystem(SDL_INIT_AUDIO);
}

void* iris_audio_sender() {
    try {
        auto sender = std::make_unique<Sender>();
        if (!sender->encoder ||
            opus_encoder_ctl(sender->encoder.get(), OPUS_SET_BITRATE(48000)) != OPUS_OK ||
            opus_encoder_ctl(sender->encoder.get(), OPUS_SET_COMPLEXITY(5)) != OPUS_OK)
            return nullptr;
        sender->source = Source::open();
        return sender->source ? sender.release() : nullptr;
    } catch (...) {
        return nullptr;
    }
}

int iris_audio_poll(void* handle, unsigned char* out, int capacity) {
    if (!handle || !out || capacity < max_packet) return -1;
    auto& sender = *static_cast<Sender*>(handle);
    int16_t pcm[frame];
    int count = sender.source->samples->read(pcm);
    if (count <= 0) return count;
    return opus_encode(sender.encoder.get(), pcm, count, out, max_packet);
}

void iris_audio_stop(void* handle) {
    delete static_cast<Sender*>(handle);
}

void* iris_audio_player() {
    if (!playback_ready) return nullptr;
    std::unique_ptr<Player> player(new (std::nothrow) Player);
    if (!player || !player->decoder) return nullptr;
    SDL_AudioSpec spec{SDL_AUDIO_S16, 1, rate};
    player->stream.reset(SDL_OpenAudioDeviceStream(
        SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK, &spec, nullptr, nullptr));
    if (!player->stream || !SDL_ResumeAudioStreamDevice(player->stream.get())) return nullptr;
    return player.release();
}

int iris_audio_push(void* handle, const unsigned char* data, int len) {
    if (!handle || !data || len <= 0 || len > max_packet ||
        opus_packet_get_nb_samples(data, len, rate) != frame)
        return -1;
    auto& player = *static_cast<Player*>(handle);
    int16_t pcm[frame];
    if (opus_decode(player.decoder.get(), data, len, pcm, frame, 0) != frame) return -1;
    auto* stream = player.stream.get();
    int queued = SDL_GetAudioStreamQueued(stream);
    if (queued < 0 || (queued > 3 * static_cast<int>(sizeof pcm) && !SDL_ClearAudioStream(stream)))
        return -1;
    return SDL_PutAudioStreamData(stream, pcm, sizeof pcm) ? 0 : -1;
}

void iris_audio_close(void* handle) {
    delete static_cast<Player*>(handle);
}
}
