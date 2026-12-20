#ifndef IRIS_DESK_CAPTURE_H
#define IRIS_DESK_CAPTURE_H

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
 *   - Each callback delivers a tightly packed, contiguous, module-owned NV12
 *     buffer in BT.601 video range (Y plane: width * height bytes, immediately
 *     followed by interleaved UV plane: width * (height / 2) bytes), valid for
 *     the duration of the callback.
 *   - Output dimensions are the physical even-rounded size of the main monitor.
 *   - No audio is captured. No silent recovery is attempted across display
 *     changes, permission loss, or secure desktop transitions; status becomes
 *     -1 so the host can tear down and restart cleanly.
 *
 * Required link flags:
 *   macOS (ObjC++17, -fobjc-arc, macOS 14.0+):
 *     -framework ScreenCaptureKit -framework CoreGraphics
 *     -framework CoreMedia -framework CoreVideo -framework Foundation
 *   Windows (C++17, MSVC / clang-cl / MinGW-w64):
 *     d3d11.lib dxgi.lib user32.lib yuv.lib (upstream libyuv 2025.8.14)
 *   Linux (C++17, X11):
 *     -lxcb -lsystemd -lyuv -lpthread (upstream libyuv 2025.8.14)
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

void* iris_capture_start(
    int fps,
    void (*frame)(void* user, const unsigned char* nv12, int width, int height),
    void* user);

void iris_capture_stop(void* handle);

int iris_capture_status(void* handle); // 0 healthy/starting, -1 error or lost permission/secure desktop.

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
 * (Linux evdev keycode, down) and TEXT takes a single Unicode scalar in a. */
int iris_capture_input(void* handle, int kind, int a, int b, int c, int d);
#endif

#ifdef __cplusplus
}
#endif

#endif /* IRIS_DESK_CAPTURE_H */
