use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use ed25519_dalek::{Signature, VerifyingKey};
use rand::{rngs::OsRng, TryRngCore};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const PATH: &str = "/iris/presence";
pub const MAX_MESSAGE: usize = 16 * 1024;
const MAX_PEERS: usize = 128;
const MAX_BODY: usize = 4096;
const DOMAIN: &str = "IrisDesk/presence/v1/";

#[derive(Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Deserialize, Serialize)]
#[serde(try_from = "String")]
pub struct Id(String);

impl TryFrom<String> for Id {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.len() != 64 || !lower_hex(&value) {
            return Err("invalid device id");
        }
        Ok(Self(value))
    }
}

fn lower_hex(s: &str) -> bool {
    s.bytes()
        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub type Peers = BTreeSet<Id>;

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Client {
    Login {
        id: Id,
        signature: String,
        peers: Vec<Id>,
    },
    Watch {
        peers: Vec<Id>,
    },
    Send {
        to: Id,
        body: String,
    },
    Ping,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Server {
    Challenge { nonce: String },
    Ready { online: Peers },
    Online { online: Peers },
    Message { from: Id, body: String },
    Unavailable { id: Id },
    Pong,
}

pub fn nonce() -> Option<String> {
    let mut bytes = [0; 32];
    OsRng.try_fill_bytes(&mut bytes).ok()?;
    Some(hex::encode(bytes))
}

pub fn watch(id: &Id, peers: Vec<Id>) -> Option<Peers> {
    if peers.len() > MAX_PEERS {
        return None;
    }
    Some(peers.into_iter().filter(|peer| peer != id).collect())
}

pub fn authenticate(challenge: &str, message: Client) -> Option<(Id, Peers)> {
    let Client::Login {
        id,
        signature,
        peers,
    } = message
    else {
        return None;
    };
    let peers = watch(&id, peers)?;
    if signature.len() != 128 || !lower_hex(&signature) {
        return None;
    }
    let mut key = [0; 32];
    let mut sig = [0; 64];
    hex::decode_to_slice(&id.0, &mut key).ok()?;
    hex::decode_to_slice(signature, &mut sig).ok()?;
    let key = VerifyingKey::from_bytes(&key).ok()?;
    key.verify_strict(
        format!("{DOMAIN}{challenge}").as_bytes(),
        &Signature::from_bytes(&sig),
    )
    .ok()?;
    Some((id, peers))
}

pub fn valid_body(body: &str) -> bool {
    !body.is_empty() && body.len() <= MAX_BODY && URL_SAFE_NO_PAD.decode(body).is_ok()
}
