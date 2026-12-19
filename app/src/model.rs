use crate::devices::Device;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};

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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Options {
    pub role: Role,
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
        if self.invite.len() > 256 || (self.host() != self.invite.is_empty()) {
            return Err("请检查一次性邀请码".into());
        }
        if self.server.is_empty() {
            if !self.host() && !self.invite.starts_with("iris-lan-v1.") {
                return Err("请使用局域网邀请码，外网连接需要填写 WSS 地址".into());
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

#[derive(Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub approval_id: String,
    pub clipboard_requested: bool,
    pub phase: Phase,
    pub role: Option<Role>,
    pub invite: String,
    pub peer: String,
    pub message: String,
    pub route: String,
    pub fps: u32,
    pub rtt: i32,
    pub width: i32,
    pub height: i32,
    pub hardware: String,
    pub devices: Vec<Device>,
}
pub type Shared = Arc<Mutex<Status>>;

impl Status {
    pub fn request(&mut self, clipboard: bool) {
        self.set(Phase::Approval, "请核对连接方后再授权");
        self.approval_id = format!("{:032x}", rand::random::<u128>());
        self.clipboard_requested = clipboard;
    }
    pub fn permit(&self, id: &str, clipboard: bool) -> bool {
        self.phase == Phase::Approval
            && !id.is_empty()
            && id == self.approval_id
            && (!clipboard || self.clipboard_requested)
    }

    pub fn set(&mut self, phase: Phase, message: &str) {
        if phase != Phase::Waiting {
            self.invite.clear();
        }
        if phase != Phase::Approval {
            self.approval_id.clear();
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
    fn no_stale_approval_or_unsolicited_clipboard() {
        let mut s = Status::default();
        s.request(true);
        let id = s.approval_id.clone();
        assert!(s.permit(&id, true));
        s.set(Phase::Connecting, "");
        assert!(!s.permit(&id, false));
        s.request(false);
        assert!(!s.permit(&id, false));
        assert!(!s.permit(&s.approval_id, true));
        assert!(s.permit(&s.approval_id, false));
    }
}
