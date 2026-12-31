pub use crate::stats::LinkStats;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Serialize, Clone)]
pub struct Device {
    pub name: String,
    pub endpoint: String,
}

#[derive(Serialize, Clone)]
pub struct SavedPeer {
    pub online: bool,
    pub access: Access,
    pub id: String,
    pub name: String,
    pub endpoint: String,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    #[default]
    Ask,
    View,
    Control,
}

#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Presence {
    #[default]
    Off,
    Connecting,
    Online,
    Offline,
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Host,
    Viewer,
}

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    Text,
    Smooth,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Options {
    pub role: Role,
    #[serde(default)]
    pub identity: bool,
    #[serde(default)]
    pub expected_peer: String,
    pub invite: String,
    pub server: String,
    pub quality: Quality,
    pub hardware: bool,
    pub relay: bool,
    pub pixel_perfect: bool,
    pub clipboard: bool,
}
impl Options {
    pub fn host(&self) -> bool {
        self.role == Role::Host
    }
    pub fn text(&self) -> bool {
        self.quality == Quality::Text
    }
    pub fn validate(&mut self) -> Result<(), String> {
        if !self.expected_peer.is_empty()
            && (self.host() || !iris_protocol::valid_peer_id(&self.expected_peer))
        {
            return Err("已保存设备无效".into());
        }
        if self.invite.len() > 256 || (self.host() != self.invite.is_empty()) {
            return Err("请检查一次性共享码".into());
        }
        if self.server.is_empty() {
            if !self.host() && !self.invite.starts_with("iris-lan-v1.") {
                return Err("请使用局域网共享码，外网连接需要填写 WSS 地址".into());
            }
            self.relay = false;
        } else {
            self.server = iris_wan::endpoint(&self.server)?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Default, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    #[default]
    Idle,
    Starting,
    Waiting,
    Connecting,
    Approval,
    Streaming,
    Error,
}

/// Monotonic, viewer-only measurements. The clock never crosses IPC.
#[derive(Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionTiming {
    #[serde(skip)]
    since: Option<Instant>,
    pub connect_ms: u64,
    pub recovery_ms: u64,
}

impl ConnectionTiming {
    pub fn start(&mut self, now: Instant) {
        // Several attempts before the next frame belong to one wait.
        self.since.get_or_insert(now);
    }

    pub fn presented(&mut self, now: Instant) {
        let Some(start) = self.since.take() else {
            return;
        };
        let ms = now
            .saturating_duration_since(start)
            .as_millis()
            .clamp(1, u64::MAX as u128) as u64;
        if self.connect_ms == 0 {
            self.connect_ms = ms;
        } else {
            self.recovery_ms = ms;
        }
    }
}

/// Cumulative local measurements. A zero sample count means unavailable.
/// Consumers can difference two snapshots without assuming a reporting rate.
#[repr(C)]
#[derive(Debug, Clone, Copy, Serialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StageTiming {
    pub samples: u64,
    pub total_us: u64,
    pub max_us: u64,
}

impl StageTiming {
    pub fn record(&mut self, duration: std::time::Duration) {
        let us = duration.as_micros().min(u64::MAX as u128) as u64;
        self.samples = self.samples.saturating_add(1);
        self.total_us = self.total_us.saturating_add(us);
        self.max_us = self.max_us.max(us);
    }
}

/// Mirrors the fixed-size MiniRtcVideoTiming prefix in native/rtc.cpp.
#[repr(C)]
#[derive(Debug, Clone, Copy, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CodecTiming {
    pub prepare: StageTiming,
    pub encode: StageTiming,
    pub decode: StageTiming,
    pub pixel_buffer_frames: u64,
    pub scaled_pixel_buffer_frames: u64,
    pub materialized_frames: u64,
}

#[derive(Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct VideoTiming {
    pub capture: StageTiming,
    #[serde(flatten)]
    pub codec: CodecTiming,
    pub present: StageTiming,
}

#[derive(Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    #[serde(flatten)]
    pub timing: ConnectionTiming,
    #[cfg_attr(any(target_os = "ios", target_os = "android"), serde(skip))]
    pub video_timing: VideoTiming,
    pub directory: String,
    pub default_server: String,
    pub desk_available: bool,
    pub desk_connected: bool,
    pub desk_number: String,
    pub desk_pin: String,
    pub desk_remaining_secs: u64,
    pub desk_error: String,
    pub service_error: String,
    pub presence: Presence,
    pub server: String,
    pub check_code: String,
    pub control_granted: bool,
    pub clipboard_granted: bool,
    pub clipboard_warning: String,
    pub reconnecting: bool,
    pub view_only: bool,
    /// Applies only to the pending approval. It never restricts clipboard.
    #[serde(skip)]
    pub control_locked: bool,
    pub tools_focus: u32,
    pub tools_available: bool,
    pub approval_id: String,
    #[serde(skip)]
    pub approval_expires: Option<Instant>,
    pub approval_remaining_secs: u64,
    pub clipboard_requested: bool,
    pub phase: Phase,
    pub role: Option<Role>,
    pub invite: String,
    #[serde(skip)]
    pub invite_expires: Option<Instant>,
    pub invite_remaining_secs: u64,
    pub peer: String,
    pub message: String,
    pub route: String,
    pub path_detail: &'static str,
    pub fps: u32,
    pub rtt: i32,
    pub link_stats: LinkStats,
    pub width: i32,
    pub height: i32,
    pub hardware: String,
    pub devices: Vec<Device>,
    pub peer_id: String,
    pub peers: Vec<SavedPeer>,
}
pub type Shared = Arc<Mutex<Status>>;

fn seconds_left(expires: Instant, now: Instant) -> u64 {
    let remaining = expires.saturating_duration_since(now);
    remaining.as_secs() + u64::from(remaining.subsec_nanos() != 0)
}

impl Status {
    /// The existing approval UI hides both switches for view-only sessions.
    /// Project a control restriction onto the snapshot only if neither
    /// permission is available. Keep the underlying policy independent.
    pub fn snapshot(&self) -> Self {
        let mut snapshot = self.clone();
        if self.phase == Phase::Approval && self.control_locked && !self.clipboard_requested {
            snapshot.view_only = true;
        }
        snapshot
    }

    pub(crate) fn wait_for_invite(&mut self, invite: String, expires: Instant) {
        self.set(Phase::Waiting, "等待对方使用共享码");
        self.invite = invite;
        self.invite_expires = Some(expires);
        self.refresh_deadlines();
    }

    /// Refresh the outgoing snapshot even while a listener or an OS prompt is blocking.
    pub fn refresh_deadlines(&mut self) {
        let now = Instant::now();
        self.refresh_invite_at(now);
        self.approval_remaining_secs = self
            .approval_expires
            .map_or(0, |expires| seconds_left(expires, now));
    }

    fn refresh_invite_at(&mut self, now: Instant) {
        if let Some(expires) = self.invite_expires {
            self.invite_remaining_secs = seconds_left(expires, now);
            if self.invite_remaining_secs == 0 {
                self.set(Phase::Error, iris_wan::EXPIRED);
            }
        }
    }

    pub fn verified_endpoint(&self, id: &str) -> Result<&str, String> {
        if self.phase != Phase::Streaming || id.is_empty() || self.peer_id != id {
            return Err("当前会话未核验该设备".into());
        }
        Ok(&self.server)
    }
    pub fn show_check(&mut self, check: u32) -> Result<(), String> {
        if check >= 1_000_000 {
            return Err("连接核对码无效".into());
        }
        self.check_code = format!("{check:06}");
        Ok(())
    }
    pub fn request(&mut self, clipboard: bool, check: u32) -> Result<(), String> {
        self.show_check(check)?;
        self.set(Phase::Approval, "请核对连接方后再授权");
        self.approval_id = format!("{:032x}", rand::random::<u128>());
        self.clipboard_requested = clipboard && !self.view_only;
        Ok(())
    }
    pub fn permit(&self, id: &str, control: bool, clipboard: bool) -> bool {
        self.phase == Phase::Approval
            && !self.check_code.is_empty()
            && !id.is_empty()
            && id == self.approval_id
            && self
                .approval_expires
                .is_none_or(|until| Instant::now() < until)
            && !(self.view_only && (control || clipboard))
            && !(self.control_locked && control)
            && (!clipboard || self.clipboard_requested)
    }

    pub fn set(&mut self, phase: Phase, message: &str) {
        // Approval and capture startup can both use Connecting on a live
        // transport. Only an actual restart invalidates its measurements.
        if matches!(phase, Phase::Idle | Phase::Error | Phase::Starting) {
            self.reset_media();
            self.link_stats = LinkStats::default();
        } else if phase == Phase::Connecting
            && (self.phase == Phase::Streaming || self.route.is_empty())
        {
            self.reset_media();
        }
        self.control_locked = false;
        if phase != Phase::Approval {
            self.check_code.clear();
        }
        if phase != Phase::Streaming {
            self.control_granted = false;
            self.clipboard_granted = false;
            self.tools_available = false;
            self.clipboard_warning.clear();
        }
        if phase != Phase::Waiting {
            self.invite.clear();
            self.invite_expires = None;
            self.invite_remaining_secs = 0;
        }
        if phase != Phase::Approval {
            self.approval_id.clear();
            self.approval_expires = None;
            self.approval_remaining_secs = 0;
            self.clipboard_requested = false;
        }
        self.phase = phase;
        self.message = message.into();
    }
}
pub struct Approval {
    pub control: bool,
    pub clipboard: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_and_countdown_use_the_same_monotonic_deadline() {
        use std::time::Duration;
        let mut status = Status::default();
        status.request(false, 123456).unwrap();
        let id = status.approval_id.clone();
        let now = Instant::now();
        assert_eq!(seconds_left(now + Duration::from_millis(1250), now), 2);
        status.approval_expires = Some(now + Duration::from_secs(100));
        status.refresh_deadlines();
        assert!(status.approval_remaining_secs > 0 && status.permit(&id, false, false));
        status.approval_expires = Some(now);
        status.refresh_deadlines();
        assert_eq!(status.approval_remaining_secs, 0);
        assert!(!status.permit(&id, false, false));
        status.set(Phase::Connecting, "");
        assert!(status.approval_expires.is_none());
    }

    #[test]
    fn invitation_countdown_rounds_up_and_stops_at_deadline() {
        use std::time::Duration;
        let now = Instant::now();
        let expires = now + Duration::from_secs(599);
        let mut status = Status::default();
        status.wait_for_invite("example".into(), expires);
        status.refresh_invite_at(now);
        assert_eq!(status.invite_remaining_secs, 599);
        status.refresh_invite_at(expires - Duration::from_nanos(1));
        let snapshot = serde_json::to_value(&status).unwrap();
        assert_eq!(snapshot["inviteRemainingSecs"], 1);
        assert!(snapshot.get("inviteExpires").is_none());
        status.refresh_invite_at(expires);
        assert_eq!(status.invite_remaining_secs, 0);
        assert!(status.invite.is_empty() && status.invite_expires.is_none());
        assert_eq!(status.message, iris_wan::EXPIRED);
    }

    #[test]
    fn used_invitation_cannot_expire_during_connection() {
        let expires = Instant::now() + std::time::Duration::from_secs(1);
        let mut status = Status::default();
        status.wait_for_invite("example".into(), expires);
        status.set(Phase::Connecting, "共享码已使用");
        status.refresh_invite_at(expires);
        assert!(status.invite.is_empty() && status.invite_expires.is_none());
        assert_eq!(status.invite_remaining_secs, 0);
        assert!(status.phase == Phase::Connecting);
    }

    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    #[test]
    fn video_stage_snapshots_keep_local_counts_and_units() {
        let mut state = Status::default();
        let timing = &mut state.video_timing;
        for us in [0, 12, 7] {
            timing.capture.record(std::time::Duration::from_micros(us));
        }
        timing
            .codec
            .encode
            .record(std::time::Duration::from_millis(4));
        timing.codec.pixel_buffer_frames = 1;
        let snapshot = serde_json::to_value(state).unwrap();
        let video = &snapshot["videoTiming"];
        assert_eq!(
            video["capture"],
            serde_json::json!({"samples":3,"totalUs":19,"maxUs":12})
        );
        assert_eq!(video["encode"]["totalUs"], 4000);
        assert_eq!(video["pixelBufferFrames"], 1);
        for stage in ["prepare", "decode", "present"] {
            assert_eq!(video[stage]["samples"], 0);
        }
        assert_eq!(snapshot["connectMs"], 0);
    }

    #[test]
    fn connection_times_cover_all_attempts_and_end_at_presentation() {
        let mut timing = ConnectionTiming::default();
        let start = Instant::now();
        let t = |ms| start + std::time::Duration::from_millis(ms);
        timing.start(start);
        timing.start(t(100));
        timing.presented(t(400));
        timing.presented(t(430));
        assert_eq!((timing.connect_ms, timing.recovery_ms), (400, 0));
        timing.start(t(1100));
        timing.start(t(1500));
        timing.presented(t(1700));
        assert_eq!((timing.connect_ms, timing.recovery_ms), (400, 600));
    }

    #[test]
    fn reconnect_clears_live_tool_and_permission_status() {
        let mut status = Status {
            phase: Phase::Streaming,
            tools_available: true,
            control_granted: true,
            clipboard_granted: true,
            clipboard_warning: "previous".into(),
            ..Default::default()
        };
        status.set(Phase::Connecting, "");
        assert!(!status.tools_available && !status.control_granted && !status.clipboard_granted);
        assert!(status.clipboard_warning.is_empty());
    }

    #[test]
    fn control_denial_is_scoped_to_one_approval_and_keeps_clipboard_independent() {
        let mut status = Status::default();
        status.request(true, 123).unwrap();
        status.control_locked = true;
        let id = &status.approval_id;
        assert!(status.permit(id, false, true));
        assert!(!status.permit(id, true, false));
        assert!(!status.permit(id, true, true));
        let ui = status.snapshot();
        assert!(!ui.view_only && ui.clipboard_requested);

        status.request(false, 456).unwrap();
        assert!(!status.control_locked);
        status.control_locked = true;
        assert!(status.snapshot().view_only);
        assert!(!status.view_only);
        assert!(status.permit(&status.approval_id, false, false));
        status.set(Phase::Connecting, "");
        assert!(!status.control_locked && !status.snapshot().view_only);
        status.request(true, 789).unwrap();
        assert!(status.permit(&status.approval_id, true, true));
    }

    #[test]
    fn view_only_hosts_never_accept_input_or_clipboard_permissions() {
        let mut status = Status {
            view_only: true,
            ..Default::default()
        };
        status.request(true, 123).unwrap();
        assert!(!status.clipboard_requested);
        assert!(status.permit(&status.approval_id, false, false));
        assert!(!status.permit(&status.approval_id, true, false));
        assert!(!status.permit(&status.approval_id, false, true));
    }

    #[test]
    fn only_active_peers_can_be_remembered() {
        let mut s = Status {
            peer_id: "a".repeat(64),
            ..Default::default()
        };
        assert!(s.verified_endpoint(&s.peer_id).is_err());
        s.set(Phase::Streaming, "");
        assert!(s.verified_endpoint(&s.peer_id).is_ok());
        assert!(s.verified_endpoint(&"b".repeat(64)).is_err());
        s.peer_id.clear();
        assert!(s.verified_endpoint("").is_err());
    }
    #[test]
    fn no_stale_approval_or_unsolicited_clipboard() {
        let mut s = Status::default();
        assert!(s.request(false, 1_000_000).is_err());
        assert!(s.approval_id.is_empty());
        s.request(true, 123).unwrap();
        assert_eq!(s.check_code, "000123");
        let id = s.approval_id.clone();
        assert!(s.permit(&id, false, true));
        s.set(Phase::Connecting, "");
        assert!(s.check_code.is_empty());
        assert!(!s.permit(&id, false, false));
        s.request(false, 456).unwrap();
        assert!(!s.permit(&id, false, false));
        assert!(!s.permit(&s.approval_id, false, true));
        assert!(s.permit(&s.approval_id, false, false));
    }
}
