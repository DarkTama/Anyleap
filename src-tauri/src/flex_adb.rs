//! Transport backend for [`crate::flex_control::FlexControl`].
//!
//! Uses `dumpsys activity activities` and `am` / `input` shell commands. All
//! serial numbers, display ids, and dump text stay inside this module.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager};

use crate::flex_control::{
    verify_close_result, verify_close_target, verify_switch_target, AllAppsOutcome, FlexControl,
    FlexError, FlexFuture, FlexLoadSample, FlexTask, SessionTaskCache,
};
use crate::flex_home::{
    adb_shell, adb_shell_status, display_lines, display_task_args, plan_home, run_am_start,
    ComponentProbe, HomeAction, StartStatus, AM_START_LIMIT, COMPONENT, DISPLAY_CHECK_LIMIT,
};
use crate::phone_hub::apps::{am_command_failed, validate_app_package};
use crate::state::AppState;

/// How long one `dumpsys activity activities` read may be shared between the
/// orientation watch and the Flex taskbar.
pub const ACTIVITY_DUMP_TTL: Duration = Duration::from_millis(1000);
/// `KEYCODE_MENU`: AnyFlex opens its app list on Menu and never closes it.
pub const KEYCODE_MENU: u32 = 82;
/// How long to wait for AnyFlex to appear on top after focusing or starting it.
const ALL_APPS_FRONT_WAIT: Duration = Duration::from_secs(2);
const ALL_APPS_POLL_STEP: Duration = Duration::from_millis(150);

/// Parsed task metadata used internally by the taskbar and load collector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedTask {
    pub task: u32,
    pub package: String,
    pub front: bool,
    pub is_anyflex: bool,
    pub is_home: bool,
    pub process_name: Option<String>,
    pub uid: Option<u32>,
}

/// Snapshot of a display section read from `dumpsys activity activities`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DisplayTasksDump {
    /// All non-finishing direct root tasks in top-to-bottom order (includes AnyFlex and home).
    pub root_tasks: Vec<ParsedTask>,
}

impl DisplayTasksDump {
    /// Open app tasks for the taskbar, in the order opened (ascending task id),
    /// excluding AnyFlex and the phone's own launcher.
    pub fn taskbar_tasks(&self) -> Vec<FlexTask> {
        let mut apps: Vec<FlexTask> = self
            .root_tasks
            .iter()
            .filter(|t| !t.is_anyflex && !t.is_home)
            .map(|t| FlexTask {
                task: t.task,
                package: t.package.clone(),
                front: t.front,
            })
            .collect();
        apps.sort_by_key(|t| t.task);
        apps
    }

    /// True when the top non-finishing direct root task on this display is AnyFlex.
    pub fn anyflex_in_front(&self) -> bool {
        self.root_tasks
            .iter()
            .find(|t| t.front)
            .is_some_and(|t| t.is_anyflex)
    }
}

fn line_indent(line: &str) -> usize {
    line.bytes()
        .take_while(|b| *b == b' ' || *b == b'\t')
        .count()
}

fn parse_task_header(trimmed: &str) -> Option<(u32, bool)> {
    let body = trimmed.strip_prefix("* ").unwrap_or(trimmed);
    let inner = body.strip_prefix("Task{")?;
    let (_, after_hash) = inner.split_once('#')?;
    let digits: String = after_hash
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    let task_id = digits.parse::<u32>().ok()?;
    let is_home = inner.contains("type=home");
    Some((task_id, is_home))
}

fn parse_activity_record(line: &str) -> Option<(String, String, Option<u32>, bool)> {
    let (_, after_brace) = line.split_once("ActivityRecord{")?;
    let finishing = after_brace.contains(" f}");
    let mut component = None;
    let mut task_id = None;
    for tok in after_brace.split_whitespace() {
        let clean = tok.trim_end_matches('}');
        if component.is_none() {
            if let Some((pkg, act)) = clean.split_once('/') {
                // The name goes on to shell scripts and the page: valid ones only.
                if !act.is_empty() && validate_app_package(pkg).is_ok() {
                    component = Some((pkg.to_string(), clean.to_string()));
                }
            }
        } else if task_id.is_none() {
            if let Some(id_str) = clean.strip_prefix('t') {
                if !id_str.is_empty() && id_str.bytes().all(|b| b.is_ascii_digit()) {
                    task_id = id_str.parse::<u32>().ok();
                }
            }
        }
    }
    let (package, comp) = component?;
    Some((package, comp, task_id, finishing))
}

/// Parses Android UID tags such as `u0a332`, `u0_a332`, `u10a15`, or numeric `1000`.
pub(crate) fn parse_android_uid_tag(tag: &str) -> Option<u32> {
    let clean = tag.trim().trim_end_matches('}');
    if clean.is_empty() {
        return None;
    }
    if clean.bytes().all(|b| b.is_ascii_digit()) {
        return clean.parse::<u32>().ok();
    }
    let rest = clean.strip_prefix('u')?;
    let user_digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    let user_id = user_digits.parse::<u32>().ok()?;
    let suffix = rest[user_digits.len()..].trim_start_matches('_');
    // Android prints appId 10000 + n as `a<n>` and isolated 99000 + n as `i<n>`.
    let (base, number) = match (suffix.strip_prefix('a'), suffix.strip_prefix('i')) {
        (Some(n), _) => (10_000u32, n),
        (None, Some(n)) => (99_000u32, n),
        (None, None) => return None,
    };
    let app_id = base.checked_add(number.parse::<u32>().ok()?)?;
    // Past the user's range it would read as another user's shared system uid.
    if app_id >= 100_000 {
        return None;
    }
    user_id.checked_mul(100_000)?.checked_add(app_id)
}

fn parse_process_record(trimmed: &str) -> Option<(String, Option<u32>)> {
    let (_, after) = trimmed.split_once("ProcessRecord{")?;
    // Format: ProcessRecord{<hash> <pid>:<process>/<uid_tag>}
    for tok in after.split_whitespace() {
        if let Some((left, right)) = tok.split_once('/') {
            let proc_name = left.split_once(':').map(|(_, p)| p).unwrap_or(left).trim();
            if !proc_name.is_empty() {
                let uid = parse_android_uid_tag(right);
                return Some((proc_name.to_string(), uid));
            }
        }
    }
    None
}

/// Parses direct root tasks in the `Display #display_id` section of
/// `dumpsys activity activities`.
///
/// - Task id comes from the `Task{` line (never the affinity name on that line).
/// - Package comes from the task's own `* Hist` line (never `ResumedActivity`).
/// - Nested child tasks are ignored because only direct root tasks can be closed.
///
/// Returns `None` when `Display #display_id` is absent from the dump.
pub(crate) fn parse_display_tasks(dump: &str, display_id: u32) -> Option<DisplayTasksDump> {
    let lines = display_lines(dump, display_id)?;
    let mut task_indents: Vec<usize> = Vec::new();
    let mut root_tasks: Vec<ParsedTask> = Vec::new();
    let mut current_root: Option<CurrentRoot> = None;
    let mut roots_seen = 0usize;

    struct CurrentRoot {
        task: u32,
        is_home: bool,
        is_top: bool,
        package: Option<String>,
        is_anyflex: bool,
        process_name: Option<String>,
        uid: Option<u32>,
    }

    let flush_root = |cur: &mut Option<CurrentRoot>, out: &mut Vec<ParsedTask>| {
        if let Some(root) = cur.take() {
            if let Some(package) = root.package {
                out.push(ParsedTask {
                    task: root.task,
                    package,
                    // Only the top root task can be in front, listed or not.
                    front: root.is_top,
                    is_anyflex: root.is_anyflex,
                    is_home: root.is_home,
                    process_name: root.process_name,
                    uid: root.uid,
                });
            }
        }
    };

    for line in lines {
        let trimmed = line.trim_start();
        if trimmed.is_empty() {
            continue;
        }
        // Explicitly never read ResumedActivity lines (they can name another display's app).
        if trimmed.starts_with("ResumedActivity:")
            || trimmed.starts_with("topResumedActivity=")
            || trimmed.starts_with("mResumedActivity:")
        {
            continue;
        }
        let indent = line_indent(line);

        if let Some((task_id, is_home)) = parse_task_header(trimmed) {
            while task_indents.last().is_some_and(|&top| top >= indent) {
                task_indents.pop();
                if task_indents.is_empty() {
                    flush_root(&mut current_root, &mut root_tasks);
                }
            }
            if task_indents.is_empty() {
                current_root = Some(CurrentRoot {
                    task: task_id,
                    is_home,
                    is_top: roots_seen == 0,
                    package: None,
                    is_anyflex: false,
                    process_name: None,
                    uid: None,
                });
                roots_seen += 1;
            }
            task_indents.push(indent);
            continue;
        }

        // Only read `* Hist` and `ProcessRecord` belonging directly to the root task.
        if task_indents.len() == 1 {
            if let Some(ref mut root) = current_root {
                if trimmed.starts_with("* Hist") {
                    if let Some((pkg, comp, rec_task, finishing)) = parse_activity_record(trimmed) {
                        if !finishing
                            && rec_task.is_none_or(|tid| tid == root.task)
                            && root.package.is_none()
                        {
                            root.package = Some(pkg);
                            root.is_anyflex = comp == COMPONENT;
                        }
                    }
                } else if root.process_name.is_none() && trimmed.contains("ProcessRecord{") {
                    if let Some((proc_name, uid)) = parse_process_record(trimmed) {
                        root.process_name = Some(proc_name);
                        root.uid = uid;
                    }
                }
            }
        }
    }

    flush_root(&mut current_root, &mut root_tasks);
    Some(DisplayTasksDump { root_tasks })
}

pub(crate) fn is_anyflex_in_front(dump: &str, display_id: u32) -> bool {
    parse_display_tasks(dump, display_id).is_some_and(|d| d.anyflex_in_front())
}

pub(crate) fn focus_task_args(serial: &str, task: u32) -> Vec<String> {
    ["-s", serial, "shell", "am", "task", "focus"]
        .into_iter()
        .map(String::from)
        .chain(std::iter::once(task.to_string()))
        .collect()
}

pub(crate) fn remove_task_args(serial: &str, task: u32) -> Vec<String> {
    ["-s", serial, "shell", "am", "stack", "remove"]
        .into_iter()
        .map(String::from)
        .chain(std::iter::once(task.to_string()))
        .collect()
}

pub(crate) fn menu_key_args(serial: &str, display_id: u32) -> Vec<String> {
    crate::commands::keyevent_args(serial, KEYCODE_MENU, Some(display_id))
}

#[derive(Default)]
struct CacheSlot {
    /// A read that began at or before this saw the phone before a command.
    invalidated_at: Option<Instant>,
    /// When the read began, and what it got.
    dump: Option<(Instant, String)>,
}

#[derive(Default)]
pub(crate) struct ActivityDumpCache {
    by_serial: Mutex<HashMap<String, CacheSlot>>,
}

impl ActivityDumpCache {
    pub fn get_fresh(&self, serial: &str, now: Instant, ttl: Duration) -> Option<String> {
        let map = self.by_serial.lock().ok()?;
        let (started, text) = map.get(serial)?.dump.as_ref()?;
        (now.saturating_duration_since(*started) < ttl).then(|| text.clone())
    }

    /// Stores a read that began at `started`, unless it is older than what is known.
    pub fn put(&self, serial: &str, started: Instant, text: String) {
        if let Ok(mut map) = self.by_serial.lock() {
            let slot = map.entry(serial.to_string()).or_default();
            if slot.invalidated_at.is_some_and(|at| started <= at)
                || slot
                    .dump
                    .as_ref()
                    .is_some_and(|(other, _)| *other > started)
            {
                return;
            }
            slot.dump = Some((started, text));
        }
    }

    pub fn invalidate(&self, serial: &str, now: Instant) {
        if let Ok(mut map) = self.by_serial.lock() {
            let slot = map.entry(serial.to_string()).or_default();
            slot.invalidated_at = Some(now);
            slot.dump = None;
        }
    }
}

/// Shared helper for synchronous callers (such as the orientation watch thread)
/// that want to reuse the cached activity dump read.
#[cfg(windows)]
pub(crate) fn read_activity_dump_shared_blocking(
    app: &AppHandle,
    serial: &str,
    force_fresh: bool,
) -> Option<String> {
    tauri::async_runtime::block_on(read_activity_dump_shared(app, serial, force_fresh))
}

/// Drops any cached activity dump for `serial` after a command changes what is in front.
pub(crate) fn invalidate_activity_dump(serial: &str) {
    dump_cache().invalidate(serial, Instant::now());
}

fn dump_cache() -> &'static ActivityDumpCache {
    static CACHE: OnceLock<ActivityDumpCache> = OnceLock::new();
    CACHE.get_or_init(ActivityDumpCache::default)
}

fn task_cache() -> &'static SessionTaskCache {
    static CACHE: OnceLock<SessionTaskCache> = OnceLock::new();
    CACHE.get_or_init(SessionTaskCache::default)
}

/// Reads `dumpsys activity activities` for `serial`, sharing one read across
/// callers within [`ACTIVITY_DUMP_TTL`] unless `force_fresh` is true.
pub(crate) async fn read_activity_dump_shared(
    app: &AppHandle,
    serial: &str,
    force_fresh: bool,
) -> Option<String> {
    if !force_fresh {
        if let Some(cached) = dump_cache().get_fresh(serial, Instant::now(), ACTIVITY_DUMP_TTL) {
            return Some(cached);
        }
    }
    let started = Instant::now();
    let text = adb_shell(app, display_task_args(serial), DISPLAY_CHECK_LIMIT).await?;
    if text.trim().is_empty() {
        return None;
    }
    dump_cache().put(serial, started, text.clone());
    Some(text)
}

/// Resolves a running Flex session by its `session_id` alone.
pub(crate) struct ResolvedFlexSession {
    pub serial: String,
    pub display_id: u32,
    pub anyflex_enabled: bool,
    pub component_present: bool,
}

/// True only for a Flex window session, never for a mirror or a single app window.
pub(crate) fn is_flex_taskbar_session(args: &[String]) -> bool {
    crate::flex_watch::is_flex_session(args)
}

fn resolve_flex_session(
    app: &AppHandle,
    session_id: &str,
) -> Result<ResolvedFlexSession, FlexError> {
    let state = app
        .try_state::<AppState>()
        .ok_or(FlexError::SessionNotFound)?;
    let sessions = state
        .sessions
        .lock()
        .map_err(|_| FlexError::Unavailable("Session state unavailable.".into()))?;
    let session = sessions.get(session_id).ok_or(FlexError::SessionNotFound)?;
    if !is_flex_taskbar_session(&session.args) {
        return Err(FlexError::NotFlex);
    }
    let display_id = session.display_id.ok_or(FlexError::DisplayNotReady)?;
    let plan = session.flex_home.as_ref().map(|rt| rt.plan());
    let anyflex_enabled = plan.is_some_and(|p| p.enabled);
    let component_present = plan.is_some_and(|p| p.probe != ComponentProbe::Absent);
    Ok(ResolvedFlexSession {
        serial: session.serial.clone(),
        display_id,
        anyflex_enabled,
        component_present,
    })
}

async fn focus_or_start_anyflex(
    app: &AppHandle,
    serial: &str,
    display_id: u32,
) -> Result<bool, FlexError> {
    let dump = read_activity_dump_shared(app, serial, true)
        .await
        .ok_or(FlexError::Timeout)?;
    match plan_home(&dump, display_id) {
        HomeAction::Key => Ok(false),
        HomeAction::Start => {
            Ok(run_am_start(app, serial, display_id).await == StartStatus::Started)
        }
        HomeAction::Focus(task) => {
            let (ok, out) = adb_shell_status(app, focus_task_args(serial, task), AM_START_LIMIT)
                .await
                .ok_or(FlexError::Timeout)?;
            Ok(!am_command_failed(ok, &out))
        }
    }
}

/// Core pure decision for All apps: when AnyFlex is not active, open the Phone
/// tab's list; otherwise focus AnyFlex, verify it is on top, and only then send
/// Menu to the session's display.
pub(crate) async fn run_all_apps_flow<BringFront, BFut, ReadDump, RFut, SendMenu, SFut>(
    anyflex_active: bool,
    bring_front: BringFront,
    mut read_dump: ReadDump,
    send_menu: SendMenu,
    display_id: u32,
    wait_limit: Duration,
    poll_step: Duration,
) -> Result<AllAppsOutcome, FlexError>
where
    BringFront: FnOnce() -> BFut,
    BFut: std::future::Future<Output = Result<bool, FlexError>>,
    ReadDump: FnMut() -> RFut,
    RFut: std::future::Future<Output = Option<String>>,
    SendMenu: FnOnce() -> SFut,
    SFut: std::future::Future<Output = Result<(), FlexError>>,
{
    if !anyflex_active {
        return Ok(AllAppsOutcome::OpenPhoneApps);
    }
    if !bring_front().await? {
        return Err(FlexError::HomeUnavailable);
    }
    let deadline = tokio::time::Instant::now() + wait_limit;
    loop {
        if let Some(dump) = read_dump().await {
            if is_anyflex_in_front(&dump, display_id) {
                send_menu().await?;
                return Ok(AllAppsOutcome::Opened);
            }
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(FlexError::HomeUnavailable);
        }
        tokio::time::sleep(poll_step).await;
    }
}

/// Runs close verification, removal, and post-close verification using injected
/// transport closures so every edge case is unit-testable without a device.
pub(crate) async fn run_close_flow<ReadFresh, RFut, Remove, MFut>(
    cache: &SessionTaskCache,
    session_id: &str,
    task: u32,
    mut read_fresh: ReadFresh,
    remove: Remove,
) -> Result<Vec<FlexTask>, FlexError>
where
    ReadFresh: FnMut() -> RFut,
    RFut: std::future::Future<Output = Result<Vec<FlexTask>, FlexError>>,
    Remove: FnOnce(u32) -> MFut,
    MFut: std::future::Future<Output = Result<(), FlexError>>,
{
    let last = cache.get(session_id).ok_or(FlexError::TaskGone)?;
    // Re-read the task list right before sending the remove command.
    let before = read_fresh().await?;
    cache.set(session_id, before.clone());
    let expected_package = verify_close_target(&last, &before, task)?;
    remove(task).await?;
    // `am stack remove` reports success even when a task is gone or refused:
    // only reading the list again counts.
    let after = read_fresh().await?;
    cache.set(session_id, after.clone());
    verify_close_result(after, task, &expected_package)
}

pub struct AdbFlexControl {
    app: AppHandle,
}

impl AdbFlexControl {
    pub fn new(app: AppHandle) -> Self {
        Self { app }
    }
}

async fn fetch_tasks_for_session(
    app: &AppHandle,
    session_id: &str,
    force_fresh: bool,
) -> Result<Vec<FlexTask>, FlexError> {
    let target = resolve_flex_session(app, session_id)?;
    let dump = read_activity_dump_shared(app, &target.serial, force_fresh)
        .await
        .ok_or(FlexError::Timeout)?;
    let parsed = parse_display_tasks(&dump, target.display_id).ok_or(FlexError::DisplayNotReady)?;
    let tasks = parsed.taskbar_tasks();
    task_cache().set(session_id, tasks.clone());
    Ok(tasks)
}

impl FlexControl for AdbFlexControl {
    fn list_tasks<'a>(&'a self, session_id: &'a str) -> FlexFuture<'a, Vec<FlexTask>> {
        Box::pin(async move { fetch_tasks_for_session(&self.app, session_id, false).await })
    }

    fn switch_task<'a>(&'a self, session_id: &'a str, task: u32) -> FlexFuture<'a, ()> {
        Box::pin(async move {
            let target = resolve_flex_session(&self.app, session_id)?;
            let last = task_cache().get(session_id).ok_or(FlexError::TaskGone)?;
            verify_switch_target(&last, task)?;
            let answer = adb_shell_status(
                &self.app,
                focus_task_args(&target.serial, task),
                AM_START_LIMIT,
            )
            .await;
            // It may have run even without an answer.
            invalidate_activity_dump(&target.serial);
            let (ok, out) = answer.ok_or(FlexError::Timeout)?;
            if am_command_failed(ok, &out) {
                return Err(FlexError::Unavailable(
                    "Could not switch to that app.".into(),
                ));
            }
            Ok(())
        })
    }

    fn close_task<'a>(&'a self, session_id: &'a str, task: u32) -> FlexFuture<'a, Vec<FlexTask>> {
        Box::pin(async move {
            let target = resolve_flex_session(&self.app, session_id)?;
            let app = self.app.clone();
            let serial = target.serial.clone();
            run_close_flow(
                task_cache(),
                session_id,
                task,
                || fetch_tasks_for_session(&self.app, session_id, true),
                |tid| async move {
                    let answer =
                        adb_shell_status(&app, remove_task_args(&serial, tid), AM_START_LIMIT)
                            .await;
                    invalidate_activity_dump(&serial);
                    let (ok, out) = answer.ok_or(FlexError::Timeout)?;
                    if am_command_failed(ok, &out) {
                        return Err(FlexError::CloseRefused);
                    }
                    Ok(())
                },
            )
            .await
        })
    }

    fn home<'a>(&'a self, session_id: &'a str) -> FlexFuture<'a, ()> {
        Box::pin(async move {
            let target = resolve_flex_session(&self.app, session_id)?;
            if target.anyflex_enabled
                && target.component_present
                && matches!(
                    focus_or_start_anyflex(&self.app, &target.serial, target.display_id).await,
                    Ok(true)
                )
            {
                invalidate_activity_dump(&target.serial);
                return Ok(());
            }
            let res = crate::commands::send_keyevent(
                self.app.clone(),
                target.serial.clone(),
                3,
                Some(session_id.to_string()),
            )
            .await
            .map_err(FlexError::Unavailable);
            invalidate_activity_dump(&target.serial);
            res
        })
    }

    fn all_apps<'a>(&'a self, session_id: &'a str) -> FlexFuture<'a, AllAppsOutcome> {
        Box::pin(async move {
            let target = resolve_flex_session(&self.app, session_id)?;
            let anyflex_active = target.anyflex_enabled && target.component_present;
            let app = self.app.clone();
            let serial = target.serial.clone();
            let display_id = target.display_id;
            let res = run_all_apps_flow(
                anyflex_active,
                || focus_or_start_anyflex(&self.app, &target.serial, display_id),
                || read_activity_dump_shared(&self.app, &target.serial, true),
                || async move {
                    let (ok, out) =
                        adb_shell_status(&app, menu_key_args(&serial, display_id), AM_START_LIMIT)
                            .await
                            .ok_or(FlexError::Timeout)?;
                    if am_command_failed(ok, &out) {
                        return Err(FlexError::HomeUnavailable);
                    }
                    Ok(())
                },
                display_id,
                ALL_APPS_FRONT_WAIT,
                ALL_APPS_POLL_STEP,
            )
            .await;
            if matches!(res, Ok(AllAppsOutcome::Opened)) {
                invalidate_activity_dump(&target.serial);
            }
            res
        })
    }

    fn load<'a>(
        &'a self,
        session_id: &'a str,
        include_memory: bool,
    ) -> FlexFuture<'a, FlexLoadSample> {
        Box::pin(async move {
            let target = resolve_flex_session(&self.app, session_id)?;
            crate::flex_load::read_load_sample(
                &self.app,
                session_id,
                &target.serial,
                target.display_id,
                include_memory,
            )
            .await
        })
    }
}

/// Drops cached task lists and load baselines for sessions that are no longer running.
#[cfg(windows)]
pub fn retain_sessions(active_session_ids: &[String]) {
    task_cache().retain_sessions(active_session_ids);
    crate::flex_load::retain_sessions(active_session_ids);
}

/// The way this window's Flex is reached: the phone helper for its own window, else `adb`.
fn control(app: AppHandle, session_id: &str) -> Box<dyn FlexControl> {
    if crate::phone_link::flex_apps::handles(session_id) {
        Box::new(crate::phone_link::flex_apps::LinkFlexControl::new(app))
    } else {
        Box::new(AdbFlexControl::new(app))
    }
}

#[tauri::command]
pub async fn flex_list_tasks(app: AppHandle, session_id: String) -> Result<Vec<FlexTask>, String> {
    control(app, &session_id)
        .list_tasks(&session_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn flex_switch_task(app: AppHandle, session_id: String, task: u32) -> Result<(), String> {
    control(app, &session_id)
        .switch_task(&session_id, task)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn flex_close_task(
    app: AppHandle,
    session_id: String,
    task: u32,
) -> Result<Vec<FlexTask>, String> {
    control(app, &session_id)
        .close_task(&session_id, task)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn flex_go_home(app: AppHandle, session_id: String) -> Result<(), String> {
    control(app, &session_id)
        .home(&session_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn flex_all_apps(app: AppHandle, session_id: String) -> Result<AllAppsOutcome, String> {
    control(app, &session_id)
        .all_apps(&session_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn flex_load_sample(
    app: AppHandle,
    session_id: String,
    include_memory: bool,
) -> Result<Option<FlexLoadSample>, String> {
    match control(app, &session_id)
        .load(&session_id, include_memory)
        .await
    {
        // Locked, asleep or unknown: nothing was read, and that is no error.
        Err(FlexError::Paused) => Ok(None),
        other => other.map(Some).map_err(|e| e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    #[test]
    fn package_comes_from_hist_line_not_task_affinity_or_resumed_activity() {
        let dump = "\
Display #0 (activities from top to bottom):
  * Task{aaa #10 type=standard A=10100:com.phone.only}
    * Hist  #0: ActivityRecord{1 u0 com.phone.only/.Main t10}
Display #7 (activities from top to bottom):
  ResumedActivity: ActivityRecord{999 u0 com.wrong.otherdisplay/.Main t999}
  * Task{bbb #25 type=standard A=10200:com.wrong.affinity}
    * Hist  #0: ActivityRecord{2 u0 com.real.browser/.Main t25}
      app=ProcessRecord{abc 4100:com.real.browser/u0a200}
  * Task{ccc #20 type=standard A=10201:com.other.affinity}
    * Hist  #0: ActivityRecord{3 u0 com.real.notes/.Editor t20}
  * Task{ddd #19 type=standard A=10202:dev.anyleap.companion}
    * Hist  #0: ActivityRecord{4 u0 dev.anyleap.companion/.ui.flex.FlexActivity t19}
";
        let parsed = parse_display_tasks(dump, 7).unwrap();
        assert!(!parsed.anyflex_in_front());
        assert_eq!(parsed.root_tasks[0].package, "com.real.browser");
        // Task 25 has affinity com.wrong.affinity but real package com.real.browser.
        // Order is ascending task id (order opened), AnyFlex excluded, display 0 excluded.
        assert_eq!(
            parsed.taskbar_tasks(),
            vec![
                FlexTask {
                    task: 20,
                    package: "com.real.notes".into(),
                    front: false,
                },
                FlexTask {
                    task: 25,
                    package: "com.real.browser".into(),
                    front: true,
                },
            ]
        );
        assert_eq!(
            parsed.root_tasks[0].process_name.as_deref(),
            Some("com.real.browser")
        );
        assert_eq!(parsed.root_tasks[0].uid, Some(10_200));
    }

    #[test]
    fn nested_child_tasks_and_home_tasks_are_excluded() {
        let dump = "\
Display #12 (activities from top to bottom):
  * Task{root1 #50 type=standard A=10200:com.wrapper}
    * Task{child1 #51 type=standard A=10201:com.nested.app}
      * Hist  #0: ActivityRecord{1 u0 com.nested.app/.Main t51}
  * Task{home1 #40 type=home A=10001:com.launcher.home}
    * Hist  #0: ActivityRecord{2 u0 com.launcher.home/.Home t40}
  * Task{direct1 #45 type=standard A=10202:com.direct.app}
    * Hist  #0: ActivityRecord{3 u0 com.direct.app/.Main t45}
";
        let parsed = parse_display_tasks(dump, 12).unwrap();
        // The top root task has no activity of its own, so nothing listed is in front.
        assert_eq!(
            parsed.taskbar_tasks(),
            vec![FlexTask {
                task: 45,
                package: "com.direct.app".into(),
                front: false,
            }]
        );
    }

    #[test]
    fn a_name_that_is_no_package_is_not_listed_and_promotes_nothing() {
        let dump = "\
Display #3 (activities from top to bottom):
  * Task{a #9 type=standard}
    * Hist  #0: ActivityRecord{1 u0 com.bad;rm.x/.Main t9}
  * Task{b #8 type=standard}
    * Hist  #0: ActivityRecord{2 u0 com.example.ok/.Main t8}
";
        assert_eq!(
            parse_display_tasks(dump, 3).unwrap().taskbar_tasks(),
            vec![FlexTask {
                task: 8,
                package: "com.example.ok".into(),
                front: false,
            }]
        );
    }

    #[test]
    fn anyflex_in_front_leaves_no_app_marked_front() {
        let dump = "\
Display #9 (activities from top to bottom):
  * Task{af #19 type=standard}
    * Hist  #0: ActivityRecord{1 u0 dev.anyleap.companion/.ui.flex.FlexActivity t19}
  * Task{app #21 type=standard}
    * Hist  #0: ActivityRecord{2 u0 com.example.mail/.Main t21}
";
        let parsed = parse_display_tasks(dump, 9).unwrap();
        assert!(parsed.anyflex_in_front());
        assert_eq!(
            parsed.taskbar_tasks(),
            vec![FlexTask {
                task: 21,
                package: "com.example.mail".into(),
                front: false,
            }]
        );
    }

    #[test]
    fn two_flex_displays_stay_strictly_separate() {
        let dump = "\
Display #7 (activities from top to bottom):
  * Task{a #10 type=standard}
    * Hist  #0: ActivityRecord{1 u0 com.app.one/.Main t10}
Display #8 (activities from top to bottom):
  * Task{b #10 type=standard}
    * Hist  #0: ActivityRecord{2 u0 com.app.two/.Main t10}
";
        let d7 = parse_display_tasks(dump, 7).unwrap().taskbar_tasks();
        let d8 = parse_display_tasks(dump, 8).unwrap().taskbar_tasks();
        assert_eq!(d7[0].package, "com.app.one");
        assert_eq!(d8[0].package, "com.app.two");
        assert_eq!(parse_display_tasks(dump, 99), None);
    }

    #[tokio::test]
    async fn close_flow_handles_gone_moved_reassigned_and_refused_tasks() {
        let t = |task, pkg: &str, front| FlexTask {
            task,
            package: pkg.to_string(),
            front,
        };

        // 1. Task gone or moved to phone display before remove -> never calls remove.
        let cache = SessionTaskCache::default();
        cache.set("s1", vec![t(10, "app.one", true)]);
        let called = Arc::new(AtomicUsize::new(0));
        let c = Arc::clone(&called);
        let res = run_close_flow(
            &cache,
            "s1",
            10,
            || async { Ok(vec![]) },
            |_| async move {
                c.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        )
        .await;
        assert_eq!(res, Err(FlexError::TaskGone));
        assert_eq!(called.load(Ordering::SeqCst), 0);

        // 2. Task id reassigned to another package before remove -> never calls remove.
        cache.set("s1", vec![t(10, "app.one", true)]);
        let c = Arc::clone(&called);
        let res = run_close_flow(
            &cache,
            "s1",
            10,
            || async { Ok(vec![t(10, "app.other", true)]) },
            |_| async move {
                c.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        )
        .await;
        assert_eq!(res, Err(FlexError::TaskChanged));
        assert_eq!(called.load(Ordering::SeqCst), 0);

        // 3. App refuses to close (remove returns Ok, fresh list still shows it).
        cache.set("s1", vec![t(10, "app.one", true)]);
        let c = Arc::clone(&called);
        let res = run_close_flow(
            &cache,
            "s1",
            10,
            || async { Ok(vec![t(10, "app.one", true)]) },
            |_| async move {
                c.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        )
        .await;
        assert_eq!(res, Err(FlexError::CloseRefused));
        assert_eq!(called.load(Ordering::SeqCst), 1);

        // 4. Successful close removes only after confirming it vanished.
        cache.set("s1", vec![t(10, "app.one", true), t(11, "app.two", false)]);
        let step = Arc::new(AtomicUsize::new(0));
        let st = Arc::clone(&step);
        let res = run_close_flow(
            &cache,
            "s1",
            10,
            move || {
                let n = st.fetch_add(1, Ordering::SeqCst);
                async move {
                    if n == 0 {
                        Ok(vec![t(10, "app.one", true), t(11, "app.two", false)])
                    } else {
                        Ok(vec![t(11, "app.two", true)])
                    }
                }
            },
            |_| async { Ok(()) },
        )
        .await;
        assert_eq!(res, Ok(vec![t(11, "app.two", true)]));
    }

    #[tokio::test(start_paused = true)]
    async fn all_apps_sends_menu_only_when_anyflex_is_in_front() {
        let menu_sent = Arc::new(AtomicUsize::new(0));
        let m = Arc::clone(&menu_sent);
        let phone_home = run_all_apps_flow(
            false,
            || async { Ok(true) },
            || async { None },
            || async move {
                m.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
            7,
            Duration::from_millis(300),
            Duration::from_millis(50),
        )
        .await;
        assert_eq!(phone_home, Ok(AllAppsOutcome::OpenPhoneApps));
        assert_eq!(menu_sent.load(Ordering::SeqCst), 0);

        let anyflex_front_dump = "\
Display #7 (activities from top to bottom):
  * Task{af #19 type=standard}
    * Hist  #0: ActivityRecord{1 u0 dev.anyleap.companion/.ui.flex.FlexActivity t19}
";
        let app_front_dump = "\
Display #7 (activities from top to bottom):
  * Task{app #21 type=standard}
    * Hist  #0: ActivityRecord{2 u0 com.example.app/.Main t21}
  * Task{af #19 type=standard}
    * Hist  #0: ActivityRecord{1 u0 dev.anyleap.companion/.ui.flex.FlexActivity t19}
";

        // When AnyFlex never comes to the front, NO menu key is sent.
        let m = Arc::clone(&menu_sent);
        let failed = run_all_apps_flow(
            true,
            || async { Ok(true) },
            || async { Some(app_front_dump.to_string()) },
            || async move {
                m.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
            7,
            Duration::from_millis(200),
            Duration::from_millis(50),
        )
        .await;
        assert_eq!(failed, Err(FlexError::HomeUnavailable));
        assert_eq!(menu_sent.load(Ordering::SeqCst), 0);

        // When AnyFlex is confirmed on top on the second look, menu key is sent once.
        let look = Arc::new(AtomicUsize::new(0));
        let l = Arc::clone(&look);
        let m = Arc::clone(&menu_sent);
        let ok = run_all_apps_flow(
            true,
            || async { Ok(true) },
            move || {
                let n = l.fetch_add(1, Ordering::SeqCst);
                async move {
                    Some(
                        if n == 0 {
                            app_front_dump
                        } else {
                            anyflex_front_dump
                        }
                        .to_string(),
                    )
                }
            },
            || async move {
                m.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
            7,
            Duration::from_millis(300),
            Duration::from_millis(50),
        )
        .await;
        assert_eq!(ok, Ok(AllAppsOutcome::Opened));
        assert_eq!(menu_sent.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn activity_dump_cache_shares_within_ttl() {
        let cache = ActivityDumpCache::default();
        let t0 = Instant::now();
        cache.put("SER1", t0, "dump-a".to_string());
        assert_eq!(
            cache.get_fresh("SER1", t0 + Duration::from_millis(500), ACTIVITY_DUMP_TTL),
            Some("dump-a".to_string())
        );
        assert_eq!(
            cache.get_fresh("SER1", t0 + ACTIVITY_DUMP_TTL, ACTIVITY_DUMP_TTL),
            None
        );
        assert_eq!(
            cache.get_fresh("SER2", t0 + Duration::from_millis(100), ACTIVITY_DUMP_TTL),
            None
        );
        cache.invalidate("SER1", t0 + Duration::from_millis(100));
        assert_eq!(
            cache.get_fresh("SER1", t0 + Duration::from_millis(100), ACTIVITY_DUMP_TTL),
            None
        );
    }

    #[test]
    fn a_read_that_began_before_a_command_does_not_land() {
        let cache = ActivityDumpCache::default();
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        cache.invalidate("SER1", at(100));
        // Began before the command, ended after it.
        cache.put("SER1", at(0), "before".to_string());
        assert_eq!(cache.get_fresh("SER1", at(150), ACTIVITY_DUMP_TTL), None);
        cache.put("SER1", at(200), "after".to_string());
        // A slower read that began earlier does not replace a newer one.
        cache.put("SER1", at(150), "older".to_string());
        assert_eq!(
            cache.get_fresh("SER1", at(250), ACTIVITY_DUMP_TTL),
            Some("after".to_string())
        );
        // Age counts from the start of the read.
        assert_eq!(cache.get_fresh("SER1", at(1200), ACTIVITY_DUMP_TTL), None);
    }

    #[test]
    fn single_app_window_with_display_id_is_not_a_flex_taskbar_session() {
        let flex = vec![
            "--new-display=1920x1080/240".into(),
            "--flex-display".into(),
        ];
        let app_window = vec![
            "--new-display=1280x720/240".into(),
            "--start-app=com.example.chat".into(),
        ];
        let app_with_flex_flag = vec![
            "--new-display=1280x720/240".into(),
            "--flex-display".into(),
            "--start-app=com.example.chat".into(),
        ];
        let mirror = vec!["--max-size=1280".into()];

        assert!(is_flex_taskbar_session(&flex));
        assert!(!is_flex_taskbar_session(&app_window));
        assert!(!is_flex_taskbar_session(&app_with_flex_flag));
        assert!(!is_flex_taskbar_session(&mirror));
    }

    #[test]
    fn android_uid_tag_parses_app_isolated_and_system_uids() {
        assert_eq!(parse_android_uid_tag("u0a332"), Some(10_332));
        assert_eq!(parse_android_uid_tag("u0_a332"), Some(10_332));
        assert_eq!(parse_android_uid_tag("u10a15"), Some(1_010_015));
        assert_eq!(parse_android_uid_tag("u0_i1"), Some(99_001));
        assert_eq!(parse_android_uid_tag("u0i999"), Some(99_999));
        assert_eq!(parse_android_uid_tag("u10_i5"), Some(1_099_005));
        // Outside the user's range: refused, never another user's system uid.
        assert_eq!(parse_android_uid_tag("u0_i9001"), None);
        assert_eq!(parse_android_uid_tag("u0a90000"), None);
        assert_eq!(parse_android_uid_tag("u0_i4294967295"), None);
        assert_eq!(parse_android_uid_tag("1000"), Some(1_000));
        assert_eq!(parse_android_uid_tag("invalid"), None);
    }
}
