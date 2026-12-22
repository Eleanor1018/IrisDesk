//! Use Quartz directly. Enigo 0.6.1 accumulates a 20 ms drop delay per posted
//! event on macOS, which can stall disconnect after high-rate mouse input.

use super::{Control, Device, Event, Result};
use core_graphics::{
    display::CGDisplay,
    event::{
        CGEvent, CGEventFlags as Flags, CGEventTapLocation, CGEventType as Kind,
        CGMouseButton as Button, EventField, KeyCode, ScrollEventUnit,
    },
    event_source::{CGEventSource, CGEventSourceStateID},
    geometry::CGPoint,
};
use std::time::{Duration, Instant};
use unicode_segmentation::UnicodeSegmentation;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightPostEventAccess() -> bool;
}

pub(super) fn open() -> Result<(impl Device, (i32, i32))> {
    // SAFETY: the no-argument preflight queries permission without prompting.
    if !unsafe { CGPreflightPostEventAccess() } {
        return Err("请在系统设置的「隐私与安全性 → 辅助功能」中允许 IrisDesk 控制此 Mac".into());
    }
    let source =
        CGEventSource::new(CGEventSourceStateID::Private).map_err(|_| "无法创建独立的输入源")?;
    // Quartz events use global logical points, not Retina backing pixels.
    let size = CGDisplay::main().bounds().size;
    let quartz = Quartz {
        source,
        cursor: CGPoint::new(0., 0.),
        last_click: None,
    };
    Ok((quartz, (size.width as i32, size.height as i32)))
}

struct Quartz {
    source: CGEventSource,
    cursor: CGPoint,
    last_click: Option<Click>,
}

struct Click {
    at: Instant,
    position: CGPoint,
    button: u8,
    count: i64,
}

impl Quartz {
    fn click_count(&mut self, button: u8, down: bool) -> i64 {
        let last = self.last_click.as_ref().filter(|c| c.button == button);
        if !down {
            return last.map_or(1, |c| c.count);
        }
        let count = last
            .filter(|c| {
                c.at.elapsed() < Duration::from_millis(500)
                    && (c.position.x - self.cursor.x).abs() <= 4.
                    && (c.position.y - self.cursor.y).abs() <= 4.
            })
            .map_or(1, |c| c.count + 1);
        self.last_click = Some(Click {
            at: Instant::now(),
            position: self.cursor,
            button,
            count,
        });
        count
    }

    fn commit(&self, text: &str) -> Result<()> {
        // Use one balanced key pair per grapheme. Quartz truncates strings
        // over 20 UTF-16 units, so reject oversized clusters before posting.
        let clusters = text.graphemes(true);
        if clusters.clone().any(|g| g.encode_utf16().count() > 20) {
            return Err("输入法单个字符过长".into());
        }
        for cluster in clusters {
            let create = |down| {
                CGEvent::new_keyboard_event(self.source.clone(), KeyCode::SPACE, down)
                    .map_err(|_| "无法创建输入法事件")
            };
            for event in [create(true)?, create(false)?] {
                event.set_flags(Flags::empty());
                event.set_string(cluster);
                event.post(CGEventTapLocation::HID);
            }
        }
        Ok(())
    }
}

impl Device for Quartz {
    fn send(&mut self, event: Event<'_>, held: &[Control]) -> Result<()> {
        let source = self.source.clone();
        let native = match event {
            Event::Text(text) => return self.commit(text),
            Event::Change(key @ Control::Key { scan, .. }, down) => {
                CGEvent::new_keyboard_event(source, scan, down).inspect(|e| {
                    if down && held.contains(&key) {
                        e.set_integer_value_field(EventField::KEYBOARD_EVENT_AUTOREPEAT, 1);
                    }
                })
            }
            Event::Change(Control::Button(button), down) => {
                let (kind, native_button) = match (button, down) {
                    (1, true) => (Kind::LeftMouseDown, Button::Left),
                    (1, false) => (Kind::LeftMouseUp, Button::Left),
                    (2, true) => (Kind::RightMouseDown, Button::Right),
                    (2, false) => (Kind::RightMouseUp, Button::Right),
                    (_, true) => (Kind::OtherMouseDown, Button::Center),
                    (_, false) => (Kind::OtherMouseUp, Button::Center),
                };
                CGEvent::new_mouse_event(source, kind, self.cursor, native_button).inspect(|e| {
                    e.set_integer_value_field(
                        EventField::MOUSE_EVENT_CLICK_STATE,
                        self.click_count(button, down),
                    );
                    e.set_integer_value_field(
                        EventField::MOUSE_EVENT_BUTTON_NUMBER,
                        native_button as i64,
                    );
                })
            }
            Event::Motion(x, y) => {
                self.cursor = CGPoint::new(x.into(), y.into());
                let (kind, button) = held
                    .iter()
                    .rev()
                    .find_map(|key| match key {
                        Control::Button(1) => Some((Kind::LeftMouseDragged, Button::Left)),
                        Control::Button(2) => Some((Kind::RightMouseDragged, Button::Right)),
                        Control::Button(3) => Some((Kind::OtherMouseDragged, Button::Center)),
                        _ => None,
                    })
                    .unwrap_or((Kind::MouseMoved, Button::Left));
                CGEvent::new_mouse_event(source, kind, self.cursor, button)
            }
            Event::Scroll(x, y) => {
                CGEvent::new_scroll_event(source, ScrollEventUnit::LINE, 2, -y, -x, 0)
            }
        }
        .map_err(|_| "无法创建系统输入事件")?;
        native.set_flags(modifiers(held, event));
        native.post(CGEventTapLocation::HID);
        Ok(())
    }
}

// Derive flags from pressed sides, including the pending transition. Releasing
// the left Shift must not cancel a still-held right Shift.
fn modifiers(held: &[Control], event: Event<'_>) -> Flags {
    let pressed = match event {
        Event::Change(key, true) => Some(key),
        _ => None,
    };
    let mut flags = Flags::empty();
    for key in held.iter().copied().chain(pressed) {
        if event == Event::Change(key, false) {
            continue;
        }
        if let Control::Key { usb, .. } = key {
            flags |= match usb {
                224 | 228 => Flags::CGEventFlagControl,
                225 | 229 => Flags::CGEventFlagShift,
                226 | 230 => Flags::CGEventFlagAlternate,
                227 | 231 => Flags::CGEventFlagCommand,
                _ => Flags::empty(),
            };
        }
    }
    flags
}

#[test]
fn opposing_modifiers_release_independently() {
    let left = super::map_key(225, false).unwrap();
    let right = super::map_key(229, false).unwrap();
    assert_eq!(
        modifiers(&[], Event::Change(left, true)),
        Flags::CGEventFlagShift
    );
    assert_eq!(
        modifiers(&[left, right], Event::Change(left, false)),
        Flags::CGEventFlagShift
    );
    assert!(modifiers(&[right], Event::Change(right, false)).is_empty());
}
