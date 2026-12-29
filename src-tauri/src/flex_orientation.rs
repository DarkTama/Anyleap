//! Flex virtual-display orientation follow, self-heal, and manual switch.
//!
//! Apps running on the Flex `--new-display` virtual display keep full freedom to
//! request portrait or landscape (`wm set-ignore-orientation-request` and
//! `user-rotation lock` are never used). Instead:
//! 1. **Follow**: when the virtual display rotates (`rotation % 2 == 1`) or swaps
//!    aspect relative to the window for 2 consecutive reads, AnyLeap adapts the
//!    desktop window between landscape and portrait so the picture stays upright,
//!    saving the pre-follow size. Resizing the window resizes the display, so
//!    rotation 0 is then the steady state. Each further confirmed quarter turn
//!    of the same app swaps again; the saved size comes back only when the app
//!    that was on top at the follow no longer is.
//! 2. **Self-heal**: if window and display aspects still disagree after 2 reads,
//!    AnyLeap re-pushes the current window viewport size to scrcpy; if the
//!    mismatch persists, it performs at most one in-place Flex restart per 30 s
//!    using the live window size.
//! 3. **Manual switch**: the control-bar button swaps the Flex window between
//!    portrait and landscape (clamped to the monitor work area) and suppresses
//!    automatic follow reversals during a cooldown/override window so manual
//!    choices never fight an app's orientation request in a loop.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use tauri::{AppHandle, Manager};

/// Half-open orientation aspect classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Aspect {
    Portrait,
    Landscape,
}

impl Aspect {
    pub fn from_size(w: u32, h: u32) -> Self {
        if h > w {
            Self::Portrait
        } else {
            Self::Landscape
        }
    }
}

/// Live virtual display state parsed from `adb shell dumpsys display`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VirtualDisplayInfo {
    pub display_id: u32,
    pub width: u32,
    pub height: u32,
    /// Android surface rotation quadrant: 0 = 0°, 1 = 90°, 2 = 180°, 3 = 270°.
    pub rotation: u8,
}

fn extract_rotation_token(line: &str) -> Option<u8> {
    if let Some(rest) = line.split("rotation ").nth(1) {
        let tok = rest.split([',', ' ', ')']).next().unwrap_or("").trim();
        if let Ok(r) = tok.parse::<u8>() {
            return Some(r % 4);
        }
    }
    if let Some(rest) = line.split("mRotation=").nth(1) {
        let tok = rest.split([',', ' ', ')']).next().unwrap_or("").trim();
        if let Ok(r) = tok.parse::<u8>() {
            return Some(r % 4);
        }
    }
    if line.contains("ROTATION_90") {
        return Some(1);
    }
    if line.contains("ROTATION_180") {
        return Some(2);
    }
    if line.contains("ROTATION_270") {
        return Some(3);
    }
    if line.contains("ROTATION_0") {
        return Some(0);
    }
    None
}

fn parse_display_info_line(line: &str) -> Option<(VirtualDisplayInfo, bool)> {
    if !line.contains("DisplayInfo{\"scrcpy\"") {
        return None;
    }
    let rest = line.split("displayId ").nth(1)?;
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    let display_id = digits.parse::<u32>().ok()?;
    let real = line.split(" real ").nth(1)?;
    let (w_str, h_rest) = real.split_once(" x ")?;
    let h_digits: String = h_rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    let width = w_str.trim().parse::<u32>().ok()?;
    let height = h_digits.parse::<u32>().ok()?;
    let rotation = extract_rotation_token(line).unwrap_or(0);
    let is_override = line.contains("mOverrideDisplayInfo");
    Some((
        VirtualDisplayInfo {
            display_id,
            width,
            height,
            rotation,
        },
        is_override,
    ))
}

/// Parse the scrcpy virtual display's live id, size, and rotation from `dumpsys display`.
///
/// Prefers `mOverrideDisplayInfo` (live rotated dimensions and rotation) over
/// `mBaseDisplayInfo` when both exist for the target display.
pub fn parse_virtual_display_info(
    dumpsys: &str,
    preferred_id: Option<u32>,
) -> Option<VirtualDisplayInfo> {
    let mut best_override: Option<VirtualDisplayInfo> = None;
    let mut best_base: Option<VirtualDisplayInfo> = None;
    let mut fallback_override: Option<VirtualDisplayInfo> = None;
    let mut fallback_base: Option<VirtualDisplayInfo> = None;

    // Track LogicalDisplay block-level `mRotation=` in case rotation appears on a
    // sibling line after `DisplayInfo{"scrcpy", ...}` rather than inline.
    let mut active_id: Option<u32> = None;
    let mut block_rotation: HashMap<u32, u8> = HashMap::new();

    for line in dumpsys.lines() {
        if let Some((info, is_override)) = parse_display_info_line(line) {
            active_id = Some(info.display_id);
            if preferred_id == Some(info.display_id) {
                if is_override {
                    best_override = Some(info);
                } else if best_base.is_none() {
                    best_base = Some(info);
                }
            } else if is_override && fallback_override.is_none() {
                fallback_override = Some(info);
            } else if !is_override && fallback_base.is_none() {
                fallback_base = Some(info);
            }
            continue;
        }
        if let Some(id) = active_id {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with("DisplayInfo{") {
                active_id = None;
            } else if line.contains("mRotation=") {
                if let Some(rot) = extract_rotation_token(line) {
                    block_rotation.insert(id, rot);
                }
            }
        }
    }

    let mut chosen = best_override
        .or(best_base)
        .or(fallback_override)
        .or(fallback_base)?;
    if chosen.rotation == 0 {
        if let Some(&rot) = block_rotation.get(&chosen.display_id) {
            chosen.rotation = rot;
        }
    }
    Some(chosen)
}

/// The package on top of `Display #N` in `dumpsys activity activities`: the
/// first `topResumedActivity` or `* Hist` line of that section. `Some("")` when
/// the section lists no activity, `None` when the display is not listed.
pub fn parse_top_app(dump: &str, display_id: u32) -> Option<String> {
    for line in crate::flex_home::display_lines(dump, display_id)? {
        let trimmed = line.trim_start();
        if !(trimmed.starts_with("* Hist")
            || trimmed.starts_with("topResumedActivity=ActivityRecord{"))
        {
            continue;
        }
        let package = trimmed
            .split_once("ActivityRecord{")
            .and_then(|(_, record)| record.split_whitespace().find_map(|t| t.split_once('/')));
        if let Some((package, _)) = package {
            return Some(package.to_string());
        }
    }
    Some(String::new())
}

/// Whether the scrcpy display `display_id` reads `state ON` or `state OFF`.
pub fn parse_virtual_display_on(dumpsys: &str, display_id: u32) -> Option<bool> {
    let mut base = None;
    for line in dumpsys.lines() {
        let Some((info, is_override)) = parse_display_info_line(line) else {
            continue;
        };
        if info.display_id != display_id {
            continue;
        }
        let on = line.split_once(", state ").and_then(|(_, rest)| {
            match rest.split([',', '}']).next().unwrap_or("").trim() {
                "ON" => Some(true),
                "OFF" => Some(false),
                _ => None,
            }
        });
        // The override line is the live one.
        if is_override {
            return on;
        }
        base = base.or(on);
    }
    base
}

/// Consecutive matching reads required before acting on follow/mismatch.
pub const REQUIRED_ORIENTATION_READS: u32 = 2;
/// Cooldown after an automatic follow window swap (ms).
pub const FOLLOW_COOLDOWN_MS: u64 = 3_000;
/// Cooldown after a manual orientation switch (ms).
pub const MANUAL_COOLDOWN_MS: u64 = 10_000;
/// Minimum interval between automatic in-place Flex restarts (ms).
pub const RESTART_COOLDOWN_MS: u64 = 30_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrientationObs<'a> {
    pub display_w: u32,
    pub display_h: u32,
    pub rotation: u8,
    pub window_w: u32,
    pub window_h: u32,
    /// Package on top of the display; `None` when it was not read.
    pub top_app: Option<&'a str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrientationAction {
    None,
    AdaptWindow { target_w: u32, target_h: u32 },
    ResyncSize { width: u32, height: u32 },
    RestartInPlace,
}

/// Pure per-session state machine for Flex orientation follow, self-heal, and manual override.
#[derive(Debug, Default)]
pub struct OrientationTracker {
    pre_follow_size: Option<(u32, u32)>,
    /// Package that was on top when the active follow happened.
    follow_app: Option<String>,
    consecutive_follow: u32,
    consecutive_return: u32,
    consecutive_mismatch: u32,
    resynced_for_mismatch: bool,
    follow_cooldown_until_ms: u64,
    manual_cooldown_until_ms: u64,
    manual_override_rotation: Option<u8>,
    last_restart_ms: Option<u64>,
    last_seen_rotation: Option<u8>,
}

impl OrientationTracker {
    /// Record a user-initiated manual portrait/landscape switch so follow mode cooperates
    /// with app orientation requests instead of fighting in a loop.
    pub fn notify_manual_switch(&mut self, current_rotation: u8, now_ms: u64) {
        self.pre_follow_size = None;
        self.follow_app = None;
        self.consecutive_follow = 0;
        self.consecutive_return = 0;
        self.consecutive_mismatch = 0;
        self.resynced_for_mismatch = false;
        self.manual_cooldown_until_ms = now_ms.saturating_add(MANUAL_COOLDOWN_MS);
        self.manual_override_rotation = Some(current_rotation % 4);
    }

    pub fn follow_active(&self) -> bool {
        self.pre_follow_size.is_some()
    }

    /// Remember whose request is being followed: the first readable answer wins.
    pub fn note_follow_app(&mut self, top_app: Option<&str>) {
        if self.follow_app.is_none() {
            self.follow_app = top_app.map(str::to_string);
        }
    }

    pub fn step(&mut self, obs: OrientationObs<'_>, now_ms: u64) -> OrientationAction {
        if obs.display_w == 0 || obs.display_h == 0 || obs.window_w == 0 || obs.window_h == 0 {
            return OrientationAction::None;
        }

        let rot = obs.rotation % 4;
        let rotated_quarter = rot == 1 || rot == 3;
        let display_aspect = Aspect::from_size(obs.display_w, obs.display_h);
        let window_aspect = Aspect::from_size(obs.window_w, obs.window_h);

        // If a manual switch suppressed follow for a non-zero rotation, lift the override
        // once the app's rotation actually changes (e.g. app closed and rotation returned to 0).
        if let Some(ov_rot) = self.manual_override_rotation {
            if ov_rot != rot && self.last_seen_rotation == Some(ov_rot) {
                self.manual_override_rotation = None;
            }
        }
        self.last_seen_rotation = Some(rot);

        if now_ms < self.manual_cooldown_until_ms {
            self.consecutive_follow = 0;
            self.consecutive_return = 0;
            self.consecutive_mismatch = 0;
            return OrientationAction::None;
        }

        let manual_locks_nonzero_follow =
            rotated_quarter && self.manual_override_rotation == Some(rot);

        // Layer 1 (FOLLOW): swap the window on each confirmed quarter turn, and
        // restore the earlier size when the followed app leaves the top.
        if now_ms >= self.follow_cooldown_until_ms && !manual_locks_nonzero_follow {
            // Another app on top is the return's business, not a new swap.
            let left = obs
                .top_app
                .zip(self.follow_app.as_deref())
                .is_some_and(|(top, app)| top != app);
            if !left && rotated_quarter && display_aspect != window_aspect {
                self.consecutive_follow += 1;
                self.consecutive_return = 0;
                if self.consecutive_follow >= REQUIRED_ORIENTATION_READS {
                    self.consecutive_follow = 0;
                    self.consecutive_mismatch = 0;
                    self.resynced_for_mismatch = false;
                    // A later turn keeps the size from before the first follow.
                    if self.pre_follow_size.is_none() {
                        self.pre_follow_size = Some((obs.window_w, obs.window_h));
                        self.follow_app = None;
                    }
                    self.follow_cooldown_until_ms = now_ms.saturating_add(FOLLOW_COOLDOWN_MS);
                    return OrientationAction::AdaptWindow {
                        target_w: obs.window_h,
                        target_h: obs.window_w,
                    };
                }
                return OrientationAction::None;
            } else {
                self.consecutive_follow = 0;
            }

            if let Some((prev_w, prev_h)) = self.pre_follow_size {
                // An unread top app changes nothing, not even the count.
                if let Some(top) = obs.top_app {
                    if self.follow_app.as_deref().is_some_and(|app| app != top) {
                        self.consecutive_return += 1;
                        if self.consecutive_return >= REQUIRED_ORIENTATION_READS {
                            self.consecutive_return = 0;
                            self.consecutive_mismatch = 0;
                            self.resynced_for_mismatch = false;
                            self.pre_follow_size = None;
                            self.follow_app = None;
                            self.follow_cooldown_until_ms =
                                now_ms.saturating_add(FOLLOW_COOLDOWN_MS);
                            // A later turn may have put the window back already.
                            if (prev_w, prev_h) == (obs.window_w, obs.window_h) {
                                return OrientationAction::None;
                            }
                            return OrientationAction::AdaptWindow {
                                target_w: prev_w,
                                target_h: prev_h,
                            };
                        }
                        return OrientationAction::None;
                    }
                    self.consecutive_return = 0;
                    self.note_follow_app(Some(top));
                }
            }
        } else {
            self.consecutive_follow = 0;
            self.consecutive_return = 0;
        }

        // Layer 2 (Self-heal): window and display aspects must agree (and picture not sideways).
        if display_aspect != window_aspect && !manual_locks_nonzero_follow {
            self.consecutive_mismatch += 1;
            if self.consecutive_mismatch < REQUIRED_ORIENTATION_READS {
                return OrientationAction::None;
            }
            if !self.resynced_for_mismatch {
                self.resynced_for_mismatch = true;
                return OrientationAction::ResyncSize {
                    width: obs.window_w,
                    height: obs.window_h,
                };
            }
            let can_restart = self
                .last_restart_ms
                .map(|last| now_ms.saturating_sub(last) >= RESTART_COOLDOWN_MS)
                .unwrap_or(true);
            if can_restart {
                self.last_restart_ms = Some(now_ms);
                self.consecutive_mismatch = 0;
                self.resynced_for_mismatch = false;
                return OrientationAction::RestartInPlace;
            }
            return OrientationAction::None;
        }

        self.consecutive_mismatch = 0;
        self.resynced_for_mismatch = false;
        OrientationAction::None
    }
}

/// Monitor work area rectangle in physical screen pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[cfg(any(windows, test))]
/// Outer window rectangle in physical screen pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowBounds {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[cfg(any(windows, test))]
/// Saved state for reversing the load panel's window growth on close.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PanelGeometry {
    pub grew_by: i32,
    pub expected: WindowBounds,
}

#[cfg(any(windows, test))]
/// Grows the window to the right by up to `panel_px` so the Flex picture keeps
/// its size while the load panel opens. When maximised or without room on the
/// right, returns `None` (the picture gives way once instead).
pub fn plan_panel_open(
    cur: WindowBounds,
    work: WorkRect,
    panel_px: i32,
    maximized: bool,
) -> (Option<WindowBounds>, PanelGeometry) {
    if maximized || panel_px <= 0 {
        return (
            None,
            PanelGeometry {
                grew_by: 0,
                expected: cur,
            },
        );
    }
    let available_right = (work.right - cur.x.saturating_add(cur.w)).max(0);
    let grew_by = panel_px.min(available_right);
    if grew_by == 0 {
        return (
            None,
            PanelGeometry {
                grew_by: 0,
                expected: cur,
            },
        );
    }
    let next = WindowBounds {
        x: cur.x,
        y: cur.y,
        w: cur.w.saturating_add(grew_by),
        h: cur.h,
    };
    (
        Some(next),
        PanelGeometry {
            grew_by,
            expected: next,
        },
    )
}

#[cfg(any(windows, test))]
/// Takes back the width added when the load panel opened.
///
/// - If the window was moved meanwhile (same size, new position), keeps the new position.
/// - If the window was resized meanwhile, leaves the user's new size untouched.
pub fn plan_panel_close(cur: WindowBounds, saved: PanelGeometry) -> Option<WindowBounds> {
    if saved.grew_by <= 0 {
        return None;
    }
    if cur.w != saved.expected.w || cur.h != saved.expected.h {
        return None;
    }
    let new_w = (cur.w - saved.grew_by).max(320);
    if new_w == cur.w {
        return None;
    }
    Some(WindowBounds {
        x: cur.x,
        y: cur.y,
        w: new_w,
        h: cur.h,
    })
}

#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, Default)]
struct FlexChrome {
    /// Logical px height of the Flex taskbar below the picture.
    taskbar_logical_h: i32,
    /// Logical px the open Flex load panel takes: its width beside the
    /// picture, or its height below it. The page reports the one that applies.
    panel_logical_w: i32,
    panel_logical_h: i32,
    saved_panel: Option<PanelGeometry>,
}

#[cfg(any(windows, test))]
impl FlexChrome {
    fn scaled(&self, scale: f64) -> ChromePx {
        let px = |logical: i32| (logical as f64 * scale).round() as i32;
        ChromePx {
            title_h: px(36),
            sidebar_w: px(60),
            taskbar_h: px(self.taskbar_logical_h),
            panel_w: px(self.panel_logical_w),
            panel_h: px(self.panel_logical_h),
        }
    }
}

/// What the embedded window's client area holds besides the picture.
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ChromePx {
    title_h: i32,
    sidebar_w: i32,
    taskbar_h: i32,
    panel_w: i32,
    panel_h: i32,
}

#[cfg(any(windows, test))]
impl ChromePx {
    /// The picture's size in a client area of this size.
    fn viewport(&self, client_w: i32, client_h: i32) -> (i32, i32) {
        (
            client_w - self.sidebar_w - self.panel_w,
            client_h - self.title_h - self.taskbar_h - self.panel_h,
        )
    }

    /// The client area that gives a picture of this size. A panel below the
    /// picture keeps its share of the height, as the page lays it out.
    fn client_for(&self, vp_w: i32, vp_h: i32, cur_client_h: i32) -> (i32, i32) {
        let body = cur_client_h - self.title_h - self.taskbar_h;
        let new_body = if self.panel_h > 0 && body > self.panel_h {
            vp_h * body / (body - self.panel_h)
        } else {
            vp_h + self.panel_h
        };
        (
            vp_w + self.sidebar_w + self.panel_w,
            self.title_h + self.taskbar_h + new_body,
        )
    }

    /// This chrome once the client height changed from `old` to `new`.
    fn resized(mut self, old_client_h: i32, new_client_h: i32) -> Self {
        let fixed = self.title_h + self.taskbar_h;
        let (old, new) = (old_client_h - fixed, new_client_h - fixed);
        if self.panel_h > 0 && old > 0 {
            self.panel_h = self.panel_h * new.max(0) / old;
        }
        self
    }
}

#[cfg(any(windows, test))]
fn chrome_map() -> &'static Mutex<HashMap<String, FlexChrome>> {
    static CHROME: OnceLock<Mutex<HashMap<String, FlexChrome>>> = OnceLock::new();
    CHROME.get_or_init(|| Mutex::new(HashMap::new()))
}

#[cfg(any(windows, test))]
fn chrome_for(label: &str) -> FlexChrome {
    chrome_map()
        .lock()
        .ok()
        .and_then(|map| map.get(label).copied())
        .unwrap_or_default()
}

/// Whether a display id found in `dumpsys display` may be stored for a session.
/// The dump does not say whose a display is: with more than one virtual display
/// session on the phone, only the id the session already has is its own.
pub(crate) fn owns_display_reading(known: Option<u32>, read: u32, virtual_sessions: usize) -> bool {
    virtual_sessions <= 1 || known == Some(read)
}

/// The window one Flex session acts on: the phone's embedded window, or the
/// session's own scrcpy window. Neither ever touches the other's.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlexWindow {
    Embedded,
    Standalone { pid: u32 },
}

/// `None` for every other window of the phone: mirror, camera, an app's own.
pub fn flex_window_of(args: &[String], embedded: bool, pid: u32) -> Option<FlexWindow> {
    crate::flex_watch::is_flex_session(args).then_some(if embedded {
        FlexWindow::Embedded
    } else {
        FlexWindow::Standalone { pid }
    })
}

/// Looks a session's window up where its kind lives, and nowhere else. The flag
/// says that it is the embedded one.
#[cfg(any(windows, test))]
fn resolve_window<H>(
    window: FlexWindow,
    embedded: impl FnOnce() -> Option<H>,
    own: impl FnOnce(u32) -> Option<H>,
) -> Option<(H, bool)> {
    match window {
        FlexWindow::Embedded => embedded().map(|h| (h, true)),
        FlexWindow::Standalone { pid } => own(pid).map(|h| (h, false)),
    }
}

/// Fit a resized window `(target_w, target_h)` near `(cur_x, cur_y)` inside `work`,
/// preserving the target aspect ratio if scaled down to fit the monitor.
pub fn fit_swapped_window_rect(
    cur_x: i32,
    cur_y: i32,
    target_w: i32,
    target_h: i32,
    work: WorkRect,
) -> (i32, i32, i32, i32) {
    let work_w = (work.right - work.left).max(320);
    let work_h = (work.bottom - work.top).max(320);
    let mut w = target_w.max(320);
    let mut h = target_h.max(320);

    if w > work_w || h > work_h {
        let sx = work_w as f64 / w as f64;
        let sy = work_h as f64 / h as f64;
        let scale = sx.min(sy).min(1.0);
        w = ((w as f64) * scale).floor().max(320.0) as i32;
        h = ((h as f64) * scale).floor().max(320.0) as i32;
    }

    let max_x = work.right - w;
    let max_y = work.bottom - h;
    let x = cur_x.clamp(work.left, max_x.max(work.left));
    let y = cur_y.clamp(work.top, max_y.max(work.top));
    (x, y, w, h)
}

static TRACKERS: OnceLock<Mutex<HashMap<String, OrientationTracker>>> = OnceLock::new();

fn trackers() -> &'static Mutex<HashMap<String, OrientationTracker>> {
    TRACKERS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn retain_trackers(active_session_ids: &[String]) {
    if let Ok(mut map) = trackers().lock() {
        map.retain(|id, _| active_session_ids.iter().any(|a| a == id));
    }
}

#[cfg(windows)]
mod win_flex {
    use super::{
        chrome_for, chrome_map, fit_swapped_window_rect, plan_panel_close, plan_panel_open,
        resolve_window, FlexWindow, WindowBounds, WorkRect,
    };
    use tauri::{AppHandle, Manager};
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClientRect, GetWindowRect, IsIconic, IsWindow, IsZoomed, SetWindowPos, HWND_TOP,
        SWP_NOACTIVATE, SWP_NOZORDER,
    };

    unsafe fn monitor_work_rect(hwnd: HWND) -> WorkRect {
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            WorkRect {
                left: mi.rcWork.left,
                top: mi.rcWork.top,
                right: mi.rcWork.right,
                bottom: mi.rcWork.bottom,
            }
        } else {
            WorkRect {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            }
        }
    }

    /// The session's window, if it is there; `true` = the embedded one.
    fn session_window(app: &AppHandle, label: &str, window: FlexWindow) -> Option<(HWND, bool)> {
        resolve_window(
            window,
            || Some(HWND(app.get_webview_window(label)?.hwnd().ok()?.0)),
            |pid| crate::embed::window_of_pid(pid).map(|h| HWND(h as *mut _)),
        )
    }

    pub fn get_flex_window_viewport_size_impl(
        app: &AppHandle,
        serial: &str,
        window: FlexWindow,
    ) -> Option<(u32, u32)> {
        let label = crate::commands::mirror_label_for_serial(serial);
        let (hwnd, embedded) = session_window(app, &label, window)?;
        if unsafe { IsIconic(hwnd) }.as_bool() {
            return None;
        }
        let mut client = RECT::default();
        if unsafe { GetClientRect(hwnd, &mut client) }.is_err() {
            return None;
        }
        let (client_w, client_h) = (client.right - client.left, client.bottom - client.top);
        if embedded {
            let scale = app
                .get_webview_window(&label)?
                .scale_factor()
                .unwrap_or(1.0);
            let (vp_w, vp_h) = chrome_for(&label)
                .scaled(scale)
                .viewport(client_w, client_h);
            let (w, h) = crate::embed::safe_embed_size(vp_w, vp_h, false)?;
            return Some((w as u32, h as u32));
        }
        let w = client_w.max(0) as u32;
        let h = client_h.max(0) as u32;
        (w != 0 && h != 0).then_some((w, h))
    }

    pub fn resize_flex_window_impl(
        app: &AppHandle,
        serial: &str,
        window: FlexWindow,
        target_vp_w: u32,
        target_vp_h: u32,
    ) -> Result<(u32, u32), String> {
        let label = crate::commands::mirror_label_for_serial(serial);
        if window == FlexWindow::Embedded {
            let win = app
                .get_webview_window(&label)
                .ok_or_else(|| "No active Flex mirror window found".to_string())?;
            let hwnd_raw = win.hwnd().map_err(|e| e.to_string())?.0 as isize;
            let scale = win.scale_factor().unwrap_or(1.0);
            let chrome = chrome_for(&label).scaled(scale);
            let (vp_w, vp_h) = crate::embed::safe_embed_size(
                i32::try_from(target_vp_w).unwrap_or(i32::MAX),
                i32::try_from(target_vp_h).unwrap_or(i32::MAX),
                false,
            )
            .ok_or_else(|| "Invalid Flex viewport size".to_string())?;

            let (tx, rx) = std::sync::mpsc::channel::<Result<(u32, u32), String>>();
            let app_clone = app.clone();
            let label_clone = label.clone();
            let serial_clone = serial.to_string();
            win.run_on_main_thread(move || {
                let hwnd = HWND(hwnd_raw as *mut _);
                let mut wr = RECT::default();
                let mut cr = RECT::default();
                unsafe {
                    if !IsWindow(Some(hwnd)).as_bool()
                        || GetWindowRect(hwnd, &mut wr).is_err()
                        || GetClientRect(hwnd, &mut cr).is_err()
                    {
                        let _ = tx.send(Err("Failed to read mirror window bounds".into()));
                        return;
                    }
                    let frame_w = (wr.right - wr.left) - (cr.right - cr.left);
                    let frame_h = (wr.bottom - wr.top) - (cr.bottom - cr.top);
                    let client_h = cr.bottom - cr.top;
                    let (want_w, want_h) = chrome.client_for(vp_w, vp_h, client_h);
                    let desired_outer_w = want_w + frame_w;
                    let desired_outer_h = want_h + frame_h;
                    let work = monitor_work_rect(hwnd);
                    let (nx, ny, nw, nh) = fit_swapped_window_rect(
                        wr.left,
                        wr.top,
                        desired_outer_w,
                        desired_outer_h,
                        work,
                    );
                    let _ = SetWindowPos(
                        hwnd,
                        Some(HWND_TOP),
                        nx,
                        ny,
                        nw,
                        nh,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                    let (fit_w, fit_h) = chrome
                        .resized(client_h, nh - frame_h)
                        .viewport(nw - frame_w, nh - frame_h);
                    let new_vp_w = fit_w.max(crate::embed::MIN_EMBED_SIDE) as u32;
                    let new_vp_h = fit_h.max(crate::embed::MIN_EMBED_SIDE) as u32;
                    let _ = crate::embed::resize_embedded_mirror(
                        app_clone,
                        label_clone,
                        serial_clone,
                        new_vp_w,
                        new_vp_h,
                        Some(0),
                        Some(chrome.title_h),
                    );
                    let _ = tx.send(Ok((new_vp_w, new_vp_h)));
                }
            })
            .map_err(|e| e.to_string())?;
            return rx.recv().map_err(|e| e.to_string())?;
        }

        let (hwnd, _) = session_window(app, &label, window)
            .ok_or_else(|| "No active Flex mirror window found".to_string())?;
        unsafe {
            let mut wr = RECT::default();
            let mut cr = RECT::default();
            if GetWindowRect(hwnd, &mut wr).is_err() || GetClientRect(hwnd, &mut cr).is_err() {
                return Err("Failed to read scrcpy window bounds".into());
            }
            let frame_w = (wr.right - wr.left) - (cr.right - cr.left);
            let frame_h = (wr.bottom - wr.top) - (cr.bottom - cr.top);
            let desired_outer_w = target_vp_w as i32 + frame_w;
            let desired_outer_h = target_vp_h as i32 + frame_h;
            let work = monitor_work_rect(hwnd);
            let (nx, ny, nw, nh) =
                fit_swapped_window_rect(wr.left, wr.top, desired_outer_w, desired_outer_h, work);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOP),
                nx,
                ny,
                nw,
                nh,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            let new_vp_w = (nw - frame_w).max(1) as u32;
            let new_vp_h = (nh - frame_h).max(1) as u32;
            Ok((new_vp_w, new_vp_h))
        }
    }

    pub fn set_load_panel_open_impl(
        app: &AppHandle,
        window_label: &str,
        open: bool,
        panel_logical_w: i32,
    ) -> Result<Option<tokio::sync::oneshot::Receiver<bool>>, String> {
        let Some(win) = app.get_webview_window(window_label) else {
            return Ok(None);
        };
        let hwnd_raw = win.hwnd().map_err(|e| e.to_string())?.0 as isize;
        let scale = win.scale_factor().unwrap_or(1.0);
        let label = window_label.to_string();
        // Awaited by the caller: waiting here would block the thread that has to
        // run the closure. A window that is gone drops or answers the sender.
        let (tx, rx) = tokio::sync::oneshot::channel::<bool>();
        win.run_on_main_thread(move || {
            let hwnd = HWND(hwnd_raw as *mut _);
            let mut wr = RECT::default();
            unsafe {
                if !IsWindow(Some(hwnd)).as_bool() || GetWindowRect(hwnd, &mut wr).is_err() {
                    let _ = tx.send(false);
                    return;
                }
                let cur = WindowBounds {
                    x: wr.left,
                    y: wr.top,
                    w: wr.right - wr.left,
                    h: wr.bottom - wr.top,
                };
                let maximized = IsZoomed(hwnd).as_bool();
                let work = monitor_work_rect(hwnd);
                let panel_px = (panel_logical_w.max(0) as f64 * scale).round() as i32;
                let mut resized = false;
                if open {
                    let was_saved = chrome_for(&label).saved_panel;
                    if was_saved.is_none() {
                        let (next, saved) = plan_panel_open(cur, work, panel_px, maximized);
                        if let Some(b) = next {
                            let _ = SetWindowPos(
                                hwnd,
                                Some(HWND_TOP),
                                b.x,
                                b.y,
                                b.w,
                                b.h,
                                SWP_NOZORDER | SWP_NOACTIVATE,
                            );
                            resized = true;
                        }
                        if let Ok(mut map) = chrome_map().lock() {
                            map.entry(label).or_default().saved_panel = Some(saved);
                        }
                    }
                } else {
                    let saved = chrome_map()
                        .lock()
                        .ok()
                        .and_then(|mut map| map.entry(label).or_default().saved_panel.take());
                    if let Some(saved) = saved {
                        if let Some(b) = plan_panel_close(cur, saved) {
                            let _ = SetWindowPos(
                                hwnd,
                                Some(HWND_TOP),
                                b.x,
                                b.y,
                                b.w,
                                b.h,
                                SWP_NOZORDER | SWP_NOACTIVATE,
                            );
                            resized = true;
                        }
                    }
                }
                let _ = tx.send(resized);
            }
        })
        .map_err(|e| e.to_string())?;
        Ok(Some(rx))
    }
}

/// Live viewport `(width, height)` of a Flex session's window, never from cached session fields.
pub fn get_flex_window_viewport_size(
    app: &AppHandle,
    serial: &str,
    window: FlexWindow,
) -> Option<(u32, u32)> {
    #[cfg(windows)]
    {
        win_flex::get_flex_window_viewport_size_impl(app, serial, window)
    }
    #[cfg(not(windows))]
    {
        let _ = (app, serial, window);
        None
    }
}

/// Resize the Flex window so its viewport matches `(target_vp_w, target_vp_h)` and sync scrcpy.
pub fn resize_flex_window(
    app: &AppHandle,
    serial: &str,
    window: FlexWindow,
    target_vp_w: u32,
    target_vp_h: u32,
) -> Result<(u32, u32), String> {
    #[cfg(windows)]
    {
        win_flex::resize_flex_window_impl(app, serial, window, target_vp_w, target_vp_h)
    }
    #[cfg(not(windows))]
    {
        let _ = (app, serial, window, target_vp_w, target_vp_h);
        Err("Flex window resize is only supported on Windows".to_string())
    }
}

/// Who is on top of the Flex display now, sharing the cached activity dump read.
/// Call off any lock.
#[cfg(windows)]
fn read_top_app(app: &AppHandle, serial: &str, display_id: u32) -> Option<String> {
    let dump = crate::flex_adb::read_activity_dump_shared_blocking(app, serial, false)?;
    parse_top_app(&dump, display_id)
}

#[cfg(windows)]
fn follow_active(session_id: &str) -> bool {
    trackers()
        .lock()
        .is_ok_and(|map| map.get(session_id).is_some_and(|t| t.follow_active()))
}

#[cfg(windows)]
fn session_flex_window(app: &AppHandle, session_id: &str) -> Option<FlexWindow> {
    let state = app.try_state::<crate::state::AppState>()?;
    let map = state.sessions.lock().ok()?;
    let session = map.get(session_id)?;
    flex_window_of(&session.args, session.window.embedded, session.pid)
}

/// Feed a fresh `dumpsys display` Flex observation into the per-session orientation tracker
/// and execute any follow / self-heal action outside locks.
#[cfg(windows)]
pub fn handle_flex_poll(app: &AppHandle, serial: &str, session_id: &str, info: VirtualDisplayInfo) {
    let Some(window) = session_flex_window(app, session_id) else {
        return;
    };
    let Some((win_w, win_h)) = get_flex_window_viewport_size(app, serial, window) else {
        return;
    };
    // Only a follow needs to know the top app; the read is off the lock and shared with the taskbar.
    let top_app = follow_active(session_id)
        .then(|| read_top_app(app, serial, info.display_id))
        .flatten();
    let action = {
        let Ok(mut map) = trackers().lock() else {
            return;
        };
        let tracker = map.entry(session_id.to_string()).or_default();
        tracker.step(
            OrientationObs {
                display_w: info.width,
                display_h: info.height,
                rotation: info.rotation,
                window_w: win_w,
                window_h: win_h,
                top_app: top_app.as_deref(),
            },
            now_ms(),
        )
    };

    match action {
        OrientationAction::None => {}
        OrientationAction::AdaptWindow { target_w, target_h } => {
            // Read before the resize: this is the app that asked.
            let asking = follow_active(session_id)
                .then(|| read_top_app(app, serial, info.display_id))
                .flatten();
            if let Ok(mut map) = trackers().lock() {
                if let Some(tracker) = map.get_mut(session_id) {
                    tracker.note_follow_app(asking.as_deref());
                }
            }
            let _ = resize_flex_window(app, serial, window, target_w, target_h);
        }
        OrientationAction::ResyncSize { width, height } => {
            let _ = resize_flex_window(app, serial, window, width, height);
        }
        OrientationAction::RestartInPlace => {
            let app_c = app.clone();
            let sid = session_id.to_string();
            tauri::async_runtime::spawn(async move {
                let _ = crate::commands::restart_flex_session_in_place(&app_c, &sid).await;
            });
        }
    }
}

/// Drops any saved taskbar/panel chrome state when its window is destroyed.
pub fn remove_window_chrome(window_label: &str) {
    #[cfg(any(windows, test))]
    if let Ok(mut map) = chrome_map().lock() {
        map.remove(window_label);
    }
    #[cfg(not(any(windows, test)))]
    let _ = window_label;
}

/// Updates the logical height of the Flex taskbar for orientation calculations.
#[tauri::command]
pub fn set_flex_taskbar_height(window_label: String, height_px: i32) {
    #[cfg(any(windows, test))]
    if let Ok(mut map) = chrome_map().lock() {
        map.entry(window_label).or_default().taskbar_logical_h = height_px.max(0);
    }
    #[cfg(not(any(windows, test)))]
    let _ = (window_label, height_px);
}

/// What the open load panel takes from the picture, as the page lays it out:
/// its width when it stands beside it, its height when below. Zero for both
/// when it is closed.
#[tauri::command]
pub fn set_flex_load_panel_size(window_label: String, width_px: i32, height_px: i32) {
    #[cfg(any(windows, test))]
    if let Ok(mut map) = chrome_map().lock() {
        let chrome = map.entry(window_label).or_default();
        chrome.panel_logical_w = width_px.max(0);
        chrome.panel_logical_h = height_px.max(0);
    }
    #[cfg(not(any(windows, test)))]
    let _ = (window_label, width_px, height_px);
}

/// Grows the Flex window right by `panel_width_px` when opening the load panel
/// (if the screen has room) and takes that width back when closing it.
#[tauri::command]
pub async fn set_flex_load_panel_open(
    app: AppHandle,
    window_label: String,
    open: bool,
    panel_width_px: i32,
) -> Result<bool, String> {
    #[cfg(windows)]
    {
        let done = win_flex::set_load_panel_open_impl(&app, &window_label, open, panel_width_px)?;
        match done {
            // A dropped sender means the window went away first.
            Some(done) => Ok(done.await.unwrap_or(false)),
            None => Ok(false),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (app, window_label, open, panel_width_px);
        Ok(false)
    }
}

/// Manual Flex portrait/landscape switch: swaps client viewport width/height, keeps the
/// window on screen, re-syncs the virtual display size, and sets manual cooldown/hysteresis.
#[tauri::command]
pub async fn toggle_flex_orientation(
    app: AppHandle,
    serial: String,
    session_id: Option<String>,
) -> Result<String, String> {
    let (resolved_id, preferred_display_id, window) = {
        let state = app.state::<crate::state::AppState>();
        let map = state.sessions.lock().map_err(crate::state::poison_error)?;
        let picked = crate::commands::resolve_control_session_id(
            // With no session named, only a Flex window can be meant.
            map.values()
                .filter(|s| session_id.is_some() || crate::flex_watch::is_flex_session(&s.args))
                .map(|s| {
                    (
                        s.id.as_str(),
                        s.serial.as_str(),
                        s.mode.as_str(),
                        s.window,
                        s.started_at,
                    )
                }),
            &serial,
            session_id.as_deref(),
        )?;
        let session = map.get(&picked);
        let did = session.and_then(|s| s.display_id);
        let window = session
            .and_then(|s| flex_window_of(&s.args, s.window.embedded, s.pid))
            .ok_or_else(|| "No visible Flex window found".to_string())?;
        (picked, did, window)
    };
    let (cur_w, cur_h) = get_flex_window_viewport_size(&app, &serial, window)
        .ok_or_else(|| "No visible Flex window found".to_string())?;
    let current_rotation = {
        let mut rot = 0u8;
        if let Ok(cmd) = crate::commands::adb_cmd(&app).await {
            if let Ok(out) = cmd
                .args(["-s", &serial, "shell", "dumpsys", "display"])
                .output()
                .await
            {
                let text = String::from_utf8_lossy(&out.stdout);
                if let Some(info) = parse_virtual_display_info(&text, preferred_display_id) {
                    rot = info.rotation;
                }
            }
        }
        rot
    };

    let (new_w, new_h) = resize_flex_window(&app, &serial, window, cur_h, cur_w)?;
    if let Ok(mut map) = trackers().lock() {
        map.entry(resolved_id)
            .or_default()
            .notify_manual_switch(current_rotation, now_ms());
    }
    Ok(if new_h > new_w {
        "portrait".to_string()
    } else {
        "landscape".to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rotation_and_size_from_fictional_dumpsys_fixtures() {
        let dump_rot1 = r#"
    mBaseDisplayInfo=DisplayInfo{"Built-in Screen", displayId 0, real 1080 x 2400, rotation 0, density 440}
    mBaseDisplayInfo=DisplayInfo{"scrcpy", displayId 42, displayGroupId 1, real 1280 x 720, rotation 0 (ROTATION_0), density 200}
    mOverrideDisplayInfo=DisplayInfo{"scrcpy", displayId 42, displayGroupId 1, real 720 x 1280, rotation 1 (ROTATION_90), density 200}
"#;
        assert_eq!(
            parse_virtual_display_info(dump_rot1, Some(42)),
            Some(VirtualDisplayInfo {
                display_id: 42,
                width: 720,
                height: 1280,
                rotation: 1,
            })
        );

        let dump_rot3_sibling = r#"
  LogicalDisplay 19:
    mDisplayInfo=DisplayInfo{"scrcpy", displayId 19, real 600 x 1024, density 160}
    mRotation=3
"#;
        assert_eq!(
            parse_virtual_display_info(dump_rot3_sibling, Some(19)),
            Some(VirtualDisplayInfo {
                display_id: 19,
                width: 600,
                height: 1024,
                rotation: 3,
            })
        );

        let dump_rot2 = r#"
    mOverrideDisplayInfo=DisplayInfo{"scrcpy", displayId 7, real 1600 x 900, rotation 2 (ROTATION_180), density 200}
"#;
        assert_eq!(
            parse_virtual_display_info(dump_rot2, None),
            Some(VirtualDisplayInfo {
                display_id: 7,
                width: 1600,
                height: 900,
                rotation: 2,
            })
        );
    }

    #[test]
    fn follow_mode_adapts_window_and_restores_when_the_top_app_changes() {
        let mut tr = OrientationTracker::default();
        let landscape_obs = |rot: u8, dw: u32, dh: u32| OrientationObs {
            display_w: dw,
            display_h: dh,
            rotation: rot,
            window_w: 1280,
            window_h: 720,
            top_app: None,
        };

        // Read 1 of rotation=1 -> wait for 2 consecutive reads.
        assert_eq!(
            tr.step(landscape_obs(1, 720, 1280), 1_000),
            OrientationAction::None
        );
        // Read 2 -> swap window to portrait (720 x 1280).
        assert_eq!(
            tr.step(landscape_obs(1, 720, 1280), 2_500),
            OrientationAction::AdaptWindow {
                target_w: 720,
                target_h: 1280,
            }
        );

        // Now window is portrait (720 x 1280) while app keeps rotation=1.
        let portrait_obs = |rot: u8, top: &'static str| OrientationObs {
            display_w: 720,
            display_h: 1280,
            rotation: rot,
            window_w: 720,
            window_h: 1280,
            top_app: Some(top),
        };
        assert_eq!(
            tr.step(portrait_obs(1, "app.one"), 6_000),
            OrientationAction::None
        );

        // Another app is on top -> wait 2 reads, then restore (1280 x 720).
        assert_eq!(
            tr.step(portrait_obs(0, "app.home"), 7_500),
            OrientationAction::None
        );
        assert_eq!(
            tr.step(portrait_obs(0, "app.home"), 9_000),
            OrientationAction::AdaptWindow {
                target_w: 1280,
                target_h: 720,
            }
        );
    }

    #[test]
    fn mismatch_detector_waits_two_reads_resyncs_restarts_once_then_cools_down() {
        let mut tr = OrientationTracker::default();
        // Window is portrait (524 x 1030), display stuck in landscape (1782 x 1070) at rot=0.
        let mismatch = OrientationObs {
            display_w: 1782,
            display_h: 1070,
            rotation: 0,
            window_w: 524,
            window_h: 1030,
            top_app: None,
        };

        // Read 1: wait.
        assert_eq!(tr.step(mismatch, 1_000), OrientationAction::None);
        // Read 2: first re-push window/display size.
        assert_eq!(
            tr.step(mismatch, 2_500),
            OrientationAction::ResyncSize {
                width: 524,
                height: 1030,
            }
        );
        // Read 3 (mismatch persists): one in-place restart.
        assert_eq!(tr.step(mismatch, 4_000), OrientationAction::RestartInPlace);

        // Within 30 s cooldown: further mismatch reads re-sync at most once and NEVER restart again.
        assert_eq!(tr.step(mismatch, 5_500), OrientationAction::None);
        assert_eq!(
            tr.step(mismatch, 7_000),
            OrientationAction::ResyncSize {
                width: 524,
                height: 1030,
            }
        );
        assert_eq!(tr.step(mismatch, 20_000), OrientationAction::None);

        // After 30 s cooldown elapses (4_000 + 30_000 = 34_000): allowed again.
        assert_eq!(tr.step(mismatch, 34_000), OrientationAction::RestartInPlace);
    }

    #[test]
    fn manual_switch_cooperates_with_app_rotation_and_never_fights_in_loop() {
        let mut tr = OrientationTracker::default();
        // App requests portrait (rot=1); user manually switches back to landscape.
        tr.notify_manual_switch(1, 10_000);

        let app_rot1_landscape_win = OrientationObs {
            display_w: 720,
            display_h: 1280,
            rotation: 1,
            window_w: 1280,
            window_h: 720,
            top_app: None,
        };

        // Both during cooldown and long after cooldown while rotation remains 1,
        // tracker must NOT flip the window back to portrait in a fight loop.
        for t in [11_500u64, 13_000, 15_000, 21_000, 25_000, 40_000] {
            assert_eq!(
                tr.step(app_rot1_landscape_win, t),
                OrientationAction::None,
                "must not fight manual switch at t={t}"
            );
        }

        // Once the app exits and rotation changes (1 -> 0), manual override clears
        // so future app rotation requests work again.
        assert_eq!(
            tr.step(
                OrientationObs {
                    display_w: 1280,
                    display_h: 720,
                    rotation: 0,
                    window_w: 1280,
                    window_h: 720,
                    top_app: None,
                },
                42_000,
            ),
            OrientationAction::None
        );

        assert_eq!(
            tr.step(app_rot1_landscape_win, 43_500),
            OrientationAction::None
        );
        assert_eq!(
            tr.step(app_rot1_landscape_win, 45_000),
            OrientationAction::AdaptWindow {
                target_w: 720,
                target_h: 1280,
            }
        );
    }

    /// The phone and window as measured: a natural-portrait size while the
    /// window is portrait, a quarter turn while a portrait app sits in a
    /// landscape window. Returns the number of window changes.
    struct Sim {
        tr: OrientationTracker,
        window: (u32, u32),
        now: u64,
        swaps: u32,
        /// The app asks for landscape (a video in a portrait app).
        video: bool,
    }

    impl Sim {
        fn new() -> Self {
            Self {
                tr: OrientationTracker::default(),
                window: (960, 540),
                now: 0,
                swaps: 0,
                video: false,
            }
        }

        fn obs<'a>(&self, portrait_app: bool, top: Option<&'a str>) -> OrientationObs<'a> {
            let (w, h) = self.window;
            let turned = if self.video {
                h > w
            } else {
                portrait_app && w > h
            };
            let (dw, dh) = if turned { (h, w) } else { (w, h) };
            OrientationObs {
                display_w: dw,
                display_h: dh,
                rotation: u8::from(turned),
                window_w: w,
                window_h: h,
                top_app: top,
            }
        }

        fn run(&mut self, reads: u32, portrait_app: bool, top: Option<&str>) -> u32 {
            let before = self.swaps;
            for _ in 0..reads {
                self.now += 1_500;
                let obs = self.obs(portrait_app, top);
                match self.tr.step(obs, self.now) {
                    OrientationAction::None => {}
                    OrientationAction::AdaptWindow { target_w, target_h } => {
                        self.window = (target_w, target_h);
                        self.swaps += 1;
                        // The caller reads the top app right after a follow.
                        if self.tr.follow_active() {
                            self.tr.note_follow_app(top);
                        }
                    }
                    other => panic!("unexpected {other:?} at {}", self.now),
                }
            }
            self.swaps - before
        }
    }

    #[test]
    fn portrait_app_changes_the_window_once_and_stays() {
        let mut sim = Sim::new();
        assert_eq!(sim.run(120, true, Some("app.one")), 1);
        assert_eq!(sim.window, (540, 960));
    }

    #[test]
    fn video_in_a_portrait_app_swaps_once_per_turn_without_restart() {
        let mut sim = Sim::new();
        assert_eq!(sim.run(10, true, Some("app.one")), 1);
        sim.video = true;
        assert_eq!(sim.run(120, true, Some("app.one")), 1);
        assert_eq!(sim.window, (960, 540));
        sim.video = false;
        assert_eq!(sim.run(120, true, Some("app.one")), 1);
        assert_eq!(sim.window, (540, 960));
        assert_eq!(sim.run(120, false, Some("app.home")), 1);
        assert_eq!(sim.window, (960, 540));
    }

    #[test]
    fn leaving_the_app_during_its_video_needs_no_swap() {
        let mut sim = Sim::new();
        sim.run(10, true, Some("app.one"));
        sim.video = true;
        sim.run(10, true, Some("app.one"));
        sim.video = false;
        assert_eq!(sim.run(120, false, Some("app.home")), 0);
        assert_eq!(sim.window, (960, 540));
        assert!(!sim.tr.follow_active());
    }

    #[test]
    fn earlier_size_returns_once_when_the_top_app_changes() {
        let mut sim = Sim::new();
        sim.run(10, true, Some("app.one"));
        assert_eq!(sim.run(120, false, Some("app.home")), 1);
        assert_eq!(sim.window, (960, 540));
    }

    #[test]
    fn unreadable_top_app_changes_nothing() {
        let mut sim = Sim::new();
        sim.run(10, true, Some("app.one"));
        assert_eq!(sim.run(120, true, None), 0);
        assert_eq!(sim.run(120, true, Some("app.one")), 0);
        assert_eq!(sim.window, (540, 960));
    }

    #[test]
    fn unreadable_top_app_at_the_follow_takes_the_first_readable_one() {
        let mut sim = Sim::new();
        assert_eq!(sim.run(10, true, None), 1);
        assert_eq!(sim.run(10, true, Some("app.one")), 0);
        assert_eq!(sim.run(10, false, Some("app.home")), 1);
    }

    #[test]
    fn a_second_portrait_app_gets_its_own_follow() {
        let mut sim = Sim::new();
        sim.run(10, true, Some("app.one"));
        // Back to landscape for the change of app, then portrait again.
        assert_eq!(sim.run(120, true, Some("app.two")), 2);
        assert_eq!(sim.window, (540, 960));
    }

    #[test]
    fn manual_switch_during_a_follow_drops_the_saved_size() {
        let mut sim = Sim::new();
        sim.run(10, true, Some("app.one"));
        sim.window = (960, 540);
        sim.tr.notify_manual_switch(0, sim.now);
        assert!(!sim.tr.follow_active());
        assert_eq!(sim.run(6, true, Some("app.one")), 0, "manual cooldown");
        // As before: after the cooldown the app's request is followed, once.
        assert_eq!(sim.run(120, true, Some("app.one")), 1);
    }

    #[test]
    fn top_app_parser_reads_only_the_asked_display() {
        let dump = "Display #0 (activities from top to bottom):\n\
\x20\x20\x20\x20topResumedActivity=ActivityRecord{1 u0 phone.app/.Main t1}\n\
Display #7 (activities from top to bottom):\n\
\x20\x20* Task{abc #9 type=standard}\n\
\x20\x20\x20\x20\x20\x20* Hist  #0: ActivityRecord{2 u10 app.one/.Main t9}\n\
Display #8 (activities from top to bottom):\n\
\x20\x20\x20\x20topResumedActivity=ActivityRecord{3 u0 app.two/app.two.Main t12}\n\
\x20\x20\x20\x20\x20\x20* Hist  #0: ActivityRecord{4 u0 app.below/.Main t12}\n\
Display #9 (activities from top to bottom):\n";
        assert_eq!(parse_top_app(dump, 7).as_deref(), Some("app.one"));
        assert_eq!(parse_top_app(dump, 8).as_deref(), Some("app.two"));
        // Listed but empty: nothing is on top, which is a readable answer.
        assert_eq!(parse_top_app(dump, 9).as_deref(), Some(""));
        assert_eq!(parse_top_app(dump, 3), None);
        assert_eq!(parse_top_app("", 7), None);
    }

    #[test]
    fn each_session_acts_on_its_own_window_with_both_kinds_running() {
        let flex: Vec<String> = vec![
            "--new-display=1920x1080/240".into(),
            "--flex-display".into(),
        ];
        let app_window: Vec<String> = vec![
            "--new-display=1280x720/240".into(),
            "--start-app=com.example.chat".into(),
        ];
        let embedded = flex_window_of(&flex, true, 11).unwrap();
        let floating = flex_window_of(&flex, false, 22).unwrap();
        // An app's own window of the same phone is no Flex window.
        assert_eq!(flex_window_of(&app_window, false, 33), None);

        let host = || Some("host");
        let own = |pid: u32| (pid == 22).then_some("own-22");
        assert_eq!(resolve_window(embedded, host, own), Some(("host", true)));
        assert_eq!(resolve_window(floating, host, own), Some(("own-22", false)));
        // A missing window is never replaced by the other kind's.
        assert_eq!(resolve_window(embedded, || None, |_| Some("own")), None);
        assert_eq!(resolve_window(floating, host, |_| None), None);
    }

    #[test]
    fn an_unowned_display_id_is_stored_only_for_a_single_session() {
        assert!(owns_display_reading(None, 7, 1));
        assert!(owns_display_reading(Some(3), 7, 1), "a display made anew");
        assert!(!owns_display_reading(None, 7, 2));
        assert!(!owns_display_reading(Some(3), 7, 2), "the other's display");
        assert!(owns_display_reading(Some(7), 7, 2));
    }

    #[test]
    fn viewport_is_what_the_panel_beside_or_below_leaves() {
        let chrome = |panel_w, panel_h| FlexChrome {
            taskbar_logical_h: 52,
            panel_logical_w: panel_w,
            panel_logical_h: panel_h,
            saved_panel: None,
        };
        let beside = chrome(290, 0).scaled(1.0);
        assert_eq!(beside.viewport(1000, 800), (650, 712));
        assert_eq!(beside.client_for(650, 712, 800), (1000, 800));

        // Narrow window: 55 % of the body (712) is the panel, the width is free.
        let below = chrome(0, 392).scaled(1.0);
        assert_eq!(below.viewport(500, 800), (440, 320));
        // Rotated: the panel keeps its share, so the picture really gets the size.
        let (w, h) = below.client_for(320, 440, 800);
        assert_eq!((w, h), (380, 1067));
        let (vp_w, vp_h) = below.resized(800, h).viewport(w, h);
        assert_eq!(vp_w, 320);
        assert!((vp_h - 440).abs() <= 1, "{vp_h}");
    }

    #[test]
    fn window_chrome_is_removed_when_its_window_is_destroyed() {
        let label = "mirror-chrome-cleanup-test";
        {
            let mut map = chrome_map().lock().unwrap();
            map.insert(
                label.to_string(),
                FlexChrome {
                    taskbar_logical_h: 52,
                    panel_logical_w: 290,
                    panel_logical_h: 0,
                    saved_panel: Some(PanelGeometry {
                        grew_by: 290,
                        expected: WindowBounds {
                            x: 0,
                            y: 0,
                            w: 1290,
                            h: 700,
                        },
                    }),
                },
            );
        }
        assert_eq!(chrome_for(label).panel_logical_w, 290);
        assert!(chrome_for(label).saved_panel.is_some());
        remove_window_chrome(label);
        let cleared = chrome_for(label);
        assert_eq!(cleared.panel_logical_w, 0);
        assert_eq!(cleared.taskbar_logical_h, 0);
        assert_eq!(cleared.saved_panel, None);
    }

    #[test]
    fn display_state_is_read_for_the_asked_scrcpy_display_only() {
        let dump = r#"
    mBaseDisplayInfo=DisplayInfo{"scrcpy", displayId 42, state ON, committedState ON, real 1280 x 720, rotation 0}
    mOverrideDisplayInfo=DisplayInfo{"scrcpy", displayId 42, state OFF, committedState ON, real 1280 x 720, rotation 0}
    mBaseDisplayInfo=DisplayInfo{"scrcpy", displayId 43, state ON, committedState OFF, real 1280 x 720, rotation 0}
    mBaseDisplayInfo=DisplayInfo{"scrcpy", displayId 44, state DOZE, real 1280 x 720, rotation 0}
"#;
        assert_eq!(parse_virtual_display_on(dump, 42), Some(false));
        assert_eq!(parse_virtual_display_on(dump, 43), Some(true));
        assert_eq!(parse_virtual_display_on(dump, 44), None);
        assert_eq!(parse_virtual_display_on(dump, 9), None);
    }

    #[test]
    fn fit_swapped_window_rect_keeps_window_on_monitor_work_area() {
        let work = WorkRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        // Swapping 1600x900 to 900x1600 exceeds 1040 height -> scales down proportionally and clamps y.
        let (x, y, w, h) = fit_swapped_window_rect(1200, 500, 900, 1600, work);
        assert!(w <= 1920 && h <= 1040);
        assert!(x >= work.left && x + w <= work.right);
        assert!(y >= work.top && y + h <= work.bottom);
        assert!(h > w);
    }

    #[test]
    fn panel_open_and_close_with_room_without_room_and_moved_meanwhile() {
        let work = WorkRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        let win = WindowBounds {
            x: 200,
            y: 100,
            w: 1000,
            h: 700,
        };

        // 1. With room: grows right by panel width and shrinks back to original width.
        let (opened, saved) = plan_panel_open(win, work, 290, false);
        assert_eq!(
            opened,
            Some(WindowBounds {
                x: 200,
                y: 100,
                w: 1290,
                h: 700,
            })
        );
        assert_eq!(saved.grew_by, 290);
        assert_eq!(plan_panel_close(opened.unwrap(), saved), Some(win));

        // 2. Without room (maximised or touching right edge): no window resize.
        let (max_open, max_saved) = plan_panel_open(win, work, 290, true);
        assert_eq!(max_open, None);
        assert_eq!(max_saved.grew_by, 0);
        assert_eq!(plan_panel_close(win, max_saved), None);

        let full = WindowBounds {
            x: 0,
            y: 0,
            w: 1920,
            h: 1040,
        };
        let (full_open, full_saved) = plan_panel_open(full, work, 290, false);
        assert_eq!(full_open, None);
        assert_eq!(full_saved.grew_by, 0);
        assert_eq!(plan_panel_close(full, full_saved), None);

        // 3. Partial room: grows only by what fits on the right and takes that back.
        let near_edge = WindowBounds {
            x: 800,
            y: 100,
            w: 1000,
            h: 700,
        };
        let (part_open, part_saved) = plan_panel_open(near_edge, work, 290, false);
        assert_eq!(part_saved.grew_by, 120);
        assert_eq!(
            part_open,
            Some(WindowBounds {
                x: 800,
                y: 100,
                w: 1120,
                h: 700,
            })
        );
        assert_eq!(
            plan_panel_close(part_open.unwrap(), part_saved),
            Some(near_edge)
        );

        // 4. Moved meanwhile: shrinks width back while keeping the NEW position.
        let moved = WindowBounds {
            x: 500,
            y: 220,
            w: 1290,
            h: 700,
        };
        assert_eq!(
            plan_panel_close(moved, saved),
            Some(WindowBounds {
                x: 500,
                y: 220,
                w: 1000,
                h: 700,
            })
        );

        // 5. Resized meanwhile: leaves the user's new size untouched.
        let resized = WindowBounds {
            x: 200,
            y: 100,
            w: 1400,
            h: 800,
        };
        assert_eq!(plan_panel_close(resized, saved), None);
    }
}
