//! One ordered queue for discrete input and committed text. A whole paste is
//! preflighted before admission and occupies one slot while it is paced out.
use crate::{Action, IrisMobile, Ordering, Phase};
use std::collections::VecDeque;
use unicode_segmentation::UnicodeSegmentation;

const BUSY: i32 = -3;
const TOO_LONG: i32 = -4;
const UNSUPPORTED: i32 = -5;
const MAX_BYTES: usize = 16 * 1024;
const MAX_PARTS: usize = 1024;
const MAX_PENDING: usize = 256;

enum Part {
    Text(String),
    Stroke(u16),
}

enum Item {
    Single(Action),
    Paste(VecDeque<Part>),
}

#[derive(Default)]
pub(super) struct Queue(VecDeque<Item>);

impl Queue {
    pub(super) fn clear(&mut self) {
        self.0.clear();
    }

    pub(super) fn push(&mut self, action: Action) -> bool {
        // Cancel unconsumed text on focus loss. Do not replay a paste after
        // a release barrier. Preserve already queued clicks and key pairs.
        if matches!(action, Action::Release) {
            self.0.retain(|i| matches!(i, Item::Single(_)));
        }
        // A long paste or transport backpressure can span many display
        // frames. Bound gesture history and keep slots for key/button releases.
        if matches!(action, Action::Move(..) | Action::Wheel(..)) {
            if self.0.len() >= MAX_PENDING - 16 {
                return true;
            }
            match (&action, self.0.back_mut()) {
                (Action::Move(..), Some(Item::Single(last @ Action::Move(..)))) => {
                    *last = action;
                    return true;
                }
                (Action::Wheel(x, y), Some(Item::Single(Action::Wheel(dx, dy)))) => {
                    // The host bounds a single wheel action to 32 steps.
                    *dx = dx.saturating_add(*x).clamp(-32, 32);
                    *dy = dy.saturating_add(*y).clamp(-32, 32);
                    return true;
                }
                _ => {}
            }
        }
        if self.0.len() == MAX_PENDING {
            return false;
        }
        self.0.push_back(Item::Single(action));
        true
    }

    fn paste(&mut self, parts: VecDeque<Part>) -> Result<(), i32> {
        // Reserve headroom for key/button releases. A busy UI keeps its draft.
        if self.0.len() >= MAX_PENDING / 2 || self.0.iter().any(|i| matches!(i, Item::Paste(_))) {
            return Err(BUSY);
        }
        self.0.push_back(Item::Paste(parts));
        Ok(())
    }

    pub(super) fn take(&mut self) -> Vec<Action> {
        let mut out = Vec::new();
        while matches!(self.0.front(), Some(Item::Single(_))) && out.len() < 64 {
            if let Some(Item::Single(action)) = self.0.pop_front() {
                out.push(action);
            }
        }
        if !out.is_empty() {
            return out;
        }
        if let Some(Item::Paste(parts)) = self.0.front_mut() {
            // Limit pressure on the host worker. Tab/Return always leave
            // together with their key-up, including at a tick boundary.
            while out.len() < 8 {
                match parts.pop_front() {
                    Some(Part::Stroke(code)) => {
                        out.push(Action::Key(code, true));
                        out.push(Action::Key(code, false));
                    }
                    Some(Part::Text(text)) => {
                        out.push(Action::Text(text));
                        break;
                    }
                    None => break,
                }
            }
            if parts.is_empty() {
                self.0.pop_front();
            }
        }
        out
    }
}

// Keep the existing wire actions. Quartz requires <=20 UTF-16 units per
// grapheme. Never cut a family emoji or combining sequence at a packet edge.
fn prepare(raw: &str) -> Result<VecDeque<Part>, i32> {
    let filtered: String = raw
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\r' | '\n' | '\t'))
        .collect();
    let mut parts = VecDeque::new();
    let mut text = String::new();
    let mut scalars = 0;
    for g in filtered.graphemes(true) {
        if g.encode_utf16().count() > 20 {
            return Err(UNSUPPORTED);
        }
        let stroke = match g {
            "\r\n" | "\n" | "\r" => Some(40),
            "\t" => Some(43),
            _ => None,
        };
        let count = g.chars().count();
        // 32 scalars fit in the protocol's 255-byte limit even at 4 bytes each.
        if !text.is_empty() && (stroke.is_some() || scalars + count > 32) {
            parts.push_back(Part::Text(std::mem::take(&mut text)));
            scalars = 0;
        }
        if let Some(code) = stroke {
            parts.push_back(Part::Stroke(code));
        } else {
            text.push_str(g);
            scalars += count;
        }
        if parts.len() > MAX_PARTS {
            return Err(TOO_LONG);
        }
    }
    if !text.is_empty() {
        parts.push_back(Part::Text(text));
    }
    if parts.is_empty() {
        return Err(UNSUPPORTED);
    }
    if parts.len() > MAX_PARTS {
        return Err(TOO_LONG);
    }
    Ok(parts)
}

impl IrisMobile {
    pub(super) fn enqueue(
        &self,
        epoch: u32,
        commit: impl FnOnce(&mut Queue) -> Result<(), i32>,
    ) -> i32 {
        // Validate and admit under the status lock so a concurrent epoch
        // change or revocation always clears anything accepted on the old grant.
        let Ok(status) = self.state.status.lock() else {
            return -1;
        };
        if !self.state.display.lock().is_ok_and(|d| d.epoch == epoch) {
            return -2;
        }
        if self.state.stop.load(Ordering::Acquire)
            || status.phase != Phase::Streaming
            || !status.control_granted
        {
            return -1;
        }
        let Ok(mut queue) = self.state.input.lock() else {
            return -1;
        };
        commit(&mut queue).err().unwrap_or(0)
    }
}

/// # Safety
/// Handle must remain live. The text pointer must be readable for size bytes.
#[no_mangle]
pub unsafe extern "C" fn iris_mobile_text_at(
    handle: Option<&IrisMobile>,
    epoch: u32,
    text: *const u8,
    size: usize,
) -> i32 {
    let Some(h) = handle else { return -1 };
    if size > MAX_BYTES {
        return TOO_LONG;
    }
    if text.is_null() {
        return UNSUPPORTED;
    }
    // SAFETY: the caller provides a live byte slice and we cap its size above.
    let Ok(raw) = std::str::from_utf8(unsafe { std::slice::from_raw_parts(text, size) }) else {
        return UNSUPPORTED;
    };
    match prepare(raw) {
        Ok(parts) => h.enqueue(epoch, |queue| queue.paste(parts)),
        Err(code) => code,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn streaming() -> IrisMobile {
        let h = IrisMobile {
            state: Default::default(),
            worker: std::thread::spawn(|| {}),
        };
        h.state.begin(1);
        {
            let mut status = h.state.status.lock().unwrap();
            status.set(Phase::Streaming, "");
            status.control_granted = true;
        }
        h
    }

    fn send(h: &IrisMobile, text: &str) -> i32 {
        unsafe { iris_mobile_text_at(Some(h), 1, text.as_ptr(), text.len()) }
    }

    #[test]
    fn segmented_paste_has_one_admission_and_does_not_exhaust_the_control_queue() {
        let h = streaming();
        let table = vec!["A"; 130].join("\t");
        assert_eq!(send(&h, &table), 0);
        assert_eq!(send(&h, "second"), BUSY);
        let mut q = h.state.input.lock().unwrap();
        let mut emitted = Vec::new();
        loop {
            let tick = q.take();
            if tick.is_empty() {
                break;
            }
            assert!(tick.len() <= 8);
            assert!(!matches!(tick.last(), Some(Action::Key(_, true))));
            emitted.extend(tick);
        }
        assert_eq!(emitted.len(), 388);
        for (i, a) in emitted.iter().enumerate() {
            assert_eq!(
                *a,
                match i % 3 {
                    0 => Action::Text("A".into()),
                    1 => Action::Key(43, true),
                    _ => Action::Key(43, false),
                }
            );
        }
        assert!(!h.state.stop.load(Ordering::Acquire));
    }

    #[test]
    fn whole_graphemes_and_balanced_control_pairs_survive_chunking() {
        let family = "👨‍👩‍👧‍👦";
        let raw = format!(
            "{}{}{}\r\n\t\u{1b}",
            "雪".repeat(31),
            family,
            "🌈".repeat(200)
        );
        let mut q = Queue::default();
        q.paste(prepare(&raw).unwrap()).unwrap();
        let mut restored = String::new();
        let mut keys = Vec::new();
        loop {
            let batch = q.take();
            if batch.is_empty() {
                break;
            }
            for action in batch {
                assert!(crate::allowed(&action));
                match action {
                    Action::Text(text) => {
                        if text.contains('👨') {
                            assert!(text.starts_with(family));
                        }
                        restored.push_str(&text);
                    }
                    a => keys.push(a),
                }
            }
        }
        assert_eq!(restored, raw.trim_end_matches("\r\n\t\u{1b}"));
        assert_eq!(
            keys,
            [
                Action::Key(40, true),
                Action::Key(40, false),
                Action::Key(43, true),
                Action::Key(43, false)
            ]
        );
    }

    #[test]
    fn rejected_commits_leave_both_the_channel_and_session_intact() {
        let h = streaming();
        assert_eq!(send(&h, &"x".repeat(MAX_BYTES + 1)), TOO_LONG);
        assert_eq!(send(&h, &"\t".repeat(MAX_PARTS + 1)), TOO_LONG);
        assert_eq!(
            send(&h, &format!("prefix a{}", "\u{301}".repeat(20))),
            UNSUPPORTED
        );
        assert!(h.state.input.lock().unwrap().take().is_empty());
        assert!(!h.state.stop.load(Ordering::Acquire));
        assert_eq!(send(&h, "你好"), 0);
    }

    #[test]
    fn scrolling_during_a_maximum_paste_leaves_room_for_releases() {
        let h = streaming();
        let input = |json: &std::ffi::CStr| {
            assert_eq!(
                unsafe { crate::iris_mobile_input_at(Some(&h), 1, json.as_ptr()) },
                0
            );
        };
        assert_eq!(send(&h, &"a".repeat(MAX_BYTES)), 0);
        for _ in 0..1024 {
            input(c"{\"Wheel\":[1,-1]}");
        }
        {
            let q = h.state.input.lock().unwrap();
            assert_eq!(q.0.len(), 2);
            assert!(matches!(
                q.0.back(),
                Some(Item::Single(Action::Wheel(32, -32)))
            ));
        }
        // Even alternating gestures that cannot coalesce must not consume
        // every slot while the sender is stalled.
        for _ in 0..1024 {
            input(c"{\"Move\":[20,30]}");
            input(c"{\"Wheel\":[1,1]}");
        }
        input(c"{\"Key\":[43,true]}");
        input(c"{\"Key\":[43,false]}");
        input(c"\"Release\"");
        assert!(!h.state.stop.load(Ordering::Acquire));
        let mut q = h.state.input.lock().unwrap();
        let mut actions = Vec::new();
        while !q.0.is_empty() {
            actions.extend(q.take());
        }
        assert!(actions.ends_with(&[
            Action::Key(43, true),
            Action::Key(43, false),
            Action::Release
        ]));
    }

    #[test]
    fn release_and_epoch_change_cancel_text_without_replaying_it() {
        let h = streaming();
        assert_eq!(send(&h, &"A".repeat(256)), 0);
        {
            let mut q = h.state.input.lock().unwrap();
            assert_eq!(q.take(), [Action::Text("A".repeat(32))]);
            assert!(q.push(Action::Release));
            assert_eq!(q.take(), [Action::Release]);
            assert!(q.take().is_empty());
        }
        assert_eq!(send(&h, "old"), 0);
        h.state.begin(2);
        assert!(h.state.input.lock().unwrap().take().is_empty());
        assert_eq!(send(&h, "old"), -2);
    }
}
