use serde_json::{json, Value};
use std::time::{Duration, Instant};

const INVALID: &str = "外网共享码格式不正确。";
const UNAVAILABLE: &str = "一次性邀请不可用，请重新发起共享。";
pub const EXPIRED: &str = "共享码已过期，请重新生成";

/// Only a matching server reply can issue or consume the current code.
pub enum InviteUpdate {
    Issued { invite: String, expires: Instant },
    Used,
}

fn valid_code(code: &str) -> bool {
    const ALPHABET: &[u8] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
    code.len() == 8 && code.bytes().all(|c| ALPHABET.contains(&c))
}

/// Convert only a typed, single-use invite into a MiniRtcJoinConnection target.
/// Raw device IDs and long-term device passwords never enter the join path.
pub fn target(invite: &str) -> Result<String, String> {
    let Some((id, code)) = invite.strip_prefix("WAN1-").and_then(|s| s.split_once('-')) else {
        return Err(INVALID.into());
    };
    if !crate::valid_id(id) || !valid_code(code) {
        return Err(INVALID.into());
    }
    Ok(format!("{id}@invite:{code}"))
}

#[derive(Default)]
pub(super) enum Invites {
    #[default]
    Empty,
    Requested {
        id: String,
        sent: Instant,
    },
    Active {
        generation: String,
        invite: String,
        expires: Instant,
    },
}

impl Invites {
    pub fn issue(&mut self) -> Result<Vec<u8>, String> {
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|_| UNAVAILABLE)?;
        let id = hex::encode(bytes);
        let msg = json!({
            "type": "device_invite", "action": "issue", "mode": "once", "request_id": id,
        });
        *self = Self::Requested {
            id,
            sent: Instant::now(),
        };
        Ok(msg.to_string().into_bytes())
    }

    pub fn receive(&mut self, device: &str, msg: &Value) -> Result<Option<InviteUpdate>, String> {
        if msg["type"] != "device_invite" || msg["user_id"] != device {
            return Ok(None);
        }
        match self {
            Self::Active { generation, .. }
                if msg["action"] == "used" && msg["invite_id"] == *generation =>
            {
                *self = Self::Empty;
                return Ok(Some(InviteUpdate::Used));
            }
            Self::Requested { id, .. } if msg["action"] == "issue" && msg["request_id"] == *id => {}
            _ => return Ok(None),
        }
        let Self::Requested { sent, .. } = std::mem::take(self) else {
            return Err(UNAVAILABLE.into());
        };
        let code = msg["code"].as_str().ok_or(UNAVAILABLE)?;
        let generation = msg["invite_id"].as_str().ok_or(UNAVAILABLE)?;
        let ttl = msg["expires_in"].as_u64().ok_or(UNAVAILABLE)?;
        if msg["status"] != "success"
            || msg["mode"] != "once"
            || msg["remaining_uses"] != 1
            || !(1..=600).contains(&ttl)
            || generation.is_empty()
            || generation.len() > 128
            || !valid_code(code)
        {
            return Err(UNAVAILABLE.into());
        }
        // Use request time, so network delay can only shorten local validity.
        let expires = sent + Duration::from_secs(ttl);
        if Instant::now() >= expires {
            return Err(EXPIRED.into());
        }
        let invite = format!("WAN1-{device}-{code}");
        *self = Self::Active {
            generation: generation.into(),
            invite: invite.clone(),
            expires,
        };
        Ok(Some(InviteUpdate::Issued { invite, expires }))
    }

    pub fn current(&self) -> Result<String, String> {
        match self {
            Self::Active {
                invite, expires, ..
            } if *expires > Instant::now() => Ok(invite.clone()),
            Self::Active { .. } => Err(EXPIRED.into()),
            _ => Err(UNAVAILABLE.into()),
        }
    }
}
