//! The peer selects an action, never a native key sequence. Both the viewer
//! menu and the host dispatcher use this fixed table for the target desktop.
#[cfg(any(target_os = "linux", test))]
use crate::protocol::Action;
use crate::protocol::{DesktopProfile, Shortcut};
use serde::Serialize;

#[derive(Serialize)]
pub struct Binding {
    pub id: Shortcut,
    keys: &'static str,
    #[serde(skip)]
    pub codes: &'static [u16],
}

const fn binding(id: Shortcut, keys: &'static str, codes: &'static [u16]) -> Binding {
    Binding { id, keys, codes }
}

// USB HID keyboard page 0x07. These are already in the host's layout.
const CTRL: u16 = 224;
const SHIFT: u16 = 225;
const ALT: u16 = 226;
const GUI: u16 = 227;
const TAB: u16 = 43;
const D: u16 = 7;

use Shortcut::*;
const MAC: &[Binding] = &[
    binding(SwitchApp, "⌘ + Tab", &[GUI, TAB]),
    binding(Search, "⌘ + Space", &[GUI, 44]),
    binding(MissionControl, "Control + ↑", &[CTRL, 82]),
    binding(AppWindows, "Control + ↓", &[CTRL, 81]),
];
const WINDOWS: &[Binding] = &[
    binding(SwitchApp, "Alt + Tab", &[ALT, TAB]),
    binding(ShowDesktop, "Win + D", &[GUI, D]),
    binding(TaskView, "Win + Tab", &[GUI, TAB]),
    binding(TaskManager, "Ctrl + Shift + Esc", &[CTRL, SHIFT, 41]),
    binding(Search, "Win + S", &[GUI, 22]),
];
const LINUX: &[Binding] = &[
    binding(SwitchApp, "Alt + Tab", &[ALT, TAB]),
    binding(ShowDesktop, "Super + D", &[GUI, D]),
];

pub fn local_profile(control: bool) -> DesktopProfile {
    if !control {
        DesktopProfile::RevokeOnly
    } else if cfg!(target_os = "macos") {
        DesktopProfile::Mac
    } else if cfg!(windows) {
        DesktopProfile::Windows
    } else {
        DesktopProfile::Linux
    }
}

pub fn bindings(profile: Option<DesktopProfile>) -> &'static [Binding] {
    match profile {
        Some(DesktopProfile::Mac) => MAC,
        Some(DesktopProfile::Windows) => WINDOWS,
        Some(DesktopProfile::Linux) => LINUX,
        _ => &[],
    }
}

#[cfg(any(target_os = "linux", test))]
impl Binding {
    /// The portal worker owns the pressed set. A Release also discards its
    /// pending queue, so issue one before the chord, never after a success.
    pub fn portal(&self, mut send: impl FnMut(Action) -> Result<(), String>) -> Result<(), String> {
        send(Action::Release)?;
        let down = self.codes.iter().map(|&code| Action::Key(code, true));
        let up = self
            .codes
            .iter()
            .rev()
            .map(|&code| Action::Key(code, false));
        for event in down.chain(up) {
            if let Err(error) = send(event) {
                let _ = send(Action::Release);
                return Err(error);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portal_balances_host_keys_and_cancels_a_partial_chord() {
        let mut events = vec![];
        LINUX[0]
            .portal(|a| {
                events.push(a);
                Ok(())
            })
            .unwrap();
        assert_eq!(
            events,
            [
                Action::Release,
                Action::Key(ALT, true),
                Action::Key(TAB, true),
                Action::Key(TAB, false),
                Action::Key(ALT, false),
            ]
        );
        events.clear();
        assert!(LINUX[1]
            .portal(|a| {
                if a == Action::Key(D, true) {
                    return Err("mock".into());
                }
                events.push(a);
                Ok(())
            })
            .is_err());
        assert_eq!(
            events,
            [Action::Release, Action::Key(GUI, true), Action::Release]
        );
    }

    #[test]
    fn each_action_uses_only_the_target_platforms_bounded_chord() {
        assert!(bindings(None).is_empty());
        assert!(bindings(Some(local_profile(false))).is_empty());
        assert!(!bindings(Some(local_profile(true))).is_empty());
        for table in [WINDOWS, MAC, LINUX] {
            for (i, b) in table.iter().enumerate() {
                assert!(!table[..i].iter().any(|other| other.id == b.id));
                assert!((2..=3).contains(&b.codes.len()));
                let (key, modifiers) = b.codes.split_last().unwrap();
                assert!(modifiers.iter().all(|c| (CTRL..=GUI).contains(c)));
                assert!(matches!(key, 7 | 22 | 41 | 43 | 44 | 81 | 82));
                assert!(b
                    .codes
                    .iter()
                    .all(|&c| iris_input::portal_keycode(c, false).is_some()));
            }
        }
        let keys = |p, id| {
            bindings(Some(p))
                .iter()
                .find(|b| b.id == id)
                .map(|b| b.codes)
        };
        assert_eq!(
            keys(DesktopProfile::Mac, SwitchApp),
            Some([GUI, TAB].as_slice())
        );
        assert_eq!(
            keys(DesktopProfile::Windows, SwitchApp),
            Some([ALT, TAB].as_slice())
        );
        assert_eq!(keys(DesktopProfile::Linux, TaskManager), None);
        assert_eq!(keys(DesktopProfile::Windows, MissionControl), None);
    }
}
