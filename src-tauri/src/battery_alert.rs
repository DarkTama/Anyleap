//! Low and full battery alerts (SPEC-38 Part C).
use crate::commands::BatteryInfo;
use crate::device_identity::DeviceInfo;
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Duration;
use tauri::AppHandle;
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_store::StoreExt;

const ANSWER_WAIT: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Low,
    Full,
}

/// A transition into a band warrants one alert; leaving the band arms it again.
fn alert(prev: Option<&BatteryInfo>, now: &BatteryInfo) -> Option<Kind> {
    let low = |b: &BatteryInfo| b.level.is_some_and(|l| l <= 20) && !b.charging;
    let full = |b: &BatteryInfo| b.level.is_some_and(|l| l >= 100) && b.charging;
    if low(now) && !prev.is_some_and(low) {
        Some(Kind::Low)
    } else if full(now) && !prev.is_some_and(full) {
        Some(Kind::Full)
    } else {
        None
    }
}

/// Remembers the reading under every name of the phone, so that the other source does not
/// repeat an alert. It remembers with the switch off too.
fn observe(
    seen: &mut BTreeMap<String, BatteryInfo>,
    keys: &[String],
    now: BatteryInfo,
    enabled: bool,
) -> Option<Kind> {
    let prev = keys.iter().find_map(|k| seen.get(k)).cloned();
    for key in keys {
        seen.insert(key.clone(), now.clone());
    }
    alert(prev.as_ref(), &now).filter(|_| enabled)
}

/// What was last seen per phone. Outlives the links, so a reconnect or the other source does
/// not repeat an alert.
static SEEN: Mutex<BTreeMap<String, BatteryInfo>> = Mutex::new(BTreeMap::new());

/// The names a phone's readings are remembered under: its hardware serial (or adb serial),
/// and its Companion.
fn keys(dev: &DeviceInfo) -> Vec<String> {
    let hw = dev.hw_serial.as_ref().filter(|h| !h.is_empty());
    let companion = dev.companion.as_ref().map(|c| c.device_id.clone());
    let own = Some(hw.unwrap_or(&dev.serial).clone());
    [own, companion].into_iter().flatten().collect()
}

/// What the notification calls the phone.
fn name(dev: &DeviceInfo) -> &str {
    [&dev.model, &dev.product]
        .into_iter()
        .flatten()
        .chain(dev.companion.as_ref().map(|c| &c.name))
        .find(|n| !n.is_empty())
        .unwrap_or(&dev.serial)
}

/// Whether the tick asks this phone over adb: a connected Companion reports every change itself.
fn asked_over_adb(dev: &DeviceInfo) -> bool {
    dev.state == "device" && !dev.companion.as_ref().is_some_and(|c| c.connected)
}

/// The switch in the settings, on unless turned off. Read anew each time.
pub(crate) fn enabled(app: &AppHandle) -> bool {
    app.store("settings.json")
        .ok()
        .and_then(|s| s.get("appPrefs")?.get("batteryAlerts")?.as_bool())
        .unwrap_or(true)
}

/// A reading of this phone, from adb or from its Companion.
pub(crate) fn reading(app: &AppHandle, dev: &DeviceInfo, now: BatteryInfo) {
    let keys = keys(dev);
    let level = now.level.unwrap_or(0);
    let on = enabled(app);
    // The lock ends here: none is held while a notification is shown.
    let kind = {
        let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
        observe(&mut seen, &keys, now, on)
    };
    let Some(kind) = kind else {
        return;
    };
    let name = name(dev);
    let (title, body) = match kind {
        Kind::Low => (
            format!("{name}: Battery low ({level}%)"),
            "Plug in your device to avoid disconnecting.",
        ),
        Kind::Full => (
            format!("{name}: Battery full (100%)"),
            "Device is fully charged.",
        ),
    };
    let note = app.notification().builder().title(title).body(body);
    if note.show().is_err() {
        eprintln!("[battery] a notification could not be shown");
    }
}

/// Asks over adb for the phones whose Companion does not report itself.
pub(crate) async fn over_adb(app: &AppHandle, devices: &[DeviceInfo]) {
    for dev in devices.iter().filter(|d| asked_over_adb(d)) {
        let ask = crate::commands::get_battery_info(app.clone(), dev.serial.clone());
        if let Ok(Ok(info)) = tokio::time::timeout(ANSWER_WAIT, ask).await {
            reading(app, dev, info);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::phone_link::linking::CompanionInfo;

    fn at(level: u32, charging: bool) -> BatteryInfo {
        BatteryInfo {
            level: Some(level),
            charging,
        }
    }

    const UNKNOWN: BatteryInfo = BatteryInfo {
        level: None,
        charging: false,
    };

    #[test]
    fn low_at_20_or_less_once_until_it_leaves_the_band() {
        assert_eq!(alert(Some(&at(21, false)), &at(20, false)), Some(Kind::Low));
        assert_eq!(alert(None, &at(15, false)), Some(Kind::Low));
        assert_eq!(alert(Some(&at(20, false)), &at(19, false)), None);
        assert_eq!(alert(Some(&at(21, false)), &at(21, false)), None);
        assert_eq!(alert(Some(&at(18, true)), &at(18, false)), Some(Kind::Low));
        assert_eq!(alert(None, &at(15, true)), None);
    }

    #[test]
    fn full_at_100_while_charging_once_until_it_leaves_the_band() {
        assert_eq!(alert(Some(&at(99, true)), &at(100, true)), Some(Kind::Full));
        assert_eq!(alert(None, &at(100, true)), Some(Kind::Full));
        assert_eq!(alert(Some(&at(100, true)), &at(100, true)), None);
        assert_eq!(
            alert(Some(&at(100, false)), &at(100, true)),
            Some(Kind::Full)
        );
        assert_eq!(alert(None, &at(100, false)), None);
        assert_eq!(alert(None, &UNKNOWN), None);
    }

    fn keys(k: &[&str]) -> Vec<String> {
        k.iter().map(|k| k.to_string()).collect()
    }

    #[test]
    fn the_same_phone_from_adb_and_then_its_companion_alerts_once() {
        let mut seen = BTreeMap::new();
        assert_eq!(
            observe(&mut seen, &keys(&["HW1"]), at(15, false), true),
            Some(Kind::Low)
        );
        // Linked now: the Companion's entry knows both names.
        assert_eq!(
            observe(&mut seen, &keys(&["HW1", "cmp"]), at(15, false), true),
            None
        );
        // Reached by the Companion alone.
        assert_eq!(
            observe(&mut seen, &keys(&["cmp"]), at(14, false), true),
            None
        );
    }

    #[test]
    fn the_switch_off_shows_nothing_but_remembers() {
        let mut seen = BTreeMap::new();
        assert_eq!(
            observe(&mut seen, &keys(&["HW1"]), at(15, false), false),
            None
        );
        assert_eq!(
            observe(&mut seen, &keys(&["HW1"]), at(14, false), true),
            None
        );
    }

    fn phone(state: &str, hw: Option<&str>, companion: Option<bool>) -> DeviceInfo {
        DeviceInfo {
            serial: "USB1".into(),
            hw_serial: hw.map(String::from),
            state: state.into(),
            model: None,
            product: None,
            transports: Default::default(),
            companion: companion.map(|connected| CompanionInfo {
                device_id: "cmp".into(),
                name: "Test Phone".into(),
                connected,
                ..Default::default()
            }),
        }
    }

    #[test]
    fn a_phone_is_remembered_under_its_hardware_serial_and_its_companion() {
        let linked = phone("offline", Some("HW1"), Some(true));
        assert_eq!(super::keys(&linked), ["HW1", "cmp"]);
        assert_eq!(super::keys(&phone("device", None, None)), ["USB1"]);
        assert_eq!(super::keys(&phone("device", Some(""), None)), ["USB1"]);
    }

    #[test]
    fn the_name_is_the_model_then_product_then_companion_then_serial() {
        let mut dev = phone("device", None, Some(true));
        assert_eq!(name(&dev), "Test Phone");
        dev.product = Some("prod".into());
        assert_eq!(name(&dev), "prod");
        dev.model = Some("Pixel".into());
        assert_eq!(name(&dev), "Pixel");
        assert_eq!(name(&phone("device", None, None)), "USB1");
    }

    #[test]
    fn adb_is_asked_only_for_a_live_phone_without_a_connected_companion() {
        assert!(asked_over_adb(&phone("device", None, None)));
        assert!(asked_over_adb(&phone("device", None, Some(false))));
        assert!(!asked_over_adb(&phone("device", None, Some(true))));
        assert!(!asked_over_adb(&phone("offline", None, None)));
    }

    #[test]
    fn a_reading_without_a_level_arms_the_alert_again() {
        let mut seen = BTreeMap::new();
        observe(&mut seen, &keys(&["HW1"]), at(15, false), true);
        observe(&mut seen, &keys(&["HW1"]), UNKNOWN, true);
        assert_eq!(
            observe(&mut seen, &keys(&["HW1"]), at(15, false), true),
            Some(Kind::Low)
        );
    }
}
