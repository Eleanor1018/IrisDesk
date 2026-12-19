// Tauri owns NSApplication. AppKit reaches SDL's NSWindow for mouse events,
// but its default keyDown:/keyUp: are empty. Keep one *local* monitor while
// this viewer is key, and route only events explicitly addressed to it.
#import <AppKit/AppKit.h>

#include <cstdint>

namespace {
// Darwin virtual key positions -> USB HID keyboard usages (SDL3 scancodes).
// A position, not the localized character, survives layouts and IME changes.
// Zero means this key is handled locally (e.g. Fn, media and power).
constexpr std::uint8_t hid[128] = {
    4, 22, 7, 9, 11, 10, 29, 27, 6, 25, 100, 5, 20, 26, 8, 21,       // 00
    28, 23, 30, 31, 32, 33, 35, 34, 46, 38, 36, 45, 37, 39, 48, 18, // 10
    24, 47, 12, 19, 40, 15, 13, 52, 14, 51, 49, 54, 56, 17, 16, 55, // 20
    43, 44, 53, 42, 0, 41, 231, 227, 225, 57, 226, 224, 229, 230, 228, 0, // 30
    108, 99, 0, 85, 0, 87, 0, 83, 0, 0, 0, 84, 88, 0, 86, 109,       // 40
    110, 103, 98, 89, 90, 91, 92, 93, 94, 95, 111, 96, 97, 137, 135, 133, // 50
    62, 63, 64, 60, 65, 66, 145, 68, 144, 104, 107, 105, 0, 67, 101, 69, // 60
    0, 106, 73, 74, 75, 76, 61, 77, 59, 78, 58, 80, 79, 81, 82, 0,   // 70
};
static_assert(hid[0] == 4 && hid[55] == 227 && hid[99] == 60);
static_assert(hid[100] == 65 && hid[103] == 68 && hid[111] == 69);

// Dispatch results: 0 = local, 1 = forwarded, 2 = also ask the SDL text client.
using Dispatch = int (*)(void*, int, int, bool, bool);
constexpr NSEventModifierFlags masks[] = {
    NSEventModifierFlagControl, NSEventModifierFlagShift,
    NSEventModifierFlagOption, NSEventModifierFlagCommand
};
}

@interface IrisViewerKeyboard : NSObject {
    __weak NSWindow* _window;
    void* _context;
    Dispatch _dispatch;
    id _monitor;
    unsigned _held;
}
- (instancetype)initWithWindow:(NSWindow*)window context:(void*)context dispatch:(Dispatch)dispatch;
- (void)detach;
@end

@implementation IrisViewerKeyboard

- (instancetype)initWithWindow:(NSWindow*)window context:(void*)context dispatch:(Dispatch)dispatch {
    if ((self = [super init])) {
        _window = window;
        _context = context;
        _dispatch = dispatch;
        NSNotificationCenter* center = NSNotificationCenter.defaultCenter;
        [center addObserver:self selector:@selector(activate:) name:NSWindowDidBecomeKeyNotification object:window];
        [center addObserver:self selector:@selector(deactivate:) name:NSWindowDidResignKeyNotification object:window];
        [center addObserver:self selector:@selector(deactivate:) name:NSWindowWillCloseNotification object:window];
        if (window.isKeyWindow) [self activate:nil];
    }
    return self;
}

- (NSEvent*)route:(NSEvent*)event {
    NSWindow* window = _window;
    if (!_context || !window || event.window != window || NSApp.keyWindow != window ||
        !NSApp.active || window.attachedSheet || NSApp.modalWindow) {
        return event;
    }

    const unsigned code = event.keyCode;
    if (code >= 128 || !hid[code]) return event;
    const unsigned key = hid[code];
    const NSEventModifierFlags flags = event.modifierFlags;
    int modifiers = 0;
    for (int i = 0; i < 4; ++i) {
        if (flags & masks[i]) modifiers |= (1 << i);
    }

    if (event.type == NSEventTypeFlagsChanged) {
        // SDL's window already tracks Caps Lock. Track the two sides of each
        // ordinary modifier independently, and never read global key state.
        if (key < 224 || key > 231) return event;
        const unsigned bit = 1u << (key - 224);
        const bool down = (flags & masks[key & 3]) && !(_held & bit);
        if (down) _held |= bit;
        else _held &= ~bit;
        _dispatch(_context, key, modifiers, down, false);
        return event;
    }

    const bool down = event.type == NSEventTypeKeyDown;
    const int action = _dispatch(_context, key, modifiers, down, event.isARepeat);
    if (!action) return event;
    if (action == 2) {
        // SDL_StartTextInput installs an NSTextInputClient on this window.
        // Its insertText/setMarkedText produce normal SDL text/edit events.
        NSResponder* editor = window.firstResponder;
        if (![editor conformsToProtocol:@protocol(NSTextInputClient)]) {
            // During a Space/fullscreen transition AppKit can temporarily put
            // the content view in front of the editor. SDL keeps the client
            // attached directly to this viewer's content view.
            editor = nil;
            for (NSView* child in window.contentView.subviews) {
                if ([child conformsToProtocol:@protocol(NSTextInputClient)]) {
                    editor = child;
                    break;
                }
            }
        }
        [editor interpretKeyEvents:@[event]];
    }
    // Don't let local app menus consume remote Command shortcuts a second time.
    return nil;
}

- (void)activate:(NSNotification*)notification {
    if (_monitor || !_context) return;
    __weak IrisViewerKeyboard* weakSelf = self;
    _monitor = [NSEvent addLocalMonitorForEventsMatchingMask:
        NSEventMaskKeyDown | NSEventMaskKeyUp | NSEventMaskFlagsChanged
        handler:^NSEvent*(NSEvent* event) {
            IrisViewerKeyboard* keyboard = weakSelf;
            return keyboard ? [keyboard route:event] : event;
        }];
}

- (void)deactivate:(NSNotification*)notification {
    if (_monitor) [NSEvent removeMonitor:_monitor];
    _monitor = nil;
    _held = 0;
}

- (void)detach {
    _context = nullptr;
    [NSNotificationCenter.defaultCenter removeObserver:self];
    [self deactivate:nil];
}
@end

extern "C" void* iris_apple_keys_attach(void* window, void* context, Dispatch dispatch) {
    if (!window || !context || !dispatch || !NSThread.isMainThread) return nullptr;
    IrisViewerKeyboard* keyboard = [[IrisViewerKeyboard alloc]
        initWithWindow:(__bridge NSWindow*)window context:context dispatch:dispatch];
    return (__bridge_retained void*)keyboard;
}

extern "C" void iris_apple_keys_detach(void* token) {
    IrisViewerKeyboard* keyboard = (__bridge_transfer IrisViewerKeyboard*)token;
    [keyboard detach];
}
