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
pub struct Status {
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
    pub fn set(&mut self, phase: Phase, message: &str) {
        if phase != Phase::Waiting {
            self.invite.clear();
        }
        self.phase = phase;
        self.message = message.into();
    }
}
pub struct Approval {
    pub control: bool,
    pub clipboard: bool,
}
