//! Phone link wire messages and the pairing QR payload (SPEC-35 Phase 1a).

use serde::{Deserialize, Serialize};

pub const PHONE_PROTO_VERSION: u32 = 2;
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
    /// Phone -> PC (v2).
    Overview {
        ov: PhoneOverviewWire,
    },
    /// PC -> phone (v2): this PC is (not) showing the phone's Overview.
    Watch {
        overview: bool,
    },
    /// Phone -> PC (v2).
    DebugState(DebugStateWire),
    /// PC -> phone (v2): how this PC reaches the phone over adb, `None` if it does not.
    AdbPresence {
        transport: Option<AdbTransport>,
    },
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum AdbTransport {
    Usb,
    Wifi,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct DebugStateWire {
    pub usb_enabled: bool,
    pub wifi_enabled: bool,
    pub adb_notice: bool,
    pub wifi_port: Option<u16>,
    pub foreign: bool,
}

// The shapes below mirror the desktop's `phone_hub::overview::PhoneOverview`, without the
// timestamp: the receiver stamps it.

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct BatteryWire {
    pub level: Option<u32>,
    pub charging: Option<bool>,
    pub temp_c: Option<f32>,
    pub health: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct UsageWire {
    pub used_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct WifiWire {
    pub ssid: Option<String>,
    pub signal_level: Option<u8>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct CellWire {
    pub operator: Option<String>,
    pub signal_level: Option<u8>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum ScreenWire {
    On,
    Off,
    Locked,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct PhoneOverviewWire {
    pub model: Option<String>,
    pub brand: Option<String>,
    pub android_version: Option<String>,
    pub security_patch: Option<String>,
    pub battery: Option<BatteryWire>,
    pub storage: Option<UsageWire>,
    pub ram: Option<UsageWire>,
    pub wifi: Option<WifiWire>,
    pub cellular: Option<CellWire>,
    pub screen: Option<ScreenWire>,
    pub uptime_secs: Option<u64>,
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
    use crate::framing::{read_frame_skip_unknown, write_frame};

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

    fn new_kinds() -> Vec<(&'static str, PhoneMsg)> {
        vec![
            (
                "overview",
                PhoneMsg::Overview {
                    ov: PhoneOverviewWire {
                        model: Some("M".into()),
                        battery: Some(BatteryWire {
                            level: Some(50),
                            temp_c: Some(31.5),
                            ..Default::default()
                        }),
                        ram: Some(UsageWire {
                            used_bytes: 1,
                            total_bytes: 2,
                        }),
                        screen: Some(ScreenWire::Locked),
                        ..Default::default()
                    },
                },
            ),
            ("watch", PhoneMsg::Watch { overview: true }),
            (
                "debug_state",
                PhoneMsg::DebugState(DebugStateWire {
                    usb_enabled: true,
                    wifi_enabled: true,
                    adb_notice: false,
                    wifi_port: Some(37_000),
                    foreign: false,
                }),
            ),
            (
                "adb_presence",
                PhoneMsg::AdbPresence {
                    transport: Some(AdbTransport::Wifi),
                },
            ),
        ]
    }

    #[test]
    fn new_kinds_round_trip_json() {
        for (kind, msg) in new_kinds() {
            let json = serde_json::to_string(&msg).unwrap();
            assert!(json.contains(&format!(r#""kind":"{kind}""#)), "{json}");
            assert_eq!(serde_json::from_str::<PhoneMsg>(&json).unwrap(), msg);
        }
    }

    #[tokio::test]
    async fn v1_peer_ignores_new_kinds() {
        /// What a version 1 build knows.
        #[derive(Deserialize, Debug, PartialEq)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum V1Msg {
            Unpair {},
        }
        let mut buf = Vec::new();
        for (_, msg) in new_kinds() {
            write_frame(&mut buf, &msg).await.unwrap();
        }
        write_frame(&mut buf, &PhoneMsg::Unpair {}).await.unwrap();
        let mut r = buf.as_slice();
        let got = read_frame_skip_unknown::<_, V1Msg>(&mut r).await.unwrap();
        assert_eq!(got, Some(V1Msg::Unpair {}));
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
