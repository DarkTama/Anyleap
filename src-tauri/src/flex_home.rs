//! AnyFlex: the Companion's launcher of the Flex display (SPEC-46).
//!
//! The PC asks the phone once whether the activity exists, then starts it with
//! `adb shell am start` as soon as scrcpy announces the virtual display. An app
//! opened from the Phone tab waits for that start (at most 3 s) so it lands
//! above AnyFlex. Every adb call names the serial, has a time limit and runs off
//! the event loop and without a lock held.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Deserializer, Serialize};
use tauri::{AppHandle, Manager};
use tokio::sync::Notify;

use crate::state::AppState;

/// The launcher activity inside the Companion.
pub const COMPONENT: &str = "dev.anyleap.companion/.ui.flex.FlexActivity";
/// `--display <id>` target, new task and multiple task (one instance per display).
pub const START_FLAGS: &str = "0x18000000";
/// Upper bound for asking the phone whether the component exists.
pub const PROBE_LIMIT: Duration = Duration::from_secs(2);
/// Upper bound for the `am start` command.
pub const AM_START_LIMIT: Duration = Duration::from_secs(4);
/// How long an app opened from the Phone tab waits for AnyFlex to start.
pub const APP_OPEN_WAIT: Duration = Duration::from_secs(3);

/// The home of the Flex display: AnyFlex (default) or the phone's own home.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FlexHome {
    #[default]
    Anyflex,
    Phone,
}

impl<'de> Deserialize<'de> for FlexHome {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Ok(match raw.as_str() {
            "phone" => Self::Phone,
            _ => Self::Anyflex,
        })
    }
}

/// What the probe knows about the component on the phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComponentProbe {
    Present,
    Absent,
    Unknown,
}

/// What a Flex session does about AnyFlex. `enabled` is false for the phone's
/// own home; `probe` tells whether the component is on the phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnyFlexPlan {
    pub enabled: bool,
    pub probe: ComponentProbe,
}

/// Why AnyFlex did not start on a display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartFailure {
    /// The Companion is missing or too old (no component, or the phone has no such activity).
    Missing,
    /// The phone refused the start (permission / security).
    Refused,
    /// `am start` printed another error or adb could not run.
    Failed,
    /// `am start` did not answer within its time limit.
    Timeout,
}

/// Where the AnyFlex start of one display stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StartStatus {
    #[default]
    Idle,
    Opening,
    Started,
    Failed(StartFailure),
}

#[derive(Default)]
struct HomeState {
    /// One entry per announced display id of this session.
    displays: HashMap<u32, StartStatus>,
}

/// Per-session AnyFlex state: one start per display id, and a gate an app
/// launch waits on.
pub struct FlexHomeRuntime {
    plan: AnyFlexPlan,
    state: Mutex<HomeState>,
    notify: Notify,
}

impl FlexHomeRuntime {
    pub fn new(plan: AnyFlexPlan) -> Self {
        Self {
            plan,
            state: Mutex::new(HomeState::default()),
            notify: Notify::new(),
        }
    }

    pub fn plan(&self) -> AnyFlexPlan {
        self.plan
    }

    /// Claims the one AnyFlex start for `display_id` in this session.
    pub fn claim_display(&self, display_id: u32) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if state.displays.contains_key(&display_id) {
            return false;
        }
        state.displays.insert(display_id, StartStatus::Opening);
        drop(state);
        self.notify.notify_waiters();
        true
    }

    /// Records a failure that did not come from an `am start` command.
    pub fn mark_failed(&self, display_id: u32, failure: StartFailure) {
        self.finish_start(display_id, StartStatus::Failed(failure));
    }

    /// Records the end of the AnyFlex start attempt for a display.
    pub fn finish_start(&self, display_id: u32, status: StartStatus) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        state.displays.insert(display_id, status);
        drop(state);
        self.notify.notify_waiters();
    }

    /// True until every announced display's start settled, and while no display
    /// was announced yet. A stall restart must not take this start for a stall.
    pub fn is_starting(&self) -> bool {
        let Ok(state) = self.state.lock() else {
            return false;
        };
        if state.displays.is_empty() {
            return true;
        }
        state
            .displays
            .values()
            .any(|status| matches!(status, StartStatus::Opening))
    }

    /// Waits until the AnyFlex start of `display_id` settled or `limit` passed.
    /// No wait when AnyFlex is off or the component is absent.
    pub async fn wait_for_display_start(
        &self,
        display_id: u32,
        limit: Duration,
    ) -> Option<StartStatus> {
        if !self.plan.enabled || self.plan.probe == ComponentProbe::Absent {
            return None;
        }
        let deadline = tokio::time::Instant::now() + limit;
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let Ok(state) = self.state.lock() else {
                    return None;
                };
                if let Some(status) = state.displays.get(&display_id) {
                    if !matches!(status, StartStatus::Opening) {
                        return Some(*status);
                    }
                }
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return None;
            }
        }
    }
}

/// Runs `launch` after the AnyFlex start of the app's display is done, at most
/// `limit` late.
pub async fn with_home_started<T, F, Fut>(
    runtime: Option<&Arc<FlexHomeRuntime>>,
    display_id: u32,
    limit: Duration,
    launch: F,
) -> T
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = T>,
{
    if let Some(runtime) = runtime {
        let _ = runtime.wait_for_display_start(display_id, limit).await;
    }
    launch().await
}

/// True when this session may be restarted for a stall. While AnyFlex is still
/// starting on the new display, a zero frame rate is the start, not a stall.
pub fn stall_restart_allowed(app: &AppHandle, session_id: &str) -> bool {
    match session_flex_home(app, session_id) {
        Some((_, runtime)) => !runtime.is_starting(),
        None => true,
    }
}

/// Parses the output of `cmd package query-activities --brief -n <component>`.
pub fn parse_component_probe(output: &str) -> ComponentProbe {
    let trimmed = output.trim();
    if trimmed.is_empty() {
        return ComponentProbe::Unknown;
    }
    let present = trimmed.lines().map(str::trim).any(|line| {
        let low = line.to_ascii_lowercase();
        line.contains("dev.anyleap.companion")
            && line.contains("FlexActivity")
            && !low.contains("does not exist")
            && !low.contains("error:")
            && !low.contains("exception")
    });
    if present {
        return ComponentProbe::Present;
    }
    let low = trimmed.to_ascii_lowercase();
    if low.contains("0 activities found")
        || low.contains("no activities found")
        || low.contains("does not exist")
        || low.contains("unable to find explicit activity class")
    {
        return ComponentProbe::Absent;
    }
    ComponentProbe::Unknown
}

/// Classifies what `am start` said. An empty error list is success even when
/// adb exits 0 after printing an error.
pub fn classify_am_start(output: &str) -> StartStatus {
    if !crate::phone_hub::apps::am_start_failed(output) && !output.contains("No activities found") {
        return StartStatus::Started;
    }
    let low = output.to_ascii_lowercase();
    if low.contains("permission denial")
        || low.contains("securityexception")
        || low.contains("requires android.permission")
        || low.contains("not exported")
    {
        StartStatus::Failed(StartFailure::Refused)
    } else if low.contains("does not exist")
        || low.contains("unable to find explicit activity class")
    {
        StartStatus::Failed(StartFailure::Missing)
    } else {
        StartStatus::Failed(StartFailure::Failed)
    }
}

/// The `adb` arguments for asking the phone whether the component exists.
pub fn probe_args(serial: &str) -> Vec<String> {
    [
        "-s",
        serial,
        "shell",
        "cmd",
        "package",
        "query-activities",
        "--brief",
        "-n",
        COMPONENT,
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// The `adb` arguments for starting AnyFlex on a display.
pub fn start_args(serial: &str, display_id: u32) -> Vec<String> {
    [
        "-s",
        serial,
        "shell",
        "am",
        "start",
        "--display",
        &display_id.to_string(),
        "-f",
        START_FLAGS,
        "-n",
        COMPONENT,
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

async fn adb_shell(app: &AppHandle, args: Vec<String>, limit: Duration) -> Option<String> {
    let fut = async {
        let cmd = crate::commands::adb_cmd(app).await.ok()?;
        let out = cmd.args(args).output().await.ok()?;
        Some(format!(
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ))
    };
    tokio::time::timeout(limit, fut).await.ok().flatten()
}

/// Asks the phone whether the AnyFlex component exists, bounded to 2 s.
pub async fn probe_component(app: &AppHandle, serial: &str) -> ComponentProbe {
    match adb_shell(app, probe_args(serial), PROBE_LIMIT).await {
        Some(text) => parse_component_probe(&text),
        None => ComponentProbe::Unknown,
    }
}

async fn run_am_start(app: &AppHandle, serial: &str, display_id: u32) -> StartStatus {
    match adb_shell(app, start_args(serial, display_id), AM_START_LIMIT).await {
        Some(text) => classify_am_start(&text),
        None => StartStatus::Failed(StartFailure::Timeout),
    }
}

fn session_flex_home(app: &AppHandle, session_id: &str) -> Option<(String, Arc<FlexHomeRuntime>)> {
    let state = app.try_state::<AppState>()?;
    let map = state.sessions.lock().ok()?;
    let session = map.get(session_id)?;
    let runtime = session.flex_home.clone()?;
    Some((session.serial.clone(), runtime))
}

fn session_exists(app: &AppHandle, session_id: &str) -> bool {
    app.try_state::<AppState>()
        .and_then(|state| {
            state
                .sessions
                .lock()
                .ok()
                .map(|map| map.contains_key(session_id))
        })
        .unwrap_or(false)
}

/// Called from the scrcpy event loop when `New display ... (id=N)` was read.
/// Spawns the start off the event loop; at most one start per session and display id.
pub fn on_display_announced(app: &AppHandle, session_id: &str, display_id: u32) {
    let Some((serial, runtime)) = session_flex_home(app, session_id) else {
        return;
    };
    if !runtime.claim_display(display_id) {
        return;
    }
    if runtime.plan().probe == ComponentProbe::Absent {
        runtime.mark_failed(display_id, StartFailure::Missing);
        return;
    }
    let app = app.clone();
    let session_id = session_id.to_string();
    tauri::async_runtime::spawn(async move {
        if !session_exists(&app, &session_id) {
            return;
        }
        let status = run_am_start(&app, &serial, display_id).await;
        runtime.finish_start(display_id, status);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn present_runtime() -> Arc<FlexHomeRuntime> {
        Arc::new(FlexHomeRuntime::new(AnyFlexPlan {
            enabled: true,
            probe: ComponentProbe::Present,
        }))
    }

    #[test]
    fn probe_output_tells_present_absent_and_unknown() {
        assert_eq!(
            parse_component_probe(
                "priority=0 preferredOrder=0 match=0x108000\n  dev.anyleap.companion/.ui.flex.FlexActivity\n"
            ),
            ComponentProbe::Present
        );
        assert_eq!(
            parse_component_probe("0 activities found:\n"),
            ComponentProbe::Absent
        );
        assert_eq!(
            parse_component_probe("Error: Activity class {dev.anyleap.companion/.ui.flex.FlexActivity} does not exist."),
            ComponentProbe::Absent
        );
        assert_eq!(parse_component_probe(""), ComponentProbe::Unknown);
        assert_eq!(
            parse_component_probe("SecurityException: Permission Denial"),
            ComponentProbe::Unknown
        );
    }

    #[test]
    fn probe_and_start_commands_name_the_serial_and_component() {
        let probe = probe_args("SER1");
        assert_eq!(&probe[..2], ["-s", "SER1"]);
        assert!(probe.contains(&"query-activities".to_string()));
        assert!(probe.contains(&COMPONENT.to_string()));

        let start = start_args("SER1", 42);
        assert_eq!(&start[..2], ["-s", "SER1"]);
        assert_eq!(
            &start[2..],
            [
                "shell",
                "am",
                "start",
                "--display",
                "42",
                "-f",
                "0x18000000",
                "-n",
                "dev.anyleap.companion/.ui.flex.FlexActivity",
            ]
        );
    }

    #[test]
    fn am_start_output_keeps_success_and_classifies_failures() {
        assert_eq!(
            classify_am_start("Starting: Intent { cmp=dev.anyleap.companion/.ui.flex.FlexActivity }\nWarning: Activity not started, intent has been delivered to currently running top-most instance."),
            StartStatus::Started
        );
        assert_eq!(
            classify_am_start("Error: Activity class {dev.anyleap.companion/.ui.flex.FlexActivity} does not exist."),
            StartStatus::Failed(StartFailure::Missing)
        );
        assert_eq!(
            classify_am_start("java.lang.SecurityException: Permission Denial: starting Intent requires android.permission.INJECT_EVENTS"),
            StartStatus::Failed(StartFailure::Refused)
        );
        assert_eq!(
            classify_am_start("Error: something else"),
            StartStatus::Failed(StartFailure::Failed)
        );
    }

    #[test]
    fn one_start_per_display_per_session_and_a_new_session_starts_again() {
        let runtime = present_runtime();
        assert!(runtime.claim_display(7));
        assert!(!runtime.claim_display(7));
        assert!(runtime.claim_display(8));

        // A restart creates a new session runtime with the same plan.
        let restarted = FlexHomeRuntime::new(runtime.plan());
        assert!(restarted.claim_display(7));
    }

    #[test]
    fn stall_restart_waits_until_the_anyflex_start_settles() {
        let runtime = present_runtime();
        assert!(runtime.is_starting());
        assert!(runtime.claim_display(7));
        assert!(runtime.is_starting());
        runtime.finish_start(7, StartStatus::Started);
        assert!(!runtime.is_starting());

        let failed = present_runtime();
        assert!(failed.claim_display(9));
        failed.mark_failed(9, StartFailure::Missing);
        assert!(!failed.is_starting());
    }

    #[tokio::test]
    async fn app_launch_waits_for_anyflex_start_of_its_display() {
        let runtime = present_runtime();
        let order = Arc::new(Mutex::new(Vec::<&'static str>::new()));
        let rt = Arc::clone(&runtime);
        let log = Arc::clone(&order);
        let waiter = tokio::spawn(async move {
            with_home_started(Some(&rt), 7, APP_OPEN_WAIT, || async {
                log.lock().unwrap().push("app");
                Ok::<(), String>(())
            })
            .await
            .unwrap();
        });

        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(order.lock().unwrap().is_empty());

        assert!(runtime.claim_display(7));
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(
            order.lock().unwrap().is_empty(),
            "the app must wait while am start is in flight"
        );

        order.lock().unwrap().push("anyflex");
        runtime.finish_start(7, StartStatus::Started);
        waiter.await.unwrap();
        assert_eq!(*order.lock().unwrap(), vec!["anyflex", "app"]);
    }

    #[tokio::test]
    async fn app_launch_goes_on_after_the_wait_limit() {
        let runtime = present_runtime();
        let order = Arc::new(Mutex::new(Vec::<&'static str>::new()));
        let rt = Arc::clone(&runtime);
        let log = Arc::clone(&order);
        with_home_started(Some(&rt), 7, Duration::from_millis(30), || async {
            log.lock().unwrap().push("app");
        })
        .await;
        assert_eq!(*order.lock().unwrap(), vec!["app"]);
    }

    #[tokio::test]
    async fn no_wait_without_anyflex_or_without_the_component() {
        let absent = Arc::new(FlexHomeRuntime::new(AnyFlexPlan {
            enabled: true,
            probe: ComponentProbe::Absent,
        }));
        assert_eq!(
            absent
                .wait_for_display_start(7, Duration::from_millis(30))
                .await,
            None
        );
        let phone = Arc::new(FlexHomeRuntime::new(AnyFlexPlan {
            enabled: false,
            probe: ComponentProbe::Unknown,
        }));
        assert_eq!(
            phone
                .wait_for_display_start(7, Duration::from_millis(30))
                .await,
            None
        );
    }
}
