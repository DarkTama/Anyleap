//! Whether a phone can do Flex (SPEC-47 §4), from three sources: AnyFlex reached on it during
//! this app run, the Companion's Overview, and for a phone without that the answer over `adb`.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyleap_proto::phone::FlexWire;
use tauri::{AppHandle, Manager};
use tokio::sync::OnceCell;

use crate::phone_hub::{resolve_device_identity, validate_serial, PhoneHubState};

/// What this app run knows, by the phone's identity.
#[derive(Default)]
pub struct FlexSupport {
    reached: Mutex<HashSet<String>>,
    asked: Mutex<HashMap<String, Arc<OnceCell<Option<FlexWire>>>>>,
}

/// Upper bound for asking the phone over `adb`.
const ASK_LIMIT: Duration = Duration::from_secs(2);
/// The oldest Android that shows apps on a second display to another app.
const MIN_SDK: u32 = 29;
const ASK_SCRIPT: &str = "getprop ro.build.version.sdk; \
    pm has-feature android.software.activities_on_secondary_displays";

/// Reads what [`ASK_SCRIPT`] printed. `None`: the phone did not answer.
fn parse_adb(output: &str) -> Option<Option<FlexWire>> {
    let mut lines = output.lines().map(str::trim).filter(|l| !l.is_empty());
    let sdk: u32 = lines.next()?.parse().ok()?;
    Some(match lines.next() {
        _ if sdk < MIN_SDK => Some(FlexWire::Unsupported),
        Some("true") => Some(FlexWire::Supported),
        Some("false") => Some(FlexWire::Unsupported),
        _ => None,
    })
}

fn merge(reached: bool, companion: Option<FlexWire>, adb: Option<FlexWire>) -> Option<FlexWire> {
    if reached {
        return Some(FlexWire::Works);
    }
    companion.or(adb)
}

impl FlexSupport {
    fn reached(&self, phone: &str) {
        if let Ok(mut set) = self.reached.lock() {
            set.insert(phone.to_string());
        }
    }

    fn was_reached(&self, phone: &str) -> bool {
        self.reached.lock().is_ok_and(|set| set.contains(phone))
    }

    /// Runs `ask` once per phone. No answer is not remembered.
    async fn ask_once(
        &self,
        phone: &str,
        ask: impl Future<Output = Option<Option<FlexWire>>>,
    ) -> Option<FlexWire> {
        let cell = match self.asked.lock() {
            Ok(mut map) => map.entry(phone.to_string()).or_default().clone(),
            Err(_) => return None,
        };
        cell.get_or_try_init(|| async { ask.await.ok_or(()) })
            .await
            .ok()
            .copied()
            .flatten()
    }
}

/// A Flex start reached AnyFlex on this phone.
pub async fn anyflex_reached(app: &AppHandle, serial: &str) {
    if let Some(state) = app.try_state::<PhoneHubState>() {
        let phone = resolve_device_identity(app, &state, serial).await;
        state.flex.reached(&phone);
    }
}

async fn ask_adb(app: &AppHandle, serial: &str) -> Option<Option<FlexWire>> {
    let args = ["-s", serial, "shell", ASK_SCRIPT]
        .map(String::from)
        .to_vec();
    parse_adb(&crate::flex_home::adb_shell(app, args, ASK_LIMIT).await?)
}

/// What is known about Flex on this phone; `None` when nothing is.
#[tauri::command]
pub async fn phone_flex_support(
    app: AppHandle,
    serial: String,
) -> Result<Option<FlexWire>, String> {
    validate_serial(&serial)?;
    let state = app.state::<PhoneHubState>();
    let phone = resolve_device_identity(&app, &state, &serial).await;
    let reached = state.flex.was_reached(&phone);
    let companion =
        crate::phone_link::companion_overview(&app, &serial).and_then(|overview| overview.flex);
    let adb = if reached || companion.is_some() || !crate::phone_link::has_adb(&app, &serial) {
        None
    } else {
        state.flex.ask_once(&phone, ask_adb(&app, &serial)).await
    };
    Ok(merge(reached, companion, adb))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_phone_answers_by_its_android_version_and_the_printed_word() {
        use FlexWire::{Supported, Unsupported};
        for (out, want) in [
            ("36\ntrue\n\n", Some(Some(Supported))),
            ("36\r\nfalse\r\n", Some(Some(Unsupported))),
            ("28\ntrue\n", Some(Some(Unsupported))),
            ("29\ntrue\n", Some(Some(Supported))),
            ("36\n/system/bin/sh: pm: not found\n", Some(None)),
            ("36\n", Some(None)),
            // The phone did not answer: not an answer to remember.
            ("", None),
            ("\nadb.exe: device unauthorized.\n", None),
        ] {
            assert_eq!(parse_adb(out), want, "{out:?}");
        }
    }

    #[test]
    fn a_reached_anyflex_beats_the_companion_which_beats_adb() {
        use FlexWire::{Supported, Unsupported, Works};
        assert_eq!(merge(true, Some(Unsupported), None), Some(Works));
        assert_eq!(
            merge(false, Some(Unsupported), Some(Supported)),
            Some(Unsupported)
        );
        assert_eq!(merge(false, None, Some(Supported)), Some(Supported));
        assert_eq!(merge(false, None, None), None);
    }

    #[tokio::test]
    async fn adb_is_asked_once_per_phone_and_again_only_after_no_answer() {
        let support = FlexSupport::default();
        assert_eq!(support.ask_once("HW1", async { None }).await, None);
        assert_eq!(
            support
                .ask_once("HW1", async { Some(Some(FlexWire::Supported)) })
                .await,
            Some(FlexWire::Supported)
        );
        assert_eq!(
            support
                .ask_once("HW1", async { Some(Some(FlexWire::Unsupported)) })
                .await,
            Some(FlexWire::Supported)
        );
        assert_eq!(support.ask_once("HW2", async { Some(None) }).await, None);
        assert_eq!(
            support
                .ask_once("HW2", async { Some(Some(FlexWire::Supported)) })
                .await,
            None
        );
    }

    #[test]
    fn a_reached_anyflex_is_kept_per_phone() {
        let support = FlexSupport::default();
        support.reached("HW1");
        assert!(support.was_reached("HW1"));
        assert!(!support.was_reached("HW2"));
    }
}
