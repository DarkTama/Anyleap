use anyleap_proto::phone::FlexWire;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OverviewBattery {
    pub level: Option<u32>,
    pub charging: Option<bool>,
    pub temp_c: Option<f32>,
    pub health: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BytesUsage {
    pub used_bytes: u64,
    pub total_bytes: u64,
}

pub type Bytes2 = BytesUsage;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WifiInfo {
    pub ssid: Option<String>,
    pub signal_level: Option<u8>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CellInfo {
    pub operator: Option<String>,
    pub signal_level: Option<u8>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ScreenState {
    On,
    Off,
    Locked,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PhoneOverview {
    pub model: Option<String>,
    pub brand: Option<String>,
    pub android_version: Option<String>,
    pub security_patch: Option<String>,
    pub battery: Option<OverviewBattery>,
    pub storage: Option<BytesUsage>,
    pub ram: Option<BytesUsage>,
    pub wifi: Option<WifiInfo>,
    pub cellular: Option<CellInfo>,
    pub screen: Option<ScreenState>,
    pub uptime_secs: Option<u64>,
    pub flex: Option<FlexWire>,
    pub updated_at_ms: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_overview_serializes_camel_case() {
        let ov = PhoneOverview {
            model: Some("Phone X1".into()),
            android_version: Some("15".into()),
            security_patch: Some("2026-10-05".into()),
            battery: Some(OverviewBattery {
                level: Some(82),
                charging: Some(true),
                temp_c: Some(32.5),
                health: Some("Good".into()),
            }),
            storage: Some(BytesUsage {
                used_bytes: 100,
                total_bytes: 200,
            }),
            wifi: Some(WifiInfo {
                ssid: Some("Home".into()),
                signal_level: Some(4),
            }),
            screen: Some(ScreenState::Locked),
            uptime_secs: Some(42),
            updated_at_ms: 1700000000000,
            ..Default::default()
        };
        let v = serde_json::to_value(&ov).unwrap();
        assert_eq!(v["androidVersion"], "15");
        assert_eq!(v["securityPatch"], "2026-10-05");
        assert_eq!(v["battery"]["tempC"], 32.5);
        assert_eq!(v["storage"]["usedBytes"], 100);
        assert_eq!(v["wifi"]["signalLevel"], 4);
        assert_eq!(v["screen"], "locked");
        assert_eq!(v["uptimeSecs"], 42);
        assert_eq!(v["updatedAtMs"], 1700000000000i64);
    }
}
