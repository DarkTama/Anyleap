//! What the phone's Companion sends, on its way to the views and the stores, and what happens
//! when adb loses a device (SPEC-35).

use std::collections::{HashMap, HashSet};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::phone_files::ParsedNotificationRecord;
use crate::phone_hub::overview::PhoneOverview;
use crate::phone_hub::{validate_serial, PhoneHubState};

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PhoneOverviewEvent {
    pub serial: String,
    pub overview: PhoneOverview,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PhoneHubNotification {
    pub key: String,
    pub package: String,
    pub app_label: String,
    pub title: String,
    pub text: String,
    pub posted_unix: i64,
    /// The time a stored history entry or Money record is identified by: the notification's own
    /// `when`, else its post time. `posted_unix` stays what is shown and ordered by.
    #[serde(skip)]
    pub identity_unix: i64,
    pub dismissable: bool,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PhoneNotificationsEvent {
    pub serial: String,
    pub items: Vec<PhoneHubNotification>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PhoneMessagesUpdatedEvent {
    pub serial: String,
    pub conversation_key: String,
}

/// Forget what was only true while adb had this device.
pub fn disconnect_cleanup_state(state: &PhoneHubState, serial: &str) {
    // Companion conversations do not depend on adb; only unpairing clears them.
    if !serial.starts_with(crate::phone_link::linking::SERIAL_PREFIX) {
        if let Ok(mut msgs) = state.messages.lock() {
            msgs.clear(serial);
        }
    }
    if let Ok(mut ids) = state.serial_identities.lock() {
        ids.remove(serial);
    }
}

pub fn on_disconnect(app: &AppHandle, serial: &str) {
    if let Some(state) = app.try_state::<PhoneHubState>() {
        disconnect_cleanup_state(&state, serial);
    }
    crate::phone_hub::audio_only::stop_for_serial(app, serial);
    crate::commands::end_sessions_for_unexpected_disconnect(app, serial);
}

/// The serials adb had at the last look and no longer has; `live` becomes the new list.
fn take_gone_serials(state: &PhoneHubState, live: &[String]) -> Vec<String> {
    let live: HashSet<String> = live.iter().cloned().collect();
    let Ok(mut known) = state.live_serials.lock() else {
        return Vec::new();
    };
    let gone = known.difference(&live).cloned().collect();
    *known = live;
    gone
}

pub(crate) fn reconcile_connected_serials(app: &AppHandle, live_serials: &[String]) {
    let Some(state) = app.try_state::<PhoneHubState>() else {
        return;
    };
    for serial in take_gone_serials(&state, live_serials) {
        on_disconnect(app, &serial);
    }
}

/// Where the Messages read for `serial` are filed.
pub(crate) fn message_key(app: &AppHandle, serial: &str) -> String {
    crate::phone_link::message_key_for(app, serial).unwrap_or_else(|| serial.to_string())
}

/// What a fresh list of notifications goes through, as the Companion sent it:
/// Messages under `message_key`, history under `identity`, events for `serial`.
pub(crate) fn publish_notifications(
    app: &AppHandle,
    state: &PhoneHubState,
    serial: &str,
    message_key: &str,
    identity: &str,
    records: &[ParsedNotificationRecord],
    label_and_identity_of: impl Fn(&ParsedNotificationRecord) -> (String, i64),
) {
    let mut labels_map: HashMap<String, String> = HashMap::new();
    let mut items = Vec::with_capacity(records.len());
    for rec in records {
        let (label, identity_unix) = label_and_identity_of(rec);
        labels_map.insert(rec.base.package.clone(), label.clone());
        items.push(PhoneHubNotification {
            key: rec.base.key.clone(),
            package: rec.base.package.clone(),
            app_label: label,
            title: rec.base.title.clone(),
            text: rec.base.text.clone(),
            posted_unix: rec.base.posted_unix,
            identity_unix,
            dismissable: rec.base.dismissable,
        });
    }

    let changed_keys = if let Ok(mut msgs) = state.messages.lock() {
        msgs.ingest(message_key, records, &labels_map)
    } else {
        Vec::new()
    };

    crate::phone_hub::vault::ingest_notifications_into_vault(app, state, identity, &items);

    let _ = app.emit(
        "phone-notifications",
        PhoneNotificationsEvent {
            serial: serial.to_string(),
            items,
        },
    );

    for conversation_key in changed_keys {
        let _ = app.emit(
            "phone-messages-updated",
            PhoneMessagesUpdatedEvent {
                serial: serial.to_string(),
                conversation_key,
            },
        );
    }
}

/// The last Overview the phone's Companion sent.
#[tauri::command]
pub fn phone_get_overview(app: AppHandle, serial: String) -> Result<PhoneOverview, String> {
    validate_serial(&serial)?;
    crate::phone_link::companion_overview(&app, &serial)
        .ok_or_else(|| "Waiting for the phone".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_serial_adb_no_longer_lists_is_reported_once() {
        let state = PhoneHubState::default();
        let list = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(take_gone_serials(&state, &list(&["USB1", "10.0.0.2:5555"])).is_empty());
        assert_eq!(
            take_gone_serials(&state, &list(&["USB1"])),
            ["10.0.0.2:5555"]
        );
        assert!(take_gone_serials(&state, &list(&["USB1"])).is_empty());
        assert_eq!(take_gone_serials(&state, &[]), ["USB1"]);
    }
}
