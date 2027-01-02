#ifndef IRIS_MOBILE_H
#define IRIS_MOBILE_H
#include <stdint.h>
#include <stddef.h>
#ifdef __cplusplus
extern "C" {
#endif
typedef struct IrisMobile IrisMobile;
/* All strings are UTF-8. Pass "" for LAN or an unpinned peer. Non-blocking.
 * Compile native/rtc.cpp alongside libiris_mobile.a, and link MiniRTC. */
IrisMobile *iris_mobile_open(const char *server, const char *invite,
                            const char *expected_peer, int hardware, int relay);
/* Named pairing is opt-in. seed is exactly 32 secure random bytes.
 * Persist a verified peerId only after phase == streaming. Server URLs
 * are private. peers is a comma-separated list of saved public keys.
 * Snapshot and endpoint return UTF-8 length before NUL, or -1 on failure. */
typedef struct IrisDirectory IrisDirectory;
int iris_mobile_endpoint(const char *server, char *out, size_t capacity);
IrisDirectory *iris_mobile_directory(const uint8_t *seed, const char *server,
                                     const char *peers);
/* >=16384 bytes. JSON {connected:bool,online:[id,...]} */
int iris_mobile_snapshot(const IrisDirectory *, char *out, size_t capacity);
void iris_mobile_sign_out(IrisDirectory *);
/* IRIS1- requires this authenticated entry point and a stable device seed.
 * Pass a public WSS origin or this identity's own saved /d/ route. */
IrisMobile *iris_mobile_pair(const uint8_t *seed, const char *server,
                             const char *invite, int hardware, int relay);
/* IRIS1- streaming only. Returns the viewer's private directory endpoint.
 * Store in Keychain with the same seed, never log or display. Use 256 bytes.
 * Returns UTF-8 length excluding NUL, or -1 while unavailable. */
int iris_mobile_desk_endpoint(const IrisMobile *, char *out, size_t capacity);
IrisMobile *iris_mobile_dial(const IrisDirectory *, const char *peer,
                             int hardware, int relay);
/* Poll into >=2048 bytes. JSON object {phase,checkCode,message,control,route,peerId,rtt,epoch}.
 * phase is connecting, waiting, granted, streaming, ended, error.
 * While waiting, show the six-digit checkCode if present. An empty code
 * means the host is preparing capture and has not issued a media grant.
 * Returns byte count excluding NUL, or -1. */
int iris_mobile_status(const IrisMobile *, char *json, size_t capacity);
/* Poll from render thread at display cadence. Newest frame only, contiguous NV12
 * with Y then UV, valid during callback only. Returns 1 if called, 0 if empty.
 * Callback is synchronous on caller's thread. Do not block it or destroy handle within it. */
typedef void (*IrisMobileFrame)(void *context, const uint8_t *nv12, int width, int height);
int iris_mobile_frame(const IrisMobile *, IrisMobileFrame callback, void *context);
/* Only once actually displayed. Enables authorized input. */
int iris_mobile_presented(const IrisMobile *);
/* Send UTF-8 JSON e.g. {"Move":[0,65535]}, {"Button":[x,y,1,true]},
 * {"Wheel":[0,1]}, {"Key":[4,true]}, {"Text":"你好"}, or "Release".
 * 0 = queued, -1 = invalid, full, or not authorized. */
int iris_mobile_input(const IrisMobile *, const char *action_json);
/* Epoch is 1 for initial transport and changes before every rejoin.
 * Reject stale frames with 0, stale input/presentation with -2.
 * The legacy functions above are pinned to epoch 1. */
int iris_mobile_frame_at(const IrisMobile *, uint32_t epoch, IrisMobileFrame, void *);
/* Also retain the last sample by reference. Set redraw on a newly attached
 * surface only, to redraw if the screen has not changed since rotation. */
int iris_mobile_surface_at(const IrisMobile *, uint32_t epoch, int redraw,
                           IrisMobileFrame, void *);
int iris_mobile_presented_at(const IrisMobile *, uint32_t epoch);
int iris_mobile_input_at(const IrisMobile *, uint32_t epoch, const char *action_json);
/* Queue one complete, length-delimited UTF-8 commit, including tabs and newlines.
 * -1 unauthorized, -2 stale epoch, -3 busy, -4 too long, -5 unsupported text.
 * No part is queued on error. Release, revocation and reconnect cancel pending text. */
int iris_mobile_text_at(const IrisMobile *, uint32_t epoch, const uint8_t *text, size_t size);
/* Stop may race polling. Close once off main thread after all users have stopped. */
void iris_mobile_stop(const IrisMobile *);
void iris_mobile_close(IrisMobile *);
#ifdef __cplusplus
}
#endif
#endif
