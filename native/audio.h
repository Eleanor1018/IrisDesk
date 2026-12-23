#pragma once

#ifdef __cplusplus
extern "C" {
#endif

// Initialize the SDL audio subsystem on the main thread, without opening an
// output device. All remaining functions run serially on the session worker.
void iris_audio_init(void);

// A source captures system output only. Poll writes one Opus packet (48 kHz,
// mono, 20 ms, up to 512 bytes), returning its size, 0 when idle or -1 on error.
void* iris_audio_sender(void);
int iris_audio_poll(void* handle, unsigned char* out, int capacity);
void iris_audio_stop(void* handle);

// The output device is closed on mute or disconnect. Push validates one
// complete packet and returns 0 on success or -1 on invalid data/device loss.
void* iris_audio_player(void);
int iris_audio_push(void* handle, const unsigned char* data, int len);
void iris_audio_close(void* handle);

#ifdef __cplusplus
}
#endif
