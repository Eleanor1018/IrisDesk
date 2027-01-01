//! Session-scoped, opt-in plain-text synchronization. Create only after both
//! peers agree and drop on revocation, disconnection or renegotiation.

mod revision;

use crate::devices::contains_invite;
#[cfg(target_os = "macos")]
use arboard::SetExtApple;
#[cfg(windows)]
use arboard::SetExtWindows;
use iris_protocol::Message;
use revision::Revisions;
use sha2::{Digest, Sha256};

const MANUAL_LIMIT: usize = 4 * 1024;
const TOO_LONG: &str = "剪贴板文本过长，本次未同步";
const UNAVAILABLE: &str = "无法访问本机剪贴板";

pub struct Clipboard {
    system: arboard::Clipboard,
    revisions: Revisions,
    changes: Changes,
}

impl Clipboard {
    pub fn new(paired: bool) -> Result<Self, String> {
        let mut system = arboard::Clipboard::new().map_err(|_| UNAVAILABLE)?;
        // A manual invitation can still reach a legacy desktop with a 4 KiB limit.
        let limit = if paired {
            Message::CLIPBOARD_LIMIT
        } else {
            MANUAL_LIMIT
        };
        let mut revisions = Revisions::new();
        let changes = Changes::baseline(system.get_text(), limit, revisions.read())?;
        Ok(Self {
            system,
            revisions,
            changes,
        })
    }

    pub fn poll(&mut self) -> Result<Option<Message>, &'static str> {
        let before = self.revisions.read();
        let text = self.system.get_text();
        self.changes.observe(before, text, self.revisions.read())
    }

    pub fn apply(&mut self, text: &str, allowed: impl FnOnce() -> bool) -> Result<(), String> {
        self.changes.receive(text, self.revisions.read(), |value| {
            let writer = self.system.set();
            #[cfg(target_os = "macos")]
            let writer = writer.exclude_from_history();
            #[cfg(windows)]
            let writer = writer.exclude_from_monitoring();
            // Acquiring Windows clipboard ownership may itself have blocked.
            // Check the grant at the final boundary before writing any data.
            if !allowed() {
                return Err(UNAVAILABLE.into());
            }
            writer.text(value).map_err(|_| UNAVAILABLE.to_owned())?;
            Ok(self.revisions.after_write())
        })
    }
}

// Keep just the previous fingerprint. Do not retain or log local clipboard data.
#[derive(PartialEq)]
enum Content {
    Unreadable,
    Skip,
    TooLong,
    Text([u8; 32]),
}

struct Changes {
    last: Content,
    limit: usize,
    revision: Option<u64>,
    non_text: bool,
    raced: bool,
}

impl Changes {
    fn baseline(
        initial: Result<String, arboard::Error>,
        limit: usize,
        revision: Option<u64>,
    ) -> Result<Self, String> {
        let last = match initial {
            Ok(text) => classify(&text, limit),
            Err(arboard::Error::ContentNotAvailable) => Content::Unreadable,
            // A failed initial read could make an existing secret look new.
            Err(_) => return Err(UNAVAILABLE.into()),
        };
        Ok(Self {
            last,
            limit,
            revision,
            non_text: false,
            raced: false,
        })
    }

    fn observe(
        &mut self,
        before: Option<u64>,
        text: Result<String, arboard::Error>,
        after: Option<u64>,
    ) -> Result<Option<Message>, &'static str> {
        // Another copy (or Windows delayed rendering) raced this read.
        // Leave the revision unconsumed and sample it again next poll.
        self.raced = before != after;
        if self.raced {
            return Ok(None);
        }
        let text = match text {
            Ok(text) => text,
            Err(arboard::Error::ContentNotAvailable) => {
                // An incoming copy must replace an image even on systems
                // without a revision counter. Keep the old fingerprint:
                // X11 also reports this error when a text owner times out.
                self.non_text = true;
                return Ok(None);
            }
            Err(_) => return Ok(None),
        };
        self.non_text = false;
        let current = classify(&text, self.limit);
        if !self.changed(after) && (self.last == current || self.last == Content::Unreadable) {
            // Keep a known serial across a temporary counter outage. With
            // neither initial text nor a serial, the first successful read
            // establishes the baseline, never an outbound copy.
            if self.revision.is_none() {
                self.last = current;
                self.revision = after;
            }
            return Ok(None);
        }
        self.last = current;
        self.revision = after;
        match self.last {
            Content::Unreadable | Content::Skip => Ok(None),
            Content::TooLong => Err(TOO_LONG),
            Content::Text(_) => Message::clipboard(text).map(Some).ok_or(TOO_LONG),
        }
    }

    fn changed(&self, revision: Option<u64>) -> bool {
        self.revision
            .zip(revision)
            .is_some_and(|(old, new)| old != new)
    }

    fn receive(
        &mut self,
        text: &str,
        before: Option<u64>,
        write: impl FnOnce(&str) -> Result<Option<u64>, String>,
    ) -> Result<(), String> {
        let current = classify(text, self.limit);
        if !matches!(current, Content::Text(_)) {
            return Err("剪贴板内容不符合纯文本同步规则".into());
        }
        // A local copy raced the last read. Give it one stable sample
        // before a concurrent inbound write can replace it.
        if self.raced {
            return Err(UNAVAILABLE.into());
        }
        // The user may have copied an image since the previous poll.
        // Compare with the live revision before deduplicating a remote copy.
        if self.last != current || self.non_text || self.changed(before) {
            self.revision = write(text)?;
            self.last = current;
            self.non_text = false;
        }
        Ok(())
    }
}

fn classify(text: &str, limit: usize) -> Content {
    if text.len() > limit {
        return Content::TooLong;
    }
    if text.is_empty() || text.contains('\0') || contains_invite(text) {
        return Content::Skip;
    }
    // A platform line-ending conversion is not a new user copy.
    Content::Text(Sha256::digest(text.replace("\r\n", "\n")).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn observed(changes: &mut Changes, text: String) -> Result<Option<Message>, &'static str> {
        changes.observe(None, Ok(text), None)
    }

    #[test]
    fn already_present_content_stays_local_and_busy_initial_reads_fail_closed() {
        assert!(
            Changes::baseline(Err(arboard::Error::ClipboardOccupied), MANUAL_LIMIT, None).is_err()
        );
        let mut changes = Changes::baseline(Ok("private".into()), MANUAL_LIMIT, None).unwrap();
        assert!(observed(&mut changes, "private".into()).unwrap().is_none());
        assert_eq!(
            observed(&mut changes, "新内容".into()).unwrap(),
            Some(Message::Clipboard("新内容".into()))
        );
        assert!(observed(&mut changes, "新内容".into()).unwrap().is_none());
    }

    fn with_revision(text: &str, serial: u64) -> Changes {
        Changes::baseline(Ok(text.into()), MANUAL_LIMIT, Some(serial)).unwrap()
    }

    fn poll(changes: &mut Changes, text: &str, serial: u64) -> Option<Message> {
        changes
            .observe(Some(serial), Ok(text.into()), Some(serial))
            .unwrap()
    }

    #[test]
    fn recopied_text_replaces_an_image_even_before_the_receiver_polls() {
        for image_seen in [false, true] {
            let mut a = with_revision("a", 1);
            let mut b = with_revision("b", 20);
            for (send, receive) in [(2, 20), (3, 22)] {
                let Some(Message::Clipboard(text)) = poll(&mut a, "X", send) else {
                    panic!("missing copy")
                };
                assert_eq!(text, "X");
                assert!(poll(&mut a, "X", send).is_none());
                let mut written = false;
                b.receive(&text, Some(receive), |_| {
                    written = true;
                    Ok(Some(receive + 1))
                })
                .unwrap();
                assert!(written);
                assert!(poll(&mut b, "X", receive + 1).is_none());
                if image_seen && send == 2 {
                    assert!(b
                        .observe(Some(22), Err(arboard::Error::ContentNotAvailable), Some(22))
                        .unwrap()
                        .is_none());
                }
            }
        }
    }

    #[test]
    fn busy_or_racing_reads_do_not_consume_a_copy_or_leak_the_previous_value() {
        let mut changes = with_revision("private", 7);
        for error in [
            arboard::Error::ClipboardOccupied,
            arboard::Error::ContentNotAvailable,
        ] {
            assert!(changes
                .observe(Some(7), Err(error), Some(7))
                .unwrap()
                .is_none());
            assert!(poll(&mut changes, "private", 7).is_none());
        }
        assert!(changes
            .observe(Some(8), Err(arboard::Error::ClipboardOccupied), Some(8))
            .unwrap()
            .is_none());
        assert!(changes
            .observe(Some(8), Ok("stale".into()), Some(9))
            .unwrap()
            .is_none());
        assert_eq!(
            poll(&mut changes, "private", 9),
            Some(Message::Clipboard("private".into()))
        );
        assert!(poll(&mut changes, "private", 9).is_none());
    }

    #[test]
    fn a_local_copy_during_a_read_wins_over_a_concurrent_remote_write() {
        let mut changes = with_revision("old", 7);
        assert!(changes
            .observe(Some(7), Ok("old".into()), Some(8))
            .unwrap()
            .is_none());
        assert!(changes
            .receive("remote", Some(8), |_| panic!("would overwrite fresh text"))
            .is_err());
        assert_eq!(
            poll(&mut changes, "new", 8),
            Some(Message::Clipboard("new".into()))
        );
        assert!(changes.receive("remote", Some(8), |_| Ok(Some(9))).is_ok());
        assert!(poll(&mut changes, "remote", 9).is_none());
    }

    #[test]
    fn delayed_baseline_text_stays_local_until_a_new_copy() {
        let mut changes = Changes::baseline(
            Err(arboard::Error::ContentNotAvailable),
            MANUAL_LIMIT,
            Some(7),
        )
        .unwrap();
        assert!(poll(&mut changes, "private", 7).is_none());
        assert!(observed(&mut changes, "private".into()).unwrap().is_none());
        assert_eq!(
            poll(&mut changes, "X", 8),
            Some(Message::Clipboard("X".into()))
        );
        assert!(observed(&mut changes, "X".into()).unwrap().is_none());
        assert_eq!(
            poll(&mut changes, "X", 9),
            Some(Message::Clipboard("X".into()))
        );
    }

    #[test]
    fn unknown_baseline_and_counter_require_a_silent_first_successful_read() {
        for revision in [None, Some(7)] {
            let mut changes =
                Changes::baseline(Err(arboard::Error::ContentNotAvailable), MANUAL_LIMIT, None)
                    .unwrap();
            assert!(changes
                .observe(revision, Err(arboard::Error::ClipboardOccupied), revision)
                .unwrap()
                .is_none());
            for _ in 0..2 {
                assert!(changes
                    .observe(revision, Ok("private".into()), revision)
                    .unwrap()
                    .is_none());
            }
            let next = revision.map(|n| n + 1);
            assert_eq!(
                changes.observe(next, Ok("fresh".into()), next).unwrap(),
                Some(Message::Clipboard("fresh".into()))
            );
        }
    }

    #[test]
    fn without_revisions_non_text_allows_a_remote_recopy_but_busy_does_not() {
        let mut changes = Changes::baseline(Ok("X".into()), MANUAL_LIMIT, None).unwrap();
        changes
            .observe(None, Err(arboard::Error::ClipboardOccupied), None)
            .unwrap();
        changes
            .receive("X", None, |_| panic!("busy is not a new copy"))
            .unwrap();
        changes
            .observe(None, Err(arboard::Error::ContentNotAvailable), None)
            .unwrap();
        let mut writes = 0;
        changes
            .receive("X", None, |_| {
                writes += 1;
                Ok(None)
            })
            .unwrap();
        assert_eq!(writes, 1);
        assert!(observed(&mut changes, "X".into()).unwrap().is_none());
    }

    #[test]
    fn post_write_revision_handles_multi_step_updates_and_interleaved_local_text() {
        let mut changes = with_revision("local", 1);
        changes.receive("X\n", Some(1), |_| Ok(Some(4))).unwrap();
        assert!(poll(&mut changes, "X\r\n", 4).is_none());
        changes.receive("remote", Some(4), |_| Ok(Some(9))).unwrap();
        assert_eq!(
            poll(&mut changes, "concurrent", 9),
            Some(Message::Clipboard("concurrent".into()))
        );
        assert!(poll(&mut changes, "untrusted WAN1-private", 10).is_none());
        assert!(poll(&mut changes, "untrusted WAN1-private", 11).is_none());
    }

    #[test]
    fn missing_counter_recovers_without_echoing_the_previous_value() {
        let mut changes = with_revision("initial", 1);
        changes.receive("X", Some(1), |_| Ok(None)).unwrap();
        assert!(poll(&mut changes, "X", 3).is_none());
        assert_eq!(
            poll(&mut changes, "X", 4),
            Some(Message::Clipboard("X".into()))
        );
    }

    #[test]
    fn rejects_embedded_invites_empty_and_oversized_values_both_directions() {
        let mut changes =
            Changes::baseline(Err(arboard::Error::ContentNotAvailable), MANUAL_LIMIT, None)
                .unwrap();
        for text in [
            "",
            "embedded\0nul",
            "邀请 iris-lan-v1.private",
            "code WAN1-private",
            "123456789@invite:private",
        ] {
            assert!(observed(&mut changes, text.into()).unwrap().is_none());
            let error = changes
                .receive(text, None, |_| panic!("unexpected write"))
                .unwrap_err();
            assert!(!error.contains("private"));
        }
        for limit in [MANUAL_LIMIT, Message::CLIPBOARD_LIMIT] {
            let mut changes = Changes::baseline(Ok("".into()), limit, None).unwrap();
            let long = "🦀".repeat(limit / 4 + 1);
            assert_eq!(observed(&mut changes, long.clone()).unwrap_err(), TOO_LONG);
            assert!(observed(&mut changes, long.clone()).unwrap().is_none());
            assert!(changes
                .receive(&long, None, |_| panic!("unexpected write"))
                .is_err());
            let allowed = "🦀".repeat(limit / 4);
            assert_eq!(
                observed(&mut changes, allowed.clone()).unwrap(),
                Some(Message::Clipboard(allowed))
            );
        }
    }

    #[test]
    fn escaped_text_does_not_overflow_the_packet_or_block_the_next_copy() {
        let limit = Message::CLIPBOARD_LIMIT;
        let mut changes = Changes::baseline(Ok("".into()), limit, None).unwrap();
        assert_eq!(
            observed(&mut changes, "\u{1}".repeat(limit)).unwrap_err(),
            TOO_LONG
        );
        assert!(observed(&mut changes, "ok".into()).unwrap().is_some());
    }

    #[test]
    fn echoes_are_suppressed_and_failed_remote_writes_can_retry() {
        let mut changes = Changes::baseline(Ok("old".into()), MANUAL_LIMIT, None).unwrap();
        let text = "remote\ntext";
        assert!(changes.receive(text, None, |_| Err("busy".into())).is_err());
        assert!(observed(&mut changes, "old".into()).unwrap().is_none());
        let mut writes = 0;
        for _ in 0..2 {
            changes
                .receive(text, None, |_| {
                    writes += 1;
                    Ok(None)
                })
                .unwrap();
        }
        assert_eq!(writes, 1);
        assert!(observed(&mut changes, "remote\r\ntext".into())
            .unwrap()
            .is_none());
        assert_eq!(
            observed(&mut changes, "local".into()).unwrap(),
            Some(Message::Clipboard("local".into()))
        );
    }
}
