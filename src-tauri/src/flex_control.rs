//! Session-scoped interface for managing apps, navigation, state, and load on a
//! Flex virtual display (SPEC-47).
//!
//! Callers pass a session identifier only; transport details, device
//! identifiers, display numbers, and raw system output never cross this seam.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

pub type FlexFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, FlexError>> + Send + 'a>>;

/// One app task standing directly on a Flex display.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlexTask {
    pub task: u32,
    pub package: String,
    pub front: bool,
}

/// Power and lock state relevant to a Flex session and its polling pace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlexDisplayState {
    pub display_on: Option<bool>,
    pub awake: Option<bool>,
    pub locked: Option<bool>,
}

/// Processor and memory cost of one app running in Flex.
/// `None` means the reading was unavailable and must render as "–", never 0.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlexAppLoad {
    pub package: String,
    pub cpu_percent: Option<f64>,
    pub mem_mb: Option<f64>,
}

/// Snapshot of what a Flex session costs the phone.
/// `None` values are unreadable and must render as "–", never 0.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlexLoadSample {
    pub cpu_apps_percent: Option<f64>,
    pub cpu_anyleap_percent: Option<f64>,
    pub cpu_rest_percent: Option<f64>,
    pub cpu_total_percent: Option<f64>,
    pub mem_apps_mb: Option<f64>,
    pub mem_anyleap_mb: Option<f64>,
    pub mem_rest_mb: Option<f64>,
    pub mem_free_mb: Option<f64>,
    pub mem_total_mb: Option<f64>,
    pub apps: Vec<FlexAppLoad>,
    pub anyleap_cpu_percent: Option<f64>,
    pub anyleap_mem_mb: Option<f64>,
    pub battery_level: Option<u8>,
    pub battery_current_ma: Option<i32>,
    pub temperature_c: Option<f64>,
    pub thermal_status: Option<String>,
    pub memory_warning: bool,
    pub top_memory_app: Option<String>,
}

/// Outcome of pressing All apps in the Flex taskbar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AllAppsOutcome {
    /// The launcher on the Flex display opened its app list.
    Opened,
    /// The session uses the phone's own home; the PC should open the Phone tab's app list.
    OpenPhoneApps,
}

/// Transport-independent error for Flex control operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlexError {
    SessionNotFound,
    NotFlex,
    DisplayNotReady,
    TaskGone,
    TaskChanged,
    CloseRefused,
    HomeUnavailable,
    InvalidPackage,
    Timeout,
    Unavailable(String),
}

impl std::fmt::Display for FlexError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SessionNotFound => write!(f, "This Flex session is no longer running."),
            Self::NotFlex => write!(f, "This window is not a Flex session."),
            Self::DisplayNotReady => write!(f, "The Flex display is not ready yet."),
            Self::TaskGone => write!(f, "That app is no longer open on this Flex display."),
            Self::TaskChanged => {
                write!(f, "That task changed on the phone. The list was refreshed.")
            }
            Self::CloseRefused => write!(f, "The app did not close."),
            Self::HomeUnavailable => write!(f, "Could not bring AnyFlex to the front."),
            Self::InvalidPackage => write!(f, "Invalid Android package name."),
            Self::Timeout => write!(f, "The phone did not answer in time."),
            Self::Unavailable(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for FlexError {}

/// Transport-independent control interface for a running Flex session.
pub trait FlexControl: Send + Sync {
    fn list_tasks<'a>(&'a self, session_id: &'a str) -> FlexFuture<'a, Vec<FlexTask>>;
    fn switch_task<'a>(&'a self, session_id: &'a str, task: u32) -> FlexFuture<'a, ()>;
    fn close_task<'a>(&'a self, session_id: &'a str, task: u32) -> FlexFuture<'a, Vec<FlexTask>>;
    fn open_app<'a>(&'a self, session_id: &'a str, package: &'a str) -> FlexFuture<'a, ()>;
    fn home<'a>(&'a self, session_id: &'a str) -> FlexFuture<'a, ()>;
    fn all_apps<'a>(&'a self, session_id: &'a str) -> FlexFuture<'a, AllAppsOutcome>;
    fn state<'a>(&'a self, session_id: &'a str) -> FlexFuture<'a, FlexDisplayState>;
    fn load<'a>(
        &'a self,
        session_id: &'a str,
        include_memory: bool,
    ) -> FlexFuture<'a, FlexLoadSample>;
}

/// Remembers the last task list per `session_id` so switches and closes only
/// act on a task seen in the latest list of that exact session.
#[derive(Default)]
pub struct SessionTaskCache {
    by_session: Mutex<HashMap<String, Vec<FlexTask>>>,
}

impl SessionTaskCache {
    pub fn set(&self, session_id: &str, tasks: Vec<FlexTask>) {
        if let Ok(mut map) = self.by_session.lock() {
            map.insert(session_id.to_string(), tasks);
        }
    }

    pub fn get(&self, session_id: &str) -> Option<Vec<FlexTask>> {
        self.by_session
            .lock()
            .ok()
            .and_then(|map| map.get(session_id).cloned())
    }

    pub fn find_task(&self, session_id: &str, task: u32) -> Option<FlexTask> {
        self.by_session.lock().ok().and_then(|map| {
            map.get(session_id)?
                .iter()
                .find(|entry| entry.task == task)
                .cloned()
        })
    }

    pub fn remove_session(&self, session_id: &str) {
        if let Ok(mut map) = self.by_session.lock() {
            map.remove(session_id);
        }
    }

    pub fn retain_sessions(&self, active_session_ids: &[String]) {
        if let Ok(mut map) = self.by_session.lock() {
            map.retain(|id, _| active_session_ids.iter().any(|active| active == id));
        }
    }
}

/// Validates that `task` is still present in `fresh_list` with the same package
/// as recorded in `last_list` before issuing a close.
pub fn verify_close_target(
    last_list: &[FlexTask],
    fresh_list: &[FlexTask],
    task: u32,
) -> Result<String, FlexError> {
    let expected = last_list
        .iter()
        .find(|t| t.task == task)
        .ok_or(FlexError::TaskGone)?;
    let current = fresh_list
        .iter()
        .find(|t| t.task == task)
        .ok_or(FlexError::TaskGone)?;
    if current.package != expected.package {
        return Err(FlexError::TaskChanged);
    }
    Ok(expected.package.clone())
}

/// Confirms a close by checking the task list read after the remove command.
pub fn verify_close_result(
    after_list: Vec<FlexTask>,
    task: u32,
    expected_package: &str,
) -> Result<Vec<FlexTask>, FlexError> {
    if after_list
        .iter()
        .any(|t| t.task == task && t.package == expected_package)
    {
        return Err(FlexError::CloseRefused);
    }
    Ok(after_list)
}

/// Confirms that `task` belongs to the session's last task list before switching.
pub fn verify_switch_target(last_list: &[FlexTask], task: u32) -> Result<FlexTask, FlexError> {
    last_list
        .iter()
        .find(|t| t.task == task)
        .cloned()
        .ok_or(FlexError::TaskGone)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: u32, package: &str, front: bool) -> FlexTask {
        FlexTask {
            task: id,
            package: package.to_string(),
            front,
        }
    }

    #[test]
    fn close_verification_rejects_gone_moved_or_reassigned_tasks() {
        let last = vec![task(10, "app.one", true), task(11, "app.two", false)];

        assert_eq!(
            verify_close_target(&last, &[task(11, "app.two", true)], 10),
            Err(FlexError::TaskGone)
        );
        assert_eq!(
            verify_close_target(&last, &[task(10, "app.other", true)], 10),
            Err(FlexError::TaskChanged)
        );
        assert_eq!(
            verify_close_target(&last, &last, 99),
            Err(FlexError::TaskGone)
        );
        assert_eq!(
            verify_close_target(&last, &last, 10),
            Ok("app.one".to_string())
        );
    }

    #[test]
    fn close_result_reports_refused_when_same_task_remains() {
        let after = vec![task(10, "app.one", true)];
        assert_eq!(
            verify_close_result(after.clone(), 10, "app.one"),
            Err(FlexError::CloseRefused)
        );
        // Same id reassigned to a different package means the old app closed.
        let replaced = vec![task(10, "app.other", true)];
        assert_eq!(
            verify_close_result(replaced.clone(), 10, "app.one"),
            Ok(replaced)
        );
        let empty = Vec::new();
        assert_eq!(verify_close_result(empty.clone(), 10, "app.one"), Ok(empty));
    }

    #[test]
    fn task_cache_is_isolated_by_session_id_after_in_place_restart() {
        let cache = SessionTaskCache::default();
        cache.set("flex-old", vec![task(42, "app.old", true)]);
        cache.set("flex-new", vec![task(42, "app.new", true)]);

        assert_eq!(cache.find_task("flex-old", 42).unwrap().package, "app.old");
        assert_eq!(cache.find_task("flex-new", 42).unwrap().package, "app.new");

        // A fresh session with no list yet must never inherit old session ids.
        assert_eq!(cache.find_task("flex-restarted", 42), None);
        assert_eq!(
            verify_switch_target(&cache.get("flex-restarted").unwrap_or_default(), 42),
            Err(FlexError::TaskGone)
        );

        cache.retain_sessions(&["flex-new".to_string()]);
        assert_eq!(cache.get("flex-old"), None);
        assert!(cache.get("flex-new").is_some());
    }
}
