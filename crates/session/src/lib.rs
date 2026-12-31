//! Session policy shared by native clients. Platforms own UI, credentials,
//! capture, rendering and user consent. No frame copies cross this boundary.
#![forbid(unsafe_code)]

pub mod call;

use iris_protocol::{DesktopProfile, Message};
use std::time::{Duration, Instant};

pub const HEARTBEAT: Duration = Duration::from_secs(1);
const GRACE: Duration = Duration::from_secs(8);

#[derive(PartialEq, Debug, Clone, Copy)]
pub enum Step {
    Connecting,
    Requested,
    Approving,
    Starting,
    Granted,
    Active,
}

impl Step {
    fn expired(&self, silent: Duration, directory_lost: impl FnOnce() -> bool) -> bool {
        silent > GRACE || (*self == Self::Active && silent >= HEARTBEAT * 3 && directory_lost())
    }

    // Approval and OS permission prompts belong to one attempt only. A
    // queued approval must never be consumed by a replacement transport.
    pub fn can_start_retry(&self, negotiating: bool) -> bool {
        *self == Self::Active || (*self == Self::Connecting && negotiating)
    }

    pub fn can_resume(&self, recovering: bool, automatic_capture: bool) -> bool {
        match self {
            Self::Active => true,
            Self::Approving => false,
            Self::Starting => recovering && automatic_capture,
            Self::Connecting | Self::Requested | Self::Granted => recovering,
        }
    }
}

/// Only the caller owns the platform-specific side effects of a validated grant.
pub struct Grant {
    pub screen: u64,
    pub control: bool,
    pub clipboard: bool,
    pub report_size: bool,
    pub desktop_tools: bool,
    pub live_tools: Option<DesktopProfile>,
}

const UNEXPECTED: &str = "会话消息与当前授权状态不符";

impl Step {
    pub fn request(
        &mut self,
        mac: bool,
        clipboard: bool,
        tools: bool,
    ) -> Result<(u32, Message), String> {
        if *self != Self::Connecting {
            return Err(UNEXPECTED.into());
        }
        let check = rand::random_range(0..1_000_000u32);
        let mut msg = Message::request(mac, clipboard, check);
        if let Message::Request {
            report_end,
            desktop_tools,
            live_tools,
            ..
        } = &mut msg
        {
            *report_end = true;
            *desktop_tools = tools;
            *live_tools = tools;
        }
        *self = Self::Requested;
        Ok((check, msg))
    }

    pub fn grant(
        &mut self,
        msg: Message,
        expected: &str,
        peer: &str,
        requested_clipboard: bool,
        tools: bool,
    ) -> Result<Grant, String> {
        let Message::Grant {
            control,
            clipboard,
            screen,
            report_size,
            desktop_tools,
            live_tools,
            ..
        } = msg
        else {
            return Err(UNEXPECTED.into());
        };
        if *self != Self::Requested
            || (clipboard && !requested_clipboard)
            || (desktop_tools && !tools)
            || (live_tools.is_some() && !desktop_tools)
            || (!control && live_tools.is_some_and(|p| p != DesktopProfile::RevokeOnly))
        {
            return Err(UNEXPECTED.into());
        }
        if !expected.is_empty() && peer != expected {
            return Err("设备身份不匹配".into());
        }
        *self = Self::Granted;
        Ok(Grant {
            screen,
            control,
            clipboard,
            report_size,
            desktop_tools,
            live_tools,
        })
    }
}

/// One liveness clock per transport. The directory cannot independently
/// revive or terminate a healthy media path.
pub struct Health {
    seen: Instant,
    heartbeat: Instant,
    probing: bool,
}

impl Health {
    pub fn new(now: Instant) -> Self {
        Self {
            seen: now,
            heartbeat: now,
            probing: false,
        }
    }

    pub fn received(&mut self, now: Instant) {
        self.seen = now;
        self.probing = false;
    }

    pub fn alive(&mut self, step: Step, now: Instant, call: Option<&call::Call>) -> bool {
        let silent = now.saturating_duration_since(self.seen);
        if step.expired(silent, || {
            call.is_some_and(|c| c.directory_lost_since(self.seen))
        }) {
            return false;
        }
        if step == Step::Active && silent >= HEARTBEAT * 2 && !self.probing {
            if let Some(c) = call {
                c.recheck_directory();
                self.probing = true;
            }
        }
        true
    }

    pub fn heartbeat_due(&mut self, step: Step, now: Instant) -> bool {
        if step == Step::Connecting || now < self.heartbeat {
            return false;
        }
        self.heartbeat = now + HEARTBEAT;
        true
    }
}

#[cfg(test)]
mod tests;
