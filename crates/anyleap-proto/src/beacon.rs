//! The desktop's pairing/reconnect beacon: a small JSON datagram on UDP 4182.
//! It is a hint only; trust always comes from the pinned certificate fingerprint.

use serde::{Deserialize, Serialize};

pub const BEACON_PORT: u16 = 4182;
pub const MAX_BEACON: usize = 512;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PcBeacon {
    pub proto: u32,
    pub pc_id: String,
    pub name: String,
    pub port: u16,
    pub fingerprint: String,
}

impl PcBeacon {
    /// JSON of at most `MAX_BEACON` bytes; an over-long name is cut.
    pub fn encode(&self) -> Vec<u8> {
        let mut b = self.clone();
        loop {
            let bytes = serde_json::to_vec(&b).unwrap_or_default();
            if bytes.len() <= MAX_BEACON || b.name.pop().is_none() {
                return bytes;
            }
        }
    }

    pub fn decode(bytes: &[u8]) -> Option<PcBeacon> {
        if bytes.len() > MAX_BEACON {
            return None;
        }
        let b: PcBeacon = serde_json::from_slice(bytes).ok()?;
        let hex = b.fingerprint.len() == 64 && b.fingerprint.bytes().all(|c| c.is_ascii_hexdigit());
        (hex && b.fingerprint.get(..16) == Some(b.pc_id.as_str())).then_some(b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beacon_round_trip_and_size_cap() {
        let mut b = PcBeacon {
            proto: 1,
            pc_id: "ab".repeat(8),
            name: "Desk PC".into(),
            port: 4181,
            fingerprint: "ab".repeat(32),
        };
        assert_eq!(PcBeacon::decode(&b.encode()), Some(b.clone()));
        // Worst case escaping still fits.
        b.name = "\u{1}".repeat(300);
        let bytes = b.encode();
        assert!(bytes.len() <= MAX_BEACON, "{}", bytes.len());
        assert!(PcBeacon::decode(&bytes).is_some());
        assert_eq!(PcBeacon::decode(&vec![b' '; MAX_BEACON + 1]), None);
        assert_eq!(PcBeacon::decode(b"not json"), None);
        // The id must belong to the fingerprint.
        b.name = "x".into();
        b.pc_id = "cd".repeat(8);
        assert_eq!(PcBeacon::decode(&b.encode()), None);
    }
}
