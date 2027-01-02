//! The invitation key is unique to one connection. Authentication binds the role,
//! message lane and version to the payload, even across signaling retries.
#![forbid(unsafe_code)]
mod detail;
#[cfg(feature = "directory")]
mod directory;
mod identity;
pub mod transfer;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
pub use detail::Detail;
use hmac::{Hmac, Mac};
pub use identity::{valid_peer_id, DeviceKey, Proof};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::collections::VecDeque;
pub use transfer::Transfer;

#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
pub enum Action {
    Release,
    Move(u16, u16),
    Button(u16, u16, u8, bool),
    Wheel(i32, i32),
    Key(u16, bool),
    Text(String),
}

/// Active sessions can remove an existing grant, never replace it.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    Control,
    Clipboard,
}

/// A closed set of actions. The host maps these to its own native key codes.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Shortcut {
    SwitchApp,
    ShowDesktop,
    TaskView,
    TaskManager,
    Search,
    MissionControl,
    AppWindows,
}

/// Only disclosed after the viewer opts in. A clipboard-only grant does
/// not need to identify the host's keyboard platform.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopProfile {
    RevokeOnly,
    Mac,
    Windows,
    Linux,
}

/// Never relay OS error strings, device paths or clipboard contents.
#[derive(Serialize, Deserialize, Debug, PartialEq, Clone, Copy)]
pub enum EndReason {
    Declined,
    Failed,
    Stopped,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Monitor {
    pub width: u32,
    pub height: u32,
    pub primary: bool,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub enum Message {
    Request {
        mac: bool,
        clipboard: bool,
        // A visual comparison only. The wire authenticates this entire request.
        check: u32,
        #[serde(default)]
        report_end: bool,
        // Negotiated per transport. Older/mobile peers never see new messages.
        #[serde(default)]
        desktop_tools: bool,
        #[serde(default)]
        live_tools: bool,
        // A viewer can receive preparation and revocation events without
        // advertising any desktop tools (audio, files or display switching).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        session_updates: bool,
        #[serde(default)]
        file_stream: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        text_tiles: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        nonce: Option<[u8; 32]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        proof: Option<Proof>,
    },
    Grant {
        control: bool,
        clipboard: bool,
        screen: u64,
        // Older hosts do not understand Decoded. A viewer must wait for this opt-in.
        #[serde(default)]
        report_size: bool,
        // Negotiated per transport. Older/mobile peers never see new messages.
        #[serde(default)]
        desktop_tools: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        live_tools: Option<DesktopProfile>,
        #[serde(default)]
        file_stream: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        text_tiles: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        proof: Option<Proof>,
    },
    // Progress only. Never a grant of media, identity or control.
    PreparingScreen,
    Presented(u64),
    Decoded(u64, i32, i32),
    Input(u64, Action),
    Shortcut(u64, Shortcut),
    Revoke(Permission),
    Clipboard(String),
    File(Transfer),
    Detail(Detail),
    // Opus frames travel on the lossy lane in the opposite direction to mouse
    // motion. A fresh generation prevents stale audio after toggling sharing.
    Sound(Option<u64>),
    Audio(u64, String),
    Layout {
        screen: u64,
        displays: Vec<Monitor>,
        selected: u8,
    },
    Switch(u64, u8),
    Alive,
    Bye,
    End(EndReason),
}

const MAX_PACKET: usize = 32 * 1024;
const TAG_BYTES: usize = 32;
const MAX_JSON: usize = MAX_PACKET - 8 - TAG_BYTES;

impl Message {
    pub const CLIPBOARD_LIMIT: usize = 16 * 1024;

    // Escape-heavy text can exceed the packet budget even when the UTF-8
    // source fits. Reject it before enqueue can consume a sequence number.
    pub fn clipboard(text: String) -> Option<Self> {
        if text.len() > Self::CLIPBOARD_LIMIT {
            return None;
        }
        let message = Self::Clipboard(text);
        (serde_json::to_vec(&message).ok()?.len() <= MAX_JSON).then_some(message)
    }

    pub fn request(mac: bool, clipboard: bool, check: u32) -> Self {
        Self::Request {
            mac,
            clipboard,
            check,
            report_end: false,
            nonce: None,
            desktop_tools: false,
            live_tools: false,
            session_updates: false,
            file_stream: false,
            text_tiles: false,
            proof: None,
        }
    }
    pub fn end_reason(&self) -> Option<EndReason> {
        match self {
            Self::Bye => Some(EndReason::Stopped),
            Self::End(reason) => Some(*reason),
            _ => None,
        }
    }

    pub fn grant(control: bool, clipboard: bool, screen: u64) -> Self {
        Self::Grant {
            control,
            clipboard,
            screen,
            report_size: true,
            desktop_tools: false,
            live_tools: None,
            file_stream: false,
            text_tiles: false,
            proof: None,
        }
    }
}

/// The discriminants are part of both the packet authentication domain
/// and the MiniRTC bridge. Existing control and motion bytes stay unchanged.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Lane {
    Control = 0,
    Motion = 1,
    File = 2,
}

#[derive(Default)]
struct FileStream {
    supported: bool,
    offered: bool,
    active: bool,
    want_tiles: bool,
    offered_tiles: bool,
    tiles: bool,
    pending_tiles: bool,
    pending: Option<Vec<u8>>,
}

impl FileStream {
    fn observe(&mut self, msg: &Message) {
        match msg {
            Message::Request {
                desktop_tools,
                file_stream,
                text_tiles,
                ..
            } => {
                self.offered = *desktop_tools && *file_stream;
                self.offered_tiles = self.offered && *text_tiles;
            }
            Message::Grant {
                desktop_tools,
                file_stream,
                text_tiles,
                ..
            } => {
                self.active = self.supported && self.offered && *desktop_tools && *file_stream;
                self.tiles = self.active && self.want_tiles && self.offered_tiles && *text_tiles;
            }
            _ => {}
        }
    }

    fn lane(&self, msg: &Message, from_host: bool) -> Result<Lane, String> {
        Ok(match msg {
            Message::Detail(_) if !self.tiles => return Err(INVALID.into()),
            Message::Detail(Detail::Ready { .. }) if from_host => Lane::Control,
            Message::Detail(Detail::Pull { .. }) if !from_host => Lane::Control,
            Message::Detail(Detail::Tiles { .. }) if from_host => Lane::File,
            Message::Detail(_) => return Err(INVALID.into()),
            Message::Input(_, Action::Move(..)) | Message::Audio(..) => Lane::Motion,
            // Only data moves. Offers, acceptance, acknowledgements and
            // cancellation stay on control. Finish already waits for all ACKs.
            Message::File(Transfer::Data { .. }) if self.active => Lane::File,
            _ => Lane::Control,
        })
    }
}

struct Pending {
    permission: Option<Permission>,
    bytes: Vec<u8>,
}

pub struct Wire {
    files: FileStream,
    identity: identity::Identity,
    host: bool,
    key: [u8; 32],
    tx: [u64; 3],
    rx: [u64; 3],
    reliable: VecDeque<Pending>,
    motion: Option<Vec<u8>>,
}

const INVALID: &str = "会话校验失败，请重新发起邀请";
impl Wire {
    pub fn new(host: bool, key: [u8; 32]) -> Self {
        Self {
            identity: Default::default(),
            host,
            key,
            files: FileStream::default(),
            tx: [0; 3],
            rx: [0; 3],
            reliable: VecDeque::new(),
            motion: None,
        }
    }
    pub fn invitation(&self, code: &str) -> String {
        format!("{code}.{}", B64.encode(self.key))
    }
    pub fn split(invite: &str) -> Result<(&str, [u8; 32]), String> {
        let (code, key) = invite.rsplit_once('.').ok_or(INVALID)?;
        let bytes = B64.decode(key).map_err(|_| INVALID)?;
        Ok((code, bytes.try_into().map_err(|_| INVALID)?))
    }
    fn mac(&self, host: bool, lane: Lane, body: &[u8]) -> Hmac<Sha256> {
        let mut h = Hmac::new_from_slice(&self.key).expect("32 byte key");
        h.update(b"IrisDesk/1");
        h.update(&[host as u8, lane as u8]);
        h.update(body);
        h
    }
    pub fn congested(&self) -> bool {
        self.reliable.len() >= 8
    }
    pub fn enable_file_stream(&mut self) {
        self.files.supported = true;
    }
    /// Opt in on each new desktop transport, before either handshake message.
    pub fn enable_text_tiles(&mut self) {
        self.files.want_tiles = true;
    }
    pub fn text_tiles(&self) -> bool {
        self.files.tiles
    }
    pub fn file_ready(&self) -> bool {
        self.reliable.is_empty() && self.files.pending.is_none()
    }
    pub fn enqueue(&mut self, mut message: Message) -> Result<(), String> {
        match &mut message {
            Message::Request {
                desktop_tools,
                file_stream,
                text_tiles,
                ..
            } => {
                *file_stream = self.files.supported && *desktop_tools;
                *text_tiles = *file_stream && self.files.want_tiles;
            }
            Message::Grant {
                desktop_tools,
                file_stream,
                text_tiles,
                ..
            } => {
                *file_stream = self.files.supported && self.files.offered && *desktop_tools;
                *text_tiles = *file_stream && self.files.want_tiles && self.files.offered_tiles;
            }
            _ => {}
        }
        let lane = self.files.lane(&message, self.host)?;
        if lane == Lane::File && self.files.pending.is_some() {
            return Err("文件通道繁忙".into());
        }
        if self.reliable.len() >= 256 {
            return Err("控制通道阻塞，已停止会话".into());
        }
        self.sign_handshake(&mut message)?;
        let i = lane as usize;
        self.tx[i] += 1;
        let mut packet = self.tx[i].to_be_bytes().to_vec();
        serde_json::to_writer(&mut packet, &message).map_err(|_| INVALID)?;
        if packet.len() > 8 + MAX_JSON {
            return Err("消息过长".into());
        }
        packet.extend_from_slice(&self.mac(self.host, lane, &packet).finalize().into_bytes());
        self.files.observe(&message);
        if lane == Lane::File {
            self.files.pending_tiles = matches!(message, Message::Detail(_));
            self.files.pending = Some(packet)
        } else if lane == Lane::Motion {
            self.motion = Some(packet)
        } else {
            if matches!(
                message,
                Message::Input(_, Action::Button(..) | Action::Release)
            ) {
                self.motion = None
            }
            let permission = match message {
                Message::Input(..) | Message::Shortcut(..) => Some(Permission::Control),
                Message::Clipboard(_) => Some(Permission::Clipboard),
                _ => None,
            };
            self.reliable.push_back(Pending {
                permission,
                bytes: packet,
            });
        }
        Ok(())
    }

    /// WouldBlock accepted no bytes. Drop only the revoked traffic and
    /// resequence the unsent tail, preserving file, audio and display state.
    pub fn discard(&mut self, permission: Permission) {
        if permission == Permission::Control && !self.host {
            self.motion = None;
        }
        let mut queue = std::mem::take(&mut self.reliable);
        let mut seq = self.tx[0] - queue.len() as u64;
        let mut changed = false;
        queue.retain_mut(|pending| {
            if pending.permission == Some(permission) {
                changed = true;
                return false;
            }
            seq += 1;
            if changed {
                let packet = &mut pending.bytes;
                packet[..8].copy_from_slice(&seq.to_be_bytes());
                let body_len = packet.len() - TAG_BYTES;
                let (body, tag) = packet.split_at_mut(body_len);
                tag.copy_from_slice(
                    &self
                        .mac(self.host, Lane::Control, body)
                        .finalize()
                        .into_bytes(),
                );
            }
            true
        });
        self.tx[0] = seq;
        self.reliable = queue;
    }
    pub fn cancel(&mut self) {
        // WouldBlock accepts no bytes, so unsent sequence numbers can be reclaimed.
        self.tx[0] -= self.reliable.len() as u64;
        self.reliable.clear();
        self.discard_bulk();
        self.motion = None;
    }
    fn discard_bulk(&mut self) {
        if self.files.pending.take().is_some() {
            self.tx[Lane::File as usize] -= 1;
        }
    }
    pub fn flush(
        &mut self,
        mut send: impl FnMut(&[u8], Lane) -> Result<bool, String>,
    ) -> Result<(), String> {
        while let Some(msg) = self.reliable.front() {
            if !send(&msg.bytes, Lane::Control)? {
                if self.files.pending_tiles {
                    self.discard_bulk();
                }
                return Ok(());
            }
            self.reliable.pop_front();
        }
        if let Some(msg) = self.motion.take() {
            send(&msg, Lane::Motion)?;
        }
        if let Some(msg) = &self.files.pending {
            if send(msg, Lane::File)? {
                self.files.pending = None;
            } else if self.files.pending_tiles {
                // A refinement is only useful on this tick. WouldBlock
                // accepts no bytes, so the next file can reuse the sequence.
                self.discard_bulk();
            }
        }
        Ok(())
    }
    pub fn read(&mut self, packet: &[u8], lane: Lane) -> Result<Option<Message>, String> {
        if !(41..=MAX_PACKET).contains(&packet.len()) {
            return Err(INVALID.into());
        }
        let (body, tag) = packet.split_at(packet.len() - TAG_BYTES);
        self.mac(!self.host, lane, body)
            .verify_slice(tag)
            .map_err(|_| INVALID)?;
        let seq = u64::from_be_bytes(body[..8].try_into().unwrap());
        let index = lane as usize;
        if seq <= self.rx[index] {
            return Ok(None);
        }
        if lane != Lane::Motion && seq != self.rx[index] + 1 {
            return Err(INVALID.into());
        }
        let msg = serde_json::from_slice(&body[8..]).map_err(|_| INVALID)?;
        if self.files.lane(&msg, !self.host)? != lane {
            return Err(INVALID.into());
        }
        self.verify_handshake(&msg)?;
        self.files.observe(&msg);
        self.rx[index] = seq;
        Ok(Some(msg))
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn negotiate(host_support: bool, viewer_support: bool, tools: bool) -> (Wire, Wire) {
        negotiate_detail(host_support, viewer_support, tools, false, false)
    }
    fn negotiate_detail(
        host_support: bool,
        viewer_support: bool,
        tools: bool,
        host_text: bool,
        viewer_text: bool,
    ) -> (Wire, Wire) {
        let mut host = Wire::new(true, [7; 32]);
        let mut viewer = Wire::new(false, [7; 32]);
        if host_text {
            host.enable_text_tiles();
        }
        if viewer_text {
            viewer.enable_text_tiles();
        }
        if host_support {
            host.enable_file_stream();
        }
        if viewer_support {
            viewer.enable_file_stream();
        }
        let mut request = Message::request(false, false, 123);
        let mut grant = Message::grant(true, false, 42);
        if let Message::Request { desktop_tools, .. } = &mut request {
            *desktop_tools = tools;
        }
        viewer.enqueue(request).unwrap();
        deliver(&mut viewer, &mut host, Lane::Control);
        if let Message::Grant { desktop_tools, .. } = &mut grant {
            *desktop_tools = tools;
        }
        host.enqueue(grant).unwrap();
        deliver(&mut host, &mut viewer, Lane::Control);
        (host, viewer)
    }

    fn deliver(sender: &mut Wire, receiver: &mut Wire, expected: Lane) {
        let mut count = 0;
        sender
            .flush(|bytes, lane| {
                assert_eq!(lane, expected);
                assert!(receiver.read(bytes, lane)?.is_some());
                count += 1;
                Ok(true)
            })
            .unwrap();
        assert_eq!(count, 1);
    }

    fn data() -> Message {
        Message::File(Transfer::Data {
            id: 12,
            offset: 0,
            chunk: transfer::Chunk::encode(&[1; 128]),
        })
    }

    fn tiles() -> Message {
        Message::Detail(Detail::Tiles {
            screen: u64::MAX,
            sample: u64::MAX,
            width: 16384,
            height: 1200,
            size: transfer::CHUNK_BYTES as u16,
            pixels: transfer::Chunk::encode(&[255; transfer::CHUNK_BYTES]),
        })
    }

    #[test]
    fn text_tiles_require_two_text_desktops_with_bulk_support() {
        for mask in 0..32 {
            let (mut host, mut viewer) = negotiate_detail(
                mask & 1 != 0,
                mask & 2 != 0,
                mask & 4 != 0,
                mask & 8 != 0,
                mask & 16 != 0,
            );
            assert_eq!(host.text_tiles(), mask == 31);
            assert_eq!(viewer.text_tiles(), mask == 31);
            let pull = || {
                Message::Detail(Detail::Pull {
                    screen: 42,
                    sample: 5,
                })
            };
            assert!(viewer.enqueue(tiles()).is_err());
            assert!(host.enqueue(pull()).is_err());
            assert_eq!(host.enqueue(tiles()).is_ok(), mask == 31);
            assert_eq!(viewer.enqueue(pull()).is_ok(), mask == 31);
            if mask == 31 {
                deliver(&mut viewer, &mut host, Lane::Control);
                deliver(&mut host, &mut viewer, Lane::File);
            }
        }
    }

    #[test]
    fn inbound_tiles_require_matching_capability_direction_and_lane() {
        let (mut host, mut viewer) = negotiate_detail(true, true, true, true, true);
        // Both test handshakes use the same key. Only one allowed text tiles.
        let (mut legacy_host, mut legacy) = negotiate(true, true, true);
        let mut packet = Vec::new();
        host.enqueue(tiles()).unwrap();
        host.flush(|bytes, lane| {
            assert_eq!(lane, Lane::File);
            packet.extend_from_slice(bytes);
            Ok(true)
        })
        .unwrap();
        assert!(legacy.read(&packet, Lane::File).is_err());
        assert!(host.read(&packet, Lane::File).is_err());
        assert!(viewer.read(&packet, Lane::Control).is_err());
        assert!(viewer.read(&packet, Lane::Motion).is_err());
        assert_eq!(viewer.read(&packet, Lane::File).unwrap(), Some(tiles()));
        assert_eq!(viewer.read(&packet, Lane::File).unwrap(), None);
        // Rejection did not consume the first ordinary file sequence.
        legacy_host.enqueue(data()).unwrap();
        deliver(&mut legacy_host, &mut legacy, Lane::File);
    }

    #[test]
    fn stale_tiles_never_block_a_file_or_leave_a_sequence_gap() {
        let (mut host, mut viewer) = negotiate_detail(true, true, true, true, true);
        for blocked in [Lane::File, Lane::Control] {
            host.enqueue(tiles()).unwrap();
            host.enqueue(Message::Alive).unwrap();
            host.flush(|bytes, lane| {
                if lane == blocked {
                    return Ok(false);
                }
                assert_eq!(viewer.read(bytes, lane)?, Some(Message::Alive));
                Ok(true)
            })
            .unwrap();
            if blocked == Lane::Control {
                deliver(&mut host, &mut viewer, Lane::Control);
            }
            assert!(host.file_ready());
            host.enqueue(data()).unwrap();
            deliver(&mut host, &mut viewer, Lane::File);
        }
    }

    #[test]
    fn file_data_requires_mutual_opt_in_on_each_transport() {
        for (h, v, tools, expected) in [
            (true, true, true, Lane::File),
            (false, true, true, Lane::Control),
            (true, false, true, Lane::Control),
            (true, true, false, Lane::Control),
        ] {
            let (mut host, mut viewer) = negotiate(h, v, tools);
            host.enqueue(data()).unwrap();
            deliver(&mut host, &mut viewer, expected);
            viewer.enqueue(data()).unwrap();
            deliver(&mut viewer, &mut host, expected);
            viewer
                .enqueue(Message::File(Transfer::Ack {
                    id: 12,
                    through: 128,
                }))
                .unwrap();
            deliver(&mut viewer, &mut host, Lane::Control);
        }
    }

    #[test]
    fn blocked_bulk_does_not_block_input_or_share_its_sequence() {
        let (mut host, mut viewer) = negotiate(true, true, true);
        viewer.enqueue(data()).unwrap();
        viewer
            .flush(|_, lane| {
                assert_eq!(lane, Lane::File);
                Ok(false)
            })
            .unwrap();
        assert!(!viewer.file_ready());
        assert!(viewer.enqueue(data()).is_err());
        viewer
            .enqueue(Message::Input(42, Action::Key(4, false)))
            .unwrap();
        let mut keys = 0;
        viewer
            .flush(|packet, lane| {
                if lane == Lane::File {
                    return Ok(false);
                }
                assert_eq!(
                    host.read(packet, lane)?,
                    Some(Message::Input(42, Action::Key(4, false)))
                );
                keys += 1;
                Ok(true)
            })
            .unwrap();
        assert_eq!(keys, 1);
        let bytes = viewer.files.pending.as_ref().unwrap().clone();
        assert!(host.read(&bytes, Lane::Control).is_err());
        deliver(&mut viewer, &mut host, Lane::File);
        assert!(viewer.file_ready());
        assert_eq!(host.read(&bytes, Lane::File).unwrap(), None);
        viewer.enqueue(data()).unwrap();
        viewer.cancel();
        viewer.enqueue(Message::Bye).unwrap();
        deliver(&mut viewer, &mut host, Lane::Control);
    }

    #[test]
    fn clipboard_checks_the_encoded_packet_before_enqueue() {
        let mut wire = Wire::new(true, [2; 32]);
        let max = Message::CLIPBOARD_LIMIT;
        assert!(Message::clipboard("a".repeat(max + 1)).is_none());
        assert!(Message::clipboard("\\".repeat(max)).is_none());
        assert!(Message::clipboard("\u{01}".repeat(max)).is_none());
        wire.enqueue(Message::clipboard("中".repeat(max / 3)).unwrap())
            .unwrap();
        let envelope = serde_json::to_vec(&Message::Clipboard(String::new()))
            .unwrap()
            .len();
        let exact = (MAX_JSON - envelope) / 2;
        wire.enqueue(Message::clipboard("\\".repeat(exact)).unwrap())
            .unwrap();
        assert!(Message::clipboard("\\".repeat(exact + 1)).is_none());
    }

    #[test]
    fn legacy_grant_does_not_opt_in_to_size_reports() {
        let msg: Message =
            serde_json::from_str(r#"{"Grant":{"control":false,"clipboard":false,"screen":13}}"#)
                .unwrap();
        assert!(matches!(
            msg,
            Message::Grant {
                report_size: false,
                ..
            }
        ));
        assert!(matches!(
            Message::grant(false, false, 13),
            Message::Grant {
                report_size: true,
                ..
            }
        ));
    }
    #[test]
    fn legacy_and_mobile_do_not_negotiate_tools() {
        let grant: Message =
            serde_json::from_str(r#"{"Grant":{"control":false,"clipboard":false,"screen":11}}"#)
                .unwrap();
        assert!(matches!(
            grant,
            Message::Grant {
                desktop_tools: false,
                live_tools: None,
                ..
            }
        ));
        assert!(matches!(
            Message::request(true, true, 0),
            Message::Request {
                desktop_tools: false,
                live_tools: false,
                ..
            }
        ));
    }

    #[test]
    fn session_progress_is_opt_in_and_independent_of_desktop_tools() {
        let old = Message::request(true, false, 1);
        let bytes = serde_json::to_string(&old).unwrap();
        assert!(!bytes.contains("session_updates"));
        assert_eq!(serde_json::from_str::<Message>(&bytes).unwrap(), old);
        let mut request = old;
        if let Message::Request {
            session_updates, ..
        } = &mut request
        {
            *session_updates = true;
        }
        let mut viewer = Wire::new(false, [4; 32]);
        let mut host = Wire::new(true, [4; 32]);
        viewer.enqueue(request).unwrap();
        viewer
            .flush(|bytes, lane| {
                assert!(matches!(
                    host.read(bytes, lane)?,
                    Some(Message::Request {
                        session_updates: true,
                        desktop_tools: false,
                        file_stream: false,
                        ..
                    })
                ));
                Ok(true)
            })
            .unwrap();
        host.enqueue(Message::PreparingScreen).unwrap();
        host.flush(|bytes, lane| {
            assert_eq!(lane, Lane::Control);
            assert_eq!(viewer.read(bytes, lane)?, Some(Message::PreparingScreen));
            Ok(true)
        })
        .unwrap();
    }

    #[test]
    fn live_tools_are_reliable_and_verbs_are_closed() {
        let mut viewer = Wire::new(false, [4; 32]);
        let mut host = Wire::new(true, [4; 32]);
        viewer
            .enqueue(Message::Shortcut(13, Shortcut::TaskManager))
            .unwrap();
        viewer
            .flush(|bytes, lane| {
                assert_eq!(lane, Lane::Control);
                assert_eq!(
                    host.read(bytes, lane)?,
                    Some(Message::Shortcut(13, Shortcut::TaskManager))
                );
                Ok(true)
            })
            .unwrap();
        assert!(serde_json::from_str::<Message>(r#"{"Shortcut":[13,"ctrlAltDel"]}"#).is_err());
        assert!(serde_json::from_str::<Message>(r#"{"Revoke":{"Control":true}}"#).is_err());
    }

    #[test]
    fn revocation_discards_only_blocked_traffic_with_no_reliable_gap() {
        for revoke in [Permission::Control, Permission::Clipboard] {
            let mut viewer = Wire::new(false, [4; 32]);
            let mut host = Wire::new(true, [4; 32]);
            viewer.enqueue(Message::Alive).unwrap();
            viewer
                .flush(|bytes, lane| {
                    host.read(bytes, lane)?;
                    Ok(true)
                })
                .unwrap();
            viewer.enqueue(Message::Presented(13)).unwrap();
            viewer
                .enqueue(Message::Input(13, Action::Key(4, true)))
                .unwrap();
            viewer
                .enqueue(Message::Clipboard("private".into()))
                .unwrap();
            viewer
                .enqueue(Message::Shortcut(13, Shortcut::Search))
                .unwrap();
            viewer.enqueue(Message::Switch(13, 1)).unwrap();
            viewer
                .enqueue(Message::Input(13, Action::Move(1, 2)))
                .unwrap();
            viewer.flush(|_, _| Ok(false)).unwrap();
            viewer.discard(revoke);
            viewer.discard(revoke);
            viewer.enqueue(Message::Alive).unwrap();
            let mut messages = vec![];
            viewer
                .flush(|packet, lane| {
                    messages.push(host.read(packet, lane)?.unwrap());
                    Ok(true)
                })
                .unwrap();
            let expected = match revoke {
                Permission::Control => vec![
                    Message::Presented(13),
                    Message::Clipboard("private".into()),
                    Message::Switch(13, 1),
                    Message::Alive,
                ],
                Permission::Clipboard => vec![
                    Message::Presented(13),
                    Message::Input(13, Action::Key(4, true)),
                    Message::Shortcut(13, Shortcut::Search),
                    Message::Switch(13, 1),
                    Message::Alive,
                    Message::Input(13, Action::Move(1, 2)),
                ],
            };
            assert_eq!(messages, expected);
        }
    }

    #[test]
    fn host_discards_pending_copies_without_disrupting_audio() {
        let mut host = Wire::new(true, [9; 32]);
        let mut viewer = Wire::new(false, [9; 32]);
        host.enqueue(Message::Clipboard("private".into())).unwrap();
        host.enqueue(Message::Audio(1, "audio".into())).unwrap();
        host.discard(Permission::Clipboard);
        host.discard(Permission::Control);
        host.enqueue(Message::Revoke(Permission::Clipboard))
            .unwrap();
        let mut messages = vec![];
        host.flush(|bytes, lane| {
            messages.push(viewer.read(bytes, lane)?.unwrap());
            Ok(true)
        })
        .unwrap();
        assert_eq!(
            messages,
            [
                Message::Revoke(Permission::Clipboard),
                Message::Audio(1, "audio".into())
            ]
        );
    }

    #[test]
    fn audio_coalesces_and_does_not_hold_up_reliable_input() {
        let mut a = Wire::new(true, [9; 32]);
        let mut b = Wire::new(false, [9; 32]);
        a.enqueue(Message::Audio(1, "old".into())).unwrap();
        a.enqueue(Message::Audio(1, "recent".into())).unwrap();
        a.enqueue(Message::Alive).unwrap();
        let mut received = Vec::new();
        a.flush(|packet, lane| {
            received.push((b.read(packet, lane)?.unwrap(), lane));
            Ok(true)
        })
        .unwrap();
        assert_eq!(
            received,
            [
                (Message::Alive, Lane::Control),
                (Message::Audio(1, "recent".into()), Lane::Motion)
            ]
        );
    }

    #[test]
    fn rejects_forgery_replay_and_reflection() {
        let mut a = Wire::new(true, [2; 32]);
        let mut b = Wire::new(false, [2; 32]);
        a.enqueue(Message::Alive).unwrap();
        let mut p = a.reliable[0].bytes.clone();
        assert!(a.read(&p, Lane::Control).is_err());
        assert!(b.read(&p, Lane::Motion).is_err());
        assert!(Wire::new(false, [3; 32]).read(&p, Lane::Control).is_err());
        assert_eq!(b.read(&p, Lane::Control).unwrap(), Some(Message::Alive));
        assert_eq!(b.read(&p, Lane::Control).unwrap(), None);
        p[8] ^= 1;
        assert!(b.read(&p, Lane::Control).is_err());
    }
    #[test]
    fn stop_discards_unsent_keys_and_movement() {
        let mut a = Wire::new(false, [7; 32]);
        let mut b = Wire::new(true, [7; 32]);
        a.enqueue(Message::Input(10, Action::Key(4, true))).unwrap();
        a.enqueue(Message::Input(10, Action::Move(8, 9))).unwrap();
        a.flush(|_, _| Ok(false)).unwrap();
        a.cancel();
        a.enqueue(Message::Bye).unwrap();
        let mut messages = vec![];
        a.flush(|packet, lane| {
            messages.push(b.read(packet, lane)?);
            Ok(true)
        })
        .unwrap();
        assert_eq!(messages, vec![Some(Message::Bye)]);
    }

    #[test]
    fn preserves_backpressure_and_coalesces_movement() {
        let mut a = Wire::new(true, [3; 32]);
        let mut b = Wire::new(false, [3; 32]);
        a.enqueue(Message::Presented(42)).unwrap();
        for n in 0..100 {
            a.enqueue(Message::Input(42, Action::Move(n, n))).unwrap()
        }
        a.flush(|_, _| Ok(false)).unwrap();
        let mut out = vec![];
        a.flush(|p, f| {
            out.push(b.read(p, f)?.unwrap());
            Ok(true)
        })
        .unwrap();
        assert_eq!(
            out,
            vec![
                Message::Presented(42),
                Message::Input(42, Action::Move(99, 99))
            ]
        );
    }
}
