//! The phone's forwarding list as the desktop shows and applies it (SPEC-35 Phase 2b).
//! Package names and app labels are never logged.

use super::linking::{CompanionInfo, SERIAL_PREFIX};
use super::notifs::{ACTION_TIMEOUT, NOT_CONNECTED, NO_ANSWER};
use super::{state, PhoneLink};
use anyleap_proto::notif::ActionResult;
use anyleap_proto::phone::PhoneMsg;
use anyleap_proto::settings::ForwardingAppWire;
use serde::Serialize;
use std::collections::HashSet;
use std::time::Duration;
use tauri::AppHandle;

/// What the Companion settings card shows.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CompanionSettings {
    pub apps: Vec<ForwardingAppWire>,
    /// This PC may change the list. `false` while the phone is offline.
    pub can_manage: bool,
    pub connected: bool,
}

/// Payload of the `phone-link-settings` event.
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SettingsChanged {
    pub device_id: String,
}

/// The packages of the apps turned off.
pub(crate) fn blocked_of(apps: &[ForwardingAppWire]) -> HashSet<String> {
    apps.iter()
        .filter(|a| !a.forwarded)
        .map(|a| a.package.clone())
        .collect()
}

/// Remove what the phone does not send to this PC from a list adb read. Both adb roads
/// (the poller and the direct listing) go through here.
pub(crate) fn drop_blocked<T>(
    items: &mut Vec<T>,
    blocked: &HashSet<String>,
    package: impl Fn(&T) -> &str,
) {
    if !blocked.is_empty() {
        items.retain(|item| !blocked.contains(package(item)));
    }
}

impl PhoneLink {
    /// The paired phone behind any of its serials, connected or not. Once adb is linked, its
    /// device entry has taken over the Companion's own `companion-` serial, so that one is
    /// looked up by id.
    pub(super) fn phone_for(&self, serial: &str) -> Option<CompanionInfo> {
        self.companion_for(serial).or_else(|| {
            let id = serial.strip_prefix(SERIAL_PREFIX)?;
            self.companion_phones()
                .into_iter()
                .find(|p| p.info.device_id == id)
                .map(|p| p.info)
        })
    }

    /// The last known settings of the phone behind `serial` (an entry, adb or hardware
    /// serial), also while its Companion is offline. `None`: not a paired phone, or it has
    /// sent no list yet.
    pub(crate) fn settings(&self, serial: &str) -> Option<CompanionSettings> {
        let phone = self.phone_for(serial)?;
        let apps = self.forwarding.get(&phone.device_id)?;
        let can_manage = phone.connected
            && self
                .live
                .lock()
                .unwrap()
                .phones
                .get(&phone.device_id)
                .is_some_and(|p| p.can_manage);
        Some(CompanionSettings {
            apps,
            can_manage,
            connected: phone.connected,
        })
    }

    /// The apps adb must leave out for the phone behind `serial`, whatever alias adb uses
    /// and whether or not its Companion is connected.
    pub(crate) fn blocked_packages(&self, serial: &str) -> HashSet<String> {
        self.phone_for(serial)
            .and_then(|phone| self.forwarding.get(&phone.device_id))
            .map(|apps| blocked_of(&apps))
            .unwrap_or_default()
    }

    /// Ask the phone to turn an app on or off. Nothing is stored here: the phone's next list
    /// does that.
    pub(crate) async fn set_forwarding(
        &self,
        serial: &str,
        package: &str,
        forwarded: bool,
        wait: Duration,
    ) -> Result<(), String> {
        let device_id = self.connected_device_for(serial).ok_or(NOT_CONNECTED)?;
        let package = package.to_string();
        let request = |id| PhoneMsg::SetForwarding {
            id,
            package,
            forwarded,
        };
        Err(match self.ask_result(&device_id, request, wait).await? {
            ActionResult::Ok => return Ok(()),
            ActionResult::NotAllowed => {
                "Turn on May manage settings for this PC on the phone first"
            }
            ActionResult::Gone => "This app is no longer on the phone",
            ActionResult::Failed | ActionResult::NeedsUser => NO_ANSWER,
        }
        .to_string())
    }
}

#[tauri::command]
pub fn phone_link_settings(app: AppHandle, serial: String) -> Option<CompanionSettings> {
    state(&app).ok()?.settings(&serial)
}

#[tauri::command]
pub async fn phone_link_set_forwarding(
    app: AppHandle,
    serial: String,
    package: String,
    forwarded: bool,
) -> Result<(), String> {
    state(&app)?
        .set_forwarding(&serial, &package, forwarded, ACTION_TIMEOUT)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::phone_files::PhoneNotification;
    use crate::phone_link::notifs::to_records;
    use anyleap_proto::notif::NotifWire;
    use std::collections::HashSet;

    fn blocked(list: &[&str]) -> HashSet<String> {
        list.iter().map(|p| p.to_string()).collect()
    }

    fn wire(package: &str) -> NotifWire {
        NotifWire {
            key: format!("key-{package}"),
            package: package.into(),
            app_label: None,
            title: "T".into(),
            text: "B".into(),
            posted_ms: 1,
            when_ms: 0,
            shortcut: None,
            conversation_title: None,
            is_group: false,
            is_messaging: false,
            messages: Vec::new(),
            can_reply: false,
            clearable: true,
        }
    }

    #[test]
    fn adb_records_of_blocked_apps_are_dropped() {
        let mut records = to_records(&[wire("p.on"), wire("p.off"), wire("p.on")]);
        drop_blocked(&mut records, &blocked(&["p.off"]), |r| &r.base.package);
        let left: Vec<_> = records.iter().map(|r| r.base.package.as_str()).collect();
        assert_eq!(left, ["p.on", "p.on"]);
    }

    #[test]
    fn direct_listing_of_blocked_apps_is_dropped() {
        let item = |package: &str| PhoneNotification {
            key: format!("key-{package}"),
            package: package.into(),
            app_label: None,
            title: "T".into(),
            text: "B".into(),
            posted_unix: 1,
            dismissable: false,
        };
        let mut items = vec![item("p.off"), item("p.on")];
        drop_blocked(&mut items, &blocked(&["p.off"]), |n| &n.package);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].package, "p.on");
    }

    #[test]
    fn nothing_blocked_drops_nothing() {
        let mut records = to_records(&[wire("p.on")]);
        drop_blocked(&mut records, &HashSet::new(), |r| &r.base.package);
        assert_eq!(records.len(), 1);
    }

    #[test]
    fn blocked_set_is_the_apps_turned_off() {
        let apps = [("p.on", true), ("p.off", false)]
            .map(|(package, forwarded)| ForwardingAppWire {
                package: package.into(),
                label: String::new(),
                forwarded,
                launcher: false,
            })
            .to_vec();
        assert_eq!(blocked_of(&apps), blocked(&["p.off"]));
    }
}
