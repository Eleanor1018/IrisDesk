//! The directory authenticates logins but should never see a media invitation.
//! A Noise K message is a one-way exchange between two already pinned keys.
use crate::{valid_peer_id, DeviceKey, B64};
use base64::Engine;
use ed25519_dalek::{Signer, VerifyingKey};
use zeroize::Zeroizing;

impl DeviceKey {
    pub fn desk_signature(&self, challenge: &str) -> Option<String> {
        if !valid_peer_id(challenge) {
            return None;
        }
        let text = format!("IrisDesk/desk/v1/{challenge}");
        Some(hex::encode(self.0.sign(text.as_bytes()).to_bytes()))
    }

    pub fn directory_signature(&self, challenge: &str) -> Option<String> {
        if !valid_peer_id(challenge) {
            return None;
        }
        let text = format!("IrisDesk/presence/v1/{challenge}");
        Some(hex::encode(self.0.sign(text.as_bytes()).to_bytes()))
    }

    fn exchange(
        &self,
        peer: &str,
        outgoing: bool,
        psk: Option<&[u8; 32]>,
    ) -> Option<snow::HandshakeState> {
        let ours = self.id();
        if !valid_peer_id(peer) || peer == ours {
            return None;
        }
        let key = VerifyingKey::from_bytes(&hex::decode(peer).ok()?.try_into().ok()?).ok()?;
        if key.is_weak() {
            return None;
        }
        let theirs = key.to_montgomery().to_bytes();
        let private = Zeroizing::new(self.0.to_scalar_bytes());
        let (sender, receiver) = if outgoing {
            (ours.as_str(), peer)
        } else {
            (peer, ours.as_str())
        };
        let binding = format!("IrisDesk/presence/packet/v1/{sender}/{receiver}");
        let b = match psk {
            Some(secret) => {
                snow::Builder::new("Noise_Kpsk0_25519_ChaChaPoly_BLAKE2s".parse().ok()?)
                    .psk(0, secret)
                    .ok()?
            }
            None => snow::Builder::new("Noise_K_25519_ChaChaPoly_BLAKE2s".parse().ok()?),
        }
        .prologue(binding.as_bytes())
        .ok()?
        .local_private_key(&*private)
        .ok()?
        .remote_public_key(&theirs)
        .ok()?;
        if outgoing {
            b.build_initiator().ok()
        } else {
            b.build_responder().ok()
        }
    }

    pub fn seal_packet(&self, peer: &str, payload: &[u8]) -> Option<String> {
        self.seal_with(peer, payload, None)
    }

    pub fn seal_introduction(
        &self,
        peer: &str,
        payload: &[u8],
        secret: &[u8; 32],
    ) -> Option<String> {
        self.seal_with(peer, payload, Some(secret))
    }

    fn seal_with(&self, peer: &str, payload: &[u8], secret: Option<&[u8; 32]>) -> Option<String> {
        if payload.len() > 2048 {
            return None;
        }
        let mut packet = [0u8; 2304];
        let len = self
            .exchange(peer, true, secret)?
            .write_message(payload, &mut packet)
            .ok()?;
        Some(B64.encode(&packet[..len]))
    }

    pub fn open_packet(&self, peer: &str, packet: &str) -> Option<Vec<u8>> {
        self.open_with(peer, packet, None)
    }

    pub fn open_introduction(
        &self,
        peer: &str,
        packet: &str,
        secret: &[u8; 32],
    ) -> Option<Vec<u8>> {
        self.open_with(peer, packet, Some(secret))
    }

    fn open_with(&self, peer: &str, packet: &str, secret: Option<&[u8; 32]>) -> Option<Vec<u8>> {
        if packet.len() > 3072 {
            return None;
        }
        let mut payload = vec![0; 2304];
        let bytes = B64.decode(packet).ok()?;
        let len = self
            .exchange(peer, false, secret)?
            .read_message(&bytes, &mut payload)
            .ok()?;
        payload.truncate(len);
        Some(payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn desk_login_is_bound_to_its_service_and_nonce() {
        let device = DeviceKey::from_seed(&[3; 32]);
        let nonce = "ab".repeat(32);
        let signature = device.desk_signature(&nonce).unwrap();
        assert_ne!(signature, device.directory_signature(&nonce).unwrap());
        let sig = ed25519_dalek::Signature::from_slice(&hex::decode(signature).unwrap()).unwrap();
        device
            .0
            .verifying_key()
            .verify_strict(format!("IrisDesk/desk/v1/{nonce}").as_bytes(), &sig)
            .unwrap();
        assert!(device.desk_signature("abc").is_none());
        assert!(device.desk_signature(&"z".repeat(64)).is_none());
    }

    #[test]
    fn temporary_assistance_needs_both_device_keys_and_the_original_secret() {
        let (a, b) = (
            DeviceKey::from_seed(&[1; 32]),
            DeviceKey::from_seed(&[2; 32]),
        );
        let packet = a.seal_introduction(&b.id(), b"offer", &[3; 32]).unwrap();
        assert!(b.open_packet(&a.id(), &packet).is_none());
        assert!(b.open_introduction(&a.id(), &packet, &[7; 32]).is_none());
        assert_eq!(
            b.open_introduction(&a.id(), &packet, &[3; 32]).unwrap(),
            b"offer"
        );
    }

    #[test]
    fn only_the_selected_key_can_receive_an_invitation() {
        let a = DeviceKey::from_seed(&[7; 32]);
        let b = DeviceKey::from_seed(&[9; 32]);
        let c = DeviceKey::from_seed(&[4; 32]);
        let body = a.seal_packet(&b.id(), b"invite").unwrap();
        assert_eq!(b.open_packet(&a.id(), &body).unwrap(), b"invite");
        assert!(c.open_packet(&a.id(), &body).is_none());
        assert!(b.open_packet(&c.id(), &body).is_none());
        assert!(a.open_packet(&b.id(), &body).is_none());
        assert!(a.seal_packet(&"00".repeat(32), b"invite").is_none());
        assert!(a.directory_signature("invalid").is_none());
    }
}
