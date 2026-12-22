//! Session-scoped, opt-in plain-text synchronization. Create only after both
//! peers agree and drop on revocation, disconnection or renegotiation.

use crate::devices::contains_invite;
#[cfg(target_os = "macos")]
use arboard::SetExtApple;
#[cfg(windows)]
use arboard::SetExtWindows;
use iris_protocol::Message;
use sha2::{Digest, Sha256};

const MANUAL_LIMIT: usize = 4 * 1024;
const TOO_LONG: &str = "剪贴板文本过长，本次未同步";
const UNAVAILABLE: &str = "无法访问本机剪贴板";

pub struct Clipboard {
    system: arboard::Clipboard,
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
        let changes = Changes::baseline(system.get_text(), limit)?;
        Ok(Self { system, changes })
    }

    pub fn poll(&mut self) -> Result<Option<Message>, &'static str> {
        // A busy clipboard or a non-text item must not reset the baseline.
        let Ok(text) = self.system.get_text() else {
            return Ok(None);
        };
        self.changes.observe(text)
    }

    pub fn apply(&mut self, text: &str) -> Result<(), String> {
        self.changes.receive(text, |value| {
            let writer = self.system.set();
            #[cfg(target_os = "macos")]
            let writer = writer.exclude_from_history();
            #[cfg(windows)]
            let writer = writer.exclude_from_monitoring();
            writer.text(value).map_err(|_| UNAVAILABLE.to_owned())
        })
    }
}

// Keep just the previous fingerprint. Do not retain or log local clipboard data.
#[derive(PartialEq)]
enum Content {
    Skip,
    TooLong,
    Text([u8; 32]),
}

struct Changes {
    last: Content,
    limit: usize,
}

impl Changes {
    fn baseline(initial: Result<String, arboard::Error>, limit: usize) -> Result<Self, String> {
        let last = match initial {
            Ok(text) => classify(&text, limit),
            Err(arboard::Error::ContentNotAvailable) => Content::Skip,
            // A failed initial read could make an existing secret look new.
            Err(_) => return Err(UNAVAILABLE.into()),
        };
        Ok(Self { last, limit })
    }

    fn observe(&mut self, text: String) -> Result<Option<Message>, &'static str> {
        let current = classify(&text, self.limit);
        if self.last == current {
            return Ok(None);
        }
        self.last = current;
        match self.last {
            Content::Skip => Ok(None),
            Content::TooLong => Err(TOO_LONG),
            Content::Text(_) => Message::clipboard(text).map(Some).ok_or(TOO_LONG),
        }
    }

    fn receive(
        &mut self,
        text: &str,
        write: impl FnOnce(&str) -> Result<(), String>,
    ) -> Result<(), String> {
        let current = classify(text, self.limit);
        if !matches!(current, Content::Text(_)) {
            return Err("剪贴板内容不符合纯文本同步规则".into());
        }
        if self.last != current {
            write(text)?;
            self.last = current;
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

    #[test]
    fn already_present_content_stays_local_and_busy_initial_reads_fail_closed() {
        assert!(Changes::baseline(Err(arboard::Error::ClipboardOccupied), MANUAL_LIMIT).is_err());
        let mut changes = Changes::baseline(Ok("private".into()), MANUAL_LIMIT).unwrap();
        assert!(changes.observe("private".into()).unwrap().is_none());
        assert_eq!(
            changes.observe("新内容".into()).unwrap(),
            Some(Message::Clipboard("新内容".into()))
        );
        assert!(changes.observe("新内容".into()).unwrap().is_none());
    }

    #[test]
    fn rejects_embedded_invites_empty_and_oversized_values_both_directions() {
        let mut changes =
            Changes::baseline(Err(arboard::Error::ContentNotAvailable), MANUAL_LIMIT).unwrap();
        for text in [
            "",
            "embedded\0nul",
            "邀请 iris-lan-v1.private",
            "code WAN1-private",
            "123456789@invite:private",
        ] {
            assert!(changes.observe(text.into()).unwrap().is_none());
            let error = changes
                .receive(text, |_| panic!("unexpected write"))
                .unwrap_err();
            assert!(!error.contains("private"));
        }
        for limit in [MANUAL_LIMIT, Message::CLIPBOARD_LIMIT] {
            let mut changes = Changes::baseline(Ok("".into()), limit).unwrap();
            let long = "🦀".repeat(limit / 4 + 1);
            assert_eq!(changes.observe(long.clone()).unwrap_err(), TOO_LONG);
            assert!(changes.observe(long.clone()).unwrap().is_none());
            assert!(changes
                .receive(&long, |_| panic!("unexpected write"))
                .is_err());
            let allowed = "🦀".repeat(limit / 4);
            assert_eq!(
                changes.observe(allowed.clone()).unwrap(),
                Some(Message::Clipboard(allowed))
            );
        }
    }

    #[test]
    fn escaped_text_does_not_overflow_the_packet_or_block_the_next_copy() {
        let limit = Message::CLIPBOARD_LIMIT;
        let mut changes = Changes::baseline(Ok("".into()), limit).unwrap();
        assert_eq!(
            changes.observe("\u{1}".repeat(limit)).unwrap_err(),
            TOO_LONG
        );
        assert!(changes.observe("ok".into()).unwrap().is_some());
    }

    #[test]
    fn echoes_are_suppressed_and_failed_remote_writes_can_retry() {
        let mut changes = Changes::baseline(Ok("old".into()), MANUAL_LIMIT).unwrap();
        let text = "remote\ntext";
        assert!(changes.receive(text, |_| Err("busy".into())).is_err());
        assert!(changes.observe("old".into()).unwrap().is_none());
        let mut writes = 0;
        for _ in 0..2 {
            changes
                .receive(text, |_| {
                    writes += 1;
                    Ok(())
                })
                .unwrap();
        }
        assert_eq!(writes, 1);
        assert!(changes.observe("remote\r\ntext".into()).unwrap().is_none());
        assert_eq!(
            changes.observe("local".into()).unwrap(),
            Some(Message::Clipboard("local".into()))
        );
    }
}
