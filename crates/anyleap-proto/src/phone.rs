//! Phone link wire messages and the pairing QR payload (SPEC-35 Phase 1a).

use serde::{Deserialize, Serialize};

pub const PHONE_PROTO_VERSION: u32 = 1;
pub const PHONE_PROTO_MIN: u32 = 1;
pub const PHONE_LINK_PORT: u16 = 4181;
pub const QR_TOKEN_TTL_SECS: u64 = 120;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PairingProof {
    Pin { pin: String },
    QrToken { token: String },
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RefuseReason {
    NotPaired,
    BadProof,
    LockedOut,
    ProtocolTooOld,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PhoneMsg {
    Hello {
        proto: u32,
        device_id: String,
        name: String,
        proof: Option<PairingProof>,
    },
    Welcome {
        proto: u32,
        pc_id: String,
        pc_name: String,
    },
    Refused {
        reason: RefuseReason,
    },
    /// Either side forgets the other.
    Unpair {},
}

const URI_PREFIX: &str = "anyleap-phone://pair?";

/// What the pairing QR code carries.
#[derive(Clone, Debug, PartialEq)]
pub struct QrPayload {
    pub hosts: Vec<String>,
    pub port: u16,
    pub pc_fingerprint: String,
    pub token: String,
    pub pc_name: String,
}

impl QrPayload {
    pub fn to_uri(&self) -> String {
        format!(
            "{URI_PREFIX}v=1&h={}&p={}&fp={}&t={}&n={}",
            self.hosts.join(","),
            self.port,
            self.pc_fingerprint,
            self.token,
            percent_encode(&self.pc_name)
        )
    }

    pub fn parse(uri: &str) -> Option<QrPayload> {
        let (mut v, mut h, mut p, mut fp, mut t, mut n) = (None, None, None, None, None, None);
        for pair in uri.strip_prefix(URI_PREFIX)?.split('&') {
            let (key, value) = pair.split_once('=')?;
            match key {
                "v" => v = Some(value),
                "h" => h = Some(value),
                "p" => p = Some(value),
                "fp" => fp = Some(value),
                "t" => t = Some(value),
                "n" => n = Some(value),
                _ => {}
            }
        }
        let hex64 = |s: &str| {
            (s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
                .then(|| s.to_string())
        };
        let hosts: Vec<String> = h?.split(',').map(str::to_string).collect();
        if v? != "1" || hosts.iter().any(String::is_empty) {
            return None;
        }
        Some(QrPayload {
            hosts,
            port: p?.parse().ok()?,
            pc_fingerprint: hex64(fp?)?,
            token: hex64(t?)?,
            pc_name: percent_decode(n?)?,
        })
    }
}

fn percent_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn percent_decode(s: &str) -> Option<String> {
    let mut out = Vec::with_capacity(s.len());
    let mut bytes = s.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let hi = (bytes.next()? as char).to_digit(16)?;
            let lo = (bytes.next()? as char).to_digit(16)?;
            out.push((hi * 16 + lo) as u8);
        } else {
            out.push(b);
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload() -> QrPayload {
        QrPayload {
            hosts: vec!["192.168.1.10".into(), "10.0.0.2".into()],
            port: PHONE_LINK_PORT,
            pc_fingerprint: "a1".repeat(32),
            token: "0f".repeat(32),
            pc_name: "Desk PC & Co".into(),
        }
    }

    #[test]
    fn hello_round_trips_json() {
        let msg = PhoneMsg::Hello {
            proto: PHONE_PROTO_VERSION,
            device_id: "0123456789abcdef".into(),
            name: "Pixel".into(),
            proof: Some(PairingProof::Pin {
                pin: "123456".into(),
            }),
        };
        let json = serde_json::to_string(&msg).unwrap();
        assert!(json.contains(r#""kind":"hello""#));
        assert_eq!(serde_json::from_str::<PhoneMsg>(&json).unwrap(), msg);
    }

    #[test]
    fn qr_uri_round_trips() {
        let p = payload();
        let uri = p.to_uri();
        assert!(uri.starts_with("anyleap-phone://pair?v=1&h=192.168.1.10,10.0.0.2&p=4181&fp="));
        assert!(uri.ends_with("&n=Desk%20PC%20%26%20Co"));
        assert_eq!(QrPayload::parse(&uri), Some(p));
    }

    #[test]
    fn qr_parse_rejects_bad_input() {
        let p = payload();
        let good = p.to_uri();
        let bad = [
            good.replace("anyleap-phone://", "https://"),
            good.replace("v=1", "v=2"),
            good.replace(&p.pc_fingerprint, &p.pc_fingerprint.to_uppercase()),
            good.replace(&p.pc_fingerprint, &p.pc_fingerprint[1..]),
            good.replace(&p.token, &"g".repeat(64)),
            good.replace("&h=192.168.1.10,10.0.0.2", ""),
            good.replace("&n=Desk", "&n=%zz"),
            good.replace("&n=Desk", "&n=%ff"),
        ];
        for uri in bad {
            assert_eq!(QrPayload::parse(&uri), None, "{uri}");
        }
    }
}
