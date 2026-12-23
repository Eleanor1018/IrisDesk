#pragma once

#include "viewer_toolbar.hpp"

namespace iris_toolbar {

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
