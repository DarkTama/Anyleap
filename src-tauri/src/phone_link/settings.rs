//! The phone's forwarding list as the desktop shows and applies it (SPEC-35 Phase 2b).
//! Package names and app labels are never logged.

use super::linking::{CompanionInfo, SERIAL_PREFIX};
use super::notifs::{ACTION_TIMEOUT, NOT_CONNECTED, NO_ANSWER};
use super::{state, PhoneLink};
use anyleap_proto::notif::ActionResult;
use anyleap_proto::phone::PhoneMsg;
use anyleap_proto::settings::ForwardingAppWire;
use serde::Serialize;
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
