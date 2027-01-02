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
use tauri::{AppHandle, Emitter, Manager};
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
/// Upper bound for the `dumpsys activity activities` check.
pub const DISPLAY_CHECK_LIMIT: Duration = Duration::from_secs(2);
/// The two looks at the display after its announcement (3 s and 8 s).
pub const FIRST_DISPLAY_CHECK: Duration = Duration::from_secs(3);
pub const SECOND_DISPLAY_CHECK: Duration = Duration::from_secs(8);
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

/// What the session shows over the Flex window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FlexHomeNotice {
    Opening,
    MissingCompanion,
    Refused,
    Failed,
    Ready,
}

/// What one look at `dumpsys activity activities` saw on the display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayObservation {
    HasTask,
    NoTask,
    Unknown,
}

/// The pure decision: given what is known about the start and the two looks at
/// the display, what does the window say?
pub fn decide_home_notice(
    anyflex: bool,
    attempt: StartStatus,
    at_3s: DisplayObservation,
    at_8s: Option<DisplayObservation>,
) -> FlexHomeNotice {
    if !anyflex {
        return FlexHomeNotice::Ready;
    }
    if at_3s == DisplayObservation::HasTask {
        return FlexHomeNotice::Ready;
    }
    let Some(at_8s) = at_8s else {
        return FlexHomeNotice::Opening;
    };
    if at_8s == DisplayObservation::HasTask {
        return FlexHomeNotice::Ready;
    }
    match attempt {
        StartStatus::Idle | StartStatus::Opening => FlexHomeNotice::Opening,
        StartStatus::Started => FlexHomeNotice::Failed,
        StartStatus::Failed(StartFailure::Missing) => FlexHomeNotice::MissingCompanion,
        StartStatus::Failed(StartFailure::Refused) => FlexHomeNotice::Refused,
        StartStatus::Failed(StartFailure::Failed | StartFailure::Timeout) => FlexHomeNotice::Failed,
    }
}

/// The lines of the `Display #N` section of `dumpsys activity activities`;
/// `None` when the display is not listed.
pub fn display_lines(dump: &str, display_id: u32) -> Option<Vec<&str>> {
    let mut inside = false;
    let mut listed = false;
    let mut lines = Vec::new();
    for line in dump.lines() {
        if let Some(rest) = line.trim_start().strip_prefix("Display #") {
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            inside = digits.parse::<u32>().ok() == Some(display_id);
            listed |= inside;
        } else if !line.starts_with([' ', '\t']) && !line.is_empty() {
            // The next part of the dump starts in column 0.
            inside = false;
        } else if inside {
            lines.push(line);
        }
    }
    listed.then_some(lines)
}

/// True when `dumpsys activity activities` lists a task under `Display #N`.
pub fn display_has_task(dump: &str, display_id: u32) -> bool {
    display_lines(dump, display_id)
        .unwrap_or_default()
        .iter()
        .any(|line| {
            line.contains("Task{") || line.contains("Hist #") || line.contains("ActivityRecord{")
        })
}

/// What Home does on an AnyFlex display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomeAction {
    Focus(u32),
    Start,
    Key,
}

/// Focus the AnyFlex task that is on this display, start one when there is
/// none, and send the key when the display's tasks could not be read.
pub fn plan_home(dump: &str, display_id: u32) -> HomeAction {
    let Some(lines) = display_lines(dump, display_id) else {
        return HomeAction::Key;
    };
    lines
        .iter()
        .filter_map(|line| line.split_once("ActivityRecord{")?.1.split_once(COMPONENT))
        // `f}` marks an instance that is finishing.
        .filter(|(_, rest)| !rest.contains(" f}"))
        .find_map(|(_, rest)| {
            let task = rest.split_whitespace().next()?.strip_prefix('t')?;
            task.trim_end_matches('}').parse().ok()
        })
        .map_or(HomeAction::Start, HomeAction::Focus)
}

/// Home on an AnyFlex display. `false`: send the key as usual.
pub async fn go_home(app: &AppHandle, serial: &str, display_id: u32) -> bool {
    let dump = adb_shell(app, display_task_args(serial), DISPLAY_CHECK_LIMIT).await;
    match plan_home(&dump.unwrap_or_default(), display_id) {
        HomeAction::Key => false,
        HomeAction::Start => run_am_start(app, serial, display_id).await == StartStatus::Started,
        HomeAction::Focus(task) => {
            let task = task.to_string();
            let args = ["-s", serial, "shell", "am", "task", "focus", &task]
                .iter()
                .map(|s| s.to_string())
                .collect();
            adb_shell_status(app, args, AM_START_LIMIT)
                .await
                .is_some_and(|(ok, out)| !crate::phone_hub::apps::am_command_failed(ok, &out))
        }
    }
}

#[derive(Default)]
struct HomeState {
    /// One entry per announced display id of this session.
    displays: HashMap<u32, StartStatus>,
    notice: Option<FlexHomeNotice>,
    /// An app opened from the Phone tab is above AnyFlex: later looks stay quiet.
    app_opened: bool,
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
        let notice = if plan.enabled && plan.probe != ComponentProbe::Absent {
            FlexHomeNotice::Opening
        } else {
            FlexHomeNotice::Ready
        };
        Self {
            plan,
            state: Mutex::new(HomeState {
                displays: HashMap::new(),
                notice: Some(notice),
                app_opened: false,
            }),
            notify: Notify::new(),
        }
    }

    pub fn plan(&self) -> AnyFlexPlan {
        self.plan
    }

    pub fn notice(&self) -> FlexHomeNotice {
        self.state
            .lock()
            .ok()
            .and_then(|state| state.notice)
            .unwrap_or(FlexHomeNotice::Ready)
    }

    /// The app opened from the Phone tab is above AnyFlex now: the message goes
    /// away and later display looks must not bring one back.
    pub fn mark_app_opened(&self) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        state.app_opened = true;
        let changed = state.notice != Some(FlexHomeNotice::Ready);
        state.notice = Some(FlexHomeNotice::Ready);
        changed
    }

    /// Applies a notice from a display look unless an app already opened there.
    pub fn apply_look_notice(&self, notice: FlexHomeNotice) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if state.app_opened {
            return false;
        }
        let changed = state.notice != Some(notice);
        state.notice = Some(notice);
        changed
    }

    /// The start status of one display, if it was announced.
    pub fn display_status(&self, display_id: u32) -> Option<StartStatus> {
        self.state
            .lock()
            .ok()
            .and_then(|state| state.displays.get(&display_id).copied())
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

/// The one sentence an outer Flex window (`embedded: false`) gets through the
/// existing `mirror-notice` event. Embedded windows use the strip; Opening and
/// Ready say nothing there.
pub fn mirror_notice_text(embedded: bool, notice: FlexHomeNotice) -> Option<&'static str> {
    if embedded {
        return None;
    }
    match notice {
        FlexHomeNotice::Opening | FlexHomeNotice::Ready => None,
        FlexHomeNotice::MissingCompanion => Some(
            "AnyFlex is not on the phone: install or update the AnyLeap Companion, or choose an app from the Phone tab.",
        ),
        FlexHomeNotice::Refused => Some(
            "The phone refused to open AnyFlex on the Flex display; choose an app from the Phone tab, or use Mirror instead.",
        ),
        FlexHomeNotice::Failed => Some(
            "AnyFlex did not open on the Flex display; choose an app from the Phone tab.",
        ),
    }
}

fn notify_mirror_notice(app: &AppHandle, session_id: &str, notice: FlexHomeNotice) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let found = {
        let Ok(sessions) = state.sessions.lock() else {
            return;
        };
        sessions
            .get(session_id)
            .map(|session| (session.window.embedded, session.serial.clone()))
    };
    let Some((embedded, serial)) = found else {
        return;
    };
    let Some(text) = mirror_notice_text(embedded, notice) else {
        return;
    };
    let _ = app.emit(
        "mirror-notice",
        serde_json::json!({ "serial": serial, "text": text }),
    );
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
    if low.contains("permission")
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

pub(crate) async fn adb_shell(
    app: &AppHandle,
    args: Vec<String>,
    limit: Duration,
) -> Option<String> {
    Some(adb_shell_status(app, args, limit).await?.1)
}

/// Like [`adb_shell`], with whether adb exited with 0.
pub(crate) async fn adb_shell_status(
    app: &AppHandle,
    args: Vec<String>,
    limit: Duration,
) -> Option<(bool, String)> {
    let fut = async {
        let cmd = crate::commands::adb_cmd(app).await.ok()?;
        let out = cmd.args(args).output().await.ok()?;
        let text = format!(
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        Some((out.status.success(), text))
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

pub(crate) async fn run_am_start(app: &AppHandle, serial: &str, display_id: u32) -> StartStatus {
    match adb_shell_status(app, start_args(serial, display_id), AM_START_LIMIT).await {
        Some((ok, text)) => match classify_am_start(&text) {
            StartStatus::Started if crate::phone_hub::apps::am_command_failed(ok, &text) => {
                StartStatus::Failed(StartFailure::Failed)
            }
            status => status,
        },
        None => StartStatus::Failed(StartFailure::Timeout),
    }
}

/// The `adb` arguments for reading the tasks of the phone's displays.
pub fn display_task_args(serial: &str) -> Vec<String> {
    ["-s", serial, "shell", "dumpsys", "activity", "activities"]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

async fn check_display_task(app: &AppHandle, serial: &str, display_id: u32) -> DisplayObservation {
    let fut = async {
        let cmd = crate::commands::adb_cmd(app).await.ok()?;
        let out = cmd.args(display_task_args(serial)).output().await.ok()?;
        let text = format!(
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        Some((out.status.success(), text))
    };
    match tokio::time::timeout(DISPLAY_CHECK_LIMIT, fut).await {
        Ok(Some((_, text))) if !text.trim().is_empty() => {
            if display_has_task(&text, display_id) {
                DisplayObservation::HasTask
            } else if text.contains("Display #") {
                DisplayObservation::NoTask
            } else {
                DisplayObservation::Unknown
            }
        }
        _ => DisplayObservation::Unknown,
    }
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct FlexHomeEvent {
    session_id: String,
    state: FlexHomeNotice,
}

/// Sends the session's notice to every window.
pub fn emit_state(app: &AppHandle, session_id: &str, state: FlexHomeNotice) {
    let _ = app.emit(
        "flex-home-state",
        FlexHomeEvent {
            session_id: session_id.to_string(),
            state,
        },
    );
}

fn publish_notice(app: &AppHandle, session_id: &str, notice: FlexHomeNotice) {
    emit_state(app, session_id, notice);
    notify_mirror_notice(app, session_id, notice);
}

fn set_look_notice(
    app: &AppHandle,
    session_id: &str,
    runtime: &FlexHomeRuntime,
    notice: FlexHomeNotice,
) {
    if runtime.apply_look_notice(notice) {
        publish_notice(app, session_id, notice);
    }
}

/// After an app opened from the Phone tab on the Flex display: the message goes
/// away and later display looks leave it away.
pub fn app_opened(app: &AppHandle, session_id: &str, runtime: &FlexHomeRuntime) {
    runtime.mark_app_opened();
    publish_notice(app, session_id, FlexHomeNotice::Ready);
}

/// Current notice of a session, for a window that opened after the event.
#[tauri::command]
pub fn flex_home_state(app: AppHandle, session_id: String) -> Option<FlexHomeNotice> {
    let state = app.try_state::<AppState>()?;
    let sessions = state.sessions.lock().ok()?;
    let runtime = sessions.get(&session_id)?.flex_home.as_ref()?;
    Some(runtime.notice())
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

/// A look that found a task after AnyFlex was started. A `Ready` for the phone's own home, a
/// missing component or an app opened from the Phone tab says nothing about AnyFlex.
fn reached_anyflex(notice: FlexHomeNotice, status: Option<StartStatus>) -> bool {
    notice == FlexHomeNotice::Ready && status == Some(StartStatus::Started)
}

/// Notes that Flex works on this phone (SPEC-47 §4). Runs after the look's notice went out, so a
/// slow `am start` holds nothing back; `ready` is sent again for the views that ask on it.
async fn note_reached(
    app: &AppHandle,
    session_id: &str,
    serial: &str,
    runtime: &FlexHomeRuntime,
    display_id: u32,
    notice: FlexHomeNotice,
) {
    if notice != FlexHomeNotice::Ready {
        return;
    }
    let status = runtime
        .wait_for_display_start(display_id, AM_START_LIMIT)
        .await;
    if reached_anyflex(notice, status) {
        crate::phone_hub::flex_support::anyflex_reached(app, serial).await;
        emit_state(app, session_id, FlexHomeNotice::Ready);
    }
}

/// Called from the scrcpy event loop when `New display ... (id=N)` was read.
/// Spawns the start and the two display looks off the event loop; at most one
/// start per session and display id.
pub fn on_display_announced(app: &AppHandle, session_id: &str, display_id: u32) {
    let Some((serial, runtime)) = session_flex_home(app, session_id) else {
        return;
    };
    if !runtime.claim_display(display_id) {
        return;
    }
    let announced = tokio::time::Instant::now();
    if runtime.plan().probe == ComponentProbe::Absent {
        runtime.mark_failed(display_id, StartFailure::Missing);
    } else {
        let app_start = app.clone();
        let session_start = session_id.to_string();
        let serial_start = serial.clone();
        let runtime_start = Arc::clone(&runtime);
        tauri::async_runtime::spawn(async move {
            if !session_exists(&app_start, &session_start) {
                return;
            }
            let status = run_am_start(&app_start, &serial_start, display_id).await;
            runtime_start.finish_start(display_id, status);
        });
    }

    let app_check = app.clone();
    let session_check = session_id.to_string();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep_until(announced + FIRST_DISPLAY_CHECK).await;
        if !session_exists(&app_check, &session_check) {
            return;
        }
        let at_3s = check_display_task(&app_check, &serial, display_id).await;
        if !session_exists(&app_check, &session_check) {
            return;
        }
        let decided = decide_home_notice(true, StartStatus::Idle, at_3s, None);
        if decided != FlexHomeNotice::Opening {
            set_look_notice(&app_check, &session_check, &runtime, decided);
            note_reached(
                &app_check,
                &session_check,
                &serial,
                &runtime,
                display_id,
                decided,
            )
            .await;
            return;
        }

        tokio::time::sleep_until(announced + SECOND_DISPLAY_CHECK).await;
        if !session_exists(&app_check, &session_check) {
            return;
        }
        let at_8s = check_display_task(&app_check, &serial, display_id).await;
        if !session_exists(&app_check, &session_check) {
            return;
        }
        let attempt = runtime
            .display_status(display_id)
            .unwrap_or(StartStatus::Idle);
        let notice = decide_home_notice(true, attempt, at_3s, Some(at_8s));
        set_look_notice(&app_check, &session_check, &runtime, notice);
        note_reached(
            &app_check,
            &session_check,
            &serial,
            &runtime,
            display_id,
            notice,
        )
        .await;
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
    fn only_a_ready_look_after_a_started_anyflex_means_flex_works() {
        use FlexHomeNotice::{Failed, Opening, Ready};
        assert!(reached_anyflex(Ready, Some(StartStatus::Started)));
        for status in [
            None,
            Some(StartStatus::Opening),
            Some(StartStatus::Failed(StartFailure::Missing)),
        ] {
            assert!(!reached_anyflex(Ready, status), "{status:?}");
        }
        assert!(!reached_anyflex(Opening, Some(StartStatus::Started)));
        assert!(!reached_anyflex(Failed, Some(StartStatus::Started)));
    }

    #[test]
    fn probe_output_tells_present_absent_and_unknown() {
        // Measured on a real phone (Android 16):
        assert_eq!(
            parse_component_probe(
                "1 activities found:\ndev.anyleap.companion/.ui.flex.FlexActivity\n"
            ),
            ComponentProbe::Present
        );
        assert_eq!(
            parse_component_probe(
                "1 activities found:\nActivity #0:\npriority=0 preferredOrder=0 match=0x108000\n  dev.anyleap.companion/.ui.flex.FlexActivity\n"
            ),
            ComponentProbe::Present
        );
        assert_eq!(
            parse_component_probe("No activities found"),
            ComponentProbe::Absent
        );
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
    fn absent_component_starts_ready_and_a_look_can_still_say_missing() {
        let absent = FlexHomeRuntime::new(AnyFlexPlan {
            enabled: true,
            probe: ComponentProbe::Absent,
        });
        assert_eq!(absent.notice(), FlexHomeNotice::Ready);
        assert!(absent.apply_look_notice(FlexHomeNotice::MissingCompanion));
        assert_eq!(absent.notice(), FlexHomeNotice::MissingCompanion);

        let phone = FlexHomeRuntime::new(AnyFlexPlan {
            enabled: false,
            probe: ComponentProbe::Present,
        });
        assert_eq!(phone.notice(), FlexHomeNotice::Ready);

        let unknown = FlexHomeRuntime::new(AnyFlexPlan {
            enabled: true,
            probe: ComponentProbe::Unknown,
        });
        assert_eq!(unknown.notice(), FlexHomeNotice::Opening);
    }

    #[test]
    fn app_open_sets_ready_and_later_looks_keep_the_message_away() {
        let runtime = present_runtime();
        assert_eq!(runtime.notice(), FlexHomeNotice::Opening);
        assert!(runtime.claim_display(7));
        runtime.finish_start(7, StartStatus::Failed(StartFailure::Missing));
        assert!(runtime.apply_look_notice(FlexHomeNotice::MissingCompanion));
        assert_eq!(runtime.notice(), FlexHomeNotice::MissingCompanion);

        assert!(runtime.mark_app_opened());
        assert_eq!(runtime.notice(), FlexHomeNotice::Ready);
        assert!(!runtime.apply_look_notice(FlexHomeNotice::MissingCompanion));
        assert!(!runtime.apply_look_notice(FlexHomeNotice::Failed));
        assert_eq!(runtime.notice(), FlexHomeNotice::Ready);

        let opened_early = present_runtime();
        assert!(opened_early.mark_app_opened());
        assert!(!opened_early.mark_app_opened());
        assert_eq!(opened_early.notice(), FlexHomeNotice::Ready);
        assert!(!opened_early.apply_look_notice(FlexHomeNotice::Refused));
        assert_eq!(opened_early.notice(), FlexHomeNotice::Ready);
    }

    #[test]
    fn outer_window_gets_one_sentence_only_for_problems() {
        for state in [FlexHomeNotice::Opening, FlexHomeNotice::Ready] {
            assert!(mirror_notice_text(false, state).is_none());
            assert!(mirror_notice_text(true, state).is_none());
        }
        for state in [
            FlexHomeNotice::MissingCompanion,
            FlexHomeNotice::Refused,
            FlexHomeNotice::Failed,
        ] {
            assert!(mirror_notice_text(true, state).is_none());
            let text = mirror_notice_text(false, state).unwrap();
            assert_eq!(text.chars().filter(|c| *c == '.').count(), 1);
            assert!(!text.contains('\n'));
        }
    }

    #[test]
    fn notice_decision_reads_the_two_looks_and_the_start_result() {
        use DisplayObservation::{HasTask, NoTask, Unknown};
        // Phone's own home: always nothing.
        assert_eq!(
            decide_home_notice(
                false,
                StartStatus::Failed(StartFailure::Failed),
                NoTask,
                Some(NoTask)
            ),
            FlexHomeNotice::Ready
        );
        // While the 8 s look has not happened yet, no message yet.
        assert_eq!(
            decide_home_notice(
                true,
                StartStatus::Failed(StartFailure::Refused),
                NoTask,
                None
            ),
            FlexHomeNotice::Opening
        );
        // Any task (AnyFlex or the phone's own home) means no message.
        assert_eq!(
            decide_home_notice(
                true,
                StartStatus::Failed(StartFailure::Missing),
                HasTask,
                None
            ),
            FlexHomeNotice::Ready
        );
        assert_eq!(
            decide_home_notice(
                true,
                StartStatus::Failed(StartFailure::Missing),
                NoTask,
                Some(HasTask)
            ),
            FlexHomeNotice::Ready
        );
        // Still empty after the 8 s look: what is known decides the reason.
        assert_eq!(
            decide_home_notice(
                true,
                StartStatus::Failed(StartFailure::Missing),
                NoTask,
                Some(NoTask)
            ),
            FlexHomeNotice::MissingCompanion
        );
        assert_eq!(
            decide_home_notice(
                true,
                StartStatus::Failed(StartFailure::Refused),
                Unknown,
                Some(NoTask)
            ),
            FlexHomeNotice::Refused
        );
        assert_eq!(
            decide_home_notice(
                true,
                StartStatus::Failed(StartFailure::Failed),
                NoTask,
                Some(NoTask)
            ),
            FlexHomeNotice::Failed
        );
        assert_eq!(
            decide_home_notice(
                true,
                StartStatus::Failed(StartFailure::Timeout),
                NoTask,
                Some(NoTask)
            ),
            FlexHomeNotice::Failed
        );
        assert_eq!(
            decide_home_notice(true, StartStatus::Started, NoTask, Some(NoTask)),
            FlexHomeNotice::Failed
        );
    }

    #[test]
    fn display_task_detection_reads_display_sections() {
        // Measured on a real phone (Android 16): headings and `* Task{` lines.
        let dump = "Display #0 (activities from top to bottom):\n\
\x20\x20* Task{abc #1 type=home}\n\
Display #7 (activities from top to bottom):\n\
Display #8 (activities from top to bottom):\n\
\x20\x20* Task{def #2 type=standard}\n\
Display #12 (activities from top to bottom):\n\
\x20\x20* Hist #0: ActivityRecord{123 u0 com.example/.Main t2}\n";
        assert!(display_has_task(dump, 0));
        // An empty section followed by another display with a task stays empty.
        assert!(!display_has_task(dump, 7));
        assert!(display_has_task(dump, 8));
        assert!(display_has_task(dump, 12));
        assert!(!display_has_task(dump, 1));
        let empty = "Display #7 (activities from top to bottom):\n";
        assert!(!display_has_task(empty, 7));
        assert!(!display_has_task("", 7));
    }

    #[test]
    fn a_display_section_ends_at_the_next_unindented_line() {
        // Section layout as measured on a real phone (Android 16).
        let dump = "ACTIVITY MANAGER ACTIVITIES (dumpsys activity activities)\n\
Display #50 (activities from top to bottom):\n\
\x20 * Task{a1 #33400 type=standard}\n\
\n\
\x20   * Hist  #0: ActivityRecord{165354628 u0 pkg/.Main t33400}\n\
Display #36 (activities from top to bottom):\n\
\x20 mPreferredTopFocusableStack=null\n\
ActivityTaskSupervisor state:\n\
\x20       (fullscreen) Task{a4f0aeb #33355 type=standard A=10332:pkg}\n";
        assert!(!display_has_task(dump, 36));
        assert!(display_has_task(dump, 50));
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

    #[test]
    fn home_focuses_the_anyflex_task_of_its_own_display_only() {
        let dump = "Display #7 (activities from top to bottom):\n\
\x20\x20* Task{aa #21 type=standard}\n\
\x20\x20\x20\x20\x20\x20* Hist  #0: ActivityRecord{1 u0 app.one/.Main t21}\n\
\x20\x20* Task{bb #19 type=standard}\n\
\x20\x20\x20\x20\x20\x20* Hist  #0: ActivityRecord{2 u0 dev.anyleap.companion/.ui.flex.FlexActivity t19}\n\
Display #8 (activities from top to bottom):\n\
\x20\x20\x20\x20\x20\x20* Hist  #0: ActivityRecord{3 u0 dev.anyleap.companion/.ui.flex.FlexActivity t30}\n\
Display #9 (activities from top to bottom):\n\
\x20\x20\x20\x20\x20\x20* Hist  #1: ActivityRecord{4 u0 dev.anyleap.companion/.ui.flex.FlexActivity t40 f}\n\
\x20\x20\x20\x20\x20\x20* Hist  #0: ActivityRecord{5 u0 app.two/.Main t41}\n";
        assert_eq!(plan_home(dump, 7), HomeAction::Focus(19));
        assert_eq!(plan_home(dump, 8), HomeAction::Focus(30));
        // A finishing instance, and one on another display, do not count.
        assert_eq!(plan_home(dump, 9), HomeAction::Start);
        // A display that is not listed, or nothing read: the key as before.
        assert_eq!(plan_home(dump, 3), HomeAction::Key);
        assert_eq!(plan_home("", 7), HomeAction::Key);
    }
}
