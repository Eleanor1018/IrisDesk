//! Session-scoped, opt-in plain-text synchronization. Create only after both
//! peers agree and drop on revocation, disconnection or renegotiation.

use crate::devices::contains_invite;
#[cfg(target_os = "macos")]
use arboard::SetExtApple;
#[cfg(windows)]
use arboard::SetExtWindows;
use sha2::{Digest, Sha256};

const LIMIT: usize = 4096;
const UNAVAILABLE: &str = "无法访问本机剪贴板";

pub struct Clipboard {
    system: arboard::Clipboard,
    changes: Changes,
}

impl Clipboard {
    pub fn new() -> Result<Self, String> {
        let mut system = arboard::Clipboard::new().map_err(|_| UNAVAILABLE)?;
        let changes = Changes::baseline(system.get_text())?;
        Ok(Self { system, changes })
    }

    pub fn poll(&mut self) -> Option<String> {
        // A busy clipboard or a non-text item must not reset the baseline.
        self.changes.observe(self.system.get_text().ok()?)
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
struct Changes {
    last: Option<[u8; 32]>,
}

impl Changes {
    fn baseline(initial: Result<String, arboard::Error>) -> Result<Self, String> {
        let last = match initial {
            Ok(text) => fingerprint(&text),
            Err(arboard::Error::ContentNotAvailable) => None,
            // A failed initial read could make an existing secret look new.
            Err(_) => return Err(UNAVAILABLE.into()),
        };
        Ok(Self { last })
    }

    fn observe(&mut self, text: String) -> Option<String> {
        let current = fingerprint(&text);
        if self.last == current {
            return None;
        }
        self.last = current;
        current.map(|_| text)
    }

    fn receive(
        &mut self,
        text: &str,
        write: impl FnOnce(&str) -> Result<(), String>,
    ) -> Result<(), String> {
        let current = fingerprint(text).ok_or("剪贴板内容不符合纯文本同步规则")?;
        if self.last != Some(current) {
            write(text)?;
            self.last = Some(current);
        }
        Ok(())
    }
}

fn fingerprint(text: &str) -> Option<[u8; 32]> {
    if text.is_empty() || text.len() > LIMIT || text.contains('\0') || contains_invite(text) {
        return None;
    }
    // A platform line-ending conversion is not a new user copy.
    Some(Sha256::digest(text.replace("\r\n", "\n")).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn already_present_content_stays_local_and_busy_initial_reads_fail_closed() {
        assert!(Changes::baseline(Err(arboard::Error::ClipboardOccupied)).is_err());
        let mut changes = Changes::baseline(Ok("private".into())).unwrap();
        assert!(changes.observe("private".into()).is_none());
        assert_eq!(changes.observe("新内容".into()).as_deref(), Some("新内容"));
        assert!(changes.observe("新内容".into()).is_none());
    }

    #[test]
    fn rejects_embedded_invites_empty_and_oversized_values_both_directions() {
        let mut changes = Changes::baseline(Err(arboard::Error::ContentNotAvailable)).unwrap();
        for text in [
            "",
            "embedded\0nul",
            "邀请 iris-lan-v1.private",
            "code WAN1-private",
            "123456789@invite:private",
            &"🦀".repeat(1025),
        ] {
            assert!(changes.observe(text.into()).is_none());
            let error = changes
                .receive(text, |_| panic!("unexpected write"))
                .unwrap_err();
            assert!(!error.contains("private"));
        }
        let allowed = "🦀".repeat(1024);
        assert_eq!(changes.observe(allowed.clone()), Some(allowed));
    }

    #[test]
    fn echoes_are_suppressed_and_failed_remote_writes_can_retry() {
        let mut changes = Changes::baseline(Ok("old".into())).unwrap();
        let text = "remote\ntext";
        assert!(changes.receive(text, |_| Err("busy".into())).is_err());
        assert!(changes.observe("old".into()).is_none());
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
        assert!(changes.observe("remote\r\ntext".into()).is_none());
        assert_eq!(changes.observe("local".into()).as_deref(), Some("local"));
    }
}
