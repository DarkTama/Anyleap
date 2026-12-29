use crate::kvm::client::KvmClientHandle;
use crate::kvm::discovery::DiscoveryManager;
use crate::kvm::hooks::HookController;
use crate::kvm::identity::{Identity, TrustStore};
use crate::kvm::protocol::TopologyConfig;
use crate::kvm::server::KvmServerHandle;
use crate::secure_watch::{SessionWake, WatchHandle};
use std::collections::{HashMap, VecDeque};

use std::sync::{Arc, Mutex};

use tauri_plugin_shell::process::CommandChild;

#[derive(Default)]
pub struct KvmState {
    pub server: Option<KvmServerHandle>,
    pub client: Option<KvmClientHandle>,
    pub discovery: DiscoveryManager,
    pub hooks: HookController,
    pub topology: TopologyConfig,
    pub connected_peers: Vec<String>,
    /// Releases what the receiver server injected for a controller (used on exit).
    pub release_receiver: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Links started by hand so far: an automatic one gives way to any newer one.
    pub manual_dials: u64,
    /// Lazily created on first KVM use (needs the app data dir).
    pub security: Option<(Arc<Identity>, Arc<TrustStore>)>,
}

/// True when scrcpy arguments configure a virtual display (Flex mode or per-app window).
pub fn args_is_flex_display(args: &[String]) -> bool {
    args.iter()
        .any(|a| a == "--flex-display" || a == "--new-display" || a.starts_with("--new-display="))
}

/// Reason a Flex session left `AppState.sessions`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlexEndPath {
    UserStop,
    WindowClose,
    ProcessExit,
    Replaced,
    Disconnect,
}

impl FlexEndPath {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UserStop => "user_stop",
            Self::WindowClose => "window_close",
            Self::ProcessExit => "process_exit",
            Self::Replaced => "replaced",
            Self::Disconnect => "disconnect",
        }
    }
}

/// Disposition logged on `FLEX_END`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlexRestoreOutcome {
    Run,
    Deferred,
    SkippedSetting,
    SkippedRestart,
}

impl FlexRestoreOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Run => "run",
            Self::Deferred => "deferred",
            Self::SkippedSetting => "skipped_setting",
            Self::SkippedRestart => "skipped_restart",
        }
    }
}

/// Outcome logged on `LAUNCHER_RESTORE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LauncherRestoreResult {
    Ok,
    NoHomePkg,
    AdbErr,
}

impl LauncherRestoreResult {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::NoHomePkg => "no_home_pkg",
            Self::AdbErr => "adb_err",
        }
    }
}

/// Pure decision for whether a Flex session end should run, defer, or skip launcher restore.
pub fn decide_flex_restore_outcome(
    skip_for_restart: bool,
    restore_launcher: bool,
    screen_ready: Option<bool>,
) -> FlexRestoreOutcome {
    if skip_for_restart {
        FlexRestoreOutcome::SkippedRestart
    } else if !restore_launcher {
        FlexRestoreOutcome::SkippedSetting
    } else if screen_ready == Some(true) {
        FlexRestoreOutcome::Run
    } else {
        FlexRestoreOutcome::Deferred
    }
}

/// Cleanup request emitted once when a Flex session is removed from `AppState.sessions`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlexCleanupRequest {
    pub serial: String,
    pub restore_launcher: bool,
    pub path: FlexEndPath,
    pub skip_for_restart: bool,
}

/// Metadata required by the `AppState` session-end choke point.
pub trait HasSessionMeta {
    fn session_id(&self) -> &str;
    fn serial(&self) -> &str;
    fn pid(&self) -> u32;
    fn is_flex(&self) -> bool;
    fn restore_launcher_after_flex(&self) -> bool;
}

/// Maximum stderr lines retained in memory per scrcpy session.
pub const MAX_STDERR_LINES: usize = 50;
const MAX_STDERR_LINE_BYTES: usize = 2048;

fn truncate_utf8_in_place(s: &mut String, max_bytes: usize) {
    if s.len() <= max_bytes {
        return;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s.truncate(end);
}

/// Strip anything that looks like Android notification text from a stderr line.
/// Normal scrcpy stderr lines pass through unchanged.
pub fn strip_notification_text_from_stderr_line(line: &str) -> String {
    let low = line.to_ascii_lowercase();
    let looks_like_notification = line.contains("NotificationRecord(")
        || line.contains("StatusBarNotification(")
        || line.contains("Bundle[{")
        || low.contains("android.title=")
        || low.contains("android.text=")
        || low.contains("android.bigtext=")
        || low.contains("android.subtext=")
        || low.contains("android.summarytext=")
        || low.contains("tickertext=")
        || low.contains("mnotification=")
        || (low.contains("appname=")
            && (low.contains("text=") || low.contains("title=") || low.contains("key=")));
    if looks_like_notification {
        return "[redacted notification text]".to_string();
    }
    let mut out = line.to_string();
    truncate_utf8_in_place(&mut out, MAX_STDERR_LINE_BYTES);
    out
}

/// Bounded ring buffer of the last [`MAX_STDERR_LINES`] stderr lines for a session.
#[derive(Debug, Default, Clone)]
pub struct StderrTail {
    lines: VecDeque<String>,
    partial: String,
}

impl StderrTail {
    pub fn push_chunk(&mut self, chunk: &str) {
        let mut rest = chunk;
        while let Some(idx) = rest.find('\n') {
            self.partial.push_str(&rest[..idx]);
            self.flush_partial();
            rest = &rest[idx + 1..];
        }
        if !rest.is_empty() {
            self.partial.push_str(rest);
            truncate_utf8_in_place(&mut self.partial, MAX_STDERR_LINE_BYTES);
        }
    }

    pub fn finish(&mut self) {
        if !self.partial.is_empty() {
            self.flush_partial();
        }
    }

    fn flush_partial(&mut self) {
        let raw = std::mem::take(&mut self.partial);
        let line = raw.trim_end_matches('\r');
        if line.is_empty() {
            return;
        }
        let clean = strip_notification_text_from_stderr_line(line);
        if self.lines.len() >= MAX_STDERR_LINES {
            self.lines.pop_front();
        }
        self.lines.push_back(clean);
    }

    pub fn last_lines(&self, count: usize) -> Vec<String> {
        if count == 0 {
            return Vec::new();
        }
        let mut all: Vec<String> = self.lines.iter().cloned().collect();
        let tail = self.partial.trim_end_matches('\r');
        if !tail.is_empty() {
            all.push(strip_notification_text_from_stderr_line(tail));
        }
        if all.len() > count {
            all.split_off(all.len() - count)
        } else {
            all
        }
    }

    pub fn joined_lines(&self) -> String {
        self.last_lines(MAX_STDERR_LINES).join("\n")
    }
}

/// Why AnyLeap intentionally turned the physical phone screen on.
/// Shared between Mirror keep-alive (`mirror_keep_alive`) and SPEC-29
/// wake-on-secure (`secure_watch`) so the two features never fight over
/// physical screen power.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenWakeSource {
    /// User toggled screen-off off or pressed Power on the control bar.
    User,
    /// SPEC-29 wake-on-secure woke the panel for a secure window or keyguard.
    SecureContent,
    /// Mirror keep-alive briefly woke the device from sleep before re-applying `--turn-screen-off`.
    MirrorKeepAlive,
}

/// A running scrcpy mirror session.
pub struct Session {
    pub id: String,
    pub serial: String,
    pub pid: u32,
    pub started_at: i64,
    /// Handle to the spawned scrcpy child, used to kill it on demand.
    pub child: CommandChild,
    /// The scrcpy args this session was launched with (for restart-with-screen-off).
    pub args: Vec<String>,
    /// Android display id of the scrcpy virtual display (flex mode), parsed
    /// from scrcpy's "New display: WxH/dpi (id=N)" log line. None = mirroring
    /// the physical display; input injection then needs no `-d`.
    pub display_id: Option<u32>,
    /// Current size of the virtual display (flex mode resizes it with the
    /// window; refreshed from `dumpsys display`).
    pub virtual_size: Option<(u32, u32)>,
    pub mode: String, // "display" or "camera"
    /// What its window is opened with; a restart in place keeps it.
    pub(crate) window: crate::session_windows::WindowSpec,
    /// SPEC-46: AnyFlex home state for this Flex session.
    pub flex_home: Option<Arc<crate::flex_home::FlexHomeRuntime>>,
    /// A Flex session without a known display id already ran its one `dumpsys` lookup.
    pub display_lookup_done: bool,
    /// The "phone blocks input from the PC" guidance was already shown for this session.
    pub input_block_notified: bool,
    /// SPEC-29: screen and wake state shared by the ControlBar toggle and the detector.
    pub wake: SessionWake,
    /// SPEC-29: detector task. Dropping the session aborts it.
    pub watch: Option<WatchHandle>,
    /// Per-mode Flex setting: restore phone home launcher after Flex ends.
    pub restore_launcher_after_flex: bool,
    /// Per-mode Mirror setting: keep mirror alive when the phone's power button is pressed.
    pub keep_mirror_on_power_press: bool,
    /// Last ~50 lines of scrcpy stderr kept in memory for unexpected-exit diagnostics.
    pub stderr_tail: Arc<Mutex<StderrTail>>,
}

impl HasSessionMeta for Session {
    fn session_id(&self) -> &str {
        &self.id
    }

    fn serial(&self) -> &str {
        &self.serial
    }

    fn pid(&self) -> u32 {
        self.pid
    }

    fn is_flex(&self) -> bool {
        self.display_id.is_some() || args_is_flex_display(&self.args)
    }

    fn restore_launcher_after_flex(&self) -> bool {
        self.restore_launcher_after_flex
    }
}

/// App-wide state held in Tauri's managed state.
///
/// Lock scopes must stay tiny — never hold this `Mutex` across an `.await`.
#[derive(Default)]
pub struct AppState {
    pub sessions: Mutex<HashMap<String, Session>>,
    pub kvm: Mutex<KvmState>,
    /// Session ids the user stopped on purpose; their exit must not surface an error.
    pub user_stopped: Mutex<std::collections::HashSet<String>>,
    /// Session ids being replaced in-place (e.g. recording start/stop); their exit must
    /// not emit `session-exited` or tear down an embedded mirror window.
    pub restarting: Mutex<std::collections::HashSet<String>>,
    /// Per-serial count of active in-place restarts (bridging the gap between removing
    /// the old session and inserting its replacement).
    pub restarting_serials: Mutex<HashMap<String, usize>>,
    /// Wakes waiters whenever an in-place restart starts or ends.
    pub restarting_changed: tokio::sync::Notify,
    /// Flex session ids eligible for launcher cleanup when the session truly ends.
    /// Claimed at most once so stop_mirror / window Destroyed / Terminated never run it twice.
    pub flex_cleanup_tokens: Mutex<std::collections::HashSet<String>>,
    /// Serials waiting for the phone screen to turn on & unlock to finish launcher restore.
    pub pending_launcher_restore: Mutex<std::collections::HashSet<String>>,
    /// Latest per-serial Flex launcher-restore preference from launch settings.
    pub restore_launcher_by_serial: Mutex<HashMap<String, bool>>,
    /// Latest per-serial Mirror keep-alive-on-power preference from launch settings.
    pub keep_mirror_on_power_by_serial: Mutex<HashMap<String, bool>>,
    /// Shared "AnyLeap turned the screen on" flag per device serial.
    pub woke_by_us: Mutex<HashMap<String, ScreenWakeSource>>,
}

impl AppState {
    /// Mark a session as user-stopped before killing it.
    pub fn mark_user_stopped(&self, id: &str) {
        if let Ok(mut set) = self.user_stopped.lock() {
            set.insert(id.to_string());
        }
    }

    /// Consume the user-stopped flag for a session; true if it was set.
    pub fn take_user_stopped(&self, id: &str) -> bool {
        self.user_stopped
            .lock()
            .map(|mut set| set.remove(id))
            .unwrap_or(false)
    }

    /// Mark a session as being replaced in-place before stopping its child.
    pub fn mark_restarting(&self, id: &str) {
        if let Ok(mut set) = self.restarting.lock() {
            set.insert(id.to_string());
        }
        self.clear_flex_cleanup(id);
    }

    /// Consume the restarting flag for a session; true if it was set.
    pub fn take_restarting(&self, id: &str) -> bool {
        self.restarting
            .lock()
            .map(|mut set| set.remove(id))
            .unwrap_or(false)
    }

    /// Register a Flex session as needing cleanup when it truly terminates.
    pub fn register_flex_cleanup(&self, id: &str) {
        if let Ok(mut set) = self.flex_cleanup_tokens.lock() {
            set.insert(id.to_string());
        }
    }

    /// Atomically claim the one-shot cleanup token for a Flex session.
    pub fn claim_flex_cleanup(&self, id: &str) -> bool {
        self.flex_cleanup_tokens
            .lock()
            .map(|mut set| set.remove(id))
            .unwrap_or(false)
    }

    /// Drop the cleanup token without running cleanup (used by in-place restarts).
    pub fn clear_flex_cleanup(&self, id: &str) {
        if let Ok(mut set) = self.flex_cleanup_tokens.lock() {
            set.remove(id);
        }
    }

    pub fn mark_pending_launcher_restore(&self, serial: &str) {
        if let Ok(mut set) = self.pending_launcher_restore.lock() {
            set.insert(serial.to_string());
        }
    }

    pub fn clear_pending_launcher_restore(&self, serial: &str) {
        if let Ok(mut set) = self.pending_launcher_restore.lock() {
            set.remove(serial);
        }
    }

    pub fn has_pending_launcher_restore(&self, serial: &str) -> bool {
        self.pending_launcher_restore
            .lock()
            .map(|set| set.contains(serial))
            .unwrap_or(false)
    }

    pub fn set_restore_launcher_for_serial(&self, serial: &str, enabled: bool) {
        if let Ok(mut map) = self.restore_launcher_by_serial.lock() {
            map.insert(serial.to_string(), enabled);
        }
    }

    pub fn restore_launcher_for_serial(&self, serial: &str) -> bool {
        self.restore_launcher_by_serial
            .lock()
            .ok()
            .and_then(|map| map.get(serial).copied())
            .unwrap_or(true)
    }

    /// Single choke point for removing a session from `map` and producing at most one
    /// `FlexCleanupRequest` for Flex sessions.
    pub fn end_session_in_map<S: HasSessionMeta>(
        &self,
        map: &mut HashMap<String, S>,
        id: &str,
        path: FlexEndPath,
        is_restart: bool,
    ) -> Option<(S, Option<FlexCleanupRequest>)> {
        let session = map.remove(id)?;
        let flex_req = if session.is_flex() {
            let claimed = self.claim_flex_cleanup(session.session_id());
            let restarting = self
                .restarting
                .lock()
                .map(|set| set.contains(session.session_id()))
                .unwrap_or(false);
            let serial = session.serial();
            let has_other_vd = map
                .values()
                .any(|other| other.serial() == serial && other.is_flex());
            if claimed {
                Some(FlexCleanupRequest {
                    serial: serial.to_string(),
                    restore_launcher: session.restore_launcher_after_flex(),
                    path,
                    skip_for_restart: is_restart || restarting || has_other_vd,
                })
            } else if is_restart || restarting {
                Some(FlexCleanupRequest {
                    serial: serial.to_string(),
                    restore_launcher: session.restore_launcher_after_flex(),
                    path,
                    skip_for_restart: true,
                })
            } else {
                None
            }
        } else {
            self.clear_flex_cleanup(session.session_id());
            None
        };
        Some((session, flex_req))
    }

    /// Single choke point for removing all matching sessions from `map`.
    pub fn end_sessions_matching_in_map<S: HasSessionMeta, F>(
        &self,
        map: &mut HashMap<String, S>,
        mut pred: F,
        path: FlexEndPath,
        is_restart: bool,
        mark_user_stopped: bool,
    ) -> Vec<(S, Option<FlexCleanupRequest>)>
    where
        F: FnMut(&S) -> bool,
    {
        let ids: Vec<String> = map
            .iter()
            .filter(|(_, s)| pred(s))
            .map(|(id, _)| id.clone())
            .collect();
        let mut ended = Vec::with_capacity(ids.len());
        for id in ids {
            if mark_user_stopped {
                self.mark_user_stopped(&id);
            }
            if let Some(item) = self.end_session_in_map(map, &id, path, is_restart) {
                ended.push(item);
            }
        }
        ended
    }

    /// Remove a single session from `AppState.sessions` through the Flex end choke point.
    pub fn end_session(
        &self,
        id: &str,
        path: FlexEndPath,
        is_restart: bool,
    ) -> Result<Option<(Session, Option<FlexCleanupRequest>)>, String> {
        let mut map = self.sessions.lock().map_err(poison_error)?;
        Ok(self.end_session_in_map(&mut map, id, path, is_restart))
    }

    /// Reap an exiting process only if the session entry still matches BOTH `id` and `pid`.
    /// Prevents a late exit of process X from ever ending a replacement session with pid Y.
    pub fn end_session_for_exit_in_map<S: HasSessionMeta>(
        &self,
        map: &mut HashMap<String, S>,
        id: &str,
        pid: u32,
        is_restart: bool,
    ) -> Option<(S, Option<FlexCleanupRequest>)> {
        let matches = map
            .get(id)
            .is_some_and(|s| s.session_id() == id && s.pid() == pid);
        if !matches {
            return None;
        }
        self.end_session_in_map(map, id, FlexEndPath::ProcessExit, is_restart)
    }

    pub fn end_session_for_exit(
        &self,
        id: &str,
        pid: u32,
        is_restart: bool,
    ) -> Result<Option<(Session, Option<FlexCleanupRequest>)>, String> {
        let mut map = self.sessions.lock().map_err(poison_error)?;
        Ok(self.end_session_for_exit_in_map(&mut map, id, pid, is_restart))
    }

    pub fn begin_serial_restart(&self, serial: &str) {
        if let Ok(mut map) = self.restarting_serials.lock() {
            *map.entry(serial.to_string()).or_insert(0) += 1;
        }
        self.restarting_changed.notify_waiters();
    }

    pub fn finish_serial_restart(&self, serial: &str) {
        if let Ok(mut map) = self.restarting_serials.lock() {
            if let Some(count) = map.get_mut(serial) {
                if *count <= 1 {
                    map.remove(serial);
                } else {
                    *count -= 1;
                }
            }
        }
        self.restarting_changed.notify_waiters();
    }

    pub fn is_restarting_serial(&self, serial: &str) -> bool {
        self.restarting_serials
            .lock()
            .ok()
            .and_then(|map| map.get(serial).copied())
            .unwrap_or(0)
            > 0
    }

    /// Atomically select a session for an in-place restart, mark it restarting,
    /// mark `serial` as undergoing restart, and remove the old session from `map`.
    pub fn begin_in_place_restart_in_map<S: HasSessionMeta, F>(
        &self,
        map: &mut HashMap<String, S>,
        serial: &str,
        expected_session_id: Option<&str>,
        mut pred: F,
    ) -> Option<(S, Option<FlexCleanupRequest>)>
    where
        F: FnMut(&S) -> bool,
    {
        let target_id = if let Some(sid) = expected_session_id {
            map.get(sid)
                .filter(|s| s.serial() == serial && pred(s))
                .map(|s| s.session_id().to_string())?
        } else {
            map.iter()
                .find(|(_, s)| s.serial() == serial && pred(s))
                .map(|(k, _)| k.clone())?
        };
        self.mark_restarting(&target_id);
        self.begin_serial_restart(serial);
        let ended = self.end_session_in_map(map, &target_id, FlexEndPath::Replaced, true);
        if ended.is_none() {
            self.finish_serial_restart(serial);
        }
        ended
    }

    /// Atomically begin an in-place restart on `AppState.sessions` (preferring `"display"`
    /// sessions when `expected_session_id` is `None`).
    pub fn begin_in_place_restart<F>(
        &self,
        serial: &str,
        expected_session_id: Option<&str>,
        mut pred: F,
    ) -> Result<Option<(Session, Option<FlexCleanupRequest>)>, String>
    where
        F: FnMut(&Session) -> bool,
    {
        let mut map = self.sessions.lock().map_err(poison_error)?;
        let target_id = if let Some(sid) = expected_session_id {
            map.get(sid)
                .filter(|s| s.serial == serial && pred(s))
                .map(|s| s.id.clone())
        } else {
            crate::session_windows::default_session(
                map.iter()
                    .filter(|(_, s)| s.serial == serial && pred(s))
                    .map(|(k, s)| (k.clone(), s.mode.as_str(), s.window, s.started_at)),
            )
        };
        let Some(id) = target_id else {
            return Ok(None);
        };
        Ok(self.begin_in_place_restart_in_map(&mut map, serial, Some(&id), |_| true))
    }

    /// Remove all matching sessions from `AppState.sessions` through the Flex end choke point.
    pub fn end_sessions_matching<F>(
        &self,
        pred: F,
        path: FlexEndPath,
        is_restart: bool,
        mark_user_stopped: bool,
    ) -> Result<Vec<(Session, Option<FlexCleanupRequest>)>, String>
    where
        F: FnMut(&Session) -> bool,
    {
        let mut map = self.sessions.lock().map_err(poison_error)?;
        Ok(self.end_sessions_matching_in_map(&mut map, pred, path, is_restart, mark_user_stopped))
    }

    pub fn set_keep_mirror_on_power_for_serial(&self, serial: &str, enabled: bool) {
        if let Ok(mut map) = self.keep_mirror_on_power_by_serial.lock() {
            map.insert(serial.to_string(), enabled);
        }
    }

    pub fn keep_mirror_on_power_for_serial(&self, serial: &str) -> bool {
        self.keep_mirror_on_power_by_serial
            .lock()
            .ok()
            .and_then(|map| map.get(serial).copied())
            .unwrap_or(true)
    }

    pub fn set_woke_by_us(&self, serial: &str, source: Option<ScreenWakeSource>) {
        if let Ok(mut map) = self.woke_by_us.lock() {
            match source {
                Some(src) => {
                    map.insert(serial.to_string(), src);
                }
                None => {
                    map.remove(serial);
                }
            }
        }
        if source.is_none() {
            if let Ok(mut sessions) = self.sessions.lock() {
                for s in sessions.values_mut().filter(|s| s.serial == serial) {
                    s.wake.reset();
                }
            }
        }
    }

    /// Keep `AppState::woke_by_us` unified with SPEC-29's `SessionWake::woke_by_us`
    /// without clobbering an active `MirrorKeepAlive` wake-and-restart transition.
    pub fn sync_session_wake(&self, serial: &str, wake: Option<crate::secure_watch::WakeReason>) {
        if let Ok(mut map) = self.woke_by_us.lock() {
            match wake {
                Some(_) => {
                    if map.get(serial).copied() != Some(ScreenWakeSource::MirrorKeepAlive) {
                        map.insert(serial.to_string(), ScreenWakeSource::SecureContent);
                    }
                }
                None => {
                    if map.get(serial).copied() != Some(ScreenWakeSource::MirrorKeepAlive) {
                        map.remove(serial);
                    }
                }
            }
        }
    }

    pub fn woke_by_us(&self, serial: &str) -> Option<ScreenWakeSource> {
        if let Ok(map) = self.woke_by_us.lock() {
            if let Some(src) = map.get(serial).copied() {
                return Some(src);
            }
        }
        self.sessions.lock().ok().and_then(|sessions| {
            sessions
                .values()
                .find(|s| s.serial == serial && s.wake.woke_by_us.is_some())
                .map(|_| ScreenWakeSource::SecureContent)
        })
    }

    pub fn clear_woke_by_us(&self, serial: &str) {
        self.set_woke_by_us(serial, None);
    }
}

/// Format a PoisonError into a human-readable String for Tauri command results.
pub fn poison_error<T>(e: std::sync::PoisonError<T>) -> String {
    format!("Mutex lock poisoned: {e}")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeSession {
        id: String,
        serial: String,
        pid: u32,
        flex: bool,
        restore: bool,
    }

    impl HasSessionMeta for FakeSession {
        fn session_id(&self) -> &str {
            &self.id
        }
        fn serial(&self) -> &str {
            &self.serial
        }
        fn pid(&self) -> u32 {
            self.pid
        }
        fn is_flex(&self) -> bool {
            self.flex
        }
        fn restore_launcher_after_flex(&self) -> bool {
            self.restore
        }
    }

    fn insert_fake_with_pid(
        st: &AppState,
        map: &mut HashMap<String, FakeSession>,
        id: &str,
        serial: &str,
        pid: u32,
        flex: bool,
        restore: bool,
    ) {
        if flex {
            st.register_flex_cleanup(id);
        }
        map.insert(
            id.to_string(),
            FakeSession {
                id: id.to_string(),
                serial: serial.to_string(),
                pid,
                flex,
                restore,
            },
        );
    }

    fn insert_fake(
        st: &AppState,
        map: &mut HashMap<String, FakeSession>,
        id: &str,
        serial: &str,
        flex: bool,
        restore: bool,
    ) {
        insert_fake_with_pid(st, map, id, serial, 1000, flex, restore);
    }

    #[test]
    fn test_poison_error_format() {
        let m = Mutex::new(10);
        let _ = std::panic::catch_unwind(|| {
            let _guard = m.lock().unwrap();
            panic!("poison trigger");
        });
        let err = m.lock().unwrap_err();
        let formatted = poison_error(err);
        assert!(formatted.starts_with("Mutex lock poisoned:"));
    }

    #[test]
    fn restarting_flag_is_consumed_once() {
        let st = AppState::default();
        assert!(!st.take_restarting("s1"));
        st.mark_restarting("s1");
        assert!(st.take_restarting("s1"));
        assert!(!st.take_restarting("s1"));
    }

    #[test]
    fn flex_cleanup_token_claims_once_and_clears_on_restart() {
        let st = AppState::default();
        st.register_flex_cleanup("flex-1");
        assert!(st.claim_flex_cleanup("flex-1"));
        assert!(!st.claim_flex_cleanup("flex-1"));

        st.register_flex_cleanup("flex-2");
        st.mark_restarting("flex-2");
        assert!(!st.claim_flex_cleanup("flex-2"));
    }

    #[test]
    fn every_flex_end_path_claims_restore_exactly_once_and_restart_skips() {
        let end_paths = [
            FlexEndPath::UserStop,
            FlexEndPath::WindowClose,
            FlexEndPath::ProcessExit,
            FlexEndPath::Replaced,
            FlexEndPath::Disconnect,
        ];

        for path in end_paths {
            let st = AppState::default();
            let mut map = HashMap::new();
            insert_fake(&st, &mut map, "flex-1", "SER1", true, true);

            let first = st
                .end_session_in_map(&mut map, "flex-1", path, false)
                .expect("first removal should return session");
            let req = first.1.expect("flex session should emit cleanup request");
            assert_eq!(req.serial, "SER1");
            assert_eq!(req.path, path);
            assert!(req.restore_launcher);
            assert!(!req.skip_for_restart);

            // Second end attempt (e.g. Terminated after UserStop/WindowClose/Disconnect) is a no-op.
            assert!(st
                .end_session_in_map(&mut map, "flex-1", FlexEndPath::ProcessExit, false)
                .is_none());
            assert!(!st.claim_flex_cleanup("flex-1"));
        }

        // In-place restart must skip restore and never trigger on subsequent Terminated.
        let st = AppState::default();
        let mut map = HashMap::new();
        insert_fake(&st, &mut map, "flex-r", "SER1", true, true);
        let (_, req) = st
            .end_session_in_map(&mut map, "flex-r", FlexEndPath::Replaced, true)
            .expect("restart removal should return session");
        let req = req.expect("restart emits skipped_restart request for logging");
        assert!(req.skip_for_restart);
        st.mark_restarting("flex-r");
        assert!(st
            .end_session_in_map(&mut map, "flex-r", FlexEndPath::ProcessExit, false)
            .is_none());
    }

    #[test]
    fn non_flex_and_other_active_vd_guards_work() {
        let st = AppState::default();
        let mut map = HashMap::new();
        insert_fake(&st, &mut map, "mirror-1", "SER1", false, true);
        let (_, req) = st
            .end_session_in_map(&mut map, "mirror-1", FlexEndPath::UserStop, false)
            .unwrap();
        assert!(req.is_none());

        // Two virtual-display sessions on same serial: first end skips, last end restores.
        insert_fake(&st, &mut map, "flex-main", "SER1", true, true);
        insert_fake(&st, &mut map, "app-win", "SER1", true, true);
        let (_, req1) = st
            .end_session_in_map(&mut map, "flex-main", FlexEndPath::UserStop, false)
            .unwrap();
        assert!(req1.unwrap().skip_for_restart);

        let (_, req2) = st
            .end_session_in_map(&mut map, "app-win", FlexEndPath::WindowClose, false)
            .unwrap();
        assert!(!req2.unwrap().skip_for_restart);
    }

    #[test]
    fn flex_restore_outcome_decision_matrix() {
        assert_eq!(
            decide_flex_restore_outcome(true, true, Some(true)),
            FlexRestoreOutcome::SkippedRestart
        );
        assert_eq!(
            decide_flex_restore_outcome(false, false, Some(true)),
            FlexRestoreOutcome::SkippedSetting
        );
        assert_eq!(
            decide_flex_restore_outcome(false, true, Some(true)),
            FlexRestoreOutcome::Run
        );
        assert_eq!(
            decide_flex_restore_outcome(false, true, Some(false)),
            FlexRestoreOutcome::Deferred
        );
        assert_eq!(
            decide_flex_restore_outcome(false, true, None),
            FlexRestoreOutcome::Deferred
        );
    }

    #[test]
    fn shared_woke_by_us_flag_and_keep_mirror_pref_roundtrip() {
        let st = AppState::default();
        assert_eq!(st.woke_by_us("SER1"), None);
        st.set_woke_by_us("SER1", Some(ScreenWakeSource::SecureContent));
        assert_eq!(st.woke_by_us("SER1"), Some(ScreenWakeSource::SecureContent));
        st.clear_woke_by_us("SER1");
        assert_eq!(st.woke_by_us("SER1"), None);

        // SPEC-29 SessionWake sync updates AppState::woke_by_us, and never
        // clobbers an in-progress MirrorKeepAlive transition.
        st.sync_session_wake("SER1", Some(crate::secure_watch::WakeReason::Secure));
        assert_eq!(st.woke_by_us("SER1"), Some(ScreenWakeSource::SecureContent));
        st.sync_session_wake("SER1", None);
        assert_eq!(st.woke_by_us("SER1"), None);

        st.set_woke_by_us("SER1", Some(ScreenWakeSource::MirrorKeepAlive));
        st.sync_session_wake("SER1", None);
        assert_eq!(
            st.woke_by_us("SER1"),
            Some(ScreenWakeSource::MirrorKeepAlive)
        );
        st.clear_woke_by_us("SER1");
        assert_eq!(st.woke_by_us("SER1"), None);

        assert!(st.keep_mirror_on_power_for_serial("SER1"));
        st.set_keep_mirror_on_power_for_serial("SER1", false);
        assert!(!st.keep_mirror_on_power_for_serial("SER1"));
    }

    #[test]
    fn old_process_exit_cannot_end_replacement_session_with_different_pid() {
        let st = AppState::default();
        let mut map = HashMap::new();
        insert_fake_with_pid(&st, &mut map, "sess-1", "SER1", 1001, false, true);

        // Simulate in-place restart: sess-1 is removed and replaced by sess-2 (pid 2002).
        let (old, _) = st
            .begin_in_place_restart_in_map(&mut map, "SER1", None, |_| true)
            .expect("restart should remove sess-1");
        assert_eq!(old.id, "sess-1");
        assert!(st.is_restarting_serial("SER1"));

        insert_fake_with_pid(&st, &mut map, "sess-2", "SER1", 2002, false, true);
        st.finish_serial_restart("SER1");
        assert!(!st.is_restarting_serial("SER1"));

        // Late exit of pid 1001 (even if misdirected at sess-2's id) must NEVER end sess-2.
        assert!(st
            .end_session_for_exit_in_map(&mut map, "sess-1", 1001, false)
            .is_none());
        assert!(st
            .end_session_for_exit_in_map(&mut map, "sess-2", 1001, false)
            .is_none());
        assert!(map.contains_key("sess-2"));
        assert!(st.take_restarting("sess-1"));
        assert!(!st.take_restarting("sess-2"));

        // Only process exit matching (sess-2, 2002) ends sess-2.
        let (ended, _) = st
            .end_session_for_exit_in_map(&mut map, "sess-2", 2002, false)
            .expect("matching id+pid must end session");
        assert_eq!(ended.pid, 2002);
        assert!(map.is_empty());
    }

    #[test]
    fn in_place_restart_keeps_serial_restarting_and_pins_expected_session() {
        let st = AppState::default();
        let mut map = HashMap::new();
        insert_fake_with_pid(&st, &mut map, "sess-a", "SER1", 101, true, true);

        let (old, flex_req) = st
            .begin_in_place_restart_in_map(&mut map, "SER1", Some("sess-a"), |_| true)
            .unwrap();
        assert_eq!(old.id, "sess-a");
        assert!(flex_req.unwrap().skip_for_restart);
        assert!(map.is_empty());
        assert!(st.is_restarting_serial("SER1"));

        // Spawn replacement sess-b, then release the serial restart guard.
        insert_fake_with_pid(&st, &mut map, "sess-b", "SER1", 202, true, true);
        st.finish_serial_restart("SER1");

        // A stale watcher pinned to sess-a must NOT match sess-b.
        assert!(st
            .begin_in_place_restart_in_map(&mut map, "SER1", Some("sess-a"), |_| true)
            .is_none());
        assert!(map.contains_key("sess-b"));
        assert!(!st.is_restarting_serial("SER1"));
    }

    #[test]
    fn stderr_tail_keeps_last_50_lines_and_strips_notification_text() {
        let mut tail = StderrTail::default();
        for i in 1..=65 {
            tail.push_chunk(&format!("INFO: line {i}\r\n"));
        }
        tail.push_chunk("NotificationRecord(0|com.whatsapp|123|null|1000)\n");
        tail.push_chunk("Bundle[{android.title=Alice, android.text=Secret OTP 9999}]\n");
        tail.push_chunk("ERROR: Device disconnected");
        tail.finish();

        let all = tail.last_lines(MAX_STDERR_LINES);
        assert_eq!(all.len(), MAX_STDERR_LINES);
        assert_eq!(all.last().unwrap(), "ERROR: Device disconnected");
        assert!(!all.iter().any(|l| l.contains("Secret OTP 9999")));
        assert!(all.iter().any(|l| l == "[redacted notification text]"));

        let last5 = tail.last_lines(5);
        assert_eq!(last5.len(), 5);
        assert_eq!(last5[0], "INFO: line 64");
        assert_eq!(last5[1], "INFO: line 65");
        assert_eq!(last5[2], "[redacted notification text]");
        assert_eq!(last5[3], "[redacted notification text]");
        assert_eq!(last5[4], "ERROR: Device disconnected");
    }
}
