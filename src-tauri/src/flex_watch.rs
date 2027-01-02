//! Flex virtual-display post-wake stall detection and in-place recovery.
//!
//! When a phone sleeps and wakes during a Flex (`--new-display`) session, the
//! scrcpy process often stays alive while its video stream stalls indefinitely
//! at `INFO: 0 fps`. On a static screen with no sleep/lock cycle, `0 fps` is
//! normal (scrcpy only encodes frames when display content changes). This module
//! pairs `--print-fps` output from the scrcpy child with filtered on-device
//! power/keyguard probes so stalled Flex sessions restart in place once per
//! sleep/lock -> awake+unlocked transition, never restarting on static screens
//! and applying exponential back-off across repeated wake stalls.
//!
//! A display that reads `state OFF` twice while the phone is awake and unlocked
//! is restarted too, without needing to have seen the sleep or any frame. A
//! display that read ON all through the lock is not restarted for `0 fps`.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tauri::{AppHandle, Manager};
use tokio::sync::mpsc;

use crate::state::AppState;

/// Consecutive `0 fps` ticks while awake & unlocked after a sleep/lock cycle.
pub const POST_WAKE_STALL_SECS: u32 = 3;
/// Base cooldown (seconds) after an automatic in-place restart.
pub const BASE_BACKOFF_SECS: u64 = 10;
/// Maximum cooldown (seconds) between automatic restarts.
pub const MAX_BACKOFF_SECS: u64 = 120;
/// Consecutive non-zero FPS reports required to consider a restarted session healthy.
pub const HEALTHY_FRAMES_TO_RESET_BACKOFF: u32 = 3;
/// Poll cadence for phone power/keyguard state while a Flex session is active.
pub const SCREEN_POLL_INTERVAL: Duration = Duration::from_secs(3);
const POWER_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
/// Consecutive `state OFF` readings of the Flex display before a restart.
const DISPLAY_OFF_READS: u32 = 2;
/// A display that stayed on this long ends the restart back-off.
const DISPLAY_ON_RESETS_BACKOFF_MS: u64 = 30_000;

pub(crate) const POWER_PROBE_SCRIPT: &str = concat!(
    "dumpsys power | grep -E 'mWakefulness=|Display Power: state='; ",
    "echo __FL_WIN__; ",
    "dumpsys window policy 2>/dev/null | grep -E 'mDreamingLockscreen=|mShowingLockscreen=|isStatusBarKeyguard=|mKeyguardShowing=|KeyguardStateMonitor: mIsShowing=|KeyguardShowing='; ",
    "true",
);

pub(crate) fn power_probe_timeout() -> Duration {
    POWER_PROBE_TIMEOUT
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhonePowerState {
    /// Awake and unlocked (and physical panel on unless `--turn-screen-off` is active).
    Active,
    /// Phone is asleep/dozing (or physical panel off when `--turn-screen-off` is false).
    Asleep,
    /// Phone is awake on the lockscreen / keyguard.
    Locked,
    /// State could not be determined (ADB failure or unparseable output).
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StallDecision {
    KeepAlive,
    RestartInPlace,
}

#[derive(Debug, Clone, Copy)]
pub enum FpsWatchEvent {
    FpsCounterStarted,
    FpsSample(u32),
}

#[derive(Debug, Clone, Default)]
struct BackoffRecord {
    consecutive_restarts: u32,
    last_restart_ms: Option<u64>,
    dark: DisplayOff,
}

/// A Flex display that stays off. Kept per serial because a restart makes a new
/// session, and "once per wake" has to outlive it.
#[derive(Debug, Clone, Default)]
struct DisplayOff {
    session_id: String,
    off_reads: u32,
    on_since_ms: Option<u64>,
    restarted: bool,
    /// Running totals for the frame detector: `state ON`, and OFF or unreadable.
    on_total: u64,
    bad_total: u64,
}

impl DisplayOff {
    fn follow(&mut self, session_id: &str) {
        if self.session_id != session_id {
            self.session_id = session_id.to_string();
            self.off_reads = 0;
            self.on_since_ms = None;
            self.on_total = 0;
            self.bad_total = 0;
        }
    }
}

static BACKOFF_STATE: OnceLock<Mutex<HashMap<String, BackoffRecord>>> = OnceLock::new();

fn backoff_map() -> &'static Mutex<HashMap<String, BackoffRecord>> {
    BACKOFF_STATE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn get_backoff_for_serial(serial: &str) -> (u32, Option<u64>) {
    backoff_map()
        .lock()
        .ok()
        .and_then(|m| {
            m.get(serial)
                .map(|r| (r.consecutive_restarts, r.last_restart_ms))
        })
        .unwrap_or((0, None))
}

pub fn record_restart_for_serial(serial: &str, at_ms: u64) -> u32 {
    if let Ok(mut map) = backoff_map().lock() {
        let entry = map.entry(serial.to_string()).or_default();
        entry.consecutive_restarts = entry.consecutive_restarts.saturating_add(1);
        entry.last_restart_ms = Some(at_ms);
        return entry.consecutive_restarts;
    }
    1
}

/// The frame detector restarted the watched session: the dark-display check must
/// not restart again in the same wake.
fn mark_wake_restarted(serial: &str, session_id: &str) {
    if let Ok(mut map) = backoff_map().lock() {
        if let Some(record) = map.get_mut(serial) {
            if record.dark.session_id == session_id {
                record.dark.restarted = true;
            }
        }
    }
}

/// Ends the back-off. The dark-display state stays: a process exiting during a
/// restart must not allow a second restart in the same wake.
pub fn reset_backoff_for_serial(serial: &str) {
    if let Ok(mut map) = backoff_map().lock() {
        if let Some(record) = map.get_mut(serial) {
            record.consecutive_restarts = 0;
            record.last_restart_ms = None;
        }
    }
}

/// Exponential back-off in seconds after `consecutive_restarts` restarts:
/// `0 -> 0`, `1 -> 10`, `2 -> 20`, `3 -> 40`, `4 -> 80`, `>= 5 -> 120`.
pub fn restart_backoff_secs(consecutive_restarts: u32) -> u64 {
    if consecutive_restarts == 0 {
        return 0;
    }
    let shift = (consecutive_restarts - 1).min(10);
    BASE_BACKOFF_SECS
        .saturating_mul(1u64 << shift)
        .min(MAX_BACKOFF_SECS)
}

/// True when scrcpy's `--print-fps` counter has started emitting samples.
pub fn is_fps_counter_started(chunk: &str) -> bool {
    chunk.contains("FPS counter started")
}

/// Parse a single scrcpy `--print-fps` line such as `INFO: 0 fps` or
/// `INFO: 27 fps (+2 frames skipped)`.
pub fn parse_fps_line(line: &str) -> Option<u32> {
    let after_info = line.split("INFO:").nth(1)?.trim();
    let (num_str, rest) = after_info.split_once(" fps")?;
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) && !rest.starts_with('(') {
        return None;
    }
    num_str.trim().parse::<u32>().ok()
}

/// Extract all FPS samples from a stdout/stderr chunk in order.
pub fn parse_fps_samples(chunk: &str) -> Vec<u32> {
    chunk.lines().filter_map(parse_fps_line).collect()
}

/// Parse phone wakefulness and lockscreen state from filtered `dumpsys power` + `dumpsys window policy`.
pub fn parse_phone_power_state(
    power: &str,
    window: &str,
    turn_screen_off: bool,
) -> PhonePowerState {
    let mut wakefulness: Option<bool> = None;
    let mut display_on: Option<bool> = None;

    for raw in power.lines() {
        let line = raw.trim();
        if let Some(val) = line.strip_prefix("mWakefulness=") {
            let v = val.trim();
            if v.eq_ignore_ascii_case("Awake") {
                wakefulness = Some(true);
            } else if v.eq_ignore_ascii_case("Asleep") || v.eq_ignore_ascii_case("Dozing") {
                wakefulness = Some(false);
            }
        } else if line.contains("Display Power: state=OFF")
            || line.contains("Display Power: state=DOZE")
        {
            display_on = Some(false);
        } else if line.contains("Display Power: state=ON") {
            display_on = Some(true);
        }
    }

    if wakefulness == Some(false) {
        return PhonePowerState::Asleep;
    }

    let combined = format!("{power}\n{window}");
    let locked = combined.contains("mDreamingLockscreen=true")
        || combined.contains("mShowingLockscreen=true")
        || combined.contains("isStatusBarKeyguard=true")
        || combined.contains("mKeyguardShowing=true")
        || combined.contains("KeyguardStateMonitor: mIsShowing=true")
        || combined.contains("KeyguardShowing=true");

    if locked {
        return PhonePowerState::Locked;
    }

    match wakefulness {
        Some(true) => {
            if !turn_screen_off && display_on == Some(false) {
                PhonePowerState::Asleep
            } else {
                PhonePowerState::Active
            }
        }
        Some(false) => PhonePowerState::Asleep,
        None => match display_on {
            Some(false) if !turn_screen_off => PhonePowerState::Asleep,
            Some(true) => PhonePowerState::Active,
            _ => PhonePowerState::Unknown,
        },
    }
}

/// Pure stall detector state machine for a single Flex session.
#[derive(Debug, Clone)]
pub struct FlexStallDetector {
    pub fps_started: bool,
    pub power: PhonePowerState,
    pub saw_sleep_or_lock: bool,
    pub active_zero_fps: u32,
    pub consecutive_nonzero_fps: u32,
    pub consecutive_restarts: u32,
    pub last_restart_ms: Option<u64>,
    /// Display reading totals already seen.
    seen_on: u64,
    seen_bad: u64,
    /// Since the phone was last awake and unused: an ON read waiting for a probe
    /// that still says asleep, one confirmed so, and any read that was not ON.
    on_pending: bool,
    on_while_asleep: bool,
    read_not_on: bool,
}

impl FlexStallDetector {
    pub fn new(consecutive_restarts: u32, last_restart_ms: Option<u64>) -> Self {
        Self {
            fps_started: false,
            power: PhonePowerState::Unknown,
            saw_sleep_or_lock: false,
            active_zero_fps: 0,
            consecutive_nonzero_fps: 0,
            consecutive_restarts,
            last_restart_ms,
            seen_on: 0,
            seen_bad: 0,
            on_pending: false,
            on_while_asleep: false,
            read_not_on: false,
        }
    }

    pub fn on_fps_started(&mut self) {
        self.fps_started = true;
    }

    /// Update the phone power state and re-evaluate whether a stall restart should fire.
    pub fn on_power_state(&mut self, next: PhonePowerState, now_ms: u64) -> StallDecision {
        let asleep = |p| matches!(p, PhonePowerState::Asleep | PhonePowerState::Locked);
        if asleep(next) {
            // Read between two probes that both say asleep: read while asleep.
            if asleep(self.power) {
                self.on_while_asleep |= self.on_pending;
            } else {
                self.on_pending = false;
            }
        } else if !self.saw_sleep_or_lock {
            self.on_pending = false;
            self.on_while_asleep = false;
            self.read_not_on = false;
        }
        self.power = next;
        match next {
            PhonePowerState::Asleep | PhonePowerState::Locked => {
                self.saw_sleep_or_lock = true;
                self.active_zero_fps = 0;
                StallDecision::KeepAlive
            }
            PhonePowerState::Unknown => {
                self.active_zero_fps = 0;
                StallDecision::KeepAlive
            }
            PhonePowerState::Active => self.evaluate(now_ms),
        }
    }

    /// Feed a `--print-fps` sample. Returns `true` when enough healthy frames
    /// arrived to reset any prior restart back-off.
    pub fn on_fps_sample(&mut self, fps: u32, now_ms: u64) -> (StallDecision, bool) {
        self.fps_started = true;
        if fps > 0 {
            self.active_zero_fps = 0;
            self.saw_sleep_or_lock = false;
            self.consecutive_nonzero_fps = self.consecutive_nonzero_fps.saturating_add(1);
            let mut reset_backoff = false;
            if self.consecutive_nonzero_fps >= HEALTHY_FRAMES_TO_RESET_BACKOFF
                && (self.consecutive_restarts > 0 || self.last_restart_ms.is_some())
            {
                self.consecutive_restarts = 0;
                self.last_restart_ms = None;
                reset_backoff = true;
            }
            return (StallDecision::KeepAlive, reset_backoff);
        }

        self.consecutive_nonzero_fps = 0;
        if self.power == PhonePowerState::Active {
            self.active_zero_fps = self.active_zero_fps.saturating_add(1);
            (self.evaluate(now_ms), false)
        } else {
            self.active_zero_fps = 0;
            (StallDecision::KeepAlive, false)
        }
    }

    /// Running totals of the display readings: `state ON`, and OFF or unreadable.
    pub fn on_display_reads(&mut self, on_total: u64, bad_total: u64) {
        if on_total > self.seen_on
            && matches!(
                self.power,
                PhonePowerState::Asleep | PhonePowerState::Locked
            )
        {
            self.on_pending = true;
        }
        self.read_not_on |= bad_total > self.seen_bad;
        self.seen_on = on_total;
        self.seen_bad = bad_total;
    }

    fn evaluate(&mut self, now_ms: u64) -> StallDecision {
        if !self.fps_started
            || self.power != PhonePowerState::Active
            || !self.saw_sleep_or_lock
            || self.active_zero_fps < POST_WAKE_STALL_SECS
        {
            return StallDecision::KeepAlive;
        }
        if let Some(prev_ms) = self.last_restart_ms {
            let cooldown_ms = restart_backoff_secs(self.consecutive_restarts).saturating_mul(1000);
            if now_ms.saturating_sub(prev_ms) < cooldown_ms {
                return StallDecision::KeepAlive;
            }
        }
        // Consume the wake cycle so at most one automatic restart fires per wake transition.
        self.saw_sleep_or_lock = false;
        self.active_zero_fps = 0;
        // A display that stayed on all along is only showing a still picture.
        if self.on_while_asleep && !self.read_not_on {
            return StallDecision::KeepAlive;
        }
        StallDecision::RestartInPlace
    }
}

fn power_states() -> &'static Mutex<HashMap<String, PhonePowerState>> {
    static STATES: OnceLock<Mutex<HashMap<String, PhonePowerState>>> = OnceLock::new();
    STATES.get_or_init(Mutex::default)
}

/// What the watcher of a session saw last; `None` once it stops watching.
fn publish_power_state(session_id: &str, power: Option<PhonePowerState>) {
    if let Ok(mut map) = power_states().lock() {
        match power {
            Some(power) => map.insert(session_id.to_string(), power),
            None => map.remove(session_id),
        };
    }
}

/// Phone load is read only while the phone is known to be awake and unlocked
/// (SPEC-47 section 3). No probe of its own: unknown, or a lost link, says no.
pub(crate) fn load_readable(session_id: &str) -> bool {
    power_states()
        .lock()
        .is_ok_and(|map| map.get(session_id) == Some(&PhonePowerState::Active))
}

/// The Flex window itself, not an app window on a display of its own.
pub fn is_flex_session(args: &[String]) -> bool {
    args.iter().any(|a| a == "--flex-display")
        && !args.iter().any(|a| a.starts_with("--start-app="))
}

/// Readings so far of this session's display: `state ON`, and OFF or unreadable.
/// None for another window of the same phone, whose display nobody reads.
pub fn display_read_totals(serial: &str, session_id: &str) -> (u64, u64) {
    backoff_map()
        .lock()
        .ok()
        .and_then(|m| {
            m.get(serial)
                .filter(|r| r.dark.session_id == session_id)
                .map(|r| (r.dark.on_total, r.dark.bad_total))
        })
        .unwrap_or((0, 0))
}

/// One `dumpsys display` reading of a Flex session's display. `None` = it could
/// not be read.
pub fn note_display_state(serial: &str, session_id: &str, on: Option<bool>, now_ms: u64) {
    let Ok(mut map) = backoff_map().lock() else {
        return;
    };
    let record = map.entry(serial.to_string()).or_default();
    record.dark.follow(session_id);
    if on != Some(true) {
        record.dark.bad_total += 1;
        record.dark.on_since_ms = None;
        // An unreadable reading breaks the row of OFF readings.
        record.dark.off_reads = match on {
            Some(_) => record.dark.off_reads.saturating_add(1),
            None => 0,
        };
        return;
    }
    record.dark.on_total += 1;
    record.dark.off_reads = 0;
    record.dark.restarted = false;
    let since = *record.dark.on_since_ms.get_or_insert(now_ms);
    if now_ms.saturating_sub(since) >= DISPLAY_ON_RESETS_BACKOFF_MS {
        record.consecutive_restarts = 0;
        record.last_restart_ms = None;
    }
}

/// Right after a power probe: whether a display that stayed off needs a restart.
/// A `true` answer is already counted as a restart.
pub fn take_display_off_restart(
    serial: &str,
    session_id: &str,
    power: PhonePowerState,
    now_ms: u64,
) -> bool {
    let Ok(mut map) = backoff_map().lock() else {
        return false;
    };
    let record = map.entry(serial.to_string()).or_default();
    // Only the watched window has a say: any other one changes nothing.
    if record.dark.session_id != session_id {
        return false;
    }
    if power != PhonePowerState::Active {
        record.dark.off_reads = 0;
        if power != PhonePowerState::Unknown {
            record.dark.restarted = false;
        }
        return false;
    }
    let cooldown_ms = restart_backoff_secs(record.consecutive_restarts).saturating_mul(1000);
    let cooling = record
        .last_restart_ms
        .is_some_and(|last| now_ms.saturating_sub(last) < cooldown_ms);
    if record.dark.off_reads < DISPLAY_OFF_READS || record.dark.restarted || cooling {
        return false;
    }
    record.dark.off_reads = 0;
    record.dark.restarted = true;
    record.consecutive_restarts = record.consecutive_restarts.saturating_add(1);
    record.last_restart_ms = Some(now_ms);
    true
}

async fn query_phone_power_state(
    app: &AppHandle,
    serial: &str,
    turn_screen_off: bool,
) -> PhonePowerState {
    // adb_cmd uses tauri_plugin_shell::process::Command, which sets CREATE_NO_WINDOW on Windows.
    let Ok(cmd) = crate::commands::adb_cmd(app).await else {
        return PhonePowerState::Unknown;
    };
    let Ok(Ok(out)) = tokio::time::timeout(
        POWER_PROBE_TIMEOUT,
        cmd.args(["-s", serial, "shell", POWER_PROBE_SCRIPT])
            .output(),
    )
    .await
    else {
        return PhonePowerState::Unknown;
    };
    if !out.status.success() && out.stdout.is_empty() {
        return PhonePowerState::Unknown;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let (power, window) = stdout.split_once("__FL_WIN__").unwrap_or((&stdout, ""));
    parse_phone_power_state(power, window, turn_screen_off)
}

fn session_still_active(app: &AppHandle, session_id: &str) -> bool {
    app.try_state::<AppState>()
        .and_then(|st| st.sessions.lock().ok().map(|m| m.contains_key(session_id)))
        .unwrap_or(false)
}

/// Spawn a background stall monitor for an active Flex display session.
/// Returns a channel sender for feeding `--print-fps` events from scrcpy output.
pub fn spawn_flex_watcher(
    app: AppHandle,
    session_id: String,
    serial: String,
    turn_screen_off: bool,
) -> mpsc::UnboundedSender<FpsWatchEvent> {
    let (tx, mut rx) = mpsc::unbounded_channel::<FpsWatchEvent>();

    tauri::async_runtime::spawn(async move {
        let (restarts, last_ms) = get_backoff_for_serial(&serial);
        let mut detector = FlexStallDetector::new(restarts, last_ms);
        let mut poll_tick = tokio::time::interval(SCREEN_POLL_INTERVAL);
        poll_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        loop {
            tokio::select! {
                maybe_ev = rx.recv() => {
                    let Some(ev) = maybe_ev else {
                        break;
                    };
                    let ts = now_ms();
                    let (on, bad) = display_read_totals(&serial, &session_id);
                    detector.on_display_reads(on, bad);
                    let decision = match ev {
                        FpsWatchEvent::FpsCounterStarted => {
                            detector.on_fps_started();
                            StallDecision::KeepAlive
                        }
                        FpsWatchEvent::FpsSample(fps) => {
                            let (dec, reset) = detector.on_fps_sample(fps, ts);
                            if reset {
                                reset_backoff_for_serial(&serial);
                            }
                            dec
                        }
                    };
                    if decision == StallDecision::RestartInPlace {
                        if !session_still_active(&app, &session_id) {
                            break;
                        }
                        record_restart_for_serial(&serial, ts);
                        mark_wake_restarted(&serial, &session_id);
                        let _ = crate::commands::restart_flex_session_in_place(&app, &session_id).await;
                        break;
                    }
                }
                _ = poll_tick.tick() => {
                    if !session_still_active(&app, &session_id) {
                        break;
                    }
                    let power = query_phone_power_state(&app, &serial, turn_screen_off).await;
                    if !session_still_active(&app, &session_id) {
                        break;
                    }
                    publish_power_state(&session_id, Some(power));
                    let ts = now_ms();
                    // Readings so far were taken under the previous power state.
                    let (on, bad) = display_read_totals(&serial, &session_id);
                    detector.on_display_reads(on, bad);
                    // A long stretch with the display on may have ended the back-off.
                    (detector.consecutive_restarts, detector.last_restart_ms) =
                        get_backoff_for_serial(&serial);
                    let stalled =
                        detector.on_power_state(power, ts) == StallDecision::RestartInPlace;
                    if stalled {
                        record_restart_for_serial(&serial, ts);
                        mark_wake_restarted(&serial, &session_id);
                    }
                    if stalled || take_display_off_restart(&serial, &session_id, power, ts) {
                        let _ = crate::commands::restart_flex_session_in_place(&app, &session_id).await;
                        break;
                    }
                }
            }
        }
        publish_power_state(&session_id, None);
    });

    tx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_load_is_read_only_while_the_phone_is_known_to_be_unlocked() {
        let id = "load-gate-test";
        assert!(!load_readable(id), "nothing seen yet");
        for power in [
            PhonePowerState::Locked,
            PhonePowerState::Asleep,
            PhonePowerState::Unknown,
        ] {
            publish_power_state(id, Some(power));
            assert!(!load_readable(id), "{power:?}");
        }
        publish_power_state(id, Some(PhonePowerState::Active));
        assert!(load_readable(id), "starts by itself after an unlock");
        publish_power_state(id, None);
        assert!(!load_readable(id), "the watcher is gone");
    }

    /// A lock and unlock with a still picture; `reads` are the display readings
    /// (`true` = ON) taken while the phone was locked.
    fn locked_then_still(reads: &[bool]) -> (FlexStallDetector, StallDecision) {
        let mut d = FlexStallDetector::new(0, None);
        d.on_fps_started();
        d.on_power_state(PhonePowerState::Active, 1_000);
        let (mut on, mut bad) = (0, 0);
        d.on_power_state(PhonePowerState::Locked, 4_000);
        for &lit in reads {
            if lit {
                on += 1;
            } else {
                bad += 1;
            }
            d.on_display_reads(on, bad);
        }
        d.on_power_state(PhonePowerState::Locked, 7_000);
        d.on_power_state(PhonePowerState::Active, 10_000);
        // ON again after the wake.
        d.on_display_reads(on + 1, bad);
        d.on_fps_sample(0, 11_000);
        d.on_fps_sample(0, 12_000);
        let last = d.on_fps_sample(0, 13_000).0;
        (d, last)
    }

    #[test]
    fn a_display_on_throughout_the_lock_is_not_restarted_for_a_still_picture() {
        let (mut d, decision) = locked_then_still(&[true, true]);
        assert_eq!(decision, StallDecision::KeepAlive);
        assert!(!d.saw_sleep_or_lock, "it must not fire later either");
        d.on_display_reads(3, 1);
        assert_eq!(d.on_fps_sample(0, 14_000).0, StallDecision::KeepAlive);
    }

    #[test]
    fn a_display_read_off_or_unreadable_keeps_the_frame_restart() {
        for reads in [&[false, true][..], &[true, false, true][..]] {
            assert_eq!(locked_then_still(reads).1, StallDecision::RestartInPlace);
        }
    }

    #[test]
    fn a_lock_without_any_display_read_restarts_as_before() {
        assert_eq!(locked_then_still(&[]).1, StallDecision::RestartInPlace);
    }

    #[test]
    fn readings_are_counted_as_on_or_not() {
        let s = "read-totals";
        note_display_state(s, "a", Some(true), 1_000);
        note_display_state(s, "a", Some(false), 2_000);
        note_display_state(s, "a", None, 3_000);
        assert_eq!(display_read_totals(s, "a"), (1, 2));
        // An app window of the same phone must not borrow the Flex readings.
        assert_eq!(display_read_totals(s, "app-window"), (0, 0));
    }

    #[test]
    fn an_unreadable_reading_breaks_the_row_of_off_readings() {
        let s = "off-gap";
        note_display_state(s, "a", Some(false), 1_000);
        note_display_state(s, "a", None, 2_500);
        note_display_state(s, "a", Some(false), 4_000);
        assert!(!take_display_off_restart(
            s,
            "a",
            PhonePowerState::Active,
            5_000
        ));
    }

    fn off_twice(serial: &str, session: &str, at: u64) {
        note_display_state(serial, session, Some(false), at);
        note_display_state(serial, session, Some(false), at + 1_500);
    }

    #[test]
    fn a_display_left_off_restarts_once_even_without_a_seen_lock() {
        let s = "off-no-lock";
        assert!(!take_display_off_restart(
            s,
            "a",
            PhonePowerState::Active,
            1_000
        ));
        note_display_state(s, "a", Some(false), 2_000);
        assert!(!take_display_off_restart(
            s,
            "a",
            PhonePowerState::Active,
            2_500
        ));
        note_display_state(s, "a", Some(false), 3_500);
        assert!(take_display_off_restart(
            s,
            "a",
            PhonePowerState::Active,
            4_000
        ));
        // The new session's display is off too: one restart per wake.
        off_twice(s, "b", 100_000);
        assert!(!take_display_off_restart(
            s,
            "b",
            PhonePowerState::Active,
            102_000
        ));
        // A new wake allows one more.
        assert!(!take_display_off_restart(
            s,
            "b",
            PhonePowerState::Locked,
            103_000
        ));
        off_twice(s, "b", 104_000);
        assert!(take_display_off_restart(
            s,
            "b",
            PhonePowerState::Active,
            106_000
        ));
    }

    #[test]
    fn a_frame_after_the_wake_does_not_hide_the_dark_display() {
        let s = "off-after-frame";
        let mut frames = FlexStallDetector::new(0, None);
        frames.on_power_state(PhonePowerState::Asleep, 1_000);
        frames.on_power_state(PhonePowerState::Active, 2_000);
        frames.on_fps_sample(30, 2_500);
        assert!(!frames.saw_sleep_or_lock);
        off_twice(s, "a", 3_000);
        assert!(take_display_off_restart(
            s,
            "a",
            PhonePowerState::Active,
            5_000
        ));
    }

    #[test]
    fn a_display_on_for_30s_resets_the_back_off() {
        let s = "off-backoff";
        off_twice(s, "a", 1_000);
        assert!(take_display_off_restart(
            s,
            "a",
            PhonePowerState::Active,
            3_000
        ));
        // A still picture gives no frames: only the display state can tell.
        note_display_state(s, "b", Some(true), 4_000);
        note_display_state(s, "b", Some(true), 33_999);
        assert_eq!(get_backoff_for_serial(s).0, 1);
        note_display_state(s, "b", Some(true), 34_000);
        assert_eq!(get_backoff_for_serial(s), (0, None));
    }

    #[test]
    fn a_dark_display_waits_for_the_back_off() {
        let s = "off-waits";
        record_restart_for_serial(s, 1_000);
        off_twice(s, "a", 2_000);
        assert!(!take_display_off_restart(
            s,
            "a",
            PhonePowerState::Active,
            5_000
        ));
        assert!(take_display_off_restart(
            s,
            "a",
            PhonePowerState::Active,
            11_000
        ));
    }

    #[test]
    fn a_fresh_locked_probe_stops_a_restart_after_two_off_reads() {
        let s = "off-locking";
        off_twice(s, "a", 1_000);
        assert!(!take_display_off_restart(
            s,
            "a",
            PhonePowerState::Locked,
            3_000
        ));
        // Those reads belong to the lock: two new ones are needed.
        assert!(!take_display_off_restart(
            s,
            "a",
            PhonePowerState::Active,
            4_000
        ));
        off_twice(s, "a", 5_000);
        assert!(take_display_off_restart(
            s,
            "a",
            PhonePowerState::Active,
            7_000
        ));
    }

    #[test]
    fn a_back_off_reset_does_not_forget_the_restart_of_this_wake() {
        let s = "off-reset";
        off_twice(s, "a", 1_000);
        assert!(take_display_off_restart(
            s,
            "a",
            PhonePowerState::Active,
            3_000
        ));
        // The old process exiting resets the back-off.
        reset_backoff_for_serial(s);
        assert_eq!(get_backoff_for_serial(s), (0, None));
        off_twice(s, "b", 4_000);
        assert!(!take_display_off_restart(
            s,
            "b",
            PhonePowerState::Active,
            6_000
        ));
    }

    #[test]
    fn another_window_of_the_phone_does_not_disturb_a_dark_display() {
        let s = "off-two-windows";
        note_display_state(s, "a", Some(false), 1_000);
        // An app window's watcher probes between the two readings.
        assert!(!take_display_off_restart(
            s,
            "other",
            PhonePowerState::Active,
            1_100
        ));
        note_display_state(s, "a", Some(false), 2_500);
        for power in [
            PhonePowerState::Active,
            PhonePowerState::Unknown,
            PhonePowerState::Locked,
        ] {
            assert!(!take_display_off_restart(s, "other", power, 2_600));
        }
        assert!(take_display_off_restart(
            s,
            "a",
            PhonePowerState::Active,
            3_000
        ));
    }

    #[test]
    fn a_frame_restart_counts_as_the_restart_of_this_wake() {
        let s = "off-after-frame-restart";
        note_display_state(s, "a", Some(false), 1_000);
        // An app window of the same phone marks nothing.
        mark_wake_restarted(s, "other");
        note_display_state(s, "a", Some(false), 2_500);
        assert!(take_display_off_restart(
            s,
            "a",
            PhonePowerState::Active,
            3_000
        ));
        note_display_state(s, "b", Some(true), 20_000);
        mark_wake_restarted(s, "b");
        off_twice(s, "c", 100_000);
        assert!(!take_display_off_restart(
            s,
            "c",
            PhonePowerState::Active,
            102_000
        ));
        // The display reading ON arms it again.
        note_display_state(s, "c", Some(true), 103_000);
        off_twice(s, "c", 104_000);
        assert!(take_display_off_restart(
            s,
            "c",
            PhonePowerState::Active,
            106_000
        ));
    }

    #[test]
    fn only_the_flex_session_itself_is_watched_for_a_dark_display() {
        let args = |a: &[&str]| a.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert!(is_flex_session(&args(&["--new-display", "--flex-display"])));
        assert!(!is_flex_session(&args(&["--new-display"])));
        assert!(!is_flex_session(&args(&[
            "--new-display",
            "--flex-display",
            "--start-app=a.b"
        ])));
    }

    #[test]
    fn parses_scrcpy_print_fps_lines() {
        assert_eq!(parse_fps_line("INFO: 0 fps"), Some(0));
        assert_eq!(parse_fps_line("INFO: 20 fps\r\n"), Some(20));
        assert_eq!(parse_fps_line("INFO: 27 fps (+2 frames skipped)"), Some(27));
        assert_eq!(parse_fps_line("INFO: FPS counter started"), None);
        assert_eq!(
            parse_fps_line("[server] INFO: New display: 1280x960/160 (id=66)"),
            None
        );
        assert_eq!(parse_fps_line("DEBUG: User requested to quit"), None);
        assert_eq!(parse_fps_line("INFO: 12 fpsx"), None);
    }

    #[test]
    fn parses_multiline_fps_chunks() {
        let chunk = "INFO: FPS counter started\nINFO: Texture (D3D11VA): 1280x960\nINFO: 16 fps (+3 frames skipped)\nINFO: 0 fps\n";
        assert!(is_fps_counter_started(chunk));
        assert_eq!(parse_fps_samples(chunk), vec![16, 0]);
    }

    #[test]
    fn probe_script_is_filtered_and_polls_every_3s() {
        assert_eq!(SCREEN_POLL_INTERVAL, Duration::from_secs(3));
        assert!(POWER_PROBE_SCRIPT
            .contains("dumpsys power | grep -E 'mWakefulness=|Display Power: state='"));
        assert!(POWER_PROBE_SCRIPT.contains("dumpsys window policy 2>/dev/null | grep -E"));
        assert!(!POWER_PROBE_SCRIPT.contains("|| dumpsys window"));
    }

    #[test]
    fn parses_phone_power_state_variants() {
        let awake_on = "  mWakefulness=Awake\n  Display Power: state=ON\n";
        let unlocked_policy = "    mShowingLockscreen=false\n    isStatusBarKeyguard=false\n";
        assert_eq!(
            parse_phone_power_state(awake_on, unlocked_policy, false),
            PhonePowerState::Active
        );
        assert_eq!(
            parse_phone_power_state(awake_on, "", false),
            PhonePowerState::Active
        );

        let asleep = "  mWakefulness=Asleep\n  Display Power: state=OFF\n";
        assert_eq!(
            parse_phone_power_state(asleep, "", false),
            PhonePowerState::Asleep
        );
        assert_eq!(
            parse_phone_power_state(asleep, "", true),
            PhonePowerState::Asleep
        );

        let dozing = "  mWakefulness=Dozing\n  Display Power: state=DOZE\n";
        assert_eq!(
            parse_phone_power_state(dozing, "", false),
            PhonePowerState::Asleep
        );

        let locked = "  mWakefulness=Awake\n  Display Power: state=ON\n";
        assert_eq!(
            parse_phone_power_state(locked, "    isStatusBarKeyguard=true\n", false),
            PhonePowerState::Locked
        );
        assert_eq!(
            parse_phone_power_state(locked, "    mShowingLockscreen=true\n", false),
            PhonePowerState::Locked
        );
        assert_eq!(
            parse_phone_power_state(locked, "    KeyguardStateMonitor: mIsShowing=true\n", false),
            PhonePowerState::Locked
        );

        // --turn-screen-off keeps mWakefulness=Awake with Display Power: state=OFF while unlocked
        let screen_off_flag = "  mWakefulness=Awake\n  Display Power: state=OFF\n";
        assert_eq!(
            parse_phone_power_state(screen_off_flag, unlocked_policy, true),
            PhonePowerState::Active
        );
        assert_eq!(
            parse_phone_power_state(screen_off_flag, unlocked_policy, false),
            PhonePowerState::Asleep
        );

        assert_eq!(
            parse_phone_power_state("", "", false),
            PhonePowerState::Unknown
        );
        assert_eq!(
            parse_phone_power_state("garbage", "", false),
            PhonePowerState::Unknown
        );
    }

    #[test]
    fn backoff_scales_exponentially_and_caps() {
        assert_eq!(restart_backoff_secs(0), 0);
        assert_eq!(restart_backoff_secs(1), 10);
        assert_eq!(restart_backoff_secs(2), 20);
        assert_eq!(restart_backoff_secs(3), 40);
        assert_eq!(restart_backoff_secs(4), 80);
        assert_eq!(restart_backoff_secs(5), 120);
        assert_eq!(restart_backoff_secs(9), 120);
    }

    #[test]
    fn never_restarts_while_asleep_locked_or_unknown() {
        let mut d = FlexStallDetector::new(0, None);
        d.on_fps_started();

        // Unknown power state: never restart.
        for t in 0..30 {
            assert_eq!(d.on_fps_sample(0, t * 1000).0, StallDecision::KeepAlive);
        }

        // Asleep: never restart.
        assert_eq!(
            d.on_power_state(PhonePowerState::Asleep, 31_000),
            StallDecision::KeepAlive
        );
        for t in 32..80 {
            assert_eq!(d.on_fps_sample(0, t * 1000).0, StallDecision::KeepAlive);
        }

        // Locked: never restart.
        assert_eq!(
            d.on_power_state(PhonePowerState::Locked, 81_000),
            StallDecision::KeepAlive
        );
        for t in 82..120 {
            assert_eq!(d.on_fps_sample(0, t * 1000).0, StallDecision::KeepAlive);
        }
    }

    #[test]
    fn restarts_after_sleep_then_wake_if_zero_fps_persists() {
        let mut d = FlexStallDetector::new(0, None);
        d.on_fps_started();
        d.on_power_state(PhonePowerState::Active, 1_000);
        assert_eq!(d.on_fps_sample(20, 2_000).0, StallDecision::KeepAlive);

        // Phone sleeps and locks.
        assert_eq!(
            d.on_power_state(PhonePowerState::Asleep, 3_000),
            StallDecision::KeepAlive
        );
        assert_eq!(d.on_fps_sample(0, 4_000).0, StallDecision::KeepAlive);

        // User wakes and unlocks phone.
        assert_eq!(
            d.on_power_state(PhonePowerState::Active, 5_000),
            StallDecision::KeepAlive
        );
        // 1s, 2s at 0 fps -> wait for POST_WAKE_STALL_SECS (3).
        assert_eq!(d.on_fps_sample(0, 6_000).0, StallDecision::KeepAlive);
        assert_eq!(d.on_fps_sample(0, 7_000).0, StallDecision::KeepAlive);
        // 3rd consecutive 0 fps while Active after sleep -> restart!
        assert_eq!(d.on_fps_sample(0, 8_000).0, StallDecision::RestartInPlace);
    }

    #[test]
    fn self_recovery_after_wake_cancels_restart() {
        let mut d = FlexStallDetector::new(0, None);
        d.on_fps_started();
        d.on_power_state(PhonePowerState::Asleep, 1_000);
        d.on_power_state(PhonePowerState::Active, 2_000);
        assert_eq!(d.on_fps_sample(0, 3_000).0, StallDecision::KeepAlive);
        assert_eq!(d.on_fps_sample(0, 4_000).0, StallDecision::KeepAlive);
        // Burst of frames arrives on wake (like diag3/diag4): resets detector.
        assert_eq!(d.on_fps_sample(30, 5_000).0, StallDecision::KeepAlive);
        assert!(!d.saw_sleep_or_lock);
        assert_eq!(d.active_zero_fps, 0);
        // Subsequent short static pauses do NOT trigger post-wake restart.
        assert_eq!(d.on_fps_sample(0, 6_000).0, StallDecision::KeepAlive);
        assert_eq!(d.on_fps_sample(0, 7_000).0, StallDecision::KeepAlive);
        assert_eq!(d.on_fps_sample(0, 8_000).0, StallDecision::KeepAlive);
    }

    #[test]
    fn restarts_at_most_once_per_wake_transition() {
        let mut d = FlexStallDetector::new(0, None);
        d.on_fps_started();
        d.on_power_state(PhonePowerState::Asleep, 1_000);
        d.on_power_state(PhonePowerState::Active, 2_000);

        assert_eq!(d.on_fps_sample(0, 3_000).0, StallDecision::KeepAlive);
        assert_eq!(d.on_fps_sample(0, 4_000).0, StallDecision::KeepAlive);
        assert_eq!(d.on_fps_sample(0, 5_000).0, StallDecision::RestartInPlace);

        // Same wake transition must never trigger a second restart even if 0 fps persists.
        for s in 6u64..=600 {
            let ts = s * 1000;
            if s % 3 == 0 {
                assert_eq!(
                    d.on_power_state(PhonePowerState::Active, ts),
                    StallDecision::KeepAlive
                );
            }
            assert_eq!(d.on_fps_sample(0, ts).0, StallDecision::KeepAlive);
        }

        // A new sleep -> wake cycle arms one new restart.
        d.on_power_state(PhonePowerState::Locked, 601_000);
        d.on_power_state(PhonePowerState::Active, 602_000);
        assert_eq!(d.on_fps_sample(0, 603_000).0, StallDecision::KeepAlive);
        assert_eq!(d.on_fps_sample(0, 604_000).0, StallDecision::KeepAlive);
        assert_eq!(d.on_fps_sample(0, 605_000).0, StallDecision::RestartInPlace);
    }

    #[test]
    fn static_screen_for_ten_minutes_without_sleep_never_restarts() {
        let mut d = FlexStallDetector::new(0, None);
        d.on_fps_started();
        d.on_power_state(PhonePowerState::Active, 1_000);
        assert_eq!(d.on_fps_sample(24, 2_000).0, StallDecision::KeepAlive);

        // 10 minutes (600s) of 0 fps on a static page with Active power polls (and brief Unknown glitches): never restart.
        for s in 3u64..=603 {
            let ts = s * 1000;
            if s == 120 {
                assert_eq!(
                    d.on_power_state(PhonePowerState::Unknown, ts),
                    StallDecision::KeepAlive
                );
            } else if s % 3 == 0 {
                assert_eq!(
                    d.on_power_state(PhonePowerState::Active, ts),
                    StallDecision::KeepAlive
                );
            }
            assert_eq!(d.on_fps_sample(0, ts).0, StallDecision::KeepAlive);
        }
    }

    #[test]
    fn post_wake_restart_respects_backoff_and_resets_on_healthy_frames() {
        // New session inherits backoff (1 restart at t=21_000 -> 10s cooldown until 31_000).
        let mut d2 = FlexStallDetector::new(1, Some(21_000));
        d2.on_fps_started();
        d2.on_power_state(PhonePowerState::Asleep, 22_000);
        d2.on_power_state(PhonePowerState::Active, 23_000);
        assert_eq!(d2.on_fps_sample(0, 24_000).0, StallDecision::KeepAlive);
        assert_eq!(d2.on_fps_sample(0, 25_000).0, StallDecision::KeepAlive);
        // Threshold (3) reached at t=26_000, but 10s cooldown holds until 31_000!
        assert_eq!(d2.on_fps_sample(0, 26_000).0, StallDecision::KeepAlive);
        assert_eq!(d2.on_fps_sample(0, 30_999).0, StallDecision::KeepAlive);
        assert_eq!(d2.on_fps_sample(0, 31_000).0, StallDecision::RestartInPlace);
        // Consumed after firing once.
        assert_eq!(d2.on_fps_sample(0, 32_000).0, StallDecision::KeepAlive);

        // Healthy frames reset backoff after HEALTHY_FRAMES_TO_RESET_BACKOFF samples.
        let mut d3 = FlexStallDetector::new(2, Some(40_000));
        d3.on_fps_started();
        assert_eq!(
            d3.on_fps_sample(24, 41_000),
            (StallDecision::KeepAlive, false)
        );
        assert_eq!(
            d3.on_fps_sample(24, 42_000),
            (StallDecision::KeepAlive, false)
        );
        assert_eq!(
            d3.on_fps_sample(24, 43_000),
            (StallDecision::KeepAlive, true)
        );
        assert_eq!(d3.consecutive_restarts, 0);
        assert_eq!(d3.last_restart_ms, None);
    }
}
