// Standalone C++17 test. The controls and hit tests only need SDL3 headers.
#include "viewer_controls.hpp"

#include <cassert>
#include <initializer_list>
#include <set>
#include <string>
#include <utility>

using namespace iris_toolbar;

int main() {
    constexpr SDL_Keymod chord = SDL_KMOD_LCTRL | SDL_KMOD_LALT | SDL_KMOD_LSHIFT;
    for (auto key : {SDL_SCANCODE_F8, SDL_SCANCODE_F11, SDL_SCANCODE_F12}) {
        assert(shortcut(key, 0) == Item::None);
        assert(shortcut(key, chord) == Item::None);
    }
    assert(shortcut(SDL_SCANCODE_I, chord) == Item::Ime);
    assert(shortcut(SDL_SCANCODE_F, chord) == Item::Fullscreen);
    assert(shortcut(SDL_SCANCODE_P, chord) == Item::Scale);
    assert(shortcut(SDL_SCANCODE_T, chord) == Item::Tools);
    assert(shortcut(SDL_SCANCODE_D, chord) == Item::Disconnect);
    assert(shortcut(SDL_SCANCODE_D, SDL_KMOD_CTRL | SDL_KMOD_ALT) == Item::None);
    assert(shortcut(SDL_SCANCODE_D, chord | SDL_KMOD_GUI) == Item::None);
    assert(shortcut(SDL_SCANCODE_D, chord | SDL_KMOD_MODE) == Item::None);

    assert(!hint(Item::None, false, false, false, false));
    assert(!hint(Item::Handle, false, false, false, false));
    for (auto [item, key] : {std::pair{Item::Ime, 'I'}, {Item::Fullscreen, 'F'}, {Item::Scale, 'P'},
                             {Item::Tools, 'T'}, {Item::Disconnect, 'D'}}) {
        assert(std::string(hint(item, false, false, false, false)).back() == key);
        // A pending disconnect outranks whatever the pointer is over.
        assert(std::string(hint(item, true, false, false, false)).find("Esc") != std::string::npos);
    }
    assert(hint(Item::None, true, false, false, false));
    for (auto item : {Item::Ime, Item::Fullscreen, Item::Scale}) {
        assert(std::string(hint(item, false, false, false, false)) != hint(item, false, true, true, true));
    }

    for (float scale : {1.0f, 1.25f, 1.5f, 2.0f}) {
        const Layout layout(320, 200, scale);
        Controls bar;
        SDL_FPoint handle{};
        std::set<Item> found;
        for (int y = 0; y < 200; ++y) {
            for (int x = 0; x < 320; ++x) {
                if (layout.hit(x, y, false) == Item::Handle) handle = {float(x), float(y)};
                found.insert(layout.hit(x, y, true));
            }
        }
        for (auto item : {Item::Ime, Item::Fullscreen, Item::Scale, Item::Tools, Item::Disconnect}) {
            assert(found.count(item));
        }
        assert(bar.hit(layout, handle) == Item::Handle);
        assert(bar.motion(Item::Handle, 1));
        assert(bar.expanded() && bar.hit(layout, handle) != Item::None);
        assert(!bar.motion(Item::None, 2));
        assert(bar.expire(2 + Controls::linger));
        assert(!bar.expanded());

        // A drag that originated remotely releases remotely, even over the bar.
        assert(!bar.button(Item::None, SDL_BUTTON_LEFT, true, 3000).local);
        assert(bar.hit(layout, handle) == Item::None);
        assert(!bar.button(Item::None, SDL_BUTTON_LEFT, false, 3100).local);
        assert(bar.hit(layout, handle) == Item::Handle);
        // A local drag or right-click must neither activate a button nor leak out.
        assert(bar.button(Item::Ime, SDL_BUTTON_LEFT, true, 3200).local);
        assert(bar.motion(Item::None, 3250));
        assert(!bar.expire(6000));
        auto click = bar.button(Item::None, SDL_BUTTON_LEFT, false, 6200);
        assert(click.local && click.action == Item::None);
        assert(bar.button(Item::Disconnect, SDL_BUTTON_RIGHT, true, 6300).local);
        click = bar.button(Item::Disconnect, SDL_BUTTON_RIGHT, false, 6400);
        assert(click.local && click.action == Item::None);
        assert(bar.button(Item::Scale, SDL_BUTTON_LEFT, true, 6500).local);
        click = bar.button(Item::Scale, SDL_BUTTON_LEFT, false, 6600);
        assert(click.local && click.action == Item::Scale);

        assert(!bar.confirmDisconnect(7000));
        assert(bar.expire(7000 + Controls::confirmation));
        assert(!bar.armed());
        assert(!bar.confirmDisconnect(11000));
        assert(bar.confirmDisconnect(12000));
        assert(!bar.armed());
    }
}
