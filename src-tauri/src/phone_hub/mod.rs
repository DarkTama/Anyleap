use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use tauri::{AppHandle, Manager};

use crate::phone_link::linking::SERIAL_PREFIX;
use crate::phone_link::PhoneLink;

pub mod apps;
pub mod audio_only;
#[cfg(test)]
mod e2e_tests;
pub mod feed;
pub mod media;
pub mod media_copy;
pub mod messages;
pub mod money;
pub mod overview;
pub mod vault;

#[derive(Default)]
pub struct PhoneHubState {
    pub pins: Mutex<Option<apps::PinnedApps>>,
    /// What adb listed last, to notice what left.
    pub live_serials: Mutex<HashSet<String>>,
    pub serial_identities: Mutex<HashMap<String, String>>,
    pub messages: Mutex<messages::MessageStore>,
    pub audio_only: Mutex<audio_only::AudioOnlyState>,
    pub notification_vault: Mutex<vault::VaultStore>,
}

pub(crate) fn validate_serial(serial: &str) -> Result<(), String> {
    let trimmed = serial.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("Invalid device serial".to_string());
    }
    Ok(())
}

pub(crate) async fn scrcpy(
    app: &AppHandle,
) -> Result<tauri_plugin_shell::process::Command, String> {
    crate::commands::spec27_scrcpy_cmd(app).await
}

/// The key of a `companion-` serial, from the phone link; `None` for an adb serial. Never
/// cached: it changes when the phone is linked.
fn companion_identity(
    serial: &str,
    identity_for: impl FnOnce(&str) -> Option<String>,
) -> Option<String> {
    let device_id = serial.strip_prefix(SERIAL_PREFIX)?;
    Some(identity_for(device_id).unwrap_or_else(|| serial.to_string()))
}

pub(crate) async fn resolve_device_identity(
    app: &AppHandle,
    state: &PhoneHubState,
    serial: &str,
) -> String {
    let link = |id: &str| {
        app.try_state::<Arc<PhoneLink>>()
            .map(|link| link.identity_for(id))
    };
    if let Some(id) = companion_identity(serial, link) {
        return id;
    }
    if let Ok(map) = state.serial_identities.lock() {
        if let Some(id) = map.get(serial) {
            return id.clone();
        }
    }
    if let Some(hw) = crate::commands::spec27_query_hw_serial(app, serial).await {
        if let Ok(mut map) = state.serial_identities.lock() {
            map.insert(serial.to_string(), hw.clone());
        }
        return hw;
    }
    serial.to_string()
}

pub fn on_app_exit(app: &AppHandle) {
    audio_only::stop_all(app);
    if let Some(state) = app.try_state::<PhoneHubState>() {
        if let Ok(mut msgs) = state.messages.lock() {
            msgs.clear_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_companion_serial_is_identified_by_the_link_not_by_adb() {
        let unlinked = |id: &str| Some(format!("companion-{id}"));
        assert_eq!(
            companion_identity("companion-a", unlinked).as_deref(),
            Some("companion-a")
        );
        // Linked since: the answer follows.
        assert_eq!(
            companion_identity("companion-a", |id| (id == "a").then(|| "HW1".into())).as_deref(),
            Some("HW1")
        );
        // Without the phone link the serial stands; adb is still not asked.
        assert_eq!(
            companion_identity("companion-a", |_| None).as_deref(),
            Some("companion-a")
        );
        assert_eq!(companion_identity("USB1", unlinked), None);
    }
}
