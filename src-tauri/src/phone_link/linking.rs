//! One device entry per phone (SPEC-35 Phase 1c): which adb phone a Companion is, how the
//! two are shown together, and what a phone without adb may be asked to do. Pure except
//! for `run_linking`, whose adb call is passed in.
use super::server::PhoneControl;
use super::store::PairedPhone;
use crate::device_identity::{
    wireless_endpoint, DeviceInfo, DeviceTransports, MdnsService, ReconnectTarget,
};
use crate::phone_hub::overview::{
    BytesUsage, CellInfo, OverviewBattery, PhoneOverview, ScreenState, WifiInfo,
};
use anyleap_proto::phone::{
    AdbTransport, DataRulesWire, DebugStateWire, PhoneOverviewWire, ScreenWire,
};
use serde::Serialize;
use std::collections::HashSet;

/// Prefix of the serial a phone has while only the Companion reaches it. No colon: a
/// `host:port` shape would be read as a wireless adb serial.
pub const SERIAL_PREFIX: &str = "companion-";
pub const MSG_NOT_OVER_COMPANION: &str = "Not available over the Companion yet";

pub fn companion_serial(device_id: &str) -> String {
    format!("{SERIAL_PREFIX}{device_id}")
}

/// Commands that answer for a `companion-` serial without running adb.
const SERVES_COMPANION: &[&str] = &[
    "phone_get_overview",
    "phone_flex_support",
    // The camera takes the link when adb does not reach the phone (SPEC-42).
    "list_device_cameras",
    "start_camera_mirror",
    "send_camera_shortcut",
    "phone_get_conversations",
    "phone_mark_conversation_read",
    "phone_get_notification_history",
    "phone_link_dismiss",
    "phone_link_republish",
    "phone_link_reply",
    "phone_link_settings",
    "phone_link_set_forwarding",
    "phone_link_dnd",
    "phone_link_set_dnd",
    "phone_get_transactions",
    "phone_link_money_status",
    "phone_link_money_add",
    "phone_link_money_put",
    "phone_link_money_remove",
    "phone_link_money_sources",
    "phone_link_set_money_sources",
    "phone_link_copy_money_sources",
    "phone_link_send_files",
    "phone_link_can_send_files",
    "phone_gallery_state",
    "phone_list_albums",
    "phone_list_media",
    "phone_media_thumbnail",
    "phone_open_media",
    "phone_copy_media",
    "phone_save_media",
    "phone_cancel_media",
    "phone_list_apps",
    "phone_app_icon",
    "phone_link_install_state",
    "phone_get_pinned_apps",
    "phone_set_app_pinned",
    "phone_delete_app_notification_data",
];

/// The one check in front of every command: a `companion-` serial never reaches adb.
pub fn companion_guard(command: &str, args: &serde_json::Value) -> Result<(), &'static str> {
    if SERVES_COMPANION.contains(&command) {
        return Ok(());
    }
    let is_companion =
        |v: &serde_json::Value| v.as_str().is_some_and(|s| s.starts_with(SERIAL_PREFIX));
    let hit = args.as_object().is_some_and(|map| {
        map.iter()
            .filter(|(key, _)| key.to_ascii_lowercase().contains("serial"))
            .any(|(_, v)| {
                is_companion(v) || v.as_array().is_some_and(|a| a.iter().any(is_companion))
            })
    });
    if hit {
        Err(MSG_NOT_OVER_COMPANION)
    } else {
        Ok(())
    }
}

/// "Is this the same phone?", asked once when adb could not tell.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LinkQuestion {
    pub hw_serial: String,
    pub model: String,
}

#[derive(Serialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CompanionInfo {
    pub device_id: String,
    pub name: String,
    pub connected: bool,
    pub rtt_ms: Option<u32>,
    pub debug: Option<DebugStateWire>,
    pub foreign_adb: bool,
    pub link_question: Option<LinkQuestion>,
    /// Connected, and its Companion can stream the camera (SPEC-42).
    pub camera: bool,
    /// Connected, and its Companion can show the screen (SPEC-43).
    pub screen: bool,
    /// Connected, and its Companion can play PC sound (SPEC-48).
    pub pc_sound: bool,
    /// What the phone lets this PC have. `None`: offline, or it has not said.
    pub rules: Option<DataRulesWire>,
    /// Whether this PC may control the phone through its helper (SPEC-45). `None`: offline,
    /// or a Companion that cannot be controlled that way.
    pub control: Option<PhoneControl>,
}

/// A paired phone as the device list sees it.
pub struct CompanionPhone {
    pub record: PairedPhone,
    pub info: CompanionInfo,
    pub model: Option<String>,
}

/// The pairing that owns its `hw_serial`: the newest one that claims it.
fn owns_hw(phone: &CompanionPhone, all: &[CompanionPhone]) -> bool {
    let Some(hw) = phone.record.hw_serial.as_deref() else {
        return false;
    };
    !all.iter().any(|other| {
        other.record.hw_serial.as_deref() == Some(hw)
            && other.record.paired_at_ms > phone.record.paired_at_ms
    })
}

/// Add the paired phones to adb's list: a linked phone joins its adb entry, any other
/// phone is an entry of its own. A replaced pairing (the app was installed again) is left
/// out; the pairing panel still lists it. Should it be connected, it is a row without
/// `hw_serial`.
pub fn merge_companions(
    mut devices: Vec<DeviceInfo>,
    phones: &[CompanionPhone],
) -> Vec<DeviceInfo> {
    for phone in phones {
        let owns = owns_hw(phone, phones);
        if phone.record.hw_serial.is_some() && !owns && !phone.info.connected {
            continue;
        }
        let hw = phone.record.hw_serial.clone().filter(|_| owns);
        let adb = hw.as_deref().and_then(|hw| {
            devices
                .iter_mut()
                .find(|d| d.hw_serial.as_deref() == Some(hw))
        });
        let alone = DeviceInfo {
            serial: companion_serial(&phone.info.device_id),
            hw_serial: hw.clone(),
            state: if phone.info.connected {
                "companion"
            } else {
                "offline"
            }
            .to_string(),
            model: phone.model.clone(),
            product: None,
            transports: DeviceTransports::default(),
            companion: Some(phone.info.clone()),
        };
        match adb {
            // A dead adb entry must not hide a phone the Companion still reaches.
            Some(d) if d.state == "offline" && phone.info.connected => {
                let model = d.model.take().or(alone.model.clone());
                *d = DeviceInfo { model, ..alone };
            }
            Some(d) => d.companion = Some(phone.info.clone()),
            None => devices.push(alone),
        }
    }
    devices
}

/// Phones still waiting to be matched: connected over the link and not linked yet.
fn unlinked(phones: &[CompanionPhone]) -> impl Iterator<Item = &CompanionPhone> {
    phones
        .iter()
        .filter(|p| p.info.connected && p.record.hw_serial.is_none())
}

/// The adb devices worth asking for their Companion's id: `(serial, hw_serial, model)`.
/// `tried` holds `(device_id, hw_serial)` pairs already asked in this run.
pub fn dump_targets(
    phones: &[CompanionPhone],
    adb: &[DeviceInfo],
    tried: &HashSet<(String, String)>,
) -> Vec<(String, String, String)> {
    adb.iter()
        .filter(|d| d.state == "device" && !d.serial.starts_with(SERIAL_PREFIX))
        .filter_map(|d| {
            let hw = d.hw_serial.clone()?;
            unlinked(phones)
                .any(|p| !tried.contains(&(p.info.device_id.clone(), hw.clone())))
                .then(|| {
                    let model = d.model.clone().unwrap_or_else(|| d.serial.clone());
                    (d.serial.clone(), hw, model)
                })
        })
        .collect()
}

/// Reads the `anyleap-device-id=<16 hex>` line of the Companion's service dump.
pub fn parse_companion_dump(stdout: &str) -> Option<String> {
    stdout
        .lines()
        .filter_map(|line| line.trim().strip_prefix("anyleap-device-id="))
        .find(|id| id.len() == 16 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
        .map(str::to_string)
}

/// How adb reaches the phone with this hardware serial right now.
pub fn adb_transport(hw_serial: Option<&str>, adb: &[DeviceInfo]) -> Option<AdbTransport> {
    let hw = hw_serial?;
    let live = adb
        .iter()
        .find(|d| d.hw_serial.as_deref() == Some(hw) && d.state == "device")?;
    Some(if live.transports.usb.is_some() {
        AdbTransport::Usb
    } else {
        AdbTransport::Wifi
    })
}

/// The live wireless adb connection to the address a phone's link comes from. One address
/// is one device, so this is that phone, whatever the dump or the user have said so far.
pub fn wireless_at<'a>(
    phone_ip: &str,
    adb: &'a [DeviceInfo],
    mdns: &[MdnsService],
) -> Option<&'a DeviceInfo> {
    adb.iter().find(|d| {
        d.state == "device"
            && d.transports
                .wifi
                .as_deref()
                .and_then(|s| wireless_endpoint(s, mdns))
                .is_some_and(|(host, _)| host == phone_ip)
    })
}

/// Longest string taken from a phone.
const MAX_TEXT: usize = 64;

/// The phone's Overview in the shape the Overview view already shows. The values come from
/// another device, so lengths and ranges are clamped.
pub fn overview_from_wire(ov: &PhoneOverviewWire, updated_at_ms: i64) -> PhoneOverview {
    let text = |s: &Option<String>| s.as_ref().map(|s| s.chars().take(MAX_TEXT).collect());
    let bars = |level: Option<u8>| level.map(|l| l.min(4));
    PhoneOverview {
        model: text(&ov.model),
        brand: text(&ov.brand),
        android_version: text(&ov.android_version),
        security_patch: text(&ov.security_patch),
        battery: ov.battery.as_ref().map(|b| OverviewBattery {
            level: b.level.map(|l| l.min(100)),
            charging: b.charging,
            temp_c: b.temp_c,
            health: text(&b.health),
        }),
        storage: ov.storage.map(|u| BytesUsage {
            used_bytes: u.used_bytes,
            total_bytes: u.total_bytes,
        }),
        ram: ov.ram.map(|u| BytesUsage {
            used_bytes: u.used_bytes,
            total_bytes: u.total_bytes,
        }),
        wifi: ov.wifi.as_ref().map(|w| WifiInfo {
            ssid: text(&w.ssid),
            signal_level: bars(w.signal_level),
        }),
        cellular: ov.cellular.as_ref().map(|c| CellInfo {
            operator: text(&c.operator),
            signal_level: bars(c.signal_level),
        }),
        screen: ov.screen.map(|s| match s {
            ScreenWire::On => ScreenState::On,
            ScreenWire::Off => ScreenState::Off,
            ScreenWire::Locked => ScreenState::Locked,
        }),
        uptime_secs: ov.uptime_secs,
        flex: ov.flex,
        updated_at_ms,
    }
}

/// The wireless endpoint to connect adb to, from what the phone reports about itself.
pub fn wireless_assist_target(
    hw_serial: Option<&str>,
    debug: &DebugStateWire,
    phone_ip: Option<&str>,
    adb: &[DeviceInfo],
) -> Option<ReconnectTarget> {
    let (hw, port, ip) = (hw_serial?, debug.wifi_port?, phone_ip?);
    let live_wireless = adb.iter().any(|d| {
        d.hw_serial.as_deref() == Some(hw) && d.state == "device" && d.transports.wifi.is_some()
    });
    (!live_wireless).then(|| ReconnectTarget {
        hw_serial: Some(hw.to_string()),
        host: ip.to_string(),
        port,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn phone(id: &str, hw: Option<&str>, paired_at_ms: i64, connected: bool) -> CompanionPhone {
        CompanionPhone {
            record: PairedPhone {
                device_id: id.into(),
                name: "Phone".into(),
                fingerprint: format!("fp-{id}"),
                last_address: None,
                paired_at_ms,
                hw_serial: hw.map(str::to_string),
                not_same: Vec::new(),
            },
            info: CompanionInfo {
                device_id: id.into(),
                name: "Phone".into(),
                connected,
                ..Default::default()
            },
            model: None,
        }
    }

    fn adb(serial: &str, hw: &str, state: &str) -> DeviceInfo {
        DeviceInfo {
            serial: serial.into(),
            hw_serial: Some(hw.into()),
            state: state.into(),
            model: Some("Model".into()),
            transports: DeviceTransports {
                usb: Some(serial.into()),
                wifi: None,
            },
            ..Default::default()
        }
    }

    #[test]
    fn parse_companion_dump_finds_id() {
        let dump = "SERVICE dev.anyleap.companion/.platform.LinkService\n  Client:\n    anyleap-device-id=0123456789abcdef\n";
        assert_eq!(
            parse_companion_dump(dump).as_deref(),
            Some("0123456789abcdef")
        );
        assert_eq!(parse_companion_dump("No services match"), None);
        assert_eq!(parse_companion_dump("anyleap-device-id=xyz"), None);
        assert_eq!(
            parse_companion_dump("anyleap-device-id=0123456789ABCDEF"),
            None
        );
    }

    #[test]
    fn linked_phone_merges_into_adb_entry() {
        let out = merge_companions(
            vec![adb("USB1", "HW1", "device")],
            &[phone("a", Some("HW1"), 1, true)],
        );
        assert_eq!(out.len(), 1);
        assert_eq!(
            (out[0].serial.as_str(), out[0].state.as_str()),
            ("USB1", "device")
        );
        assert_eq!(out[0].companion.as_ref().unwrap().device_id, "a");

        // adb gone: same hardware key, synthetic serial.
        let out = merge_companions(vec![], &[phone("a", Some("HW1"), 1, true)]);
        assert_eq!(out[0].hw_serial.as_deref(), Some("HW1"));
        assert_eq!(out[0].serial, "companion-a");
        assert_eq!(out[0].state, "companion");

        // A dead adb entry gives way to the Companion.
        let out = merge_companions(
            vec![adb("USB1", "HW1", "offline")],
            &[phone("a", Some("HW1"), 1, true)],
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].serial, "companion-a");
        assert_eq!(out[0].model.as_deref(), Some("Model"));
    }

    #[test]
    fn companion_only_phone_is_own_entry() {
        let out = merge_companions(
            vec![adb("USB1", "HW1", "device")],
            &[phone("a", None, 1, true), phone("b", None, 1, false)],
        );
        assert_eq!(out.len(), 3);
        assert!(out[0].companion.is_none());
        assert_eq!(out[1].serial, "companion-a");
        assert_eq!(out[1].hw_serial, None);
        assert_eq!(out[1].state, "companion");
        assert_eq!(out[1].transports, DeviceTransports::default());
        assert!(!out[1].serial.contains(':'));
        assert_eq!(out[2].state, "offline");
    }

    #[test]
    fn reinstall_relinks_same_hw_serial() {
        let phones = [
            phone("old", Some("HW1"), 1, false),
            phone("new", Some("HW1"), 2, true),
        ];
        let out = merge_companions(vec![adb("USB1", "HW1", "device")], &phones);
        assert_eq!(out.len(), 1, "the replaced pairing is no second phone");
        assert_eq!(out[0].companion.as_ref().unwrap().device_id, "new");
        // Also without adb.
        let out = merge_companions(vec![], &phones);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].serial, "companion-new");
        // One that is connected all the same is shown, without the serial.
        let both = [
            phone("old", Some("HW1"), 1, true),
            phone("new", Some("HW1"), 2, true),
        ];
        let out = merge_companions(vec![adb("USB1", "HW1", "device")], &both);
        assert_eq!(out.len(), 2);
        let old = out.iter().find(|d| d.serial == "companion-old").unwrap();
        assert_eq!(old.hw_serial, None);
        // A reinstall is matched against a phone that already has a link.
        let fresh = [
            phone("old", Some("HW1"), 1, false),
            phone("new", None, 2, true),
        ];
        let targets = dump_targets(&fresh, &[adb("USB1", "HW1", "device")], &HashSet::new());
        assert_eq!(targets.len(), 1);
    }

    #[test]
    fn linking_runs_only_for_unlinked_connected_phone() {
        let devices = [
            adb("USB1", "HW1", "device"),
            adb("USB2", "HW2", "unauthorized"),
        ];
        let none = HashSet::new();
        assert!(dump_targets(&[phone("a", Some("HW9"), 1, true)], &devices, &none).is_empty());
        assert!(dump_targets(&[phone("a", None, 1, false)], &devices, &none).is_empty());
        let phones = [phone("a", None, 1, true)];
        assert_eq!(
            dump_targets(&phones, &devices, &none),
            vec![("USB1".to_string(), "HW1".to_string(), "Model".to_string())]
        );
        let tried = HashSet::from([("a".to_string(), "HW1".to_string())]);
        assert!(dump_targets(&phones, &devices, &tried).is_empty());
    }

    #[test]
    fn companion_serial_guard_blocks_adb_commands() {
        use serde_json::json;
        let blocked = Err(MSG_NOT_OVER_COMPANION);
        for (command, args) in [
            ("start_mirror", json!({"serial": "companion-a"})),
            (
                "open_url_on_device",
                json!({"serial": "companion-a", "url": "https://example.com"}),
            ),
            ("any_command", json!({"targetSerial": "companion-a"})),
            ("any_command", json!({"serials": ["USB1", "companion-a"]})),
        ] {
            assert_eq!(companion_guard(command, &args), blocked, "{command} {args}");
        }
        assert_eq!(
            companion_guard("start_mirror", &json!({"serial": "USB1"})),
            Ok(())
        );
        // Not a serial argument.
        assert_eq!(
            companion_guard("open_url_on_device", &json!({"url": "companion-a"})),
            Ok(())
        );
        assert_eq!(
            companion_guard("phone_get_overview", &json!({"serial": "companion-a"})),
            Ok(())
        );
    }

    #[test]
    fn the_camera_commands_take_a_companion_serial() {
        let args = serde_json::json!({"serial": "companion-a"});
        for command in [
            "list_device_cameras",
            "start_camera_mirror",
            "send_camera_shortcut",
        ] {
            assert_eq!(companion_guard(command, &args), Ok(()), "{command}");
        }
    }

    /// A phone reached only over the Companion has a `companion-` serial: sending files to it
    /// has to get past the guard, or the button is never offered.
    #[test]
    fn companion_serial_guard_lets_the_sharing_commands_through() {
        use serde_json::json;
        for command in ["phone_link_send_files", "phone_link_can_send_files"] {
            let args = json!({"serial": "companion-a"});
            assert_eq!(companion_guard(command, &args), Ok(()), "{command}");
        }
    }

    /// The card's state comes from the link for a phone without adb; installing needs adb.
    #[test]
    fn companion_serial_guard_lets_only_the_install_state_through() {
        use serde_json::json;
        let args = json!({"serial": "companion-a"});
        assert_eq!(companion_guard("phone_link_install_state", &args), Ok(()));
        for command in ["phone_link_install_companion", "phone_link_open_companion"] {
            assert!(companion_guard(command, &args).is_err(), "{command}");
        }
    }

    #[test]
    fn companion_serial_guard_lets_notification_commands_through() {
        use serde_json::json;
        for command in [
            "phone_link_republish",
            "phone_get_conversations",
            "phone_mark_conversation_read",
            "phone_link_dismiss",
            "phone_link_reply",
        ] {
            let args = json!({"serial": "companion-a"});
            assert_eq!(companion_guard(command, &args), Ok(()), "{command}");
        }
        let history = json!({"hwSerial": "companion-a"});
        assert_eq!(
            companion_guard("phone_get_notification_history", &history),
            Ok(())
        );
    }

    #[test]
    fn companion_serial_guard_lets_the_pin_commands_through() {
        use serde_json::json;
        let args = json!({"serial": "companion-a", "package": "com.example.chat"});
        for command in ["phone_get_pinned_apps", "phone_set_app_pinned"] {
            assert_eq!(companion_guard(command, &args), Ok(()), "{command}");
        }
    }

    #[test]
    fn companion_serial_guard_lets_deleting_an_apps_history_through() {
        use serde_json::json;
        let args = json!({"package": "com.example.chat", "hwSerial": "companion-a"});
        assert_eq!(
            companion_guard("phone_delete_app_notification_data", &args),
            Ok(())
        );
    }

    /// A new `phone_` command is refused for a phone without adb unless somebody decides.
    #[test]
    fn every_phone_command_is_decided_for_a_companion_serial() {
        // These run adb, or take no `companion-` serial.
        const NOT_SERVED: &[&str] = &[
            "phone_open_app",
            "phone_audio_start",
            "phone_audio_stop",
            "phone_set_notification_storage_config",
            "phone_get_vault_status",
            "phone_get_saved_notification_devices",
            "phone_get_saved_history_devices",
            "phone_get_saved_notification_packages",
            "phone_set_notification_hidden",
            "phone_delete_all_notification_data",
            "phone_resolve_liability_event",
            "phone_apply_transaction_correction",
            "phone_link_start_pairing",
            "phone_link_cancel_pairing",
            "phone_link_list_phones",
            "phone_link_current_pin",
            "phone_link_unpair",
            // Its `hw_serial` is the adb phone's, never a `companion-` one.
            "phone_link_answer",
            "phone_link_watch",
            "phone_link_cancel_transfer",
            "phone_link_install_companion",
            "phone_link_open_companion",
            "phone_link_money_covered",
            // These take a Companion `device_id` (or no serial), not a `companion-` serial.
            "phone_sound_start",
            "phone_sound_stop",
            "phone_sound_state",
            "phone_mic_start",
            "phone_mic_stop",
            "phone_mic_state",
            "phone_mic_outputs",
        ];
        let registered: Vec<&str> = include_str!("../lib.rs")
            .lines()
            .filter_map(|line| line.trim().strip_suffix(',')?.rsplit("::").next())
            .filter(|name| name.starts_with("phone_"))
            .collect();
        assert!(
            registered.contains(&"phone_get_overview"),
            "lib.rs was not read"
        );
        let undecided: Vec<_> = registered
            .into_iter()
            .filter(|name| !SERVES_COMPANION.contains(name) && !NOT_SERVED.contains(name))
            .collect();
        assert!(
            undecided.is_empty(),
            "decide for {undecided:?}: add to SERVES_COMPANION if it answers a `companion-` \
             serial without adb, else to NOT_SERVED in this test"
        );
    }

    #[test]
    fn overview_wire_maps_to_phone_overview() {
        use anyleap_proto::phone::FlexWire;
        use anyleap_proto::phone::*;
        let wire = PhoneOverviewWire {
            model: Some("M".repeat(500)),
            brand: Some("B".into()),
            android_version: Some("16".into()),
            security_patch: Some("2026-01-01".into()),
            battery: Some(BatteryWire {
                level: Some(250),
                charging: Some(true),
                temp_c: Some(31.5),
                health: Some("Good".into()),
            }),
            storage: Some(UsageWire {
                used_bytes: 1,
                total_bytes: 2,
            }),
            ram: Some(UsageWire {
                used_bytes: 3,
                total_bytes: 4,
            }),
            wifi: Some(WifiWire {
                ssid: None,
                signal_level: Some(9),
            }),
            cellular: Some(CellWire {
                operator: Some("Op".into()),
                signal_level: Some(2),
            }),
            screen: Some(ScreenWire::Locked),
            uptime_secs: Some(60),
            flex: Some(FlexWire::Works),
        };
        let ov = overview_from_wire(&wire, 42);
        assert_eq!(ov.flex, Some(FlexWire::Works));
        assert_eq!(ov.model.as_ref().unwrap().chars().count(), 64);
        assert_eq!(ov.brand.as_deref(), Some("B"));
        assert_eq!(ov.android_version.as_deref(), Some("16"));
        assert_eq!(ov.security_patch.as_deref(), Some("2026-01-01"));
        let battery = ov.battery.unwrap();
        assert_eq!((battery.level, battery.charging), (Some(100), Some(true)));
        assert_eq!(
            (battery.temp_c, battery.health.as_deref()),
            (Some(31.5), Some("Good"))
        );
        assert_eq!(ov.storage.unwrap().total_bytes, 2);
        assert_eq!(ov.ram.unwrap().used_bytes, 3);
        assert_eq!(ov.wifi.unwrap().signal_level, Some(4));
        assert_eq!(ov.cellular.unwrap().operator.as_deref(), Some("Op"));
        assert_eq!(ov.screen, Some(ScreenState::Locked));
        assert_eq!((ov.uptime_secs, ov.updated_at_ms), (Some(60), 42));
    }

    #[test]
    fn assist_skips_when_mdns_transport_live() {
        use crate::device_identity::{merge_devices, parse_adb_devices};
        const NAMED: &str = "adb-HW1-abc123._adb-tls-connect._tcp";
        let listed = parse_adb_devices(&format!("{NAMED} device\n"));
        let hw = std::collections::HashMap::from([(NAMED.to_string(), "HW1".to_string())]);
        let adb = merge_devices(listed, &hw, &[]).devices;
        let debug = DebugStateWire {
            wifi_enabled: true,
            wifi_port: Some(37_000),
            ..Default::default()
        };
        assert!(wireless_assist_target(Some("HW1"), &debug, Some("192.168.1.5"), &adb).is_none());
    }

    #[test]
    fn wifi_port_triggers_wireless_reconnect() {
        let debug = DebugStateWire {
            wifi_enabled: true,
            wifi_port: Some(37_000),
            ..Default::default()
        };
        let usb = [adb("USB1", "HW1", "device")];
        let target =
            wireless_assist_target(Some("HW1"), &debug, Some("192.168.1.5"), &usb).unwrap();
        assert_eq!(
            (
                target.host.as_str(),
                target.port,
                target.hw_serial.as_deref()
            ),
            ("192.168.1.5", 37_000, Some("HW1"))
        );
        let mut wireless = adb("192.168.1.5:37000", "HW1", "device");
        wireless.transports.wifi = Some(wireless.serial.clone());
        let live = [wireless];
        assert!(wireless_assist_target(Some("HW1"), &debug, Some("192.168.1.5"), &live).is_none());
        assert!(wireless_assist_target(None, &debug, Some("192.168.1.5"), &usb).is_none());
        assert!(
            wireless_assist_target(Some("HW1"), &Default::default(), Some("x"), &usb).is_none()
        );
    }
}
