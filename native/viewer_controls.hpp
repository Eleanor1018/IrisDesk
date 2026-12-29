#pragma once

#include "viewer_toolbar.hpp"

namespace iris_toolbar {

// Works seamlessly in both C++17 (u8"" -> const char*) and C++20+ (u8"" -> const char8_t*).
inline const char* as_utf8(const char* s) noexcept { return s; }
#if defined(__cpp_char8_t)
inline const char* as_utf8(const char8_t* s) noexcept {
    return reinterpret_cast<const char*>(s);
}
#endif

// The toolbar is local to an SDL window. None of these states survives a
// transport restart, including a partially confirmed disconnect.
struct Controls {
    static constexpr Uint64 linger = 1600;
    static constexpr Uint64 confirmation = 3000;

    Item hover = Item::None;
    Item pressed = Item::None;
    Uint32 localButtons = 0;
    Uint32 remoteButtons = 0;
    Uint64 hideAt = 0;
    Uint64 confirmUntil = 0;

    bool expanded() const { return hideAt != 0; }
    bool armed() const { return confirmUntil != 0; }

    void reveal(Uint64 now) { hideAt = now + linger; }

    bool expire(Uint64 now) {
        const bool hadConfirmation = armed();
        if (now >= confirmUntil) confirmUntil = 0;
        if (expanded() && now >= hideAt && !armed() && !localButtons && hover == Item::None) {
            hideAt = 0;
            return true;
        }
        return hadConfirmation != armed();
    }

    Item hit(const Layout& layout, SDL_FPoint point) const {
        if (remoteButtons) return Item::None;
        const auto item = layout.hit(point.x, point.y, expanded());
        // Expanding the handle under a stationary pointer must never leave
        // a clickable hole through to the remote desktop.
        return expanded() && item == Item::None ? layout.hit(point.x, point.y, false) : item;
    }

    bool motion(Item item, Uint64 now) {
        if (item != Item::None || hover != Item::None) reveal(now);
        hover = item;
        return localButtons || item != Item::None;
    }

    struct Click {
        bool local;
        Item action = Item::None;
    };

    // The first press owns the entire drag. A remote drag ending on a
    // toolbar button still needs its remote button-up, and vice versa.
    Click button(Item item, Uint8 button, bool down, Uint64 now) {
        const Uint32 bit = SDL_BUTTON_MASK(button);
        const bool local = motion(item, now);
        if (down) {
            if (!local) {
                confirmUntil = 0;
                remoteButtons |= bit;
                return {false};
            }
            if (button == SDL_BUTTON_LEFT && !localButtons) pressed = item;
            localButtons |= bit;
            return {true};
        }
        if (remoteButtons & bit) {
            remoteButtons &= ~bit;
            return {false};
        }
        if (!(localButtons & bit)) return {true}; // e.g. release after focus loss
        localButtons &= ~bit;
        if (button != SDL_BUTTON_LEFT) return {true};
        const auto activated = pressed == item ? item : Item::None;
        pressed = Item::None;
        return {true, activated};
    }

    bool confirmDisconnect(Uint64 now) {
        if (now < confirmUntil) {
            confirmUntil = 0;
            return true;
        }
        confirmUntil = now + confirmation;
        return false;
    }
};

#ifdef __APPLE__
#define IRIS_CHORD "Control+Option+Shift+"
#else
#define IRIS_CHORD "Ctrl+Alt+Shift+"
#endif

// UTF-8 hint for the window title. The renderer has no text of its own.
// Null means the regular title applies.
inline const char* hint(Item hover, bool armed, bool textMode, bool fullscreen, bool pixelPerfect) {
    if (armed) return as_utf8(u8"再次点击断开，按 Esc 取消");
    switch (hover) {
        case Item::Ime:
            return textMode ? as_utf8(u8"关闭中文输入 " IRIS_CHORD "I") : as_utf8(u8"中文输入 " IRIS_CHORD "I");
        case Item::Fullscreen:
            return fullscreen ? as_utf8(u8"退出全屏 " IRIS_CHORD "F") : as_utf8(u8"全屏 " IRIS_CHORD "F");
        case Item::Scale:
            return pixelPerfect ? as_utf8(u8"适配窗口 " IRIS_CHORD "P") : as_utf8(u8"像素对齐 " IRIS_CHORD "P");
        case Item::Tools: return as_utf8(u8"会话工具 " IRIS_CHORD "T");
        case Item::Disconnect: return as_utf8(u8"断开连接 " IRIS_CHORD "D");
        default: return nullptr;
    }
}

#undef IRIS_CHORD

inline Item shortcut(SDL_Scancode sc, SDL_Keymod mods) {
    if (!(mods & SDL_KMOD_CTRL) || !(mods & SDL_KMOD_ALT) || !(mods & SDL_KMOD_SHIFT) ||
        (mods & (SDL_KMOD_GUI | SDL_KMOD_MODE))) {
        return Item::None;
    }
    switch (sc) {
        case SDL_SCANCODE_I: return Item::Ime;
        case SDL_SCANCODE_F: return Item::Fullscreen;
        case SDL_SCANCODE_P: return Item::Scale;
        case SDL_SCANCODE_T: return Item::Tools;
        case SDL_SCANCODE_D: return Item::Disconnect;
        default: return Item::None;
    }
}

} // namespace iris_toolbar
