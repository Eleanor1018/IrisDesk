/*
 * IrisDesk native C++17 SDL3 (3.2.20+) session viewer implementation.
 *
 * Upstream references:
 *   - SDL3 Render / NV12 textures: <SDL3/SDL_render.h> (SDL_CreateTextureWithProperties,
 *     SDL_UpdateNVTexture, SDL_SetTextureScaleMode, SDL_RenderCoordinatesFromWindow)
 *   - SDL3 Keyboard / IME input:   <SDL3/SDL_keyboard.h> (SDL_StartTextInput,
 *     SDL_StopTextInput, SDL_SetTextInputArea)
 *   - SDL3 Events / Hints:         <SDL3/SDL_events.h>, <SDL3/SDL_hints.h>
 *   - USB HID Usage Page 0x07:     <SDL3/SDL_scancode.h>
 */

#include "viewer.h"
#include "viewer_controls.hpp"

#include <SDL3/SDL.h>

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <deque>
#include <new>
#include <string>
#include <type_traits>
#include <unordered_map>
#include <unordered_set>
#include <vector>

static_assert(sizeof(IrisViewLayoutV2) == 8 * sizeof(std::int32_t), "IrisViewLayoutV2 must match Rust Layout");
static_assert(std::is_standard_layout<IrisEvent>::value, "IrisEvent must be standard-layout");
static_assert(std::is_trivially_copyable<IrisEvent>::value, "IrisEvent must be trivially copyable");
static_assert(sizeof(IrisEvent::text) == 256, "IrisEvent::text must be 256 bytes");

#if defined(__APPLE__)
extern "C" void* iris_apple_keys_attach(void*, void*, int (*)(void*, int, int, bool, bool),
                                        bool (*)(void*, float, float, int, bool));
extern "C" void iris_apple_keys_detach(void*);
#endif

namespace {

using iris_toolbar::Item;

constexpr std::uint64_t kViewerMagic = 0x4952495356494557ULL; // "IRISVIEW"
constexpr int kMaxDimension = 16384;
constexpr std::size_t kMaxPendingEvents = 1024;
constexpr int kMaxPeepBatch = 64;
constexpr int kMaxDrainIterations = 64; // Bounds single drain pass (<= 4096 SDL events).

using iris_toolbar::as_utf8;

struct RawWindowEvent {
    SDL_Event event{};
    std::string textCopy;
};

struct IrisViewer {
    std::uint64_t magic = kViewerMagic;

    SDL_Window* window = nullptr;
    SDL_Renderer* renderer = nullptr;
    SDL_Texture* texture = nullptr;
    SDL_WindowID windowID = 0;
#if defined(__APPLE__)
    void* appleKeys = nullptr;
    bool appleInputOverflow = false;
#endif

    int maxTextureSize = kMaxDimension;
    int textureWidth = 0;
    int textureHeight = 0;
    int frameWidth = 0;
    int frameHeight = 0;
    bool hasFrame = false;

    int cachedOutW = 0;
    int cachedOutH = 0;
    SDL_FRect contentRect{0.0f, 0.0f, 0.0f, 0.0f};
    SDL_Rect windowed{};
    bool maximized = false;

    iris_toolbar::Controls toolbar;
    bool pixelPerfect = false;
    bool scaleModeSet = false;
    SDL_ScaleMode scaleMode = SDL_SCALEMODE_LINEAR;

    bool textMode = false;      // false = USB HID scancodes, true = Chinese IME / UTF-8 text.
    bool imeComposing = false;  // Active pre-edit composition string in local IME.
    bool hasFocus = false;
    bool closeEmitted = false;

    float lastMouseWinX = -1.0f;
    float lastMouseWinY = -1.0f;
    float scrollAccumX = 0.0f;
    float scrollAccumY = 0.0f;

    std::unordered_set<int> forwardedKeys;      // Scancodes with an active remote key-down.
    std::unordered_set<int> localConsumedKeys;  // Local hotkeys consumed on key-down.

    std::deque<IrisEvent> pendingEvents;
};

// Main-thread registries of live viewer instances for safe FFI handle validation and routing.
std::unordered_set<IrisViewer*> g_live_viewers;
std::unordered_map<SDL_WindowID, IrisViewer*> g_viewers_by_window_id;

IrisViewer* validate_handle(void* handle) noexcept {
    if (!handle) {
        return nullptr;
    }
    auto* candidate = static_cast<IrisViewer*>(handle);
    if (g_live_viewers.find(candidate) == g_live_viewers.end()) {
        return nullptr;
    }
    if (candidate->magic != kViewerMagic || !candidate->window || !candidate->renderer) {
        return nullptr;
    }
    return candidate;
}

const char* build_window_title(bool textMode, bool pixelPerfect) noexcept {
    if (textMode) {
        return pixelPerfect ? as_utf8(u8"IrisDesk（中文输入，像素对齐）")
                            : as_utf8(u8"IrisDesk（中文输入）");
    }
    return pixelPerfect ? as_utf8(u8"IrisDesk（像素对齐）") : "IrisDesk";
}

void update_window_title(IrisViewer& v) noexcept {
    if (!v.window) return;
    const auto& bar = v.toolbar;
    const bool fullscreen = (SDL_GetWindowFlags(v.window) & SDL_WINDOW_FULLSCREEN) != 0;
    const char* hint = iris_toolbar::hint(bar.hover, bar.armed(), v.textMode, fullscreen, v.pixelPerfect);
    SDL_SetWindowTitle(v.window, hint ? hint : build_window_title(v.textMode, v.pixelPerfect));
}

bool ensure_sdl_video_initialized() noexcept {
    if ((SDL_WasInit(SDL_INIT_VIDEO) & SDL_INIT_VIDEO) != 0) {
        return true;
    }
    // Avoid interfering with the host Tauri application lifecycle or stealing Alt+F4.
#ifdef SDL_HINT_QUIT_ON_LAST_WINDOW_CLOSE
    SDL_SetHint(SDL_HINT_QUIT_ON_LAST_WINDOW_CLOSE, "0");
#endif
#ifdef SDL_HINT_NO_SIGNAL_HANDLERS
    SDL_SetHint(SDL_HINT_NO_SIGNAL_HANDLERS, "1");
#endif
#ifdef SDL_HINT_WINDOWS_CLOSE_ON_ALT_F4
    SDL_SetHint(SDL_HINT_WINDOWS_CLOSE_ON_ALT_F4, "0");
#endif
    return SDL_InitSubSystem(SDL_INIT_VIDEO);
}

SDL_Renderer* create_preferred_renderer(SDL_Window* window) noexcept {
#if defined(__APPLE__)
    if (SDL_Renderer* r = SDL_CreateRenderer(window, "metal")) {
        return r;
    }
#elif defined(_WIN32)
    if (SDL_Renderer* r = SDL_CreateRenderer(window, "direct3d11")) {
        return r;
    }
#endif
    return SDL_CreateRenderer(window, nullptr);
}

// The first frame can be a tiny relay preview. Only its aspect ratio matters.
// SDL screen coordinates size the window; the renderer handles physical pixels.
SDL_Rect initial_rect(SDL_Rect area, int width, int height, const IrisViewLayoutV2* saved) {
    if (saved) {
        // A monitor may have been disconnected while the transport was down.
        const int w = std::min(saved->width, area.w);
        const int h = std::min(saved->height, area.h);
        return {std::clamp(saved->x, area.x, area.x + area.w - w),
                std::clamp(saved->y, area.y, area.y + area.h - h), w, h};
    }
    const double fit = 0.90 * std::min(double(area.w) / width, double(area.h) / height);
    const int w = std::min(area.w, std::max(320, int(std::lround(width * fit))));
    const int h = std::min(area.h, std::max(200, int(std::lround(height * fit))));
    return {area.x + (area.w - w) / 2, area.y + (area.h - h) / 2, w, h};
}

void remember_windowed_rect(IrisViewer& v) {
    const auto flags = SDL_GetWindowFlags(v.window);
    if (flags & (SDL_WINDOW_FULLSCREEN | SDL_WINDOW_MINIMIZED)) return;
    v.maximized = (flags & SDL_WINDOW_MAXIMIZED) != 0;
    if (v.maximized) return;
    SDL_Rect rect = v.windowed;
    SDL_GetWindowPosition(v.window, &rect.x, &rect.y);
    if (SDL_GetWindowSize(v.window, &rect.w, &rect.h) && rect.w > 0 && rect.h > 0) {
        v.windowed = rect;
    }
}

SDL_Texture* create_nv12_texture(SDL_Renderer* renderer, int width, int height) noexcept {
    // All capture adapters output video-range BT.601, including HD desktops.
    const SDL_Colorspace colorspace = SDL_COLORSPACE_BT601_LIMITED;

    if (SDL_PropertiesID props = SDL_CreateProperties()) {
        SDL_SetNumberProperty(props, SDL_PROP_TEXTURE_CREATE_COLORSPACE_NUMBER,
                              static_cast<Sint64>(colorspace));
        SDL_SetNumberProperty(props, SDL_PROP_TEXTURE_CREATE_FORMAT_NUMBER,
                              static_cast<Sint64>(SDL_PIXELFORMAT_NV12));
        SDL_SetNumberProperty(props, SDL_PROP_TEXTURE_CREATE_ACCESS_NUMBER,
                              static_cast<Sint64>(SDL_TEXTUREACCESS_STREAMING));
        SDL_SetNumberProperty(props, SDL_PROP_TEXTURE_CREATE_WIDTH_NUMBER,
                              static_cast<Sint64>(width));
        SDL_SetNumberProperty(props, SDL_PROP_TEXTURE_CREATE_HEIGHT_NUMBER,
                              static_cast<Sint64>(height));
        SDL_Texture* tex = SDL_CreateTextureWithProperties(renderer, props);
        SDL_DestroyProperties(props);
        if (tex) {
            return tex;
        }
    }

    return SDL_CreateTexture(renderer, SDL_PIXELFORMAT_NV12,
                             SDL_TEXTUREACCESS_STREAMING, width, height);
}

void update_ime_candidate_area(IrisViewer& v) noexcept {
    if (!v.window || !v.textMode) {
        return;
    }
    int winW = 0;
    int winH = 0;
    if (!SDL_GetWindowSize(v.window, &winW, &winH) || winW <= 0 || winH <= 0) {
        return;
    }
    const int x = (v.lastMouseWinX >= 0.0f)
                      ? std::clamp(static_cast<int>(std::lround(v.lastMouseWinX)), 0, std::max(0, winW - 1))
                      : (winW / 2);
    const int y = (v.lastMouseWinY >= 0.0f)
                      ? std::clamp(static_cast<int>(std::lround(v.lastMouseWinY)), 0, std::max(0, winH - 24))
                      : std::max(0, winH - 40);
    const SDL_Rect area{x, y, 1, 24};
    SDL_SetTextInputArea(v.window, &area, 0);
}

// Computes exact integer-aligned physical render destination rect and optimal sharp scale mode.
SDL_ScaleMode compute_layout(IrisViewer& v, int outW, int outH) noexcept {
    v.cachedOutW = outW;
    v.cachedOutH = outH;

    if (outW <= 0 || outH <= 0) {
        v.contentRect = SDL_FRect{0.0f, 0.0f, 0.0f, 0.0f};
        return SDL_SCALEMODE_LINEAR;
    }

    const int srcW = (v.frameWidth > 0) ? v.frameWidth : outW;
    const int srcH = (v.frameHeight > 0) ? v.frameHeight : outH;

    int dstW = outW;
    int dstH = outH;

    if (v.pixelPerfect && outW >= srcW && outH >= srcH) {
        // Exact integer pixel scale (1x, 2x, 3x, ...) centered on integer physical pixels.
        const int factor = std::max(1, std::min(outW / srcW, outH / srcH));
        dstW = srcW * factor;
        dstH = srcH * factor;
    } else {
        // Aspect-preserving letterbox fit snapped to integer physical pixels to avoid half-pixel blur.
        const double scale = std::min(static_cast<double>(outW) / static_cast<double>(srcW),
                                      static_cast<double>(outH) / static_cast<double>(srcH));
        dstW = std::clamp(static_cast<int>(std::lround(static_cast<double>(srcW) * scale)), 1, outW);
        dstH = std::clamp(static_cast<int>(std::lround(static_cast<double>(srcH) * scale)), 1, outH);
    }

    const int dstX = (outW - dstW) / 2;
    const int dstY = (outH - dstH) / 2;
    v.contentRect = SDL_FRect{
        static_cast<float>(dstX),
        static_cast<float>(dstY),
        static_cast<float>(dstW),
        static_cast<float>(dstH)
    };

    // Nearest at exact 1:1 / integer multiples preserves razor-sharp glyphs; linear avoids aliasing when fractional.
    const bool exactIntegerScale =
        (dstW >= srcW && dstH >= srcH && (dstW % srcW) == 0 && (dstH % srcH) == 0);
    return exactIntegerScale ? SDL_SCALEMODE_NEAREST : SDL_SCALEMODE_LINEAR;
}

bool refresh_layout(IrisViewer& v, SDL_ScaleMode* outScaleMode = nullptr) noexcept {
    int outW = 0;
    int outH = 0;
    if (!SDL_GetCurrentRenderOutputSize(v.renderer, &outW, &outH)) {
        return false;
    }
    const SDL_ScaleMode mode = compute_layout(v, outW, outH);
    if (outScaleMode) {
        *outScaleMode = mode;
    }
    return (outW > 0 && outH > 0);
}

iris_toolbar::Layout toolbar_layout(const IrisViewer& v) noexcept {
    return {v.cachedOutW, v.cachedOutH, SDL_GetWindowDisplayScale(v.window)};
}

bool render_current_frame(IrisViewer& v) noexcept {
    if (!v.renderer) {
        return false;
    }
    SDL_ScaleMode desiredScale = SDL_SCALEMODE_LINEAR;
    if (!refresh_layout(v, &desiredScale)) {
        // Minimized or zero-sized render target: skip draw without treating as fatal.
        return true;
    }

    SDL_SetRenderDrawColor(v.renderer, 0, 0, 0, 255);
    if (!SDL_RenderClear(v.renderer)) {
        return false;
    }

    if (v.texture && v.hasFrame) {
        if (!v.scaleModeSet || v.scaleMode != desiredScale) {
            if (SDL_SetTextureScaleMode(v.texture, desiredScale)) {
                v.scaleMode = desiredScale;
                v.scaleModeSet = true;
            }
        }
        if (!SDL_RenderTexture(v.renderer, v.texture, nullptr, &v.contentRect)) {
            return false;
        }
    }

    // Composite only into the local backbuffer; never touch the decoded NV12.
    const auto& bar = v.toolbar;
    const bool fullscreen = (SDL_GetWindowFlags(v.window) & SDL_WINDOW_FULLSCREEN) != 0;
    toolbar_layout(v).draw(v.renderer, bar.expanded(), v.textMode, fullscreen,
                           v.pixelPerfect, bar.armed(), bar.hover);
    return SDL_RenderPresent(v.renderer);
}

SDL_FPoint window_to_pixels(IrisViewer& v, float winX, float winY) noexcept {
    int outW = 0;
    int outH = 0;
    if (SDL_GetCurrentRenderOutputSize(v.renderer, &outW, &outH) &&
        (outW != v.cachedOutW || outH != v.cachedOutH || v.contentRect.w <= 0.0f || v.contentRect.h <= 0.0f)) {
        compute_layout(v, outW, outH);
    }

    float rx = winX;
    float ry = winY;
    if (!SDL_RenderCoordinatesFromWindow(v.renderer, winX, winY, &rx, &ry)) {
        int winW = 0;
        int winH = 0;
        if (SDL_GetWindowSize(v.window, &winW, &winH) && winW > 0 && winH > 0 && outW > 0 && outH > 0) {
            rx = winX * (static_cast<float>(outW) / static_cast<float>(winW));
            ry = winY * (static_cast<float>(outH) / static_cast<float>(winH));
        }
    }

    return {rx, ry};
}

void map_pointer_to_normalized(const IrisViewer& v, SDL_FPoint point, int& normX, int& normY) noexcept {
    const auto [rx, ry] = point;
    const double cw = static_cast<double>(v.contentRect.w);
    const double ch = static_cast<double>(v.contentRect.h);
    const double u = (cw > 1.0)
                         ? (static_cast<double>(rx) - static_cast<double>(v.contentRect.x)) / (cw - 1.0)
                         : 0.0;
    const double w = (ch > 1.0)
                         ? (static_cast<double>(ry) - static_cast<double>(v.contentRect.y)) / (ch - 1.0)
                         : 0.0;

    normX = std::clamp(static_cast<int>(std::lround(std::clamp(u, 0.0, 1.0) * 65535.0)), 0, 65535);
    normY = std::clamp(static_cast<int>(std::lround(std::clamp(w, 0.0, 1.0) * 65535.0)), 0, 65535);
}

void enqueue_event(IrisViewer& v, const IrisEvent& ev) {
    if (ev.kind == IRIS_EVENT_MOTION && !v.pendingEvents.empty() &&
        v.pendingEvents.back().kind == IRIS_EVENT_MOTION) {
        v.pendingEvents.back() = ev;
        return;
    }

    if (v.pendingEvents.size() >= kMaxPendingEvents) {
        auto it = std::find_if(v.pendingEvents.begin(), v.pendingEvents.end(),
                               [](const IrisEvent& e) { return e.kind == IRIS_EVENT_MOTION; });
        if (it != v.pendingEvents.end()) {
            v.pendingEvents.erase(it);
        } else {
            // Dropping a release would leave a remote key held. Fail closed.
            if (ev.kind != IRIS_EVENT_MOTION) {
                v.pendingEvents.clear();
                IrisEvent end{};
                end.kind = IRIS_EVENT_CLOSE;
                v.pendingEvents.push_back(end);
            }
            return;
        }
    }
    v.pendingEvents.push_back(ev);
}

void emit_close_once(IrisViewer& v) {
    if (v.closeEmitted) {
        return;
    }
    v.closeEmitted = true;
    IrisEvent ev{};
    ev.kind = IRIS_EVENT_CLOSE;
    enqueue_event(v, ev);
}

void release_on_blur(IrisViewer& v) {
    v.localConsumedKeys.clear();
    v.toolbar = {};
    if (!v.hasFocus) return;
    v.hasFocus = false;
    v.forwardedKeys.clear();
    v.imeComposing = false;
    v.scrollAccumX = 0.0f;
    v.scrollAccumY = 0.0f;

    IrisEvent ev{};
    ev.kind = IRIS_EVENT_RELEASE_ALL;
    enqueue_event(v, ev);
}

bool has_printable_utf8(const std::string& text) noexcept {
    for (unsigned char c : text) {
        if (c >= 0x20 && c != 0x7F) {
            return true;
        }
    }
    return false;
}

void emit_utf8_text_chunks(IrisViewer& v, const std::string& text) {
    if (text.empty() || !has_printable_utf8(text)) {
        return;
    }

    constexpr std::size_t kMaxPayload = sizeof(IrisEvent::text) - 1;
    std::size_t offset = 0;
    while (offset < text.size()) {
        const std::size_t remaining = text.size() - offset;
        std::size_t chunk = std::min(remaining, kMaxPayload);

        // Avoid splitting multi-byte UTF-8 characters (e.g., CJK 3-byte / emoji 4-byte sequences).
        if (offset + chunk < text.size()) {
            std::size_t adjusted = chunk;
            while (adjusted > 0 &&
                   (static_cast<unsigned char>(text[offset + adjusted]) & 0xC0) == 0x80) {
                --adjusted;
            }
            if (adjusted > 0) {
                chunk = adjusted;
            }
        }

        IrisEvent ev{};
        ev.kind = IRIS_EVENT_TEXT;
        std::memcpy(ev.text, text.data() + offset, chunk);
        ev.text[chunk] = '\0';
        enqueue_event(v, ev);

        offset += chunk;
    }
}

int map_mouse_button(Uint8 sdlButton) noexcept {
    switch (sdlButton) {
        case SDL_BUTTON_LEFT:   return IRIS_BUTTON_LEFT;
        case SDL_BUTTON_RIGHT:  return IRIS_BUTTON_RIGHT;
        case SDL_BUTTON_MIDDLE: return IRIS_BUTTON_MIDDLE;
        default:                return 0;
    }
}

#if defined(__APPLE__)
// Keep AppKit clicks in the same ordered queue and use the same high-DPI
// conversion as other SDL backends. Cocoa numbers its buttons left/right/middle.
bool dispatch_apple_pointer(void* context, float x, float y, int button, bool down) {
    IrisViewer* v = validate_handle(context);
    if (!v || SDL_GetKeyboardFocus() != v->window) return false;
    SDL_Event event{};
    if (button < 0) {
        event.type = SDL_EVENT_MOUSE_MOTION;
        event.motion.windowID = v->windowID;
        event.motion.x = x;
        event.motion.y = y;
    } else {
        constexpr Uint8 buttons[] = {SDL_BUTTON_LEFT, SDL_BUTTON_RIGHT, SDL_BUTTON_MIDDLE};
        if (button > 2) return false;
        event.type = down ? SDL_EVENT_MOUSE_BUTTON_DOWN : SDL_EVENT_MOUSE_BUTTON_UP;
        event.button.windowID = v->windowID;
        event.button.x = x;
        event.button.y = y;
        event.button.button = buttons[button];
        event.button.down = down;
    }
    if (!SDL_PushEvent(&event)) v->appleInputOverflow = true;
    return true;
}

// Enqueue before interpretKeyEvents so the existing batch filter can associate
// each raw key with its following composition/commit. No nested AppKit pump.
int dispatch_apple_key(void* context, int usb, int modifiers, bool down, bool repeat) {
    IrisViewer* v = validate_handle(context);
    if (!v || SDL_GetKeyboardFocus() != v->window) return 0;
    SDL_Event event{};
    event.type = down ? SDL_EVENT_KEY_DOWN : SDL_EVENT_KEY_UP;
    event.key.windowID = v->windowID;
    event.key.scancode = static_cast<SDL_Scancode>(usb);
    event.key.down = down;
    event.key.repeat = repeat;
    event.key.mod = static_cast<SDL_Keymod>(
        ((modifiers & 1) ? SDL_KMOD_CTRL : 0) |
        ((modifiers & 2) ? SDL_KMOD_SHIFT : 0) |
        ((modifiers & 4) ? SDL_KMOD_ALT : 0) |
        ((modifiers & 8) ? SDL_KMOD_GUI : 0));
    if (!SDL_PushEvent(&event)) {
        // A lost key-up can leave a modifier pressed. Terminate the session.
        v->appleInputOverflow = true;
        return 1;
    }
    const bool functionKey = (usb >= SDL_SCANCODE_F1 && usb <= SDL_SCANCODE_F12) ||
                             (usb >= SDL_SCANCODE_F13 && usb <= SDL_SCANCODE_F24);
    const bool shortcut = (event.key.mod & (SDL_KMOD_CTRL | SDL_KMOD_GUI)) != 0;
    return down && !shortcut && !functionKey && SDL_TextInputActive(v->window) ? 2 : 1;
}
#endif

// Keys forwarded as scancodes even in Text/IME mode (when no IME composition is active).
bool is_text_mode_control_key(SDL_Scancode sc) noexcept {
    if ((sc >= SDL_SCANCODE_F1 && sc <= SDL_SCANCODE_F12) ||
        (sc >= SDL_SCANCODE_F13 && sc <= SDL_SCANCODE_F24)) {
        return true;
    }
    switch (sc) {
        case SDL_SCANCODE_RETURN:
        case SDL_SCANCODE_KP_ENTER:
        case SDL_SCANCODE_ESCAPE:
        case SDL_SCANCODE_BACKSPACE:
        case SDL_SCANCODE_TAB:
        case SDL_SCANCODE_INSERT:
        case SDL_SCANCODE_DELETE:
        case SDL_SCANCODE_HOME:
        case SDL_SCANCODE_END:
        case SDL_SCANCODE_PAGEUP:
        case SDL_SCANCODE_PAGEDOWN:
        case SDL_SCANCODE_RIGHT:
        case SDL_SCANCODE_LEFT:
        case SDL_SCANCODE_DOWN:
        case SDL_SCANCODE_UP:
        case SDL_SCANCODE_LSHIFT:
        case SDL_SCANCODE_RSHIFT:
        case SDL_SCANCODE_LCTRL:
        case SDL_SCANCODE_RCTRL:
        case SDL_SCANCODE_LGUI:
        case SDL_SCANCODE_RGUI:
        case SDL_SCANCODE_LALT:
        case SDL_SCANCODE_PRINTSCREEN:
        case SDL_SCANCODE_PAUSE:
        case SDL_SCANCODE_APPLICATION:
            return true;
        default:
            return false;
    }
}

void toggle_input_mode(IrisViewer& v) {
    // Forwarded keys keep their matching key-up even across a mode switch.
    v.textMode = !v.textMode;
    v.imeComposing = false;
    if (v.textMode) {
        SDL_StartTextInput(v.window);
        update_ime_candidate_area(v);
    } else {
        SDL_StopTextInput(v.window);
    }
    update_window_title(v);
}

void toggle_fullscreen(IrisViewer& v) noexcept {
    const bool isFs = (SDL_GetWindowFlags(v.window) & SDL_WINDOW_FULLSCREEN) != 0;
    if (!isFs) remember_windowed_rect(v);
    SDL_SetWindowFullscreen(v.window, !isFs);
}

void activate_control(IrisViewer& v, Item item, Uint64 now) {
    auto& bar = v.toolbar;
    bar.reveal(now);
    if (item != Item::Disconnect) bar.confirmUntil = 0;
    switch (item) {
        case Item::Ime:
            toggle_input_mode(v);
            break;
        case Item::Fullscreen:
            toggle_fullscreen(v);
            break;
        case Item::Scale:
            v.pixelPerfect = !v.pixelPerfect;
            update_window_title(v);
            break;
        case Item::Tools: {
            IrisEvent event{};
            event.kind = IRIS_EVENT_TOOLS;
            enqueue_event(v, event);
            break;
        }
        case Item::Disconnect:
            if (bar.confirmDisconnect(now)) emit_close_once(v);
            break;
        default:
            break;
    }
}

bool has_ime_or_text_for_key(const std::vector<RawWindowEvent>& batch, std::size_t keyIdx) noexcept {
    for (std::size_t j = keyIdx + 1; j < batch.size(); ++j) {
        const SDL_EventType t = static_cast<SDL_EventType>(batch[j].event.type);
        if (t == SDL_EVENT_KEY_DOWN) {
            break;
        }
        if (t == SDL_EVENT_TEXT_EDITING) {
            return true;
        }
        if (t == SDL_EVENT_TEXT_INPUT && has_printable_utf8(batch[j].textCopy)) {
            return true;
        }
    }
    return false;
}

void process_viewer_batch(IrisViewer& v, const std::vector<RawWindowEvent>& batch) {
    auto& bar = v.toolbar;
    const auto now = SDL_GetTicks();
    const auto before = bar;
    bool needsRedraw = bar.expire(now);
    bool imeEndedBeforeKey = false;

    for (std::size_t i = 0; i < batch.size(); ++i) {
        const SDL_Event& e = batch[i].event;
        const SDL_EventType type = static_cast<SDL_EventType>(e.type);
        // AppKit and SDL can queue a final commit or drag after focus is lost.
        if (!v.hasFocus && type >= SDL_EVENT_KEY_DOWN && type <= SDL_EVENT_MOUSE_WHEEL) continue;

        switch (type) {
            case SDL_EVENT_WINDOW_CLOSE_REQUESTED:
            case SDL_EVENT_WINDOW_DESTROYED:
                emit_close_once(v);
                break;

            case SDL_EVENT_WINDOW_FOCUS_LOST:
            case SDL_EVENT_WINDOW_MINIMIZED:
            case SDL_EVENT_WINDOW_HIDDEN:
                release_on_blur(v);
                break;

            case SDL_EVENT_WINDOW_MOUSE_LEAVE:
                bar.motion(Item::None, now);
                break;

            case SDL_EVENT_WINDOW_FOCUS_GAINED:
                v.hasFocus = true;
                if (v.textMode && !SDL_TextInputActive(v.window)) {
                    SDL_StartTextInput(v.window);
                    update_ime_candidate_area(v);
                }
                break;

            case SDL_EVENT_WINDOW_MOVED:
                remember_windowed_rect(v);
                break;
            case SDL_EVENT_WINDOW_ENTER_FULLSCREEN:
            case SDL_EVENT_WINDOW_LEAVE_FULLSCREEN:
                update_window_title(v);
                if (v.textMode) update_ime_candidate_area(v);
                needsRedraw = true;
                break;
            case SDL_EVENT_WINDOW_MAXIMIZED:
            case SDL_EVENT_WINDOW_RESIZED:
                remember_windowed_rect(v);
                [[fallthrough]];
            case SDL_EVENT_WINDOW_PIXEL_SIZE_CHANGED:
            case SDL_EVENT_WINDOW_DISPLAY_SCALE_CHANGED:
            case SDL_EVENT_WINDOW_RESTORED:
            case SDL_EVENT_WINDOW_SHOWN:
            case SDL_EVENT_WINDOW_EXPOSED:
                if (v.textMode) {
                    update_ime_candidate_area(v);
                }
                needsRedraw = true;
                break;

            case SDL_EVENT_RENDER_DEVICE_RESET:
            case SDL_EVENT_RENDER_TARGETS_RESET:
                if (v.texture) {
                    SDL_DestroyTexture(v.texture);
                    v.texture = nullptr;
                    v.textureWidth = 0;
                    v.textureHeight = 0;
                    v.hasFrame = false;
                    v.scaleModeSet = false;
                }
                break;

            case SDL_EVENT_MOUSE_MOTION: {
                const auto point = window_to_pixels(v, e.motion.x, e.motion.y);
                if (bar.motion(bar.hit(toolbar_layout(v), point), now)) break;
                v.lastMouseWinX = e.motion.x;
                v.lastMouseWinY = e.motion.y;
                IrisEvent out{};
                out.kind = IRIS_EVENT_MOTION;
                map_pointer_to_normalized(v, point, out.a, out.b);
                enqueue_event(v, out);
                break;
            }

            case SDL_EVENT_MOUSE_BUTTON_DOWN:
            case SDL_EVENT_MOUSE_BUTTON_UP: {
                const int btn = map_mouse_button(e.button.button);
                if (btn == 0) break;
                const auto point = window_to_pixels(v, e.button.x, e.button.y);
                const auto click = bar.button(bar.hit(toolbar_layout(v), point), e.button.button,
                                              type == SDL_EVENT_MOUSE_BUTTON_DOWN, now);
                if (click.local) {
                    if (click.action != Item::None) {
                        activate_control(v, click.action, now);
                        needsRedraw = true;
                    }
                    break;
                }
                v.lastMouseWinX = e.button.x;
                v.lastMouseWinY = e.button.y;
                if (type == SDL_EVENT_MOUSE_BUTTON_DOWN) {
                    if (v.textMode) {
                        update_ime_candidate_area(v);
                    }
                }
                IrisEvent out{};
                out.kind = IRIS_EVENT_BUTTON;
                map_pointer_to_normalized(v, point, out.a, out.b);
                out.c = btn;
                out.d = (type == SDL_EVENT_MOUSE_BUTTON_DOWN) ? 1 : 0;
                enqueue_event(v, out);
                break;
            }

            case SDL_EVENT_MOUSE_WHEEL: {
                const auto point = window_to_pixels(v, e.wheel.mouse_x, e.wheel.mouse_y);
                if (bar.localButtons || bar.hit(toolbar_layout(v), point) != Item::None) break;
                // SDL3: x positive right, y positive away (up). Protocol: a positive right, b positive down.
                const float dx = e.wheel.x;
                const float dy = -e.wheel.y;

                if ((dx > 0.0f && v.scrollAccumX < 0.0f) || (dx < 0.0f && v.scrollAccumX > 0.0f)) {
                    v.scrollAccumX = 0.0f;
                }
                if ((dy > 0.0f && v.scrollAccumY < 0.0f) || (dy < 0.0f && v.scrollAccumY > 0.0f)) {
                    v.scrollAccumY = 0.0f;
                }
                v.scrollAccumX += dx;
                v.scrollAccumY += dy;

                const int sx = static_cast<int>(std::trunc(v.scrollAccumX));
                const int sy = static_cast<int>(std::trunc(v.scrollAccumY));
                if (sx != 0 || sy != 0) {
                    v.scrollAccumX -= static_cast<float>(sx);
                    v.scrollAccumY -= static_cast<float>(sy);
                    IrisEvent out{};
                    out.kind = IRIS_EVENT_SCROLL;
                    out.a = sx;
                    out.b = sy;
                    enqueue_event(v, out);
                }
                break;
            }

            case SDL_EVENT_TEXT_EDITING: {
                const bool active = !batch[i].textCopy.empty();
                if (v.textMode) {
                    if (v.imeComposing && !active) {
                        imeEndedBeforeKey = true;
                    }
                    v.imeComposing = active;
                }
                break;
            }

            case SDL_EVENT_TEXT_INPUT: {
                if (v.textMode && v.localConsumedKeys.empty()) {
                    emit_utf8_text_chunks(v, batch[i].textCopy);
                }
                break;
            }

            case SDL_EVENT_KEY_DOWN: {
                const SDL_Scancode sc = e.key.scancode;
                if (sc == SDL_SCANCODE_UNKNOWN) {
                    break;
                }
                const int scInt = static_cast<int>(sc);

                // Never intercept the repeat of a key already down remotely.
                if (v.localConsumedKeys.count(scInt)) break;
                const auto item = iris_toolbar::shortcut(sc, e.key.mod);
                if (!e.key.repeat && !v.forwardedKeys.count(scInt) && item != Item::None) {
                    v.localConsumedKeys.insert(scInt);
                    // Consume only the trigger. Modifiers already forwarded
                    // still have matching up events, or one release on blur.
                    activate_control(v, item, now);
                    needsRedraw = true;
                    break;
                }
                if (bar.armed() && sc == SDL_SCANCODE_ESCAPE) {
                    v.localConsumedKeys.insert(scInt);
                    bar.confirmUntil = 0;
                    break;
                }
                if (sc < SDL_SCANCODE_LCTRL || sc > SDL_SCANCODE_RGUI) bar.confirmUntil = 0;

                if (v.textMode) {
                    const bool imeOrTextForKey =
                        v.imeComposing || imeEndedBeforeKey || has_ime_or_text_for_key(batch, i);
                    imeEndedBeforeKey = false;

                    const bool hasCmdMod =
                        (e.key.mod & static_cast<SDL_Keymod>(SDL_KMOD_CTRL | SDL_KMOD_GUI)) != 0;
                    const bool shouldForward =
                        !imeOrTextForKey && (hasCmdMod || is_text_mode_control_key(sc));

                    if (!shouldForward) {
                        break;
                    }
                }

                v.forwardedKeys.insert(scInt);
                IrisEvent out{};
                out.kind = IRIS_EVENT_KEY;
                out.a = scInt;
                out.b = 1;
                enqueue_event(v, out);
                break;
            }

            case SDL_EVENT_KEY_UP: {
                const SDL_Scancode sc = e.key.scancode;
                if (sc == SDL_SCANCODE_UNKNOWN) {
                    break;
                }
                const int scInt = static_cast<int>(sc);

                // A local shortcut, IME or focus change can consume a down
                // or release all forwarded keys before the physical key-up.
                v.localConsumedKeys.erase(scInt);
                if (!v.forwardedKeys.erase(scInt)) break;

                IrisEvent out{};
                out.kind = IRIS_EVENT_KEY;
                out.a = scInt;
                out.b = 0;
                enqueue_event(v, out);
                break;
            }

            default:
                break;
        }
    }

    if (before.armed() != bar.armed() || before.hover != bar.hover) update_window_title(v);
    if (v.hasFrame && (needsRedraw || before.expanded() != bar.expanded() ||
                       before.armed() != bar.armed() || before.hover != bar.hover)) {
        render_current_frame(v);
    }
}

SDL_WindowID extract_window_id(const SDL_Event& ev) noexcept {
    if (ev.type >= SDL_EVENT_WINDOW_FIRST && ev.type <= SDL_EVENT_WINDOW_LAST) {
        return ev.window.windowID;
    }
    switch (ev.type) {
        case SDL_EVENT_KEY_DOWN:
        case SDL_EVENT_KEY_UP:
            return ev.key.windowID;
        case SDL_EVENT_TEXT_EDITING:
            return ev.edit.windowID;
        case SDL_EVENT_TEXT_INPUT:
            return ev.text.windowID;
        case SDL_EVENT_MOUSE_MOTION:
            return ev.motion.windowID;
        case SDL_EVENT_MOUSE_BUTTON_DOWN:
        case SDL_EVENT_MOUSE_BUTTON_UP:
            return ev.button.windowID;
        case SDL_EVENT_MOUSE_WHEEL:
            return ev.wheel.windowID;
        case SDL_EVENT_RENDER_TARGETS_RESET:
        case SDL_EVENT_RENDER_DEVICE_RESET:
            return ev.render.windowID;
        default:
            return 0;
    }
}

// Drains SDL's queued events (bounded, non-blocking) and routes only session-window events.
void drain_sdl_event_queue() {
    std::unordered_map<IrisViewer*, std::vector<RawWindowEvent>> perViewerBatches;
    SDL_Event buf[kMaxPeepBatch];

    for (int iter = 0; iter < kMaxDrainIterations; ++iter) {
        const int count = SDL_PeepEvents(buf, kMaxPeepBatch, SDL_GETEVENT,
                                         SDL_EVENT_FIRST, SDL_EVENT_LAST);
        if (count <= 0) {
            break;
        }
        for (int i = 0; i < count; ++i) {
            const SDL_WindowID wid = extract_window_id(buf[i]);
            if (wid == 0) {
                continue;
            }
            auto it = g_viewers_by_window_id.find(wid);
            if (it == g_viewers_by_window_id.end() || !it->second) {
                continue;
            }
            RawWindowEvent raw{};
            raw.event = buf[i];
            if (buf[i].type == SDL_EVENT_TEXT_INPUT && buf[i].text.text) {
                raw.textCopy = buf[i].text.text;
            } else if (buf[i].type == SDL_EVENT_TEXT_EDITING && buf[i].edit.text) {
                raw.textCopy = buf[i].edit.text;
            }
            perViewerBatches[it->second].push_back(std::move(raw));
        }
        if (count < kMaxPeepBatch) {
            break;
        }
    }

    for (auto& kv : perViewerBatches) {
        if (g_live_viewers.find(kv.first) != g_live_viewers.end()) {
            process_viewer_batch(*kv.first, kv.second);
        }
    }
}

} // namespace

extern "C" {

static void* open_window(int width, int height, bool hidden, const IrisViewLayoutV2* saved = nullptr) {
    try {
        if (width <= 0 || height <= 0 || width > kMaxDimension || height > kMaxDimension) {
            return nullptr;
        }
        if (!ensure_sdl_video_initialized()) {
            return nullptr;
        }

        if (saved && (saved->width <= 0 || saved->height <= 0)) saved = nullptr;
        SDL_DisplayID display = SDL_GetPrimaryDisplay();
        if (saved) {
            const SDL_Rect previous{saved->x, saved->y, saved->width, saved->height};
            if (const auto target = SDL_GetDisplayForRect(&previous)) display = target;
        }
        SDL_Rect usable{};
        if (!SDL_GetDisplayUsableBounds(display, &usable) || usable.w <= 0 || usable.h <= 0) {
            usable = {0, 0, 1280, 800};
        }
        const SDL_Rect rect = initial_rect(usable, width, height, saved);
        const SDL_WindowFlags winFlags = SDL_WINDOW_RESIZABLE | SDL_WINDOW_HIGH_PIXEL_DENSITY |
            (hidden || saved ? SDL_WINDOW_HIDDEN : 0);
        SDL_Window* window = SDL_CreateWindow(build_window_title(false, false), rect.w, rect.h, winFlags);
        if (!window) {
            return nullptr;
        }

        SDL_SetWindowMinimumSize(window, std::min(320, rect.w), std::min(200, rect.h));
        if (saved) {
            // Wayland can leave placement entirely to the compositor.
            SDL_SetWindowPosition(window, rect.x, rect.y);
            if (!hidden) SDL_ShowWindow(window);
        }
        SDL_StopTextInput(window);

        SDL_Renderer* renderer = create_preferred_renderer(window);
        if (!renderer) {
            SDL_DestroyWindow(window);
            return nullptr;
        }

        // Non-blocking presentation keeps the host Tauri main thread responsive.
        SDL_SetRenderVSync(renderer, SDL_RENDERER_VSYNC_DISABLED);

        const SDL_WindowID wid = SDL_GetWindowID(window);
        if (wid == 0) {
            SDL_DestroyRenderer(renderer);
            SDL_DestroyWindow(window);
            return nullptr;
        }

        auto* viewer = new (std::nothrow) IrisViewer();
        if (!viewer) {
            SDL_DestroyRenderer(renderer);
            SDL_DestroyWindow(window);
            return nullptr;
        }

        viewer->window = window;
        viewer->windowed = rect;
        viewer->renderer = renderer;
        viewer->windowID = wid;
        viewer->frameWidth = width;
        viewer->frameHeight = height;
        viewer->hasFocus = (SDL_GetWindowFlags(window) & SDL_WINDOW_INPUT_FOCUS) != 0;

        if (SDL_PropertiesID rprops = SDL_GetRendererProperties(renderer)) {
            const Sint64 reported = SDL_GetNumberProperty(
                rprops, SDL_PROP_RENDERER_MAX_TEXTURE_SIZE_NUMBER, kMaxDimension);
            if (reported > 0 && reported < kMaxDimension) {
                viewer->maxTextureSize = static_cast<int>(reported);
            }
        }

        refresh_layout(*viewer);
        SDL_SetRenderDrawColor(renderer, 0, 0, 0, 255);
        SDL_RenderClear(renderer);
        SDL_RenderPresent(renderer);

#if defined(__APPLE__)
        void* cocoa = SDL_GetPointerProperty(SDL_GetWindowProperties(window),
                                             SDL_PROP_WINDOW_COCOA_WINDOW_POINTER, nullptr);
        viewer->appleKeys = iris_apple_keys_attach(cocoa, viewer, dispatch_apple_key,
                                                    dispatch_apple_pointer);
        if (!viewer->appleKeys) {
            delete viewer;
            SDL_DestroyRenderer(renderer);
            SDL_DestroyWindow(window);
            return nullptr;
        }
#endif
        g_live_viewers.insert(viewer);
        g_viewers_by_window_id[wid] = viewer;
        viewer->toolbar.reveal(SDL_GetTicks());
        if (saved) {
            iris_view_scale(viewer, saved->pixel_perfect);
            if (saved->text_mode) toggle_input_mode(*viewer);
            viewer->maximized = saved->maximized != 0;
            if (saved->maximized) SDL_MaximizeWindow(window);
            if (saved->fullscreen) SDL_SetWindowFullscreen(window, true);
        }
        return viewer;
    } catch (...) {
        return nullptr;
    }
}

IRIS_VIEWER_API void* iris_view_open(int width, int height) {
    return open_window(width, height, false);
}

IRIS_VIEWER_API void* iris_view_open_with_layout_v2(int width, int height, const IrisViewLayoutV2* layout) {
    return open_window(width, height, false, layout);
}

IRIS_VIEWER_API void iris_view_get_layout_v2(void* handle, IrisViewLayoutV2* layout) {
    auto* v = validate_handle(handle);
    if (!v || !layout) return;
    remember_windowed_rect(*v);
    const auto& rect = v->windowed;
    const bool fullscreen = (SDL_GetWindowFlags(v->window) & SDL_WINDOW_FULLSCREEN) != 0;
    *layout = {rect.x, rect.y, rect.w, rect.h, fullscreen, v->maximized, v->textMode, v->pixelPerfect};
}
// Run from the Tauri main thread, without reading any display or injecting input.
IRIS_VIEWER_API int iris_view_test_cycle(const unsigned char* frame) {
    const SDL_Rect desktop{0, 0, 1920, 1080};
    const auto preview = initial_rect(desktop, 480, 270, nullptr);
    const auto hd = initial_rect(desktop, 1920, 1080, nullptr);
    if (preview.w != hd.w || preview.h != hd.h || preview.w <= 960) return -3;

    void* handle = open_window(640, 360, true);
    if (!handle) return -1;
    auto* v = validate_handle(handle);
    IrisViewLayoutV2 saved{};
    bool ok = v && SDL_SetWindowSize(v->window, 800, 450);
    if (ok) {
        ok = iris_view_present(handle, frame, 320, 180) == 0;
        iris_view_scale(handle, 1);
        ok = ok && iris_view_present(handle, frame, 640, 360) == 0;
        v->textMode = true;
        v->imeComposing = true;
        iris_view_get_layout_v2(handle, &saved);
    }
    iris_view_close(handle);
    if (ok) {
        handle = open_window(320, 180, true, &saved);
        v = validate_handle(handle);
        ok = v && v->textMode && v->pixelPerfect && !v->imeComposing && !v->hasFrame &&
             v->pendingEvents.empty() && v->windowed.w == saved.width &&
             v->windowed.h == saved.height;
        iris_view_close(handle);
    }
    return ok && g_live_viewers.empty() && g_viewers_by_window_id.empty() ? 0 : -2;
}

IRIS_VIEWER_API int iris_view_present(void* handle, const unsigned char* nv12, int width, int height) {
    try {
        IrisViewer* v = validate_handle(handle);
        if (!v || !nv12) {
            return -1;
        }
        // Tightly packed NV12 (4:2:0 semi-planar) requires even dimensions >= 2.
        if (width < 2 || height < 2 || (width & 1) != 0 || (height & 1) != 0 ||
            width > v->maxTextureSize || height > v->maxTextureSize) {
            return -1;
        }

        if (!v->texture || v->textureWidth != width || v->textureHeight != height) {
            if (v->texture) {
                SDL_DestroyTexture(v->texture);
                v->texture = nullptr;
            }
            v->textureWidth = 0;
            v->textureHeight = 0;
            v->scaleModeSet = false;

            v->texture = create_nv12_texture(v->renderer, width, height);
            if (!v->texture) {
                return -1;
            }
            v->textureWidth = width;
            v->textureHeight = height;
        }

        const auto* yPlane = reinterpret_cast<const Uint8*>(nv12);
        const auto* uvPlane = yPlane + (static_cast<std::size_t>(width) * static_cast<std::size_t>(height));

        if (!SDL_UpdateNVTexture(v->texture, nullptr, yPlane, width, uvPlane, width)) {
            // Recover once from transient GPU device/texture invalidation.
            SDL_DestroyTexture(v->texture);
            v->texture = create_nv12_texture(v->renderer, width, height);
            v->scaleModeSet = false;
            if (!v->texture) {
                v->textureWidth = 0;
                v->textureHeight = 0;
                return -1;
            }
            if (!SDL_UpdateNVTexture(v->texture, nullptr, yPlane, width, uvPlane, width)) {
                return -1;
            }
        }

        v->frameWidth = width;
        v->frameHeight = height;
        v->hasFrame = true;

        return render_current_frame(*v) ? 0 : -1;
    } catch (...) {
        return -1;
    }
}

IRIS_VIEWER_API int iris_view_poll(void* handle, IrisEvent* out) {
    try {
        if (out) {
            std::memset(out, 0, sizeof(*out));
        }
        IrisViewer* v = validate_handle(handle);
        if (!v || !out) {
            return 0;
        }

#if defined(__APPLE__)
        if (v->appleInputOverflow) {
            out->kind = IRIS_EVENT_CLOSE;
            return 1;
        }
#endif
        // The disconnect hint can expire without a new frame or input event.
        if (v->toolbar.expire(SDL_GetTicks())) {
            update_window_title(*v);
            if (v->hasFrame) render_current_frame(*v);
        }
        if (v->pendingEvents.empty()) {
            // First consume any events already posted by the host OS/Tauri event loop.
            drain_sdl_event_queue();
#if !defined(__APPLE__)
            if (v->pendingEvents.empty()) {
                // Single non-blocking pump for standalone loops or Linux X11/Wayland sockets.
                SDL_PumpEvents();
                drain_sdl_event_queue();
            }
#endif
        }

        if (v->pendingEvents.empty()) {
            return 0;
        }

        *out = v->pendingEvents.front();
        v->pendingEvents.pop_front();
        return 1;
    } catch (...) {
        if (out) {
            std::memset(out, 0, sizeof(*out));
        }
        return 0;
    }
}

IRIS_VIEWER_API void iris_view_scale(void* handle, int pixelPerfect) {
    try {
        IrisViewer* v = validate_handle(handle);
        if (!v) {
            return;
        }
        const bool enable = (pixelPerfect != 0);
        if (v->pixelPerfect == enable) {
            return;
        }
        v->pixelPerfect = enable;
        update_window_title(*v);
        if (v->hasFrame) {
            render_current_frame(*v);
        } else {
            refresh_layout(*v);
        }
    } catch (...) {
    }
}

IRIS_VIEWER_API void iris_view_close(void* handle) {
    try {
        IrisViewer* v = validate_handle(handle);
        if (!v) {
            return;
        }

#if defined(__APPLE__)
        iris_apple_keys_detach(v->appleKeys);
#endif
        g_live_viewers.erase(v);
        if (v->windowID != 0) {
            auto it = g_viewers_by_window_id.find(v->windowID);
            if (it != g_viewers_by_window_id.end() && it->second == v) {
                g_viewers_by_window_id.erase(it);
            }
        }

        v->magic = 0;

        if (v->window && SDL_TextInputActive(v->window)) {
            SDL_StopTextInput(v->window);
        }
        if (v->texture) {
            SDL_DestroyTexture(v->texture);
            v->texture = nullptr;
        }
        if (v->renderer) {
            SDL_DestroyRenderer(v->renderer);
            v->renderer = nullptr;
        }
        if (v->window) {
            SDL_DestroyWindow(v->window);
            v->window = nullptr;
        }

        // Deliberately do NOT call SDL_Quit() so host Tauri loop & future sessions stay intact.
        delete v;
    } catch (...) {
    }
}

} // extern "C"
