#ifndef IRIS_DESK_CAPTURE_H
#define IRIS_DESK_CAPTURE_H

#include <stddef.h>
#include <stdint.h>

/*
 * IrisDesk native cross-platform host screen capture module (C++17 / C ABI).
 *
 * Contract:
 *   - iris_capture_start / iris_capture_stop are called serially by the host
 *     background worker.
 *   - On failure, iris_capture_start returns NULL without invoking `frame`.
 *   - Frame callbacks execute on an internal capture thread strictly during
 *     the handle lifetime; iris_capture_stop synchronously stops and drains
 *     in-flight callbacks before returning.
 *   - The packed callbacks deliver a tightly packed, contiguous, module-owned NV12
 *     buffer in BT.601 video range (Y plane: width * height bytes, immediately
 *     followed by interleaved UV plane: width * (height / 2) bytes), valid for
 *     the duration of the callback.
 *   - Output dimensions are the physical even-rounded size of the selected monitor.
 *   - No audio is captured. Layout changes stop frame delivery. The host
 *     may reopen only the same identified direct output. Permission loss,
 *     secure desktop transitions and portal failures are terminal.
 *
 * Required link flags:
 *   macOS (ObjC++17, -fobjc-arc, macOS 14.0+):
 *     -framework ScreenCaptureKit -framework CoreGraphics
 *     -framework CoreMedia -framework CoreVideo -framework Foundation
 *   Windows (C++17, MSVC / clang-cl / MinGW-w64):
 *     d3d11.lib dxgi.lib user32.lib yuv.lib (upstream libyuv 2025.8.14)
 *   Linux (C++17, X11):
 *     -lxcb -lxcb-randr -lsystemd -lyuv -lpthread (upstream libyuv 2025.8.14)
 *
 * Upstream references:
 *   - Apple ScreenCaptureKit (SCStream, SCShareableContent, macOS 14+)
 *   - Microsoft DXGI Desktop Duplication API (IDXGIOutputDuplication, D3D11)
 *   - XCB GetImage + systemd-logind
 *   - Chromium libyuv 2025.8.14 (<libyuv.h>)
 */

#ifdef __cplusplus
extern "C" {
#endif

#ifndef IRIS_CAPTURE_API
#define IRIS_CAPTURE_API
#endif

/* IDs are opaque and local to this desktop. Event bounds are global logical
 * points on macOS and physical desktop pixels on Windows/X11. */
typedef struct IrisDisplay {
    uint64_t id;
    int x, y, width, height;
    int pixel_width, pixel_height;
    int primary;
} IrisDisplay;

/* Returns the number written, zero while no outputs are available, or -1
 * if the desktop/session is unauthorized. A failed explicit open may also
 * set selected->primary to -1 to report an explicit authorization refusal. */
IRIS_CAPTURE_API int iris_capture_displays(IrisDisplay* output, int capacity);

/* Zero selects the default display. A missing explicit ID always fails.
 * The selected rectangle is taken from the capture actually opened. */
IRIS_CAPTURE_API void* iris_capture_start_on(
    int fps,
    void (*frame)(void* user, const unsigned char* nv12, int width, int height),
    void* user, uint64_t display, IrisDisplay* selected);

#if defined(__APPLE__) || defined(_WIN32)
/* Borrowed descriptor, not a pixel address. Retain during the callback to
 * obtain an independent, immutable handle for use after capture stops.
 * iris_frame_release must be called exactly once per successful retain. */
typedef void (*IrisNativeSample)(void* user, const void* descriptor, int width, int height);
IRIS_CAPTURE_API void* iris_capture_start_native_on(
    int fps, IrisNativeSample frame, void* user, uint64_t display, IrisDisplay* selected);
void* iris_frame_retain(const void* descriptor, int width, int height);
void iris_frame_release(void* handle);
/* Optional snapshot of one retained frame. On success all size bytes were
 * written as packed NV12. Callers must discard the destination on error. */
int iris_frame_copy_nv12(const void* handle, unsigned char* dst, size_t size,
                         int width, int height);
#endif

IRIS_CAPTURE_API void* iris_capture_start(
    int fps,
    void (*frame)(void* user, const unsigned char* nv12, int width, int height),
    void* user);

/* Local, cumulative CPU-side handling through callback return. Serialized
 * with stop. Excludes pacing and waits for the next capture notification. */
typedef struct IrisStageTiming {
    uint64_t samples, total_us, max_us;
} IrisStageTiming;
IRIS_CAPTURE_API void iris_capture_timing(void* handle, IrisStageTiming* result);

IRIS_CAPTURE_API void iris_capture_stop(void* handle);

/* Zero means healthy/starting. All capture errors return -1. A layout
 * change never authorizes a new default screen. A stalled Wayland paste
 * gates input until the host confirms release, leaving video available. */
enum { IRIS_CAPTURE_LAYOUT_CHANGED = 1, IRIS_CAPTURE_INPUT_BLOCKED = 2 };
IRIS_CAPTURE_API int iris_capture_status(void* handle);

#if defined(__linux__) && !defined(__ANDROID__)
/* Legacy probe: nonzero means this desktop requires the Wayland portal.
 * iris_capture_start() alone never requests input permission. */
int iris_capture_view_only(void);

/* control=1 requests keyboard + pointer on the same non-persistent portal
 * session as the selected monitor. No frame is delivered on partial consent.
 * Like iris_capture_start(), portal selection completes asynchronously. */
void* iris_capture_start_wayland(
    int fps,
    void (*frame)(void* user, const unsigned char* nv12, int width, int height),
    void* user, int control);

/* Serial with stop. Returns 0 if queued; -1 on rejection. Delivery errors
 * invalidate the capture. Uses viewer.h event kinds 2..7, except KEY takes
 * (Linux evdev keycode, down) and TEXT takes a single Unicode scalar in a.
 * Private kind -1 discards pending input and waits at most 700 ms for the
 * portal worker to release held controls before a local consent dialog. */
int iris_capture_input(void* handle, int kind, int a, int b, int c, int d);
#endif

#ifdef __cplusplus
}
#endif

#endif /* IRIS_DESK_CAPTURE_H */
