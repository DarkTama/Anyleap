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
pub mod flex_support;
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
    pub flex: flex_support::FlexSupport,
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

/// The key of a phone adb cannot be asked about; `None`: ask adb. Never cached: it changes
/// when the phone is linked.
fn identity_off_adb(serial: &str, link: Option<&PhoneLink>) -> Option<String> {
    match link {
        Some(link) => link.identity_without_adb(serial),
        None => serial
            .starts_with(SERIAL_PREFIX)
            .then(|| serial.to_string()),
    }
}

pub(crate) async fn resolve_device_identity(
    app: &AppHandle,
    state: &PhoneHubState,
    serial: &str,
) -> String {
    let link = app.try_state::<Arc<PhoneLink>>();
    if let Some(id) = identity_off_adb(serial, link.as_ref().map(|l| l.as_ref())) {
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
    fn without_the_phone_link_a_stand_in_serial_stands() {
        let stand_in = identity_off_adb("companion-a", None);
        assert_eq!(stand_in.as_deref(), Some("companion-a"));
        assert_eq!(identity_off_adb("USB1", None), None);
    }
}
