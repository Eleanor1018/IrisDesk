//! A file rides the existing authenticated, ordered control lane. The only path
//! information in either direction is the sender's suggested display name.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};

// A full chunk occupies 16 KiB after base64, leaving room for the JSON
// envelope, sequence number and MAC in Wire's 32 KiB limit.
pub const CHUNK_BYTES: usize = 12 * 1024;

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub enum Transfer {
    Offer { id: u64, name: String, size: u64 },
    Accept { id: u64 },
    Data { id: u64, offset: u64, chunk: Chunk },
    Ack { id: u64, through: u64 },
    Finish { id: u64, sha256: [u8; 32] },
    Saved { id: u64 },
    Cancel { id: u64 },
    Failed { id: u64 },
}

impl Transfer {
    pub fn id(&self) -> u64 {
        match self {
            Self::Offer { id, .. }
            | Self::Accept { id }
            | Self::Data { id, .. }
            | Self::Ack { id, .. }
            | Self::Finish { id, .. }
            | Self::Saved { id }
            | Self::Cancel { id }
            | Self::Failed { id } => *id,
        }
    }
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(transparent)]
pub struct Chunk(String);

impl Chunk {
    pub fn encode(bytes: &[u8]) -> Self {
        Self(URL_SAFE_NO_PAD.encode(bytes))
    }

    // Decode after checking the offer, offset and remaining byte budget. A
    // corrupt chunk aborts this file without aborting the desktop session.
    pub fn decode(&self, expected: usize) -> Option<Vec<u8>> {
        if !(1..=CHUNK_BYTES).contains(&expected) || self.0.len() != (expected * 4).div_ceil(3) {
            return None;
        }
        URL_SAFE_NO_PAD.decode(&self.0).ok()
    }
}

impl std::fmt::Debug for Chunk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Chunk(…)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Lane, Message, Wire};

    #[test]
    fn full_file_chunk_fits_authenticated_reliable_packet() {
        let mut sender = Wire::new(true, [5; 32]);
        let mut receiver = Wire::new(false, [5; 32]);
        let mut bytes = Vec::new();
        let data = vec![0xff; CHUNK_BYTES];
        let chunk = Chunk::encode(&data);
        sender
            .enqueue(Message::File(Transfer::Data {
                id: u64::MAX,
                offset: u64::MAX,
                chunk,
            }))
            .unwrap();
        sender
            .flush(|packet, lane| {
                assert_eq!(lane, Lane::Control);
                bytes.extend_from_slice(packet);
                Ok(true)
            })
            .unwrap();
        let Some(Message::File(Transfer::Data { chunk, .. })) =
            receiver.read(&bytes, Lane::Control).unwrap()
        else {
            panic!("missing file chunk");
        };
        assert_eq!(chunk.decode(data.len()).unwrap(), data);
    }

    #[test]
    fn validates_size_and_encoding_before_returning_bytes() {
        for len in [1, 2, 3, CHUNK_BYTES - 1, CHUNK_BYTES] {
            let data = vec![42; len];
            let chunk = Chunk::encode(&data);
            assert_eq!(chunk.decode(len).unwrap(), data);
            assert_eq!(chunk.decode(len - 1), None);
            assert_eq!(chunk.decode(len + 1), None);
        }
        assert_eq!(Chunk::encode(&[]).decode(0), None);
        assert_eq!(Chunk("??".into()).decode(1), None);
        assert_eq!(
            Chunk::encode(&[0; CHUNK_BYTES + 1]).decode(CHUNK_BYTES + 1),
            None
        );
    }
}
