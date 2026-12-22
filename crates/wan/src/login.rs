use crate::{invite::Invites, parse, valid_id, InviteUpdate};
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{json, Value};
use zeroize::Zeroizing;

const AUTH_ERROR: &str = "信令服务器未通过设备身份验证。";
const RANDOM_ERROR: &str = "无法获取系统随机数。";
const PREPARE_LOGIN: i32 = 0;
const INCOMING_MESSAGE: i32 = 1;

enum Phase {
    Idle,
    Challenge(Value),
    Result,
    Authenticated,
}

/// Keeps an ephemeral host key through signaling reconnects. A viewer requests
/// the server's temporary CLI identity and never allocates a host key.
pub struct Login {
    key: Option<SigningKey>,
    id: String,
    phase: Phase,
    invites: Invites,
}

impl Login {
    pub fn new(host: bool) -> Result<Self, String> {
        let key = if host {
            let mut seed = Zeroizing::new([0; 32]);
            getrandom::fill(seed.as_mut()).map_err(|_| RANDOM_ERROR)?;
            Some(SigningKey::from_bytes(&seed))
        } else {
            None
        };
        Ok(Self {
            key,
            id: if host { String::new() } else { "cli".into() },
            phase: Phase::Idle,
            invites: Invites::default(),
        })
    }

    /// Initial MiniRtcParams.user_id. Empty selects new host registration.
    pub fn user_id(&self) -> &str {
        &self.id
    }

    /// Synchronous MiniRtcOnSignalExchange adapter. An empty result leaves
    /// MiniRTC handling unchanged. On error, return -1 with no password fallback.
    pub fn exchange(&mut self, stage: i32, message: &[u8]) -> Result<Vec<u8>, String> {
        let Some(key) = &self.key else {
            return Ok(Vec::new());
        };
        let mut msg = parse(message)?;
        match stage {
            PREPARE_LOGIN => {
                // MiniRTC may retain the server's original "id@password" reply.
                // Use only the verified public ID on subsequent connections.
                self.phase = Phase::Idle;
                if msg["type"] != "login" || !msg["user_id"].is_string() {
                    return Err(AUTH_ERROR.into());
                }
                msg["user_id"] = json!(self.id);
                msg["device_key"] = json!({
                    "version": 1,
                    "public_key": hex::encode(key.verifying_key().as_bytes()),
                });
                let fields = msg.as_object_mut().ok_or(AUTH_ERROR)?;
                fields.remove("reconnect_token");
                fields.remove("reconnect_version");
                let wire = msg.to_string().into_bytes();
                self.phase = Phase::Challenge(msg);
                Ok(wire)
            }
            INCOMING_MESSAGE if msg["type"] == "login_challenge" => {
                let Phase::Challenge(mut request) = std::mem::replace(&mut self.phase, Phase::Idle)
                else {
                    return Err(AUTH_ERROR.into());
                };
                let nonce = msg["nonce"].as_str().ok_or(AUTH_ERROR)?;
                if msg["device_key_version"] != 1
                    || msg["user_id"] != self.id
                    || msg["password_required"] != false
                    || nonce.len() != 64
                    || !nonce
                        .bytes()
                        .all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
                {
                    return Err(AUTH_ERROR.into());
                }
                // Exact compact JSON transcript verified by LoginWithKey.
                let proof = &mut request["device_key"];
                let public_key = proof["public_key"].as_str().ok_or(AUTH_ERROR)?;
                let transcript = json!(["crossdesk.device-login.v1", self.id, public_key, nonce]);
                let signature = key.sign(transcript.to_string().as_bytes());
                proof["nonce"] = json!(nonce);
                proof["signature"] = json!(hex::encode(signature.to_bytes()));
                self.phase = Phase::Result;
                Ok(request.to_string().into_bytes())
            }
            INCOMING_MESSAGE if msg["type"] == "login" => {
                let previous = std::mem::replace(&mut self.phase, Phase::Idle);
                if msg["status"] == "fail" {
                    // The native client owns retry_after and failure reporting.
                    return Ok(Vec::new());
                }
                let raw = msg["user_id"].as_str().ok_or(AUTH_ERROR)?;
                let assigned = raw.split('@').next().ok_or(AUTH_ERROR)?;
                if !matches!(previous, Phase::Result)
                    || msg["status"] != "success"
                    || msg["device_key_version"] != 1
                    || !valid_id(assigned)
                    || (!self.id.is_empty() && raw != self.id)
                {
                    return Err(AUTH_ERROR.into());
                }
                self.id = assigned.to_owned();
                self.phase = Phase::Authenticated;
                Ok(Vec::new())
            }
            INCOMING_MESSAGE => Ok(Vec::new()),
            _ => Err(AUTH_ERROR.into()),
        }
    }

    /// Submit the returned bytes via MiniRtcSendSignalMessage once connected.
    pub fn issue(&mut self, assigned: &str) -> Result<Vec<u8>, String> {
        self.verify_host(assigned)?;
        self.invites.issue()
    }

    /// Pass through on_signal_message. Unrelated messages do not issue a code.
    pub fn receive(&mut self, message: &[u8]) -> Result<Option<String>, String> {
        Ok(match self.receive_update(message)? {
            Some(InviteUpdate::Issued { invite, .. }) => Some(invite),
            _ => None,
        })
    }

    pub fn receive_update(&mut self, message: &[u8]) -> Result<Option<InviteUpdate>, String> {
        if !matches!(self.phase, Phase::Authenticated) {
            return Ok(None);
        }
        self.invites.receive(&self.id, &parse(message)?)
    }

    pub fn invitation(&self, assigned: &str) -> Result<String, String> {
        self.verify_host(assigned)?;
        self.invites.current()
    }

    fn verify_host(&self, assigned: &str) -> Result<(), String> {
        if !matches!(self.phase, Phase::Authenticated) || self.id != assigned {
            return Err(AUTH_ERROR.into());
        }
        Ok(())
    }
}
