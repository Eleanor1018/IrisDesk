#ifndef IRIS_VIEWER_H
#define IRIS_VIEWER_H

/*
 * IrisDesk native SDL3 session player window and input capture C ABI.
 *
 * Designed to be driven from a host main-thread event loop (e.g., Tauri/tao on
 * macOS, Windows, and Linux) without owning main() or calling SDL_Quit() per close.
 *
 * Upstream references:
 *   - SDL3 3.2+ Video/Render/Events/Keyboard APIs: https://wiki.libsdl.org/SDL3/
 *   - USB HID Usage Tables (Keyboard/Keypad Page 0x07) via SDL_Scancode.
 */

#ifdef __cplusplus
extern "C" {
#endif

#ifndef IRIS_VIEWER_API
#  if defined(_WIN32) && defined(IRIS_VIEWER_EXPORTS)
#    define IRIS_VIEWER_API __declspec(dllexport)
#  elif defined(_WIN32) && defined(IRIS_VIEWER_IMPORTS)
#    define IRIS_VIEWER_API __declspec(dllimport)
#  elif defined(__GNUC__) || defined(__clang__)
#    define IRIS_VIEWER_API __attribute__((visibility("default")))
#  else
#    define IRIS_VIEWER_API
#  endif
#endif

/* Event kinds produced by iris_view_poll(). */
enum IrisEventKind {
    IRIS_EVENT_NONE        = 0,
    IRIS_EVENT_CLOSE       = 1, /* Window close requested or disconnect confirmed. */
    IRIS_EVENT_RELEASE_ALL = 2, /* Focus lost, window hidden or minimized. */
    IRIS_EVENT_MOTION      = 3, /* a,b normalized 0..65535 on content rect. */
    IRIS_EVENT_BUTTON      = 4, /* a,b normalized; c=1 L / 2 R / 3 M; d=1 down / 0 up. */
    IRIS_EVENT_SCROLL      = 5, /* a,b logical scroll delta (positive right / down). */
    IRIS_EVENT_KEY         = 6, /* a=SDL3 USB HID scancode; b=1 down / 0 up. */
    IRIS_EVENT_TEXT        = 7, /* text=null-terminated UTF-8 commit payload. */
    IRIS_EVENT_TOOLS       = 8  /* Local session controls. Never forward. */
};

/* Mouse button codes for IRIS_EVENT_BUTTON (IrisEvent::c). */
enum IrisMouseButton {
    IRIS_BUTTON_LEFT   = 1,
    IRIS_BUTTON_RIGHT  = 2,
    IRIS_BUTTON_MIDDLE = 3
};

typedef struct IrisEvent {
    int kind;
    int a;
    int b;
    int c;
    int d;
    char text[256];
} IrisEvent;

/* Local presentation preferences only. A zero width/height requests the default.
   The rectangle is the last normal window in SDL screen coordinates. */
typedef struct IrisViewLayoutV2 {
    int x, y, width, height;
    int fullscreen, maximized, text_mode, pixel_perfect;
} IrisViewLayoutV2;

/* Open a new session viewer window on the main thread. Returns NULL on error. */
IRIS_VIEWER_API void* iris_view_open(int width, int height);
IRIS_VIEWER_API void* iris_view_open_with_layout_v2(int width, int height, const IrisViewLayoutV2* layout);
IRIS_VIEWER_API void iris_view_get_layout_v2(void* handle, IrisViewLayoutV2* layout);

/* Upload and present a tightly packed NV12 frame. Returns 0 on success, -1 on error. */
IRIS_VIEWER_API int iris_view_present(void* handle, const unsigned char* nv12, int width, int height);

/* Poll next event for this session window (non-blocking). Returns 1 if event, 0 if none. */
IRIS_VIEWER_API int iris_view_poll(void* handle, IrisEvent* out);

/* Close and destroy this session window without shutting down SDL globally. */
IRIS_VIEWER_API void iris_view_close(void* handle);

/* Set scaling mode: 0 = letterbox fit, non-zero = pixel-perfect integer scaling. */
IRIS_VIEWER_API void iris_view_scale(void* handle, int pixelPerfect);

#ifdef __cplusplus
}
#endif

#endif /* IRIS_VIEWER_H */
