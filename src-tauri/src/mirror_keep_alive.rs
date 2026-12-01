//! Phone Mirror keep-alive watcher (physical power-press recovery).
//!
//! When mirroring the phone's physical display (Mirror mode, not Flex virtual
//! display), pressing the phone's physical power button puts Android into
//! `mWakefulness=Asleep` / `Dozing`, which stops SurfaceFlinger updates and
//! blanks the mirror stream.
//!
//! While a Mirror session has "Keep mirror on when the phone's power button is
//! pressed" enabled, this module polls `dumpsys power` every 2 seconds and, on
//! detecting `Asleep` / `Dozing`:
//! 1. Wakes the phone with `adb shell input -d 0 keyevent 224` (`KEYCODE_WAKEUP`).
//! 2. Immediately turns the physical panel off via `restart_with_screen_off`
//!    (`--turn-screen-off`), leaving the mirror live (e.g. on the lock screen)
//!    while keeping the physical panel dark.
//!
//! ## Documented side effects & safeguards
//! - **Battery impact:** Because the phone is woken immediately back to `Awake`
//!   (with only the display panel powered off via `--turn-screen-off`), the
//!   device never enters deep sleep while this setting is active.
//! - **SPEC-29 (`secure_watch`) coordination:** Both subsystems share
//!   `AppState::woke_by_us` ("AnyLeap turned the screen on"). When `Awake`,
//!   keep-alive stays idle so it never fights `secure_watch` keeping the panel
//!   on for secure screens or keyguard.
//! - **Retry cap:** Caps wake+screen-off recovery at 3 attempts per 60-second
//!   sliding window per device (surviving in-place restarts). If exceeded or if
//!   wake keeps failing, it stops waking for the sleep episode and emits a
//!   `mirror-notice` telling the user to press Power on the control bar.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tauri::{AppHandle, Emitter, Manager};

use crate::state::{AppState, ScreenWakeSource};

/// Poll cadence while a Mirror session with keep-alive enabled is active.
pub const MIRROR_SLEEP_POLL_INTERVAL: Duration = Duration::from_secs(2);
const POWER_PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// Maximum wake + screen-off attempts allowed within [`ATTEMPT_WINDOW_MS`].
pub const MAX_ATTEMPTS_PER_MINUTE: usize = 3;
/// Sliding window duration (1 minute) for the retry cap.
pub const ATTEMPT_WINDOW_MS: u64 = 60_000;

/// User-facing notice shown when keep-alive gives up after repeated power
/// presses or failed wakes.
pub const PHONE_ASLEEP_NOTICE: &str =
    "Phone is asleep \u{2014} press Power on the control bar to wake it";

pub const WAKEFULNESS_PROBE_SCRIPT: &str = "dumpsys power | grep -E 'mWakefulness='; true";

/// Device power wakefulness parsed from `dumpsys power`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wakefulness {
    Awake,
    Asleep,
    Unknown,
}

/// Pure decision produced by [`KeepAliveTracker::evaluate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeepAliveAction {
    Idle,
    WakeAndScreenOff,
    GiveUpAndNotify,
}

/// Pure per-serial rate limiter & episode state for Mirror keep-alive.
#[derive(Debug, Clone, Default)]
pub struct KeepAliveTracker {
    pub attempts_ms: VecDeque<u64>,
    pub gave_up: bool,
}

impl KeepAliveTracker {
    pub fn evaluate(
        &mut self,
        wakefulness: Wakefulness,
        enabled: bool,
        woke_by_us: Option<ScreenWakeSource>,
        now_ms: u64,
    ) -> KeepAliveAction {
        while let Some(&front) = self.attempts_ms.front() {
            if now_ms.saturating_sub(front) >= ATTEMPT_WINDOW_MS {
                self.attempts_ms.pop_front();
            } else {
                break;
            }
        }

        if !enabled {
            self.gave_up = false;
            return KeepAliveAction::Idle;
        }

        match wakefulness {
            Wakefulness::Awake => {
                self.gave_up = false;
                KeepAliveAction::Idle
            }
            Wakefulness::Unknown => KeepAliveAction::Idle,
            Wakefulness::Asleep => {
                if woke_by_us == Some(ScreenWakeSource::MirrorKeepAlive) {
                    return KeepAliveAction::Idle;
                }
                if self.gave_up {
                    return KeepAliveAction::Idle;
                }
                if self.attempts_ms.len() >= MAX_ATTEMPTS_PER_MINUTE {
                    self.gave_up = true;
                    return KeepAliveAction::GiveUpAndNotify;
                }
                self.attempts_ms.push_back(now_ms);
                KeepAliveAction::WakeAndScreenOff
            }
        }
    }
}

static TRACKER_STATE: OnceLock<Mutex<HashMap<String, KeepAliveTracker>>> = OnceLock::new();

fn tracker_map() -> &'static Mutex<HashMap<String, KeepAliveTracker>> {
    TRACKER_STATE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Clear all keep-alive rate-limit state for a device when its mirror ends.
pub fn reset_for_serial(serial: &str) {
    if let Ok(mut map) = tracker_map().lock() {
        map.remove(serial);
    }
}

/// Clear the sleep-episode `gave_up` latch when the user explicitly wakes the
/// phone from the control bar.
pub fn on_user_woke_phone(serial: &str) {
    if let Ok(mut map) = tracker_map().lock() {
        if let Some(t) = map.get_mut(serial) {
            t.gave_up = false;
        }
    }
}

/// Parse `mWakefulness=...` from `dumpsys power` output.
pub fn parse_wakefulness(dumpsys_power: &str) -> Wakefulness {
    for raw in dumpsys_power.lines() {
        let line = raw.trim();
        if let Some(after) = line.split("mWakefulness=").nth(1) {
            let val = after
                .split(|c: char| c.is_whitespace() || c == ',' || c == ';')
                .next()
                .unwrap_or("")
                .trim();
            if val.eq_ignore_ascii_case("Awake") || val.eq_ignore_ascii_case("Dreaming") {
                return Wakefulness::Awake;
            }
            if val.eq_ignore_ascii_case("Asleep") || val.eq_ignore_ascii_case("Dozing") {
                return Wakefulness::Asleep;
            }
        }
    }
    Wakefulness::Unknown
}

async fn query_wakefulness(app: &AppHandle, serial: &str) -> Wakefulness {
    let Ok(cmd) = crate::commands::adb_cmd(app).await else {
        return Wakefulness::Unknown;
    };
    let Ok(Ok(out)) = tokio::time::timeout(
        POWER_PROBE_TIMEOUT,
        cmd.args(["-s", serial, "shell", WAKEFULNESS_PROBE_SCRIPT])
            .output(),
    )
    .await
    else {
        return Wakefulness::Unknown;
    };
    if !out.status.success() && out.stdout.is_empty() {
        return Wakefulness::Unknown;
    }
    parse_wakefulness(&String::from_utf8_lossy(&out.stdout))
}

fn active_mirror_keep_alive_state(
    app: &AppHandle,
    session_id: &str,
    serial: &str,
) -> Option<(bool, Option<ScreenWakeSource>)> {
    let st = app.try_state::<AppState>()?;
    let enabled = st.sessions.lock().ok().and_then(|m| {
        m.get(session_id).and_then(|s| {
            if s.mode == "display" && !crate::commands::args_is_flex(&s.args) {
                Some(s.keep_mirror_on_power_press)
            } else {
                None
            }
        })
    })?;
    let woke = st.woke_by_us(serial);
    Some((enabled, woke))
}

/// Spawn a ~2 s sleep watcher for an active physical-display Mirror session.
/// Exits automatically when `session_id` ends or is replaced in-place.
pub fn spawn_mirror_keep_alive_watcher(app: AppHandle, session_id: String, serial: String) {
    tauri::async_runtime::spawn(async move {
        let start = tokio::time::Instant::now() + MIRROR_SLEEP_POLL_INTERVAL;
        let mut tick = tokio::time::interval_at(start, MIRROR_SLEEP_POLL_INTERVAL);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        loop {
            tick.tick().await;
            let Some((enabled, _)) = active_mirror_keep_alive_state(&app, &session_id, &serial)
            else {
                break;
            };
            if !enabled {
                break;
            }

            if let Some(st) = app.try_state::<AppState>() {
                if st.is_restarting_serial(&serial) {
                    continue;
                }
            }

            let wakefulness = query_wakefulness(&app, &serial).await;
            let Some((enabled_now, woke_now)) =
                active_mirror_keep_alive_state(&app, &session_id, &serial)
            else {
                break;
            };

            let action = {
                let Ok(mut map) = tracker_map().lock() else {
                    break;
                };
                let tracker = map.entry(serial.clone()).or_default();
                tracker.evaluate(wakefulness, enabled_now, woke_now, now_ms())
            };

            match action {
                KeepAliveAction::Idle => {}
                KeepAliveAction::GiveUpAndNotify => {
                    let _ = app.emit(
                        "mirror-notice",
                        serde_json::json!({
                            "serial": serial,
                            "text": PHONE_ASLEEP_NOTICE,
                        }),
                    );
                }
                KeepAliveAction::WakeAndScreenOff => {
                    if let Some(st) = app.try_state::<AppState>() {
                        st.set_woke_by_us(&serial, Some(ScreenWakeSource::MirrorKeepAlive));
                    }
                    match crate::commands::wake_phone_default_display(&app, &serial).await {
                        Ok(()) => {
                            let res = crate::commands::restart_with_screen_off_for_session(
                                app.clone(),
                                serial.clone(),
                                Some(&session_id),
                                true,
                            )
                            .await;
                            if let Some(st) = app.try_state::<AppState>() {
                                if st.woke_by_us(&serial) == Some(ScreenWakeSource::MirrorKeepAlive)
                                {
                                    st.clear_woke_by_us(&serial);
                                }
                            }
                            if let Err(err) = res {
                                eprintln!(
                                    "mirror_keep_alive: screen-off restart failed for {}: {}",
                                    serial, err
                                );
                            }
                            break;
                        }
                        Err(err) => {
                            if let Some(st) = app.try_state::<AppState>() {
                                if st.woke_by_us(&serial) == Some(ScreenWakeSource::MirrorKeepAlive)
                                {
                                    st.clear_woke_by_us(&serial);
                                }
                            }
                            eprintln!("mirror_keep_alive: wakeup failed for {}: {}", serial, err);
                        }
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wakefulness_states() {
        assert_eq!(
            parse_wakefulness("POWER MANAGER (dumpsys power)\n  mWakefulness=Awake\n"),
            Wakefulness::Awake
        );
        assert_eq!(
            parse_wakefulness("  mWakefulness=Asleep\n  Display Power: state=OFF\n"),
            Wakefulness::Asleep
        );
        assert_eq!(
            parse_wakefulness("  mWakefulness=Dozing\n  Display Power: state=DOZE\n"),
            Wakefulness::Asleep
        );
        assert_eq!(
            parse_wakefulness("  mWakefulness=Dreaming\n"),
            Wakefulness::Awake
        );
        assert_eq!(parse_wakefulness(""), Wakefulness::Unknown);
        assert_eq!(
            parse_wakefulness("Display Power: state=OFF\n"),
            Wakefulness::Unknown
        );
    }

    #[test]
    fn sleep_triggers_wake_and_screen_off_when_enabled() {
        let mut tracker = KeepAliveTracker::default();
        assert_eq!(
            tracker.evaluate(Wakefulness::Awake, true, None, 1_000),
            KeepAliveAction::Idle
        );
        assert_eq!(
            tracker.evaluate(Wakefulness::Asleep, true, None, 3_000),
            KeepAliveAction::WakeAndScreenOff
        );
        assert_eq!(tracker.attempts_ms.len(), 1);
        // Phone is now awake (with physical panel off via --turn-screen-off).
        assert_eq!(
            tracker.evaluate(Wakefulness::Awake, true, None, 5_000),
            KeepAliveAction::Idle
        );
    }

    #[test]
    fn does_nothing_when_setting_disabled() {
        let mut tracker = KeepAliveTracker::default();
        assert_eq!(
            tracker.evaluate(Wakefulness::Asleep, false, None, 1_000),
            KeepAliveAction::Idle
        );
        assert!(tracker.attempts_ms.is_empty());
        assert!(!tracker.gave_up);
    }

    #[test]
    fn does_not_fight_spec29_when_awake_with_woke_by_us() {
        let mut tracker = KeepAliveTracker::default();
        assert_eq!(
            tracker.evaluate(
                Wakefulness::Awake,
                true,
                Some(ScreenWakeSource::SecureContent),
                2_000
            ),
            KeepAliveAction::Idle
        );
        assert!(tracker.attempts_ms.is_empty());
    }

    #[test]
    fn gives_up_after_three_attempts_per_minute_and_notifies_once() {
        let mut tracker = KeepAliveTracker::default();
        // Three sleep->wake attempts within 60 seconds (e.g. repeated power press or failed wakes).
        assert_eq!(
            tracker.evaluate(Wakefulness::Asleep, true, None, 10_000),
            KeepAliveAction::WakeAndScreenOff
        );
        assert_eq!(
            tracker.evaluate(Wakefulness::Asleep, true, None, 20_000),
            KeepAliveAction::WakeAndScreenOff
        );
        assert_eq!(
            tracker.evaluate(Wakefulness::Asleep, true, None, 30_000),
            KeepAliveAction::WakeAndScreenOff
        );

        // 4th sleep within 60s -> gives up and notifies once.
        assert_eq!(
            tracker.evaluate(Wakefulness::Asleep, true, None, 40_000),
            KeepAliveAction::GiveUpAndNotify
        );
        assert!(tracker.gave_up);

        // Subsequent polls while still asleep do not spam wake or notice, even after 60s elapses.
        assert_eq!(
            tracker.evaluate(Wakefulness::Asleep, true, None, 42_000),
            KeepAliveAction::Idle
        );
        assert_eq!(
            tracker.evaluate(Wakefulness::Asleep, true, None, 120_000),
            KeepAliveAction::Idle
        );

        // Once the user wakes the phone (e.g. via control bar Power), episode resets.
        assert_eq!(
            tracker.evaluate(Wakefulness::Awake, true, None, 122_000),
            KeepAliveAction::Idle
        );
        assert!(!tracker.gave_up);
        assert_eq!(
            tracker.evaluate(Wakefulness::Asleep, true, None, 124_000),
            KeepAliveAction::WakeAndScreenOff
        );
    }

    #[test]
    fn window_expires_old_attempts_after_one_minute() {
        let mut tracker = KeepAliveTracker::default();
        assert_eq!(
            tracker.evaluate(Wakefulness::Asleep, true, None, 1_000),
            KeepAliveAction::WakeAndScreenOff
        );
        assert_eq!(
            tracker.evaluate(Wakefulness::Asleep, true, None, 2_000),
            KeepAliveAction::WakeAndScreenOff
        );
        assert_eq!(
            tracker.evaluate(Wakefulness::Asleep, true, None, 3_000),
            KeepAliveAction::WakeAndScreenOff
        );
        // After 61_000ms, the initial attempts have expired from the 1-minute window.
        assert_eq!(
            tracker.evaluate(Wakefulness::Asleep, true, None, 64_000),
            KeepAliveAction::WakeAndScreenOff
        );
    }
}
