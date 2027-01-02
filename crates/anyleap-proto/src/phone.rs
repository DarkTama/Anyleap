//! Phone link wire messages and the pairing QR payload (SPEC-35 Phase 1a).

use crate::dnd::DndWire;
use crate::money::types::MoneySourceConfig;
use crate::money::wire::{MoneyConfigWire, MoneyItem, MoneyOp, MoneyRecord};
use crate::notif::{ActionResult, NotifWire};
use crate::settings::ForwardingAppWire;
use crate::transfer::MediaMode;
use serde::{Deserialize, Serialize};

pub const PHONE_PROTO_VERSION: u32 = 15;
/// The first version that is told what the phone sends (`DataRules`).
pub const DATA_RULES_PROTO: u32 = 8;
/// The first version that takes a PC's older Money rows (`AddMoney`).
pub const ADD_MONEY_PROTO: u32 = 9;
/// The first version that takes rows added by hand (`MoneyOp::Put` and `Remove`).
pub const MANUAL_MONEY_PROTO: u32 = 10;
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

/// The Companion's own version, as the phone says it: untrusted, for showing only.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct AppVersion {
    pub code: u32,
    pub name: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PhoneMsg {
    Hello {
        proto: u32,
        device_id: String,
        name: String,
        proof: Option<PairingProof>,
        /// Optional within v7: older phones send none, older PCs ignore it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        app: Option<AppVersion>,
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
    /// Phone -> PC (v3): the full active set, replacing the previous one.
    Notifications {
        items: Vec<NotifWire>,
    },
    /// PC -> phone (v3).
    Dismiss {
        id: u32,
        key: String,
    },
    /// PC -> phone (v3).
    Reply {
        id: u32,
        key: String,
        text: String,
    },
    /// Phone -> PC (v3): the answer to the `Dismiss` or `Reply` with this id.
    ActionResult {
        id: u32,
        result: ActionResult,
    },
    /// Phone -> PC (v4): every app the phone knows and whether it is forwarded, replacing the
    /// previous list.
    ForwardingApps {
        apps: Vec<ForwardingAppWire>,
    },
    /// Phone -> PC (v4): whether this PC may change the phone's settings.
    Access {
        can_manage: bool,
    },
    /// PC -> phone (v4): answered by `ActionResult` with this id.
    SetForwarding {
        id: u32,
        package: String,
        forwarded: bool,
    },
    /// Phone -> PC (v5): whether Do Not Disturb is on.
    Dnd(DndWire),
    /// PC -> phone (v5): answered by `ActionResult` with this id. `ask_user`: if the phone
    /// cannot end it, tell the user how.
    SetDnd {
        id: u32,
        on: bool,
        ask_user: bool,
    },
    /// PC -> phone (v6): "I have stored everything of this `epoch` up to `seq`" and, at the
    /// same time, "send me what comes after". There is no separate acknowledgement.
    MoneySince {
        epoch: Option<String>,
        seq: u64,
    },
    /// Phone -> PC (v6): the answer to `MoneySince`. `up_to` is the cursor once the PC has
    /// stored `items`; `more` says to ask again at once.
    MoneyBatch {
        epoch: String,
        /// The seq the batch was built from; 0 when the book starts over.
        #[serde(default)]
        from: u64,
        items: Vec<MoneyItem>,
        up_to: u64,
        more: bool,
        /// v10: ids of deleted rows added by hand (`MoneyBatch::removed`).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        removed: Vec<String>,
    },
    /// Phone -> PC (v6): the phone's Money settings, after `Welcome` and after each change.
    MoneyConfig(MoneyConfigWire),
    /// PC -> phone (v6): replace the sources of one app. Needs "may manage settings";
    /// answered by `ActionResult` with this id.
    SetMoneySources {
        id: u32,
        package: String,
        sources: Vec<MoneySourceConfig>,
    },
    /// PC -> phone (v6): a correction, with the phone's own ids. Answered by `ActionResult`.
    CorrectMoney {
        id: u32,
        op: MoneyOp,
    },
    /// PC -> phone (v9): rows this PC read before the phone's book did, at most
    /// `MAX_BATCH_ITEMS` and `MAX_BATCH_BYTES`. Answered by `ActionResult`; `Ok` means every
    /// acceptable record of the message is in the book.
    AddMoney {
        id: u32,
        records: Vec<MoneyRecord>,
    },
    /// Phone -> PC (v7): what the PC may browse of the phone's photos and videos. Sent after
    /// `Welcome` and after each change; `Off` until the user chooses.
    MediaAccess {
        mode: MediaMode,
    },
    /// Phone -> PC (v8): what this PC is sent. After `Welcome` and after each change, before
    /// the data it allows.
    DataRules(DataRulesWire),
    /// Phone -> PC (v14): whether this PC may control the phone, and whether the phone helper
    /// runs (SPEC-45 §4.5). Only from a Companion that has the helper. It is for what the PC
    /// shows; the phone decides again for every session and every input.
    Control {
        allowed: bool,
        helper: bool,
        /// This phone can do Flex through its helper (SPEC-45 §4.6). Absent: it cannot, and it
        /// is sent nothing of that.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        flex: bool,
        /// This phone can send its sound through the helper (SPEC-50). Absent: it cannot, and
        /// it is sent nothing of that.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        sound: bool,
        /// This phone can send its microphone over the Companion (SPEC-51). Absent: it cannot,
        /// and it is sent nothing of that. Never sent to a PC below protocol 15.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        mic: bool,
    },
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DataRulesWire {
    pub notifications: bool,
    pub money: bool,
    pub photos: bool,
    /// Days of notification history the phone asks for: `None`, this PC decides; `Some(0)`,
    /// off. The PC takes only 0, 7, 30 and 90.
    pub history_days: Option<u16>,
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

/// Whether the phone can show apps on a second display, which Flex needs (SPEC-47 §4).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum FlexWire {
    /// Seen working on this phone since its last system update.
    Works,
    /// The system says it can; not tried yet.
    Supported,
    Unsupported,
}

/// A value this version does not know reads as nothing instead of failing the whole Overview.
fn known_flex<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<FlexWire>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Lenient {
        Known(FlexWire),
        Other(serde::de::IgnoredAny),
    }
    Ok(match Lenient::deserialize(d)? {
        Lenient::Known(flex) => Some(flex),
        Lenient::Other(_) => None,
    })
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
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "known_flex"
    )]
    pub flex: Option<FlexWire>,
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
    use crate::dnd::DndWire;
    use crate::framing::{read_frame_skip_unknown, write_frame};
    use crate::notif::ChatLineWire;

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
    fn flex_support_in_the_overview_is_optional_both_ways() {
        let without: PhoneOverviewWire =
            serde_json::from_str(r#"{"model":"X1","uptime_secs":5}"#).unwrap();
        assert_eq!(without.flex, None);
        assert!(!serde_json::to_string(&without).unwrap().contains("flex"));

        let ov = PhoneOverviewWire {
            flex: Some(FlexWire::Unsupported),
            model: Some("X1".into()),
            ..Default::default()
        };
        let json = serde_json::to_string(&ov).unwrap();
        assert!(json.contains(r#""flex":"unsupported""#));
        assert_eq!(
            serde_json::from_str::<PhoneOverviewWire>(&json).unwrap(),
            ov
        );

        // An older peer's struct has no such field.
        #[derive(Deserialize)]
        struct OldOverview {
            model: Option<String>,
        }
        let old: OldOverview = serde_json::from_str(&json).unwrap();
        assert_eq!(old.model.as_deref(), Some("X1"));
    }

    #[test]
    fn a_flex_value_of_a_newer_companion_reads_as_nothing() {
        for value in [r#""wireless""#, "7", r#"{"state":"works"}"#, "null"] {
            let json = format!(r#"{{"model":"X1","flex":{value},"uptime_secs":5}}"#);
            let ov: PhoneOverviewWire = serde_json::from_str(&json).unwrap();
            assert_eq!(ov.flex, None, "{value}");
            assert_eq!(ov.model.as_deref(), Some("X1"));
            assert_eq!(ov.uptime_secs, Some(5));
        }
        // The phone sends it inside the tagged message, which is read by another path.
        let json = r#"{"kind":"overview","ov":{"model":"X1","flex":"wireless","uptime_secs":5}}"#;
        let PhoneMsg::Overview { ov } = serde_json::from_str(json).unwrap() else {
            panic!("not an Overview");
        };
        assert_eq!((ov.flex, ov.uptime_secs), (None, Some(5)));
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
            app: Some(AppVersion {
                code: 10302,
                name: "1.3.2".into(),
            }),
        };
        let json = serde_json::to_string(&msg).unwrap();
        assert!(json.contains(r#""kind":"hello""#));
        assert_eq!(serde_json::from_str::<PhoneMsg>(&json).unwrap(), msg);
    }

    #[test]
    fn hello_without_an_app_version_still_parses() {
        let json = r#"{"kind":"hello","proto":7,"device_id":"d","name":"P","proof":null}"#;
        let msg: PhoneMsg = serde_json::from_str(json).unwrap();
        assert!(matches!(msg, PhoneMsg::Hello { app: None, .. }));
        // And none is written when there is none.
        assert_eq!(serde_json::to_string(&msg).unwrap(), json);
    }

    #[test]
    fn a_pc_without_the_field_reads_a_hello_that_has_it() {
        #[derive(Deserialize, Debug)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum OldMsg {
            Hello { proto: u32, device_id: String },
        }
        let json = r#"{"kind":"hello","proto":7,"device_id":"d","name":"P","proof":null,"app":{"code":10302,"name":"1.3.2"}}"#;
        let OldMsg::Hello { proto, device_id } = serde_json::from_str(json).unwrap();
        assert_eq!((proto, device_id.as_str()), (7, "d"));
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

    fn notification_kinds() -> Vec<(&'static str, PhoneMsg)> {
        let item = NotifWire {
            key: "0|com.example.chat|1|null|10001".into(),
            package: "com.example.chat".into(),
            app_label: None,
            title: "T".into(),
            text: "B".into(),
            posted_ms: 1,
            when_ms: 0,
            shortcut: Some("s".into()),
            conversation_title: None,
            is_group: false,
            is_messaging: true,
            messages: vec![ChatLineWire {
                sender: "A".into(),
                text: "hi".into(),
                ts_ms: 1,
                from_me: false,
            }],
            can_reply: true,
            clearable: true,
        };
        vec![
            (
                "notifications",
                PhoneMsg::Notifications { items: vec![item] },
            ),
            (
                "dismiss",
                PhoneMsg::Dismiss {
                    id: 1,
                    key: "k".into(),
                },
            ),
            (
                "reply",
                PhoneMsg::Reply {
                    id: 2,
                    key: "k".into(),
                    text: "ok".into(),
                },
            ),
            (
                "action_result",
                PhoneMsg::ActionResult {
                    id: 2,
                    result: ActionResult::NotAllowed,
                },
            ),
        ]
    }

    #[tokio::test]
    async fn notification_kinds_round_trip_frames() {
        for (kind, msg) in notification_kinds() {
            let json = serde_json::to_string(&msg).unwrap();
            assert!(json.contains(&format!(r#""kind":"{kind}""#)), "{json}");
            let mut buf = Vec::new();
            write_frame(&mut buf, &msg).await.unwrap();
            let got = read_frame_skip_unknown::<_, PhoneMsg>(&mut buf.as_slice())
                .await
                .unwrap();
            assert_eq!(got, Some(msg));
        }
    }

    #[tokio::test]
    async fn v2_reader_skips_notifications() {
        /// A version 2 build has no `notifications` kind.
        #[derive(Deserialize, Debug, PartialEq)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum V2Msg {
            Unpair {},
        }
        let mut buf = Vec::new();
        for (_, msg) in notification_kinds() {
            write_frame(&mut buf, &msg).await.unwrap();
        }
        write_frame(&mut buf, &PhoneMsg::Unpair {}).await.unwrap();
        let got = read_frame_skip_unknown::<_, V2Msg>(&mut buf.as_slice())
            .await
            .unwrap();
        assert_eq!(got, Some(V2Msg::Unpair {}));
    }

    fn settings_kinds() -> Vec<(&'static str, PhoneMsg)> {
        vec![
            (
                "forwarding_apps",
                PhoneMsg::ForwardingApps {
                    apps: vec![ForwardingAppWire {
                        package: "com.example.chat".into(),
                        label: "Chat".into(),
                        forwarded: false,
                        launcher: false,
                    }],
                },
            ),
            ("access", PhoneMsg::Access { can_manage: true }),
            (
                "set_forwarding",
                PhoneMsg::SetForwarding {
                    id: 4,
                    package: "com.example.chat".into(),
                    forwarded: true,
                },
            ),
        ]
    }

    #[tokio::test]
    async fn settings_kinds_round_trip_frames() {
        for (kind, msg) in settings_kinds() {
            let json = serde_json::to_string(&msg).unwrap();
            assert!(json.contains(&format!(r#""kind":"{kind}""#)), "{json}");
            let mut buf = Vec::new();
            write_frame(&mut buf, &msg).await.unwrap();
            let got = read_frame_skip_unknown::<_, PhoneMsg>(&mut buf.as_slice())
                .await
                .unwrap();
            assert_eq!(got, Some(msg));
        }
    }

    #[tokio::test]
    async fn v3_reader_skips_settings_kinds() {
        /// A version 3 build has none of the settings kinds.
        #[derive(Deserialize, Debug, PartialEq)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum V3Msg {
            Unpair {},
        }
        let mut buf = Vec::new();
        for (_, msg) in settings_kinds() {
            write_frame(&mut buf, &msg).await.unwrap();
        }
        write_frame(&mut buf, &PhoneMsg::Unpair {}).await.unwrap();
        let got = read_frame_skip_unknown::<_, V3Msg>(&mut buf.as_slice())
            .await
            .unwrap();
        assert_eq!(got, Some(V3Msg::Unpair {}));
    }

    fn money_kinds() -> Vec<(&'static str, PhoneMsg)> {
        use crate::money::types::{MoneySourceType, TxClassification};
        vec![
            (
                "money_since",
                PhoneMsg::MoneySince {
                    epoch: Some("e1".into()),
                    seq: 7,
                },
            ),
            (
                "money_batch",
                PhoneMsg::MoneyBatch {
                    epoch: "e1".into(),
                    from: 4,
                    items: vec![],
                    up_to: 9,
                    more: true,
                    removed: vec![],
                },
            ),
            (
                "money_batch",
                PhoneMsg::MoneyBatch {
                    epoch: "e1".into(),
                    from: 4,
                    items: vec![],
                    up_to: 9,
                    more: false,
                    removed: vec!["manual-1".into()],
                },
            ),
            (
                "money_config",
                PhoneMsg::MoneyConfig(MoneyConfigWire {
                    revision: 3,
                    ..Default::default()
                }),
            ),
            (
                "set_money_sources",
                PhoneMsg::SetMoneySources {
                    id: 8,
                    package: "com.example.bank".into(),
                    sources: vec![MoneySourceConfig {
                        id: "bank_1".into(),
                        source_type: MoneySourceType::Bank,
                        rule_template: "generic_bank".into(),
                        enabled: true,
                        label: None,
                    }],
                },
            ),
            (
                "correct_money",
                PhoneMsg::CorrectMoney {
                    id: 9,
                    op: MoneyOp::Classify {
                        tx: "tx_1".into(),
                        class: Some(TxClassification::Transfer),
                    },
                },
            ),
            (
                "correct_money",
                PhoneMsg::CorrectMoney {
                    id: 11,
                    op: MoneyOp::Put {
                        tx: crate::money::manual::ManualTx {
                            id: "manual-1".into(),
                            direction: crate::money::types::TxDirection::Out,
                            amount_minor: 5,
                            currency: "IDR".into(),
                            category: "Snacks".into(),
                            note: Some(String::new()),
                            timestamp_ms: 1,
                        },
                    },
                },
            ),
            (
                "correct_money",
                PhoneMsg::CorrectMoney {
                    id: 12,
                    op: MoneyOp::Remove {
                        tx: "manual-1".into(),
                    },
                },
            ),
            (
                "add_money",
                PhoneMsg::AddMoney {
                    id: 10,
                    records: vec![],
                },
            ),
        ]
    }

    #[test]
    fn manual_money_is_protocol_10() {
        assert_eq!(
            (
                PHONE_PROTO_VERSION,
                crate::video::MIRROR_PROTO,
                crate::audio::PC_SOUND_PROTO,
                crate::audio::PHONE_MIC_PROTO,
                MANUAL_MONEY_PROTO
            ),
            (15, 14, 13, 15, 10)
        );
    }

    /// `flex`, `sound` and `mic` are optional both ways (SPEC-45 §4.6, SPEC-50, SPEC-51).
    #[test]
    fn control_reads_with_and_without_the_word_of_flex() {
        let old = r#"{"kind":"control","allowed":true,"helper":true}"#;
        let read: PhoneMsg = serde_json::from_str(old).unwrap();
        assert_eq!(
            read,
            PhoneMsg::Control {
                allowed: true,
                helper: true,
                flex: false,
                sound: false,
                mic: false
            }
        );
        // And so it is written when there is none: an older PC sees what it knows.
        assert_eq!(serde_json::to_string(&read).unwrap(), old);
        #[derive(Deserialize)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum Before {
            Control { allowed: bool, helper: bool },
        }
        let new = serde_json::to_string(&PhoneMsg::Control {
            allowed: true,
            helper: false,
            flex: true,
            sound: true,
            mic: true,
        })
        .unwrap();
        let Before::Control { allowed, helper } = serde_json::from_str(&new).unwrap();
        assert!(allowed && !helper);
        // Sound and mic are optional both ways too (SPEC-50, SPEC-51).
        let with_mic =
            r#"{"kind":"control","allowed":false,"helper":true,"sound":true,"mic":true}"#;
        assert_eq!(
            serde_json::from_str::<PhoneMsg>(with_mic).unwrap(),
            PhoneMsg::Control {
                allowed: false,
                helper: true,
                flex: false,
                sound: true,
                mic: true
            }
        );
        // A protocol 14 PC reads a control with mic and knows none of it.
        #[derive(Deserialize)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum At14 {
            Control {
                allowed: bool,
                helper: bool,
                #[serde(default)]
                flex: bool,
                #[serde(default)]
                sound: bool,
            },
        }
        let At14::Control {
            allowed,
            helper,
            flex,
            sound,
        } = serde_json::from_str(with_mic).unwrap();
        assert!(!allowed && helper && !flex && sound);
        let plain = serde_json::to_string(&PhoneMsg::Control {
            allowed: false,
            helper: true,
            flex: false,
            sound: false,
            mic: false,
        })
        .unwrap();
        assert_eq!(plain, r#"{"kind":"control","allowed":false,"helper":true}"#);
    }

    #[tokio::test]
    async fn money_kinds_round_trip_frames() {
        for (kind, msg) in money_kinds() {
            let json = serde_json::to_string(&msg).unwrap();
            assert!(json.contains(&format!(r#""kind":"{kind}""#)), "{json}");
            let mut buf = Vec::new();
            write_frame(&mut buf, &msg).await.unwrap();
            let got = read_frame_skip_unknown::<_, PhoneMsg>(&mut buf.as_slice())
                .await
                .unwrap();
            assert_eq!(got, Some(msg));
        }
    }

    /// What 1.4.0 (protocol 9) makes of what is new in 10.
    #[tokio::test]
    async fn a_v9_peer_reads_a_batch_with_deleted_ids_and_skips_the_new_ops() {
        #[derive(Deserialize, Debug, PartialEq)]
        #[serde(tag = "op", rename_all = "snake_case")]
        enum V9Op {
            Classify {},
            Resolve {},
            Nickname {},
        }
        #[derive(Deserialize, Debug, PartialEq)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum V9Msg {
            MoneyBatch {
                epoch: String,
                #[serde(default)]
                from: u64,
                items: Vec<MoneyItem>,
                up_to: u64,
                more: bool,
            },
            CorrectMoney {
                id: u32,
                op: V9Op,
            },
            Unpair {},
        }
        let mut buf = Vec::new();
        for (_, msg) in money_kinds() {
            let new = matches!(
                &msg,
                PhoneMsg::MoneyBatch { removed, .. } if !removed.is_empty()
            ) || matches!(
                &msg,
                PhoneMsg::CorrectMoney {
                    op: MoneyOp::Put { .. } | MoneyOp::Remove { .. },
                    ..
                }
            );
            if new {
                write_frame(&mut buf, &msg).await.unwrap();
            }
        }
        write_frame(&mut buf, &PhoneMsg::Unpair {}).await.unwrap();
        let mut r = buf.as_slice();
        let mut got = Vec::new();
        while let Some(msg) = read_frame_skip_unknown::<_, V9Msg>(&mut r).await.unwrap() {
            got.push(msg);
        }
        let batch = V9Msg::MoneyBatch {
            epoch: "e1".into(),
            from: 4,
            items: vec![],
            up_to: 9,
            more: false,
        };
        assert_eq!(got, [batch, V9Msg::Unpair {}]);
    }

    #[test]
    fn nothing_deleted_and_no_note_leave_no_trace_on_the_wire() {
        let empty = PhoneMsg::MoneyBatch {
            epoch: "e1".into(),
            from: 0,
            items: vec![],
            up_to: 0,
            more: false,
            removed: vec![],
        };
        assert!(!serde_json::to_string(&empty).unwrap().contains("removed"));
        let put = money_kinds()
            .into_iter()
            .find_map(|(_, msg)| match msg {
                PhoneMsg::CorrectMoney {
                    op: MoneyOp::Put { tx },
                    ..
                } => Some(tx),
                _ => None,
            })
            .unwrap();
        let unsent = crate::money::manual::ManualTx { note: None, ..put };
        let json = serde_json::to_string(&unsent).unwrap();
        assert!(!json.contains("note"), "{json}");
        let back: crate::money::manual::ManualTx = serde_json::from_str(&json).unwrap();
        assert_eq!(back, unsent);
    }

    #[tokio::test]
    async fn v5_peer_ignores_money_messages() {
        /// A version 5 build has no Money kinds.
        #[derive(Deserialize, Debug, PartialEq)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum V5Msg {
            Unpair {},
        }
        let mut buf = Vec::new();
        for (_, msg) in money_kinds() {
            write_frame(&mut buf, &msg).await.unwrap();
        }
        write_frame(&mut buf, &PhoneMsg::Unpair {}).await.unwrap();
        let got = read_frame_skip_unknown::<_, V5Msg>(&mut buf.as_slice())
            .await
            .unwrap();
        assert_eq!(got, Some(V5Msg::Unpair {}));
    }

    #[test]
    fn the_wire_form_of_a_notification_without_when_still_parses() {
        // What a v3-v5 peer sends: no `when_ms`.
        let old = r#"{"key":"k","package":"p","app_label":null,"title":"","text":"","posted_ms":5,
            "shortcut":null,"conversation_title":null,"is_group":false,"is_messaging":false,
            "messages":[],"can_reply":false,"clearable":true}"#;
        let n: NotifWire = serde_json::from_str(old).unwrap();
        assert_eq!(n.when_ms, 0);
    }

    fn dnd_kinds() -> Vec<(&'static str, PhoneMsg)> {
        vec![
            (
                "dnd",
                PhoneMsg::Dnd(DndWire {
                    on: true,
                    can_set: false,
                }),
            ),
            (
                "set_dnd",
                PhoneMsg::SetDnd {
                    id: 5,
                    on: false,
                    ask_user: true,
                },
            ),
            (
                "action_result",
                PhoneMsg::ActionResult {
                    id: 5,
                    result: ActionResult::NeedsUser,
                },
            ),
        ]
    }

    #[tokio::test]
    async fn dnd_kinds_round_trip_frames() {
        for (kind, msg) in dnd_kinds() {
            let json = serde_json::to_string(&msg).unwrap();
            assert!(json.contains(&format!(r#""kind":"{kind}""#)), "{json}");
            let mut buf = Vec::new();
            write_frame(&mut buf, &msg).await.unwrap();
            let got = read_frame_skip_unknown::<_, PhoneMsg>(&mut buf.as_slice())
                .await
                .unwrap();
            assert_eq!(got, Some(msg));
        }
        let json = serde_json::to_string(&dnd_kinds()[2].1).unwrap();
        assert!(json.contains(r#""result":"needs_user""#), "{json}");
        // Flat like `debug_state`.
        let json = serde_json::to_string(&dnd_kinds()[0].1).unwrap();
        assert!(
            json.contains(r#""on":true"#) && json.contains(r#""can_set":false"#),
            "{json}"
        );
    }

    #[tokio::test]
    async fn v4_reader_skips_dnd_kinds() {
        /// A version 4 build has neither `dnd` nor `set_dnd`.
        #[derive(Deserialize, Debug, PartialEq)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum V4Msg {
            Unpair {},
        }
        let mut buf = Vec::new();
        for (_, msg) in dnd_kinds().into_iter().take(2) {
            write_frame(&mut buf, &msg).await.unwrap();
        }
        write_frame(&mut buf, &PhoneMsg::Unpair {}).await.unwrap();
        let got = read_frame_skip_unknown::<_, V4Msg>(&mut buf.as_slice())
            .await
            .unwrap();
        assert_eq!(got, Some(V4Msg::Unpair {}));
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
