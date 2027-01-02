//! Pure recording device, never calls platform input or permission APIs.
use super::*;
use std::{cell::RefCell, rc::Rc};

#[derive(Default)]
struct Trace {
    controls: Vec<(Control, bool)>,
    motion: Vec<(i32, i32)>,
    scroll: Vec<(i32, i32)>,
    text: String,
    fail_next: bool,
    fail_after: Option<usize>,
}

impl Device for Rc<RefCell<Trace>> {
    fn send(&mut self, event: Event<'_>, _: &[Control]) -> Result<()> {
        let mut trace = self.borrow_mut();
        if std::mem::take(&mut trace.fail_next) || trace.fail_after == Some(trace.controls.len()) {
            trace.fail_after = None;
            return Err("mock failure".into());
        }
        match event {
            Event::Change(key, down) => trace.controls.push((key, down)),
            Event::Motion(x, y) => trace.motion.push((x, y)),
            Event::Scroll(x, y) => trace.scroll.push((x, y)),
            Event::Text(text) => trace.text.push_str(text),
        }
        Ok(())
    }
}

#[test]
fn shortcuts_release_prior_keys_and_drag_then_use_the_target_layout() {
    let (mut input, trace) = fixture();
    input.set_remote_mac(!cfg!(target_os = "macos"));
    input.key(224, true).unwrap();
    input.button(0, 0, 1, true).unwrap();
    input.shortcut(&[224, 225, 41]).unwrap();
    let key = |usb| map_key(usb, false).unwrap();
    assert_eq!(
        trace.borrow().controls,
        [
            (key(227), true),
            (Control::Button(1), true),
            (Control::Button(1), false),
            (key(227), false),
            (key(224), true),
            (key(225), true),
            (key(41), true),
            (key(41), false),
            (key(225), false),
            (key(224), false),
        ]
    );
    assert!(input.held.is_empty());
    input.key(224, true).unwrap();
    assert_eq!(input.held, [key(227)]);
}

#[test]
fn failed_shortcut_must_pass_a_release_check_before_input_can_continue() {
    let (mut input, trace) = fixture();
    // Both downs succeed, then the target key fails to lift.
    trace.borrow_mut().fail_after = Some(2);
    assert!(input.shortcut(&[226, 43]).is_err());
    assert_eq!(input.held, [map_key(43, false).unwrap()]);
    trace.borrow_mut().fail_next = true;
    assert!(input.pause().is_err());
    assert!(!input.held.is_empty());
    input.pause().unwrap();
    assert!(input.held.is_empty());
    input.shortcut(&[226, 43]).unwrap();
    assert!(input.held.is_empty());
}

#[test]
fn shortcuts_validate_before_pressing_and_unwind_partial_failures() {
    let (mut input, trace) = fixture();
    assert!(input.shortcut(&[226, 0]).is_err());
    assert!(trace.borrow().controls.is_empty());
    let alt = map_key(226, false).unwrap();
    trace.borrow_mut().fail_after = Some(1);
    assert!(input.shortcut(&[226, 43]).is_err());
    assert_eq!(trace.borrow().controls, [(alt, true), (alt, false)]);
    assert!(input.held.is_empty());
    trace.borrow_mut().fail_after = Some(4);
    assert!(input.shortcut(&[226, 43]).is_err());
    let tab = map_key(43, false).unwrap();
    assert_eq!(input.held, [tab]);
    drop(input);
    assert_eq!(
        &trace.borrow().controls[2..],
        [(alt, true), (tab, true), (alt, false), (tab, false)]
    );
}

fn fixture() -> (Input, Rc<RefCell<Trace>>) {
    let trace = Rc::new(RefCell::new(Trace::default()));
    let input = Input {
        device: Box::new(trace.clone()),
        size: (3840, 2160),
        origin: (0, 0),
        held: vec![],
        swap_ctrl: false,
    };
    (input, trace)
}

#[test]
fn changing_displays_releases_a_drag_and_maps_each_edge_in_global_coordinates() {
    let (mut input, trace) = fixture();
    input.button(0, 0, 1, true).unwrap();
    input.select_display(-1920, -240, 1920, 1080).unwrap();
    input.motion(0, 0).unwrap();
    input.motion(u16::MAX, u16::MAX).unwrap();
    input.select_display(3840, 360, 1080, 1920).unwrap();
    input.button(u16::MAX, 0, 2, true).unwrap();
    let trace = trace.borrow();
    assert_eq!(
        trace.controls,
        [
            (Control::Button(1), true),
            (Control::Button(1), false),
            (Control::Button(2), true)
        ]
    );
    assert_eq!(
        trace.motion,
        [(0, 0), (-1920, -240), (-1, 839), (4919, 360)]
    );
}

#[test]
fn invalid_display_or_failed_release_preserves_the_old_mapping() {
    let (mut input, trace) = fixture();
    input.key(4, true).unwrap();
    assert!(input.select_display(1, 0, 1, 800).is_err());
    assert!(input.select_display(i32::MAX, 0, 2, 800).is_err());
    trace.borrow_mut().fail_next = true;
    assert!(input.select_display(4000, 0, 1920, 1080).is_err());
    input.motion(u16::MAX, u16::MAX).unwrap();
    assert_eq!(trace.borrow().motion, [(3839, 2159)]);
    drop(input);
    assert_eq!(trace.borrow().controls.len(), 2);
}

#[test]
fn hid_page_and_shortcut_mapping() {
    let a = map_key(4, false).unwrap();
    #[cfg(target_os = "macos")]
    assert_eq!(a, Control::Key { usb: 4, scan: 0 });
    #[cfg(windows)]
    assert_eq!(a, Control::Key { usb: 4, scan: 0x1e });
    #[cfg(target_os = "linux")]
    assert_eq!(a, Control::Key { usb: 4, scan: 0x26 });
    assert_eq!(map_key(224, true), map_key(227, false));
    assert_eq!(map_key(227, true), map_key(224, false));
    assert_eq!(map_key(228, true), map_key(228, false));
    assert_ne!(map_key(40, false), map_key(88, false)); // Main and keypad Enter
    for reserved in [0, 1, 3, 50, 102, 256, u16::MAX] {
        assert!(map_key(reserved, false).is_none());
    }
}

#[test]
fn portal_keys_use_evdev_and_the_same_hid_and_shortcut_policy() {
    assert_eq!(portal_keycode(4, false), Some(30));
    assert_eq!(portal_keycode(224, false), Some(29));
    assert_eq!(portal_keycode(227, true), Some(29));
    assert_eq!(portal_keycode(224, true), Some(125));
    assert_eq!(portal_keycode(228, true), Some(97));
    for code in [0, 3, 50, 102, 256, u16::MAX] {
        assert_eq!(portal_keycode(code, false), None);
    }
}

#[test]
fn held_key_repeats_keep_one_release_and_preserve_modifiers() {
    for code in [4, 42, 76, 79, 80, 81, 82] {
        // A, Backspace, Delete, arrows
        let (mut input, trace) = fixture();
        let shift = map_key(225, false).unwrap();
        let key = map_key(code, false).unwrap();
        input.key(225, true).unwrap();
        for _ in 0..3 {
            input.key(code, true).unwrap();
        }
        assert_eq!(input.held, [shift, key]);
        input.key(code, false).unwrap();
        input.key(code, false).unwrap();
        drop(input);

        let mut expected = vec![(shift, true), (key, true)];
        #[cfg(any(windows, target_os = "macos"))]
        expected.extend([(key, true); 2]);
        expected.extend([(key, false), (shift, false)]);
        assert_eq!(trace.borrow().controls, expected);
    }
}

#[test]
fn modifier_and_lock_keys_never_repeat() {
    let (mut input, trace) = fixture();
    input.set_remote_mac(!cfg!(target_os = "macos"));
    for code in [57, 71, 83].into_iter().chain(224..=231) {
        let Some(key) = map_key(code, true) else {
            continue;
        };
        input.key(code, true).unwrap();
        input.key(code, true).unwrap();
        input.release_all();
        assert_eq!(trace.borrow().controls, [(key, true), (key, false)]);
        trace.borrow_mut().controls.clear();
    }
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn failed_repeat_leaves_one_key_for_drop_to_release() {
    let (mut input, trace) = fixture();
    let key = map_key(42, false).unwrap();
    input.key(42, true).unwrap();
    trace.borrow_mut().fail_next = true;
    assert!(input.key(42, true).is_err());
    drop(input);
    assert_eq!(trace.borrow().controls, [(key, true), (key, false)]);
}

#[test]
fn disconnect_releases_only_held_inputs_in_reverse_order() {
    let (mut input, trace) = fixture();
    input.set_remote_mac(!cfg!(target_os = "macos"));
    input.key(6, false).unwrap();
    input.key(224, true).unwrap();
    input.key(224, true).unwrap();
    input.key(6, true).unwrap();
    input.button(0, 0, 1, true).unwrap();
    drop(input);
    let command = map_key(227, false).unwrap();
    let c = map_key(6, false).unwrap();
    let left = Control::Button(1);
    assert_eq!(
        trace.borrow().controls,
        [
            (command, true),
            (c, true),
            (left, true),
            (left, false),
            (c, false),
            (command, false)
        ]
    );
}

#[test]
fn release_failure_does_not_abandon_modifiers_and_drop_retries() {
    let (mut input, trace) = fixture();
    trace.borrow_mut().fail_next = true;
    assert!(input.key(4, true).is_err());
    assert!(input.held.is_empty());
    input.key(225, true).unwrap();
    input.key(4, true).unwrap();
    trace.borrow_mut().fail_next = true;
    assert!(input.pause().is_err());
    assert_eq!(input.held, [map_key(4, false).unwrap()]);
    drop(input);
    assert_eq!(trace.borrow().controls.len(), 4);
}

#[test]
fn stale_button_release_and_invalid_button_never_jump_the_pointer() {
    let (mut input, trace) = fixture();
    input.button(123, 123, 1, false).unwrap();
    assert!(input.button(123, 123, 4, true).is_err());
    input.button(0, u16::MAX, 2, true).unwrap();
    input.button(u16::MAX, 0, 2, false).unwrap();
    input.motion(32768, 32768).unwrap();
    assert_eq!(trace.borrow().motion, [(0, 2159), (3839, 0), (1920, 1080)]);
    assert_eq!(trace.borrow().controls.len(), 2);
}

#[test]
fn failed_motion_still_releases_a_drag() {
    let (mut input, trace) = fixture();
    input.button(0, 0, 3, true).unwrap();
    trace.borrow_mut().fail_next = true;
    assert!(input.button(1, 2, 3, false).is_err());
    assert!(input.held.is_empty());
}

#[test]
fn scrolling_is_bounded_even_for_signed_extremes() {
    let (mut input, trace) = fixture();
    input.scroll(i32::MIN, i32::MAX).unwrap();
    input.scroll(0, 0).unwrap();
    assert_eq!(trace.borrow().scroll, [(-32, 32)]);
}

#[test]
fn ime_commits_cannot_synthesize_shortcuts_or_control_characters() {
    let (mut input, trace) = fixture();
    input.key(224, true).unwrap();
    trace.borrow_mut().fail_next = true;
    assert!(input.text("x").is_err());
    assert!(input.text("a\0b").is_err());
    assert!(input.text("\n").is_err());
    assert!(input.text(&"a".repeat(256)).is_err());
    input.text("你好 👩🏻‍💻").unwrap();
    assert!(input.held.is_empty());
    assert_eq!(trace.borrow().text, "你好 👩🏻‍💻");
}

#[cfg(target_os = "macos")]
#[test]
fn quartz_rejects_the_whole_oversized_commit_before_touching_modifiers() {
    let (mut input, trace) = fixture();
    input.key(224, true).unwrap();
    assert!(!input
        .text(&format!("prefix a{}", "\u{301}".repeat(20)))
        .unwrap());
    assert!(trace.borrow().text.is_empty());
    assert_eq!(input.held.len(), 1);
    let allowed = format!("a{}", "\u{301}".repeat(19));
    assert!(input.text(&allowed).unwrap());
    assert_eq!(trace.borrow().text, allowed);
    assert!(input.held.is_empty());
}
