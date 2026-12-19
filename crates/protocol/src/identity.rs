//! Optional device recognition, independent of permission to operate the desktop.
//! A new viewer nonce and the invitation key bind both proofs to this handshake.
use super::{Message, Wire};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

const INVALID: &str = "无法核验对方设备身份，已停止连接";
const CHANGED: &str = "对方身份与已保存设备不符，已停止连接";

#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct Proof {
    key: String,
    signature: String,
}

pub struct DeviceKey(pub(super) SigningKey);

impl DeviceKey {
    pub fn from_seed(seed: &[u8; 32]) -> Self {
        Self(SigningKey::from_bytes(seed))
    }

    pub fn id(&self) -> String {
        hex::encode(self.0.verifying_key().as_bytes())
    }
}

pub fn valid_peer_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[derive(Default)]
pub(super) struct Identity {
    key: Option<DeviceKey>,
    expected: String,
    nonce: Option<[u8; 32]>,
    verified: Option<String>,
}

impl Wire {
    pub fn with_identity(mut self, key: Option<DeviceKey>, expected: &str) -> Result<Self, String> {
        if !expected.is_empty() && !valid_peer_id(expected) {
            return Err(CHANGED.into());
        }
        self.identity.key = key;
        self.identity.expected = expected.to_owned();
        Ok(self)
    }

    /// None for an anonymous peer. Only verified handshake messages set this.
    pub fn verified_peer(&self) -> Option<&str> {
        self.identity
            .verified
            .as_deref()
            .filter(|id| !id.is_empty())
    }

    fn transcript(&self, msg: &Message) -> Result<[u8; 32], String> {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.key).expect("32-byte session key");
        mac.update(b"IrisDesk/device/v1");
        mac.update(&self.identity.nonce.ok_or(INVALID)?);
        match msg {
            Message::Request {
                check,
                mac: is_mac,
                clipboard,
                ..
            } => {
                mac.update(&[0, *is_mac as u8, *clipboard as u8]);
                mac.update(&check.to_be_bytes());
            }
            Message::Grant {
                screen,
                control,
                clipboard,
                report_size,
                ..
            } => {
                mac.update(&[1, *control as u8, *clipboard as u8, *report_size as u8]);
                mac.update(&screen.to_be_bytes());
            }
            _ => return Err(INVALID.into()),
        }
        Ok(mac.finalize().into_bytes().into())
    }

    pub(super) fn sign_handshake(&mut self, msg: &mut Message) -> Result<(), String> {
        match msg {
            Message::Request { nonce, .. } if !self.host => {
                self.identity.nonce = Some(rand::random());
                *nonce = self.identity.nonce;
            }
            Message::Grant { .. } if self.host => {}
            Message::Request { .. } | Message::Grant { .. } => return Err(INVALID.into()),
            _ => return Ok(()),
        }
        let key = self.identity.key.take();
        // An older viewer supplies no challenge. Do not disclose a persistent ID to it.
        let proof = match (key, self.identity.nonce) {
            (Some(key), Some(_)) => Some(Proof {
                key: key.id(),
                signature: hex::encode(key.0.sign(&self.transcript(msg)?).to_bytes()),
            }),
            _ => None,
        };
        match msg {
            Message::Request { proof: field, .. } | Message::Grant { proof: field, .. } => {
                *field = proof
            }
            _ => unreachable!(),
        }
        Ok(())
    }

    pub(super) fn verify_handshake(&mut self, msg: &Message) -> Result<(), String> {
        let proof = match msg {
            Message::Request { nonce, proof, .. } if self.host => {
                self.identity.nonce = *nonce;
                proof
            }
            Message::Grant { proof, .. } if !self.host => proof,
            Message::Request { .. } | Message::Grant { .. } => return Err(INVALID.into()),
            _ => return Ok(()),
        };
        if self.identity.verified.is_some() {
            return Err(INVALID.into());
        }
        let id = if let Some(proof) = proof {
            if !valid_peer_id(&proof.key) || proof.signature.len() != 128 {
                return Err(INVALID.into());
            }
            let mut bytes = [0; 32];
            hex::decode_to_slice(&proof.key, &mut bytes).map_err(|_| INVALID)?;
            let key = VerifyingKey::from_bytes(&bytes).map_err(|_| INVALID)?;
            let mut sig = [0; 64];
            hex::decode_to_slice(&proof.signature, &mut sig).map_err(|_| INVALID)?;
            key.verify_strict(&self.transcript(msg)?, &Signature::from_bytes(&sig))
                .map_err(|_| INVALID)?;
            proof.key.clone()
        } else {
            String::new()
        };
        if !self.identity.expected.is_empty() && self.identity.expected != id {
            return Err(CHANGED.into());
        }
        self.identity.verified = Some(id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deliver(a: &mut Wire, b: &mut Wire, msg: Message) -> Result<(), String> {
        a.enqueue(msg)?;
        a.flush(|bytes, fast| {
            assert!(b.read(bytes, fast)?.is_some());
            Ok(true)
        })
    }

    #[test]
    fn recognizes_both_peers_only_after_validating_this_session() {
        let host_key = DeviceKey::from_seed(&[1; 32]);
        let viewer_key = DeviceKey::from_seed(&[2; 32]);
        let (host_id, viewer_id) = (host_key.id(), viewer_key.id());
        let mut host = Wire::new(true, [3; 32])
            .with_identity(Some(host_key), "")
            .unwrap();
        let mut viewer = Wire::new(false, [3; 32])
            .with_identity(Some(viewer_key), &host_id)
            .unwrap();
        deliver(&mut viewer, &mut host, Message::request(false, true, 291)).unwrap();
        assert_eq!(host.verified_peer(), Some(viewer_id.as_str()));
        assert_eq!(viewer.verified_peer(), None);
        deliver(&mut host, &mut viewer, Message::grant(false, true, 12)).unwrap();
        assert_eq!(viewer.verified_peer(), Some(host_id.as_str()));
    }

    #[test]
    fn expected_device_cannot_silently_be_replaced_or_omitted() {
        let expected = DeviceKey::from_seed(&[5; 32]).id();
        for key in [None, Some(DeviceKey::from_seed(&[6; 32]))] {
            let mut host = Wire::new(true, [1; 32]).with_identity(key, "").unwrap();
            let mut viewer = Wire::new(false, [1; 32])
                .with_identity(None, &expected)
                .unwrap();
            deliver(&mut viewer, &mut host, Message::request(true, false, 10)).unwrap();
            assert_eq!(
                deliver(&mut host, &mut viewer, Message::grant(false, false, 1)).unwrap_err(),
                CHANGED
            );
            assert!(viewer.verified_peer().is_none());
        }
    }

    #[test]
    fn rejects_replayed_or_modified_proofs() {
        let mut viewer = Wire::new(false, [1; 32])
            .with_identity(Some(DeviceKey::from_seed(&[4; 32])), "")
            .unwrap();
        let mut msg = Message::request(false, true, 11);
        viewer.sign_handshake(&mut msg).unwrap();
        assert!(Wire::new(true, [2; 32]).verify_handshake(&msg).is_err());
        if let Message::Request { clipboard, .. } = &mut msg {
            *clipboard = false;
        }
        assert!(Wire::new(true, [1; 32]).verify_handshake(&msg).is_err());
        let mut host = Wire::new(true, [3; 32])
            .with_identity(Some(DeviceKey::from_seed(&[7; 32])), "")
            .unwrap();
        host.identity.nonce = Some([3; 32]);
        let mut grant = Message::grant(false, false, 2);
        host.sign_handshake(&mut grant).unwrap();
        let mut other = Wire::new(false, [3; 32]);
        other.identity.nonce = Some([4; 32]);
        assert!(other.verify_handshake(&grant).is_err());
    }

    #[test]
    fn legacy_viewer_is_anonymous_and_gets_no_persistent_identifier() {
        let mut h = Wire::new(true, [2; 32])
            .with_identity(Some(DeviceKey::from_seed(&[7; 32])), "")
            .unwrap();
        let legacy: Message =
            serde_json::from_str(r#"{"Request":{"mac":false,"clipboard":false,"check":2}}"#)
                .unwrap();
        h.verify_handshake(&legacy).unwrap();
        assert!(h.verified_peer().is_none());
        let mut response = Message::grant(false, false, 2);
        h.sign_handshake(&mut response).unwrap();
        assert_eq!(response, Message::grant(false, false, 2));
    }
}
