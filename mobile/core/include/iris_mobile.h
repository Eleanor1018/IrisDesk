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
/* Poll into >=2048 bytes. JSON object {phase,checkCode,message,control,route,peerId,rtt}.
 * phase is connecting, waiting (show 6-digit checkCode), granted, streaming, ended, error.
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
/* Stop may race polling. Close once off main thread after all users have stopped. */
void iris_mobile_stop(const IrisMobile *);
void iris_mobile_close(IrisMobile *);
#ifdef __cplusplus
}
#endif
#endif
