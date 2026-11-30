use crate::kvm::client::KvmClientHandle;
use crate::kvm::discovery::DiscoveryManager;
use crate::kvm::hooks::HookController;
use crate::kvm::identity::{Identity, TrustStore};
use crate::kvm::protocol::TopologyConfig;
use crate::kvm::server::KvmServerHandle;
use crate::secure_watch::{SessionWake, WatchHandle};
use std::collections::HashMap;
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
    fn is_flex(&self) -> bool;
    fn restore_launcher_after_flex(&self) -> bool;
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
}

impl HasSessionMeta for Session {
    fn session_id(&self) -> &str {
        &self.id
    }

    fn serial(&self) -> &str {
        &self.serial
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
    /// Flex session ids eligible for launcher cleanup when the session truly ends.
    /// Claimed at most once so stop_mirror / window Destroyed / Terminated never run it twice.
    pub flex_cleanup_tokens: Mutex<std::collections::HashSet<String>>,
    /// Serials waiting for the phone screen to turn on & unlock to finish launcher restore.
    pub pending_launcher_restore: Mutex<std::collections::HashSet<String>>,
    /// Latest per-serial Flex launcher-restore preference from launch settings.
    pub restore_launcher_by_serial: Mutex<HashMap<String, bool>>,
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
        fn is_flex(&self) -> bool {
            self.flex
        }
        fn restore_launcher_after_flex(&self) -> bool {
            self.restore
        }
    }

    fn insert_fake(
        st: &AppState,
        map: &mut HashMap<String, FakeSession>,
        id: &str,
        serial: &str,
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
                flex,
                restore,
            },
        );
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
}
