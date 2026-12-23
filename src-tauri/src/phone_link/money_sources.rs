//! The phone's Money sources as the desktop shows and changes them (SPEC-35 Phase 3).
//! Package names, labels and amounts are never logged.

use super::money::covered_packages;
use super::notifs::{ACTION_TIMEOUT, NOT_CONNECTED, NO_ANSWER};
use super::{state, PhoneLink};
use anyleap_proto::money::types::MoneySourceConfig;
use anyleap_proto::notif::ActionResult;
use anyleap_proto::phone::PhoneMsg;
use serde::Serialize;
use std::collections::HashSet;
use std::time::Duration;

/// One app with Money sources, as in the phone's last `MoneyConfig`.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MoneySourcesApp {
    pub package: String,
    pub label: String,
    pub sources: Vec<MoneySourceConfig>,
}

/// An app installed on the phone, to add a source to.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PhoneApp {
    pub package: String,
    pub label: String,
}

/// What the Money sources card shows.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PhoneMoneySources {
    pub apps: Vec<MoneySourcesApp>,
    pub phone_apps: Vec<PhoneApp>,
    pub capture_on: bool,
    /// This PC may change the sources. `false` while the phone is offline.
    pub can_manage: bool,
    pub connected: bool,
}

/// How a copy of this PC's sources to the phone went.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CopyReport {
    /// Apps whose sources the phone took.
    pub copied: usize,
    /// Apps of this PC that the phone does not have (packages).
    pub missing: Vec<String>,
    /// Why it stopped before the end, if it did.
    pub stopped: Option<String>,
}

const NOT_ALLOWED: &str = "Turn on May manage settings for this PC on the phone first";
const TOO_OLD: &str =
    "This phone's Companion is too old for Money sources. Update it on the phone.";

impl PhoneLink {
    /// The Money sources of the phone behind `serial` from its last `MoneyConfig`, also while
    /// its Companion is offline. `None`: not a paired phone, or it has sent no Money
    /// settings (a Companion too old for Money never does).
    pub(crate) fn money_sources(&self, serial: &str) -> Option<PhoneMoneySources> {
        let phone = self.phone_for(serial)?;
        let id = phone.device_id.clone();
        let cfg = self.with_vault(|v| v.money_config_of(&id)).flatten()?;
        let list = self.forwarding.get(&phone.device_id).unwrap_or_default();
        let label_of = |package: &str| {
            list.iter()
                .find(|a| a.package == package)
                .map_or_else(|| package.to_string(), |a| a.label.clone())
        };
        let apps = cfg
            .apps
            .iter()
            .filter(|a| !a.sources.is_empty())
            .map(|a| MoneySourcesApp {
                package: a.package.clone(),
                label: label_of(&a.package),
                sources: a.sources.clone(),
            })
            .collect();
        let can_manage = phone.connected
            && self
                .live
                .lock()
                .unwrap()
                .phones
                .get(&phone.device_id)
                .is_some_and(|p| p.can_manage);
        Some(PhoneMoneySources {
            apps,
            phone_apps: list
                .iter()
                .map(|a| PhoneApp {
                    package: a.package.clone(),
                    label: a.label.clone(),
                })
                .collect(),
            capture_on: cfg.capture_on,
            can_manage,
            connected: phone.connected,
        })
    }

    /// Replace the sources of one app on the phone. Nothing is stored here: the phone's next
    /// `MoneyConfig` changes what the card shows.
    pub(crate) async fn set_money_sources(
        &self,
        serial: &str,
        package: &str,
        sources: Vec<MoneySourceConfig>,
        wait: Duration,
    ) -> Result<(), String> {
        let device_id = self.connected_device_for(serial).ok_or(NOT_CONNECTED)?;
        if !self.has_money(&device_id) {
            return Err(TOO_OLD.to_string());
        }
        let ids: HashSet<&str> = sources.iter().map(|s| s.id.as_str()).collect();
        if ids.len() != sources.len() || ids.contains("") {
            return Err("Each Money source needs its own name".to_string());
        }
        let package = package.to_string();
        let request = |id| PhoneMsg::SetMoneySources {
            id,
            package,
            sources,
        };
        Err(match self.ask_answered(&device_id, request, wait).await? {
            Some(ActionResult::Ok) => return Ok(()),
            Some(ActionResult::NotAllowed) => NOT_ALLOWED,
            Some(ActionResult::Gone) => "This app is no longer on the phone",
            // The phone answered and could not save it; `NeedsUser` is not expected here.
            Some(ActionResult::Failed | ActionResult::NeedsUser) => "The phone could not save it",
            None => NO_ANSWER,
        }
        .to_string())
    }

    /// Give the phone the Money sources of the apps this PC has them for and the phone does
    /// not read yet, one app after another. Stops at the first app the phone does not take
    /// and says why; a second call adds what is left. Nothing is deleted on this PC.
    pub(crate) async fn copy_money_sources(
        &self,
        serial: &str,
        wait: Duration,
    ) -> Result<CopyReport, String> {
        self.connected_device_for(serial).ok_or(NOT_CONNECTED)?;
        let view = self.money_sources(serial).ok_or(TOO_OLD)?;
        if !view.can_manage {
            return Err(NOT_ALLOWED.to_string());
        }
        let mut own: Vec<(String, Vec<MoneySourceConfig>)> = self
            .with_vault(|v| {
                v.config()
                    .per_app
                    .iter()
                    .filter(|(_, p)| !p.money_sources.is_empty())
                    .map(|(pkg, p)| (pkg.clone(), p.money_sources.clone()))
                    .collect()
            })
            .unwrap_or_default();
        own.sort_by(|a, b| a.0.cmp(&b.0));
        let reads: HashSet<&str> = view.apps.iter().map(|a| a.package.as_str()).collect();
        let installed: HashSet<&str> = view.phone_apps.iter().map(|a| a.package.as_str()).collect();
        let (copy, lacks): (Vec<_>, Vec<_>) = own
            .into_iter()
            .filter(|(pkg, _)| !reads.contains(pkg.as_str()))
            .partition(|(pkg, _)| installed.contains(pkg.as_str()));
        let mut report = CopyReport {
            copied: 0,
            missing: lacks.into_iter().map(|(pkg, _)| pkg).collect(),
            stopped: None,
        };
        for (package, sources) in copy {
            match self
                .set_money_sources(serial, &package, sources, wait)
                .await
            {
                Ok(()) => report.copied += 1,
                Err(why) => {
                    report.stopped = Some(why);
                    break;
                }
            }
        }
        Ok(report)
    }

    /// The apps the connected phones read for Money now: this PC leaves them to the phones.
    pub(crate) fn money_covered(&self) -> Vec<String> {
        let mut covered = HashSet::new();
        for status in self.phones().into_iter().filter(|s| s.connected) {
            let id = status.phone.device_id;
            if let Some(Some(cfg)) = self.with_vault(|v| v.money_config_of(&id)) {
                covered.extend(covered_packages(&cfg));
            }
        }
        let mut list: Vec<String> = covered.into_iter().collect();
        list.sort();
        list
    }
}

#[tauri::command]
pub async fn phone_link_money_sources(
    app: tauri::AppHandle,
    serial: String,
) -> Option<PhoneMoneySources> {
    // It takes the vault lock, which one batch can hold for over a second.
    tauri::async_runtime::spawn_blocking(move || state(&app).ok()?.money_sources(&serial))
        .await
        .ok()
        .flatten()
}

#[tauri::command]
pub async fn phone_link_set_money_sources(
    app: tauri::AppHandle,
    serial: String,
    package: String,
    sources: Vec<MoneySourceConfig>,
) -> Result<(), String> {
    state(&app)?
        .set_money_sources(&serial, &package, sources, ACTION_TIMEOUT)
        .await
}

#[tauri::command]
pub async fn phone_link_copy_money_sources(
    app: tauri::AppHandle,
    serial: String,
) -> Result<CopyReport, String> {
    state(&app)?
        .copy_money_sources(&serial, ACTION_TIMEOUT)
        .await
}

#[tauri::command]
pub async fn phone_link_money_covered(app: tauri::AppHandle) -> Vec<String> {
    tauri::async_runtime::spawn_blocking(move || {
        state(&app).map(|l| l.money_covered()).unwrap_or_default()
    })
    .await
    .unwrap_or_default()
}
