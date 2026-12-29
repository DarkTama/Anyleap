use tauri::AppHandle;

/// Smallest side (px) the embedded scrcpy window may get. Smaller sizes make the
/// Flex virtual display request a size no encoder supports (scrcpy 5.0 crash).
pub const MIN_EMBED_SIDE: i32 = 320;
/// Largest allowed long:short aspect ratio.
pub const MAX_EMBED_ASPECT: i32 = 4;

/// Single choke point for sizing the embedded child window. `None` = skip resize
/// (keep the last good size): non-positive size or minimized wrapper.
pub fn safe_embed_size(w: i32, h: i32, minimized: bool) -> Option<(i32, i32)> {
    if minimized || w <= 0 || h <= 0 {
        return None;
    }
    let mut w = w.max(MIN_EMBED_SIDE);
    let mut h = h.max(MIN_EMBED_SIDE);
    if w > h.saturating_mul(MAX_EMBED_ASPECT) {
        h = (w + MAX_EMBED_ASPECT - 1) / MAX_EMBED_ASPECT;
    } else if h > w.saturating_mul(MAX_EMBED_ASPECT) {
        w = (h + MAX_EMBED_ASPECT - 1) / MAX_EMBED_ASPECT;
    }
    Some((w, h))
}

/// Focus routing decision when the user clicks inside an embedded mirror host window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmbedFocusAction {
    None,
    FocusScrcpy,
    KeepWebview,
}

/// True when `(px, py)` lies inside the half-open screen/client rectangle `[left, right) x [top, bottom)`.
pub fn is_point_in_rect(px: i32, py: i32, left: i32, top: i32, right: i32, bottom: i32) -> bool {
    px >= left && px < right && py >= top && py < bottom
}

/// Overlay hole rectangle in host window client physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverlayHoleRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Half-open rectangle in scrcpy child-window local coordinates `[left, right) x [top, bottom)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// True when `(client_x, client_y)` lies inside the active overlay hole.
pub fn is_point_in_overlay_hole(
    client_x: i32,
    client_y: i32,
    hole: Option<OverlayHoleRect>,
) -> bool {
    let Some(h) = hole else {
        return false;
    };
    if h.width <= 0 || h.height <= 0 {
        return false;
    }
    let right = h.x.saturating_add(h.width);
    let bottom = h.y.saturating_add(h.height);
    is_point_in_rect(client_x, client_y, h.x, h.y, right, bottom)
}

/// Compute the visible `scrcpy` window region strips (`[0, bounds_w) x [0, bounds_h)` minus `hole`).
///
/// Returns `None` when the hole does not intersect the scrcpy child bounds (restore full window
/// region). Returns `Some(vec![])` when the hole covers the entire child bounds (empty region).
/// Otherwise returns 1..=4 disjoint rectangles whose union equals `bounds \ hole`.
pub fn subtract_hole_from_bounds(
    bounds_w: i32,
    bounds_h: i32,
    scrcpy_origin_x: i32,
    scrcpy_origin_y: i32,
    hole: OverlayHoleRect,
) -> Option<Vec<LocalRect>> {
    if bounds_w <= 0 || bounds_h <= 0 || hole.width <= 0 || hole.height <= 0 {
        return None;
    }
    let hole_left = hole.x.saturating_sub(scrcpy_origin_x);
    let hole_top = hole.y.saturating_sub(scrcpy_origin_y);
    let hole_right = hole_left.saturating_add(hole.width);
    let hole_bottom = hole_top.saturating_add(hole.height);

    let cl = hole_left.clamp(0, bounds_w);
    let ct = hole_top.clamp(0, bounds_h);
    let cr = hole_right.clamp(0, bounds_w);
    let cb = hole_bottom.clamp(0, bounds_h);

    if cl >= cr || ct >= cb {
        return None;
    }

    let mut strips = Vec::with_capacity(4);
    if ct > 0 {
        strips.push(LocalRect {
            left: 0,
            top: 0,
            right: bounds_w,
            bottom: ct,
        });
    }
    if cb < bounds_h {
        strips.push(LocalRect {
            left: 0,
            top: cb,
            right: bounds_w,
            bottom: bounds_h,
        });
    }
    if cl > 0 {
        strips.push(LocalRect {
            left: 0,
            top: ct,
            right: cl,
            bottom: cb,
        });
    }
    if cr < bounds_w {
        strips.push(LocalRect {
            left: cr,
            top: ct,
            right: bounds_w,
            bottom: cb,
        });
    }
    Some(strips)
}

/// Decide whether a mouse activation/click on the embedded mirror host should move Win32
/// keyboard focus to the embedded scrcpy child or leave it with the WebView2 UI.
pub fn decide_click_focus(
    in_scrcpy_rect: bool,
    scrcpy_visible: bool,
    host_minimized: bool,
) -> EmbedFocusAction {
    if host_minimized || !scrcpy_visible {
        return EmbedFocusAction::None;
    }
    if in_scrcpy_rect {
        EmbedFocusAction::FocusScrcpy
    } else {
        EmbedFocusAction::KeepWebview
    }
}

/// Guard against stealing keyboard focus when another application holds the foreground.
/// When `fg_hwnd == 0` (isolated/headless desktop transitions), allow focusing only on an
/// explicit click inside the scrcpy child so background activation never grabs focus.
pub fn should_focus_scrcpy_for_foreground(
    fg_hwnd: isize,
    tauri_hwnd: isize,
    fg_is_child_of_tauri: bool,
    from_direct_click: bool,
) -> bool {
    if tauri_hwnd == 0 {
        return false;
    }
    if fg_hwnd == tauri_hwnd || fg_is_child_of_tauri {
        return true;
    }
    fg_hwnd == 0 && from_direct_click
}

/// Cached metadata for an embedded scrcpy child window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmbeddedEntry {
    pub hwnd: isize,
    pub pid: u32,
    pub host_hwnd: isize,
}

/// Cache resolution decision for `embed_mirror`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmbedCacheAction {
    /// No valid cache hit for this `(pid, host_hwnd)` -> evict if stale and embed fresh.
    EmbedFresh { evict_stale: bool },
    /// Cached child HWND already belongs to this live session PID and host window.
    AlreadyEmbedded(isize),
}

/// Decide whether a cached embed entry is reusable for `(current_pid, current_host_hwnd)`
/// or stale and in need of eviction.
pub fn decide_embed_cache(
    cached: Option<EmbeddedEntry>,
    current_pid: u32,
    current_host_hwnd: isize,
    hwnd_valid: bool,
    is_child_of_host: bool,
) -> EmbedCacheAction {
    match cached {
        None => EmbedCacheAction::EmbedFresh { evict_stale: false },
        Some(entry) => {
            if entry.pid == current_pid
                && entry.host_hwnd == current_host_hwnd
                && hwnd_valid
                && is_child_of_host
            {
                EmbedCacheAction::AlreadyEmbedded(entry.hwnd)
            } else {
                EmbedCacheAction::EmbedFresh { evict_stale: true }
            }
        }
    }
}

/// True when a cached embed entry can be used for resize without re-resolving by PID.
pub fn is_cached_embed_valid_for_resize(
    cached: Option<EmbeddedEntry>,
    active_pid: Option<u32>,
    current_host_hwnd: isize,
    hwnd_valid: bool,
) -> bool {
    let Some(entry) = cached else {
        return false;
    };
    let Some(pid) = active_pid else {
        return false;
    };
    entry.pid == pid && entry.host_hwnd == current_host_hwnd && hwnd_valid
}

/// True when an embed entry should be removed on cleanup (either unconditional or matching `expected_pid`).
pub fn should_remove_embed_for_pid(
    cached: Option<EmbeddedEntry>,
    expected_pid: Option<u32>,
) -> bool {
    match (cached, expected_pid) {
        (None, _) => false,
        (Some(_), None) => true,
        (Some(entry), Some(pid)) => entry.pid == pid,
    }
}

/// Return the cached embedded HWND only when its recorded `pid` matches `expected_pid`.
pub fn embedded_hwnd_for_pid(cached: Option<EmbeddedEntry>, expected_pid: u32) -> Option<isize> {
    cached.filter(|e| e.pid == expected_pid).map(|e| e.hwnd)
}

/// Decision for forwarding top-level `WM_ACTIVATE` transitions to a `WS_CHILD` scrcpy window.
/// Reparented child windows never receive `WM_ACTIVATE` from Windows directly, so without
/// forwarding it SDL misses focus-loss (`SDL_ResetKeyboard()`) and focus-gain modifier sync
/// across `Alt+Tab` switches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostActivateAction {
    /// Deactivate host thread attachment and notify the child (`WA_INACTIVE`) if present.
    Detach { notify_child: bool },
    /// Restore focus to the child and notify it with the active `WM_ACTIVATE` state.
    FocusAndActivateChild(u32),
    /// Keep current focus state (e.g. WebView currently owns focus on re-activation).
    None,
}

pub fn decide_host_activate_action(
    active_state: u32,
    prefer_scrcpy_focus: bool,
    has_scrcpy_hwnd: bool,
) -> HostActivateAction {
    if active_state == 0 {
        HostActivateAction::Detach {
            notify_child: has_scrcpy_hwnd,
        }
    } else if prefer_scrcpy_focus && has_scrcpy_hwnd {
        HostActivateAction::FocusAndActivateChild(active_state)
    } else {
        HostActivateAction::None
    }
}

/// Poll cadence and ceiling when deferring `WM_ACTIVATE` child focus/activation until
/// physical shortcut modifiers (e.g. Alt from `Alt+Tab`) are released.
pub const ACTIVATE_POLL_INTERVAL_MS: u64 = 15;
pub const ACTIVATE_MAX_WAIT_MS: u64 = 500;

/// Pure decision for whether deferred child activation should wait, forward on release,
/// or forward on timeout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivateForwardDecision {
    Defer,
    ForwardReleased,
    ForwardTimeout,
}

pub fn decide_deferred_activate(
    mods_down: bool,
    elapsed_ms: u64,
    max_wait_ms: u64,
) -> ActivateForwardDecision {
    if !mods_down {
        ActivateForwardDecision::ForwardReleased
    } else if elapsed_ms >= max_wait_ms {
        ActivateForwardDecision::ForwardTimeout
    } else {
        ActivateForwardDecision::Defer
    }
}

/// True when `Ctrl+V` keypress inside an embedded mirror should be intercepted to
/// push a clipboard image to the phone instead of passing through to scrcpy.
/// Text paste (`has_text`) always takes precedence and passes through to scrcpy.
pub fn should_intercept_ctrl_v_image(
    scrcpy_focused: bool,
    has_text: bool,
    has_image: bool,
) -> bool {
    scrcpy_focused && !has_text && has_image
}

/// Map `Ctrl+Alt+=` / `Ctrl+Alt+-` (with Left Alt, excluding Right Alt / AltGr)
/// to a scroll speed step direction (`+1` or `-1`).
pub fn decide_scroll_step_key(
    vk: u32,
    ctrl: bool,
    left_alt: bool,
    right_alt: bool,
    win: bool,
    shift: bool,
) -> Option<i8> {
    if !ctrl || !left_alt || right_alt || win || shift {
        return None;
    }
    match vk {
        0xBB | 0x6B => Some(1),  // VK_OEM_PLUS | VK_ADD
        0xBD | 0x6D => Some(-1), // VK_OEM_MINUS | VK_SUBTRACT
        _ => None,
    }
}

/// Convert raw Windows `CF_DIB` clipboard bytes into an encoded PNG byte buffer.
pub fn dib_to_png(dib: &[u8]) -> Result<Vec<u8>, String> {
    if dib.len() < 40 {
        return Err("Clipboard DIB header too small".to_string());
    }
    let bi_size = u32::from_le_bytes(dib[0..4].try_into().unwrap());
    if (bi_size as usize) < 40 || (bi_size as usize) > dib.len() {
        return Err("Invalid clipboard DIB header size".to_string());
    }
    let bi_bit_count = u16::from_le_bytes(dib[14..16].try_into().unwrap());
    let bi_compression = u32::from_le_bytes(dib[16..20].try_into().unwrap());
    let bi_clr_used = u32::from_le_bytes(dib[32..36].try_into().unwrap());

    let color_table_bytes = if bi_clr_used > 0 {
        bi_clr_used.saturating_mul(4)
    } else if bi_bit_count <= 8 {
        (1u32 << bi_bit_count).saturating_mul(4)
    } else if bi_compression == 3 && bi_size == 40 {
        // BI_BITFIELDS appends 3 DWORD color masks right after BITMAPINFOHEADER.
        12
    } else {
        0
    };

    let bf_off_bits = 14u32
        .saturating_add(bi_size)
        .saturating_add(color_table_bytes);
    let total_len = 14u32.saturating_add(dib.len() as u32);

    let mut bmp = Vec::with_capacity(14 + dib.len());
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&total_len.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&bf_off_bits.to_le_bytes());
    bmp.extend_from_slice(dib);

    let img = image::load_from_memory_with_format(&bmp, image::ImageFormat::Bmp)
        .map_err(|e| format!("Failed to decode clipboard DIB: {e}"))?;
    let mut png = Vec::new();
    let mut cursor = std::io::Cursor::new(&mut png);
    img.write_to(&mut cursor, image::ImageFormat::Png)
        .map_err(|e| format!("Failed to encode clipboard PNG: {e}"))?;
    Ok(png)
}

#[cfg(windows)]
mod win_embed {
    use super::{
        decide_click_focus, decide_deferred_activate, decide_embed_cache,
        decide_host_activate_action, decide_scroll_step_key, dib_to_png,
        is_cached_embed_valid_for_resize, is_point_in_overlay_hole, is_point_in_rect,
        should_focus_scrcpy_for_foreground, should_intercept_ctrl_v_image,
        should_remove_embed_for_pid, subtract_hole_from_bounds, ActivateForwardDecision,
        EmbedCacheAction, EmbedFocusAction, EmbeddedEntry, HostActivateAction, OverlayHoleRect,
        ACTIVATE_MAX_WAIT_MS, ACTIVATE_POLL_INTERVAL_MS,
    };
    use crate::state::AppState;
    use serde::Serialize;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex, OnceLock};
    use std::time::{Duration, Instant};
    use tauri::{AppHandle, Emitter, Manager, WebviewWindow};
    use windows::core::{w, BOOL, PCWSTR};
    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        ClientToScreen, CombineRgn, CreateRectRgn, DeleteObject, RedrawWindow, ScreenToClient,
        SetWindowRgn, HRGN, RDW_ALLCHILDREN, RDW_INVALIDATE, RGN_OR,
    };
    use windows::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
        RegisterClipboardFormatW,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, GetFocus, SetFocus, VK_CONTROL, VK_LCONTROL, VK_LMENU, VK_LSHIFT,
        VK_LWIN, VK_MENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT, VK_V,
    };
    use windows::Win32::UI::Shell::{
        DefSubclassProc, GetWindowSubclass, RemoveWindowSubclass, SetWindowSubclass,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, EnumWindows, GetClientRect, GetCursorPos, GetForegroundWindow,
        GetGUIThreadInfo, GetMessageW, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId,
        IsChild, IsHungAppWindow, IsIconic, IsWindow, IsWindowVisible, KillTimer, PostMessageW,
        SendMessageTimeoutW, SetParent, SetTimer, SetWindowLongPtrW, SetWindowPos,
        SetWindowsHookExW, GUITHREADINFO, GWL_EXSTYLE, GWL_STYLE, HWND_TOP, KBDLLHOOKSTRUCT,
        LLKHF_INJECTED, MSG, SMTO_ABORTIFHUNG, SMTO_BLOCK, SWP_ASYNCWINDOWPOS, SWP_FRAMECHANGED,
        SWP_NOACTIVATE, SWP_NOSIZE, SWP_SHOWWINDOW, WA_INACTIVE, WH_KEYBOARD_LL, WM_ACTIVATE,
        WM_APP, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_MOUSEACTIVATE, WM_MOVE,
        WM_NCDESTROY, WM_NULL, WM_PARENTNOTIFY, WM_RBUTTONDOWN, WM_SETFOCUS, WM_SIZE,
        WM_SYSKEYDOWN, WM_TIMER, WM_XBUTTONDOWN, WS_CAPTION, WS_CHILD, WS_CLIPCHILDREN,
        WS_EX_NOPARENTNOTIFY, WS_POPUP, WS_THICKFRAME, WS_VISIBLE,
    };

    const WM_APP_FOCUS_SCRCPY: u32 = WM_APP + 0x4B;
    const MIRROR_HOST_SUBCLASS_ID: usize = 0x414C_454D;
    const ACTIVATE_POLL_TIMER_ID: usize = 0x414C_4154;
    const RESPONSIVE_TIMEOUT_MS: u32 = 50;

    static EMBEDDED_HWNDS: OnceLock<Arc<Mutex<HashMap<String, EmbeddedEntry>>>> = OnceLock::new();
    static HOST_STATES: OnceLock<Mutex<HashMap<isize, Arc<HostEmbedState>>>> = OnceLock::new();
    static HAS_EMBEDDED_MIRROR: AtomicBool = AtomicBool::new(false);
    static PASTE_TX: OnceLock<tokio::sync::mpsc::Sender<PasteRequest>> = OnceLock::new();
    static SCROLL_STEP_TX: OnceLock<tokio::sync::mpsc::Sender<ScrollStepRequest>> = OnceLock::new();
    static PNG_CLIPBOARD_FORMAT: OnceLock<u32> = OnceLock::new();
    static KBD_HOOK_STARTED: OnceLock<()> = OnceLock::new();

    struct PasteRequest {
        serial: String,
        window_label: String,
    }

    struct ScrollStepRequest {
        serial: String,
        window_label: String,
        delta: i8,
    }

    #[derive(Clone, Serialize)]
    struct MirrorScrollStep {
        serial: String,
        delta: i8,
    }

    #[derive(Clone, Serialize)]
    struct MirrorClipboardImageResult {
        serial: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        dest: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    }

    #[derive(Clone, Copy)]
    struct PendingActivate {
        seq: u64,
        state_code: u32,
        started_at: Instant,
    }

    struct HostEmbedState {
        scrcpy_hwnd: AtomicIsize,
        prefer_scrcpy_focus: AtomicBool,
        attached_ui_thread: AtomicU32,
        attached_scrcpy_thread: AtomicU32,
        activation_seq: AtomicU64,
        pending_activate: Mutex<Option<PendingActivate>>,
        serial: Mutex<String>,
        window_label: Mutex<String>,
        overlay_hole: Mutex<Option<OverlayHoleRect>>,
    }

    unsafe fn clear_overlay_hole(tauri_hwnd: HWND, scrcpy_hwnd: HWND, state: &HostEmbedState) {
        let had_hole = state
            .overlay_hole
            .lock()
            .ok()
            .and_then(|mut g| g.take())
            .is_some();
        if !had_hole {
            return;
        }
        if !scrcpy_hwnd.0.is_null()
            && IsWindow(Some(scrcpy_hwnd)).as_bool()
            && !IsHungAppWindow(scrcpy_hwnd).as_bool()
        {
            let _ = SetWindowRgn(scrcpy_hwnd, None, true);
        }
        if !tauri_hwnd.0.is_null() && IsWindow(Some(tauri_hwnd)).as_bool() {
            let _ = RedrawWindow(
                Some(tauri_hwnd),
                None,
                None,
                RDW_INVALIDATE | RDW_ALLCHILDREN,
            );
        }
    }

    unsafe fn apply_overlay_hole_on_hwnd(
        tauri_hwnd: HWND,
        scrcpy_hwnd: HWND,
        state: &HostEmbedState,
        hole: Option<OverlayHoleRect>,
    ) {
        let Some(h) = hole else {
            clear_overlay_hole(tauri_hwnd, scrcpy_hwnd, state);
            return;
        };

        if scrcpy_hwnd.0.is_null()
            || !IsWindow(Some(scrcpy_hwnd)).as_bool()
            || IsHungAppWindow(scrcpy_hwnd).as_bool()
        {
            return;
        }

        let mut scrcpy_rect = RECT::default();
        if GetWindowRect(scrcpy_hwnd, &mut scrcpy_rect).is_err() {
            return;
        }
        let mut host_origin = POINT { x: 0, y: 0 };
        if !ClientToScreen(tauri_hwnd, &mut host_origin).as_bool() {
            return;
        }

        let scrcpy_origin_x = scrcpy_rect.left - host_origin.x;
        let scrcpy_origin_y = scrcpy_rect.top - host_origin.y;
        let sw = scrcpy_rect.right - scrcpy_rect.left;
        let sh = scrcpy_rect.bottom - scrcpy_rect.top;

        let Some(strips) = subtract_hole_from_bounds(sw, sh, scrcpy_origin_x, scrcpy_origin_y, h)
        else {
            clear_overlay_hole(tauri_hwnd, scrcpy_hwnd, state);
            return;
        };

        let acc: HRGN = if strips.is_empty() {
            CreateRectRgn(0, 0, 0, 0)
        } else {
            let first = strips[0];
            let acc = CreateRectRgn(first.left, first.top, first.right, first.bottom);
            if acc.is_invalid() {
                return;
            }
            for r in &strips[1..] {
                let part = CreateRectRgn(r.left, r.top, r.right, r.bottom);
                if !part.is_invalid() {
                    let _ = CombineRgn(Some(acc), Some(acc), Some(part), RGN_OR);
                    let _ = DeleteObject(part.into());
                }
            }
            acc
        };

        if acc.is_invalid() {
            return;
        }

        // On success SetWindowRgn transfers ownership of `acc` to the OS; only delete on failure.
        let res = SetWindowRgn(scrcpy_hwnd, Some(acc), true);
        if res == 0 {
            let _ = DeleteObject(acc.into());
            return;
        }

        if let Ok(mut g) = state.overlay_hole.lock() {
            *g = Some(h);
        }
        let _ = RedrawWindow(
            Some(tauri_hwnd),
            None,
            None,
            RDW_INVALIDATE | RDW_ALLCHILDREN,
        );
    }

    unsafe fn are_activate_modifiers_down() -> bool {
        let vks = [
            VK_MENU,
            VK_LMENU,
            VK_RMENU,
            VK_CONTROL,
            VK_LCONTROL,
            VK_RCONTROL,
            VK_SHIFT,
            VK_LSHIFT,
            VK_RSHIFT,
            VK_LWIN,
            VK_RWIN,
        ];
        vks.iter().any(|vk| GetAsyncKeyState(vk.0 as i32) < 0)
    }

    unsafe fn cancel_pending_activate(hwnd: HWND, state: &HostEmbedState) {
        state.activation_seq.fetch_add(1, Ordering::AcqRel);
        if let Ok(mut pending) = state.pending_activate.lock() {
            *pending = None;
        }
        if !hwnd.0.is_null() {
            let _ = KillTimer(Some(hwnd), ACTIVATE_POLL_TIMER_ID);
        }
    }

    fn has_pending_activate(state: &HostEmbedState) -> bool {
        state
            .pending_activate
            .lock()
            .map(|p| p.is_some())
            .unwrap_or(false)
    }

    fn get_embedded_map() -> &'static Arc<Mutex<HashMap<String, EmbeddedEntry>>> {
        EMBEDDED_HWNDS.get_or_init(|| Arc::new(Mutex::new(HashMap::new())))
    }

    fn get_host_states() -> &'static Mutex<HashMap<isize, Arc<HostEmbedState>>> {
        HOST_STATES.get_or_init(|| Mutex::new(HashMap::new()))
    }

    fn png_clipboard_format() -> u32 {
        *PNG_CLIPBOARD_FORMAT.get_or_init(|| unsafe { RegisterClipboardFormatW(w!("PNG")) })
    }

    unsafe fn detach_thread_input(state: &HostEmbedState) {
        let ui_tid = state.attached_ui_thread.swap(0, Ordering::AcqRel);
        let scrcpy_tid = state.attached_scrcpy_thread.swap(0, Ordering::AcqRel);
        if ui_tid != 0 && scrcpy_tid != 0 && ui_tid != scrcpy_tid {
            let _ = AttachThreadInput(ui_tid, scrcpy_tid, false);
        }
    }

    unsafe fn is_window_responsive(hwnd: HWND) -> bool {
        if hwnd.0.is_null() || !IsWindow(Some(hwnd)).as_bool() {
            return false;
        }
        if IsHungAppWindow(hwnd).as_bool() {
            return false;
        }
        let mut result: usize = 0;
        let sent = SendMessageTimeoutW(
            hwnd,
            WM_NULL,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            RESPONSIVE_TIMEOUT_MS,
            Some(&mut result),
        );
        sent.0 != 0
    }

    pub fn get_embedded_hwnd_for_serial(serial: &str) -> Option<isize> {
        get_embedded_map()
            .lock()
            .ok()
            .and_then(|map| map.get(serial).map(|e| e.hwnd))
    }

    pub fn get_embedded_hwnd_for_serial_pid(serial: &str, pid: u32) -> Option<isize> {
        let cached = get_embedded_map()
            .lock()
            .ok()
            .and_then(|map| map.get(serial).copied());
        super::embedded_hwnd_for_pid(cached, pid)
    }

    pub fn remove_embedded_hwnd_for_serial_if_pid(serial: &str, expected_pid: Option<u32>) {
        let (removed, any_left) = get_embedded_map()
            .lock()
            .ok()
            .map(|mut map| {
                let cached = map.get(serial).copied();
                let removed = if should_remove_embed_for_pid(cached, expected_pid) {
                    map.remove(serial).map(|e| e.hwnd)
                } else {
                    None
                };
                (removed, !map.is_empty())
            })
            .unwrap_or((None, false));
        HAS_EMBEDDED_MIRROR.store(any_left, Ordering::Release);

        if expected_pid.is_some() && removed.is_none() {
            // Cached entry already belongs to a newer session PID; leave host state intact.
            return;
        }

        if let Ok(mut hosts) = get_host_states().lock() {
            hosts.retain(|&raw_hwnd, _| unsafe {
                IsWindow(Some(HWND(raw_hwnd as *mut _))).as_bool()
            });
            for (&host_raw, st) in hosts.iter() {
                let matches_serial = st
                    .serial
                    .lock()
                    .ok()
                    .map(|s| s.as_str() == serial)
                    .unwrap_or(false);
                let prev_scrcpy = st.scrcpy_hwnd.load(Ordering::Acquire);
                let matches_hwnd = removed.map(|h| prev_scrcpy == h).unwrap_or(false);
                if (expected_pid.is_none() && matches_serial) || matches_hwnd {
                    unsafe {
                        clear_overlay_hole(
                            HWND(host_raw as *mut _),
                            HWND(prev_scrcpy as *mut _),
                            st,
                        );
                        detach_thread_input(st);
                    }
                    st.scrcpy_hwnd.store(0, Ordering::Release);
                    st.prefer_scrcpy_focus.store(false, Ordering::Release);
                    st.activation_seq.fetch_add(1, Ordering::AcqRel);
                    if let Ok(mut pending) = st.pending_activate.lock() {
                        *pending = None;
                    }
                }
            }
        }
    }

    pub fn remove_embedded_hwnd_for_serial(serial: &str) {
        remove_embedded_hwnd_for_serial_if_pid(serial, None);
    }

    struct EnumData {
        target_pid: u32,
        tauri_hwnd_raw: isize,
        hwnd: Option<isize>,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let data = &mut *(lparam.0 as *mut EnumData);
        // Ensure we never match or reparent AnyLeap's own Tauri window into itself
        if (hwnd.0 as isize) == data.tauri_hwnd_raw {
            return BOOL(1);
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == data.target_pid && IsWindowVisible(hwnd).as_bool() {
            data.hwnd = Some(hwnd.0 as isize);
            return BOOL(0);
        }
        BOOL(1)
    }

    fn find_hwnd_by_pid(target_pid: u32, tauri_hwnd_raw: isize) -> Option<isize> {
        let mut data = EnumData {
            target_pid,
            tauri_hwnd_raw,
            hwnd: None,
        };
        let _ =
            unsafe { EnumWindows(Some(enum_proc), LPARAM(&mut data as *mut EnumData as isize)) };
        data.hwnd
    }

    /// The visible top-level window of a process, as a session's own scrcpy
    /// window is.
    pub fn window_of_pid(pid: u32) -> Option<isize> {
        find_hwnd_by_pid(pid, 0)
    }

    unsafe fn point_click_action(
        tauri_hwnd: HWND,
        scrcpy_hwnd: HWND,
        state: &HostEmbedState,
        screen_pt: Option<POINT>,
    ) -> EmbedFocusAction {
        if scrcpy_hwnd.0.is_null() || !IsWindow(Some(scrcpy_hwnd)).as_bool() {
            detach_thread_input(state);
            state.scrcpy_hwnd.store(0, Ordering::Release);
            state.prefer_scrcpy_focus.store(false, Ordering::Release);
            return EmbedFocusAction::None;
        }
        if IsHungAppWindow(scrcpy_hwnd).as_bool() {
            detach_thread_input(state);
            return EmbedFocusAction::None;
        }
        let pt = match screen_pt {
            Some(p) => p,
            None => {
                let mut p = POINT::default();
                if GetCursorPos(&mut p).is_err() {
                    return EmbedFocusAction::None;
                }
                p
            }
        };
        let mut rect = RECT::default();
        if GetWindowRect(scrcpy_hwnd, &mut rect).is_err() {
            return EmbedFocusAction::None;
        }
        // `SetWindowRgn` removes the popover's hole region from `scrcpy_hwnd` so clicks inside
        // the hole land directly on the WebView2 window instead of scrcpy. However, `GetWindowRect`
        // still returns scrcpy's unclipped bounding box; explicitly treat points inside the active
        // overlay hole as webview clicks so `WM_MOUSEACTIVATE` never steals focus back to scrcpy.
        let mut client_pt = pt;
        let in_hole = if ScreenToClient(tauri_hwnd, &mut client_pt).as_bool() {
            let hole = state.overlay_hole.lock().ok().and_then(|g| *g);
            is_point_in_overlay_hole(client_pt.x, client_pt.y, hole)
        } else {
            false
        };
        let in_rect =
            !in_hole && is_point_in_rect(pt.x, pt.y, rect.left, rect.top, rect.right, rect.bottom);
        decide_click_focus(
            in_rect,
            IsWindowVisible(scrcpy_hwnd).as_bool(),
            IsIconic(tauri_hwnd).as_bool(),
        )
    }

    unsafe fn focus_scrcpy_child(
        tauri_hwnd: HWND,
        scrcpy_hwnd: HWND,
        state: &HostEmbedState,
        from_direct_click: bool,
    ) {
        if scrcpy_hwnd.0.is_null()
            || !IsWindow(Some(scrcpy_hwnd)).as_bool()
            || !IsWindowVisible(scrcpy_hwnd).as_bool()
            || IsIconic(tauri_hwnd).as_bool()
            || !IsChild(tauri_hwnd, scrcpy_hwnd).as_bool()
        {
            detach_thread_input(state);
            return;
        }

        if !is_window_responsive(scrcpy_hwnd) {
            detach_thread_input(state);
            return;
        }

        let fg = GetForegroundWindow();
        let fg_is_child = !fg.0.is_null() && IsChild(tauri_hwnd, fg).as_bool();
        if !should_focus_scrcpy_for_foreground(
            fg.0 as isize,
            tauri_hwnd.0 as isize,
            fg_is_child,
            from_direct_click,
        ) {
            return;
        }

        if GetFocus() == scrcpy_hwnd {
            return;
        }

        let _ = SetFocus(Some(scrcpy_hwnd));
        if GetFocus() != scrcpy_hwnd {
            let current_thread = GetCurrentThreadId();
            let target_thread = GetWindowThreadProcessId(scrcpy_hwnd, None);
            if target_thread != 0 && target_thread != current_thread {
                let prev_target = state.attached_scrcpy_thread.load(Ordering::Acquire);
                if prev_target != 0 && prev_target != target_thread {
                    detach_thread_input(state);
                }
                if prev_target == target_thread
                    || AttachThreadInput(current_thread, target_thread, true).as_bool()
                {
                    state
                        .attached_ui_thread
                        .store(current_thread, Ordering::Release);
                    state
                        .attached_scrcpy_thread
                        .store(target_thread, Ordering::Release);
                    let _ = SetFocus(Some(scrcpy_hwnd));
                }
            }
        }
    }

    unsafe fn forward_focus_and_activate_child(
        hwnd: HWND,
        scrcpy_hwnd: HWND,
        state: &HostEmbedState,
        from_direct_click: bool,
        state_code: u32,
    ) {
        focus_scrcpy_child(hwnd, scrcpy_hwnd, state, from_direct_click);
        if state_code != 0 {
            let _ = PostMessageW(
                Some(scrcpy_hwnd),
                WM_ACTIVATE,
                WPARAM(state_code as usize),
                LPARAM(0),
            );
        }
    }

    unsafe fn apply_click_focus_action(
        hwnd: HWND,
        state: &HostEmbedState,
        scrcpy_hwnd: HWND,
        action: EmbedFocusAction,
        immediate: bool,
    ) {
        match action {
            EmbedFocusAction::FocusScrcpy => {
                cancel_pending_activate(hwnd, state);
                let was_focused = state.prefer_scrcpy_focus.swap(true, Ordering::AcqRel);
                if immediate {
                    focus_scrcpy_child(hwnd, scrcpy_hwnd, state, true);
                }
                let activate_lparam = if !was_focused { 1isize } else { 0isize };
                let _ = PostMessageW(
                    Some(hwnd),
                    WM_APP_FOCUS_SCRCPY,
                    WPARAM(1),
                    LPARAM(activate_lparam),
                );
            }
            EmbedFocusAction::KeepWebview => {
                cancel_pending_activate(hwnd, state);
                let was_focused = state.prefer_scrcpy_focus.swap(false, Ordering::AcqRel);
                detach_thread_input(state);
                if was_focused && !scrcpy_hwnd.0.is_null() {
                    let _ = PostMessageW(
                        Some(scrcpy_hwnd),
                        WM_ACTIVATE,
                        WPARAM(WA_INACTIVE as usize),
                        LPARAM(0),
                    );
                }
            }
            EmbedFocusAction::None => {}
        }
    }

    unsafe extern "system" fn mirror_host_subclass_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        uid_subclass: usize,
        dw_ref_data: usize,
    ) -> LRESULT {
        if dw_ref_data == 0 {
            return DefSubclassProc(hwnd, msg, wparam, lparam);
        }
        let state = &*(dw_ref_data as *const HostEmbedState);
        let scrcpy_raw = state.scrcpy_hwnd.load(Ordering::Acquire);
        let scrcpy_hwnd = HWND(scrcpy_raw as *mut _);

        match msg {
            WM_PARENTNOTIFY => {
                let child_msg = (wparam.0 & 0xFFFF) as u32;
                if matches!(
                    child_msg,
                    WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN
                ) {
                    let mut pt = POINT {
                        x: (lparam.0 & 0xFFFF) as i16 as i32,
                        y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
                    };
                    let screen_pt = if ClientToScreen(hwnd, &mut pt).as_bool() {
                        Some(pt)
                    } else {
                        None
                    };
                    let action = point_click_action(hwnd, scrcpy_hwnd, state, screen_pt);
                    apply_click_focus_action(hwnd, state, scrcpy_hwnd, action, true);
                }
                DefSubclassProc(hwnd, msg, wparam, lparam)
            }
            WM_MOUSEACTIVATE => {
                let res = DefSubclassProc(hwnd, msg, wparam, lparam);
                let action = point_click_action(hwnd, scrcpy_hwnd, state, None);
                apply_click_focus_action(hwnd, state, scrcpy_hwnd, action, false);
                res
            }
            WM_SETFOCUS => {
                let res = DefSubclassProc(hwnd, msg, wparam, lparam);
                if state.prefer_scrcpy_focus.load(Ordering::Acquire)
                    && !scrcpy_hwnd.0.is_null()
                    && !has_pending_activate(state)
                {
                    let _ = PostMessageW(Some(hwnd), WM_APP_FOCUS_SCRCPY, WPARAM(0), LPARAM(0));
                }
                res
            }
            WM_ACTIVATE => {
                let res = DefSubclassProc(hwnd, msg, wparam, lparam);
                let active_state = (wparam.0 & 0xFFFF) as u32;
                let prefer = state.prefer_scrcpy_focus.load(Ordering::Acquire);
                match decide_host_activate_action(active_state, prefer, !scrcpy_hwnd.0.is_null()) {
                    HostActivateAction::Detach { notify_child } => {
                        cancel_pending_activate(hwnd, state);
                        detach_thread_input(state);
                        if notify_child {
                            // Forward WA_INACTIVE so SDL resets any held modifiers (e.g. Alt from Alt+Tab)
                            // that would otherwise stay latched because WS_CHILD windows never get WM_ACTIVATE.
                            let _ = PostMessageW(
                                Some(scrcpy_hwnd),
                                WM_ACTIVATE,
                                WPARAM(WA_INACTIVE as usize),
                                LPARAM(0),
                            );
                        }
                    }
                    HostActivateAction::FocusAndActivateChild(state_code) => {
                        cancel_pending_activate(hwnd, state);
                        let seq = state.activation_seq.fetch_add(1, Ordering::AcqRel) + 1;
                        let mods_down = are_activate_modifiers_down();
                        match decide_deferred_activate(mods_down, 0, ACTIVATE_MAX_WAIT_MS) {
                            ActivateForwardDecision::ForwardReleased
                            | ActivateForwardDecision::ForwardTimeout => {
                                crate::kvm::debug_log::note(|| {
                                    format!(
                                        "EMBED_ACTIVATE mods_down_at_activate={mods_down} forwarded_after_ms=0"
                                    )
                                });
                                let _ = PostMessageW(
                                    Some(hwnd),
                                    WM_APP_FOCUS_SCRCPY,
                                    WPARAM(0),
                                    LPARAM(state_code as isize),
                                );
                            }
                            ActivateForwardDecision::Defer => {
                                if let Ok(mut pending) = state.pending_activate.lock() {
                                    *pending = Some(PendingActivate {
                                        seq,
                                        state_code,
                                        started_at: Instant::now(),
                                    });
                                }
                                let timer_id = SetTimer(
                                    Some(hwnd),
                                    ACTIVATE_POLL_TIMER_ID,
                                    ACTIVATE_POLL_INTERVAL_MS as u32,
                                    None,
                                );
                                if timer_id == 0 {
                                    cancel_pending_activate(hwnd, state);
                                    crate::kvm::debug_log::note(|| {
                                        "EMBED_ACTIVATE mods_down_at_activate=true forwarded_after_ms=0"
                                            .to_string()
                                    });
                                    let _ = PostMessageW(
                                        Some(hwnd),
                                        WM_APP_FOCUS_SCRCPY,
                                        WPARAM(0),
                                        LPARAM(state_code as isize),
                                    );
                                }
                            }
                        }
                    }
                    HostActivateAction::None => {}
                }
                res
            }
            WM_TIMER if wparam.0 == ACTIVATE_POLL_TIMER_ID => {
                let pending = state.pending_activate.lock().ok().and_then(|p| *p);
                let Some(pending) = pending else {
                    cancel_pending_activate(hwnd, state);
                    return LRESULT(0);
                };
                if pending.seq != state.activation_seq.load(Ordering::Acquire)
                    || !state.prefer_scrcpy_focus.load(Ordering::Acquire)
                    || scrcpy_hwnd.0.is_null()
                    || !IsWindow(Some(scrcpy_hwnd)).as_bool()
                {
                    cancel_pending_activate(hwnd, state);
                    return LRESULT(0);
                }
                let fg = GetForegroundWindow();
                let fg_ok = fg == hwnd || (!fg.0.is_null() && IsChild(hwnd, fg).as_bool());
                if !fg_ok {
                    cancel_pending_activate(hwnd, state);
                    return LRESULT(0);
                }
                let elapsed_ms = pending.started_at.elapsed().as_millis() as u64;
                let mods_down = are_activate_modifiers_down();
                match decide_deferred_activate(mods_down, elapsed_ms, ACTIVATE_MAX_WAIT_MS) {
                    ActivateForwardDecision::Defer => LRESULT(0),
                    ActivateForwardDecision::ForwardReleased
                    | ActivateForwardDecision::ForwardTimeout => {
                        cancel_pending_activate(hwnd, state);
                        crate::kvm::debug_log::note(|| {
                            format!(
                                "EMBED_ACTIVATE mods_down_at_activate=true forwarded_after_ms={elapsed_ms}"
                            )
                        });
                        forward_focus_and_activate_child(
                            hwnd,
                            scrcpy_hwnd,
                            state,
                            false,
                            pending.state_code,
                        );
                        LRESULT(0)
                    }
                }
            }
            WM_APP_FOCUS_SCRCPY => {
                if wparam.0 == 0 && lparam.0 == 0 && has_pending_activate(state) {
                    return LRESULT(0);
                }
                if state.prefer_scrcpy_focus.load(Ordering::Acquire) && !scrcpy_hwnd.0.is_null() {
                    forward_focus_and_activate_child(
                        hwnd,
                        scrcpy_hwnd,
                        state,
                        wparam.0 != 0,
                        lparam.0 as u32,
                    );
                }
                LRESULT(0)
            }
            WM_SIZE | WM_MOVE => {
                // Restore full child region whenever the host window resizes or moves so no
                // stale hole remains over a repositioned/resized scrcpy viewport.
                clear_overlay_hole(hwnd, scrcpy_hwnd, state);
                DefSubclassProc(hwnd, msg, wparam, lparam)
            }
            WM_NCDESTROY => {
                clear_overlay_hole(hwnd, scrcpy_hwnd, state);
                cancel_pending_activate(hwnd, state);
                detach_thread_input(state);
                state.scrcpy_hwnd.store(0, Ordering::Release);
                state.prefer_scrcpy_focus.store(false, Ordering::Release);
                if let Ok(mut map) = get_host_states().lock() {
                    map.remove(&(hwnd.0 as isize));
                }
                let _ = RemoveWindowSubclass(hwnd, Some(mirror_host_subclass_proc), uid_subclass);
                drop(Arc::from_raw(dw_ref_data as *const HostEmbedState));
                DefSubclassProc(hwnd, msg, wparam, lparam)
            }
            _ => DefSubclassProc(hwnd, msg, wparam, lparam),
        }
    }

    unsafe fn install_or_update_host_subclass(
        tauri_hwnd: HWND,
        scrcpy_hwnd: HWND,
        serial: &str,
        window_label: &str,
    ) {
        let host_key = tauri_hwnd.0 as isize;
        let scrcpy_raw = scrcpy_hwnd.0 as isize;

        let mut existing_ref: usize = 0;
        if GetWindowSubclass(
            tauri_hwnd,
            Some(mirror_host_subclass_proc),
            MIRROR_HOST_SUBCLASS_ID,
            Some(&mut existing_ref),
        )
        .as_bool()
            && existing_ref != 0
        {
            let existing = &*(existing_ref as *const HostEmbedState);
            let prev = existing.scrcpy_hwnd.swap(scrcpy_raw, Ordering::AcqRel);
            if prev != scrcpy_raw {
                clear_overlay_hole(tauri_hwnd, HWND(prev as *mut _), existing);
                detach_thread_input(existing);
            }
            cancel_pending_activate(tauri_hwnd, existing);
            if let Ok(mut s) = existing.serial.lock() {
                *s = serial.to_string();
            }
            if let Ok(mut l) = existing.window_label.lock() {
                *l = window_label.to_string();
            }
            existing.prefer_scrcpy_focus.store(true, Ordering::Release);
            return;
        }

        let state = Arc::new(HostEmbedState {
            scrcpy_hwnd: AtomicIsize::new(scrcpy_raw),
            prefer_scrcpy_focus: AtomicBool::new(true),
            attached_ui_thread: AtomicU32::new(0),
            attached_scrcpy_thread: AtomicU32::new(0),
            activation_seq: AtomicU64::new(0),
            pending_activate: Mutex::new(None),
            serial: Mutex::new(serial.to_string()),
            window_label: Mutex::new(window_label.to_string()),
            overlay_hole: Mutex::new(None),
        });
        let raw_ref = Arc::into_raw(state.clone()) as usize;
        if SetWindowSubclass(
            tauri_hwnd,
            Some(mirror_host_subclass_proc),
            MIRROR_HOST_SUBCLASS_ID,
            raw_ref,
        )
        .as_bool()
        {
            if let Ok(mut map) = get_host_states().lock() {
                map.insert(host_key, state);
            }
        } else {
            drop(Arc::from_raw(raw_ref as *const HostEmbedState));
        }
    }

    unsafe fn read_clipboard_bytes(format: u32) -> Option<Vec<u8>> {
        if IsClipboardFormatAvailable(format).is_err() {
            return None;
        }
        for _ in 0..5 {
            if OpenClipboard(None).is_ok() {
                let bytes = GetClipboardData(format).ok().and_then(|handle| {
                    let h_global = windows::Win32::Foundation::HGLOBAL(handle.0);
                    let size = GlobalSize(h_global);
                    if size == 0 || size > 25_000_000 {
                        return None;
                    }
                    let ptr = GlobalLock(h_global) as *const u8;
                    if ptr.is_null() {
                        return None;
                    }
                    let out = std::slice::from_raw_parts(ptr, size).to_vec();
                    let _ = GlobalUnlock(h_global);
                    Some(out)
                });
                let _ = CloseClipboard();
                return bytes;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }

    fn read_clipboard_image_as_png() -> Result<Vec<u8>, String> {
        unsafe {
            let png_fmt = png_clipboard_format();
            if png_fmt != 0 {
                if let Some(png_bytes) = read_clipboard_bytes(png_fmt) {
                    if !png_bytes.is_empty() {
                        return Ok(png_bytes);
                    }
                }
            }
            if let Some(dib) = read_clipboard_bytes(8) {
                return dib_to_png(&dib);
            }
        }
        Err("No image found on clipboard".to_string())
    }

    unsafe fn is_scrcpy_focused_in_foreground(fg: HWND) -> Option<(String, String)> {
        let fg_raw = fg.0 as isize;
        let hosts = get_host_states().try_lock().ok()?;
        let state = hosts.get(&fg_raw)?.clone();
        drop(hosts);

        let scrcpy_raw = state.scrcpy_hwnd.load(Ordering::Acquire);
        if scrcpy_raw == 0 {
            return None;
        }
        let scrcpy_hwnd = HWND(scrcpy_raw as *mut _);
        if !IsWindow(Some(scrcpy_hwnd)).as_bool() || !IsWindowVisible(scrcpy_hwnd).as_bool() {
            return None;
        }

        let fg_tid = GetWindowThreadProcessId(fg, None);
        let mut fg_gui = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let scrcpy_focused = if fg_tid != 0 && GetGUIThreadInfo(fg_tid, &mut fg_gui).is_ok() {
            if !fg_gui.hwndFocus.0.is_null() {
                fg_gui.hwndFocus == scrcpy_hwnd || IsChild(scrcpy_hwnd, fg_gui.hwndFocus).as_bool()
            } else {
                state.prefer_scrcpy_focus.load(Ordering::Acquire)
            }
        } else {
            state.prefer_scrcpy_focus.load(Ordering::Acquire)
        };

        if !scrcpy_focused {
            return None;
        }

        let serial = state.serial.try_lock().ok()?.clone();
        let label = state.window_label.try_lock().ok()?.clone();
        if serial.is_empty() {
            return None;
        }
        Some((serial, label))
    }

    unsafe extern "system" fn low_level_kbd_proc(
        code: i32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if code >= 0 && HAS_EMBEDDED_MIRROR.load(Ordering::Relaxed) {
            let msg = wparam.0 as u32;
            if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
                let kbd = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
                if (kbd.flags.0 & LLKHF_INJECTED.0) == 0 {
                    let ctrl_down = GetAsyncKeyState(VK_CONTROL.0 as i32) < 0;
                    let alt_down = GetAsyncKeyState(VK_MENU.0 as i32) < 0;
                    let win_down = GetAsyncKeyState(VK_LWIN.0 as i32) < 0
                        || GetAsyncKeyState(VK_RWIN.0 as i32) < 0;
                    if kbd.vkCode == VK_V.0 as u32 && ctrl_down && !alt_down && !win_down {
                        let fg = GetForegroundWindow();
                        if !fg.0.is_null() {
                            if let Some((serial, window_label)) =
                                is_scrcpy_focused_in_foreground(fg)
                            {
                                let has_text = IsClipboardFormatAvailable(13).is_ok();
                                let png_fmt = png_clipboard_format();
                                let has_image = IsClipboardFormatAvailable(8).is_ok()
                                    || (png_fmt != 0
                                        && IsClipboardFormatAvailable(png_fmt).is_ok());
                                if should_intercept_ctrl_v_image(true, has_text, has_image) {
                                    if let Some(tx) = PASTE_TX.get() {
                                        if tx
                                            .try_send(PasteRequest {
                                                serial,
                                                window_label,
                                            })
                                            .is_ok()
                                        {
                                            return LRESULT(1);
                                        }
                                    }
                                }
                            }
                        }
                    } else if ctrl_down && alt_down && !win_down {
                        let left_alt = GetAsyncKeyState(VK_LMENU.0 as i32) < 0;
                        let right_alt = GetAsyncKeyState(VK_RMENU.0 as i32) < 0;
                        let shift_down = GetAsyncKeyState(VK_SHIFT.0 as i32) < 0;
                        if let Some(delta) = decide_scroll_step_key(
                            kbd.vkCode, ctrl_down, left_alt, right_alt, win_down, shift_down,
                        ) {
                            let fg = GetForegroundWindow();
                            if !fg.0.is_null() {
                                if let Some((serial, window_label)) =
                                    is_scrcpy_focused_in_foreground(fg)
                                {
                                    if let Some(tx) = SCROLL_STEP_TX.get() {
                                        if tx
                                            .try_send(ScrollStepRequest {
                                                serial,
                                                window_label,
                                                delta,
                                            })
                                            .is_ok()
                                        {
                                            return LRESULT(1);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }

    fn ensure_paste_hook_started(app: &AppHandle) {
        KBD_HOOK_STARTED.get_or_init(|| {
            let _ = png_clipboard_format();
            let (tx, mut rx) = tokio::sync::mpsc::channel::<PasteRequest>(8);
            let _ = PASTE_TX.set(tx);
            let (step_tx, mut step_rx) = tokio::sync::mpsc::channel::<ScrollStepRequest>(16);
            let _ = SCROLL_STEP_TX.set(step_tx);

            let step_app = app.clone();
            tauri::async_runtime::spawn(async move {
                while let Some(req) = step_rx.recv().await {
                    let _ = step_app.emit_to(
                        &req.window_label,
                        "mirror-scroll-step",
                        MirrorScrollStep {
                            serial: req.serial,
                            delta: req.delta,
                        },
                    );
                }
            });

            let app_handle = app.clone();
            tauri::async_runtime::spawn(async move {
                while let Some(req) = rx.recv().await {
                    let app_clone = app_handle.clone();
                    let serial = req.serial;
                    let label = req.window_label;
                    let img_res = tokio::task::spawn_blocking(read_clipboard_image_as_png).await;
                    let payload = match img_res {
                        Ok(Ok(png_bytes)) => match crate::commands::push_clipboard_image_bytes(
                            &app_clone, &serial, png_bytes, None,
                        )
                        .await
                        {
                            Ok(dest) => MirrorClipboardImageResult {
                                serial,
                                dest: Some(dest),
                                error: None,
                            },
                            Err(err) => MirrorClipboardImageResult {
                                serial,
                                dest: None,
                                error: Some(err),
                            },
                        },
                        Ok(Err(err)) => MirrorClipboardImageResult {
                            serial,
                            dest: None,
                            error: Some(err),
                        },
                        Err(err) => MirrorClipboardImageResult {
                            serial,
                            dest: None,
                            error: Some(err.to_string()),
                        },
                    };
                    let _ = app_clone.emit_to(&label, "mirror-clipboard-image-result", payload);
                }
            });

            std::thread::spawn(|| unsafe {
                let hmod = match GetModuleHandleW(PCWSTR::null()) {
                    Ok(m) => m,
                    Err(_) => return,
                };
                let hinstance: HINSTANCE = hmod.into();
                if SetWindowsHookExW(WH_KEYBOARD_LL, Some(low_level_kbd_proc), Some(hinstance), 0)
                    .is_err()
                {
                    return;
                }
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {}
            });
        });
    }

    pub async fn embed_mirror_impl(
        app: &AppHandle,
        window_label: &str,
        serial: &str,
    ) -> Result<(), String> {
        let win = app
            .get_webview_window(window_label)
            .ok_or_else(|| format!("Window '{}' not found", window_label))?;
        let tauri_hwnd_raw = win.hwnd().map_err(|e| e.to_string())?.0 as isize;

        let state = app.state::<AppState>();
        let target_pid = {
            let map = state.sessions.lock().map_err(|e| e.to_string())?;
            crate::session_windows::embed_pid(
                map.values()
                    .filter(|s| s.serial == serial)
                    .map(|s| (s.mode.as_str(), s.window, s.pid)),
            )
        }
        .ok_or_else(|| format!("No active session found for serial '{}'", serial))?;

        let cached = get_embedded_map()
            .lock()
            .ok()
            .and_then(|map| map.get(serial).copied());
        let (hwnd_valid, is_child_of_host) = match cached {
            Some(entry) => unsafe {
                let h = HWND(entry.hwnd as *mut _);
                let host = HWND(tauri_hwnd_raw as *mut _);
                let valid = !h.0.is_null() && IsWindow(Some(h)).as_bool();
                let child = valid && IsChild(host, h).as_bool();
                (valid, child)
            },
            None => (false, false),
        };

        let scrcpy_hwnd_raw = match decide_embed_cache(
            cached,
            target_pid,
            tauri_hwnd_raw,
            hwnd_valid,
            is_child_of_host,
        ) {
            EmbedCacheAction::AlreadyEmbedded(existing_hwnd) => existing_hwnd,
            EmbedCacheAction::EmbedFresh { evict_stale } => {
                if evict_stale {
                    remove_embedded_hwnd_for_serial_if_pid(serial, None);
                }
                // scrcpy may take a brief moment (especially on wireless) to create its window; retry for up to 12 seconds.
                let mut found_hwnd: Option<isize> = None;
                for _ in 0..120 {
                    let still_alive = state
                        .sessions
                        .lock()
                        .map(|map| {
                            map.values()
                                .any(|s| s.serial == serial && s.pid == target_pid)
                        })
                        .unwrap_or(false);
                    if !still_alive {
                        return Err(format!("Session for '{}' exited during embed", serial));
                    }
                    if let Some(h) = find_hwnd_by_pid(target_pid, tauri_hwnd_raw) {
                        found_hwnd = Some(h);
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                found_hwnd.ok_or_else(|| format!("scrcpy HWND not found for pid {}", target_pid))?
            }
        };

        if scrcpy_hwnd_raw == tauri_hwnd_raw {
            return Err("Cannot embed host Tauri window into itself".to_string());
        }

        ensure_paste_hook_started(app);

        let scale = win.scale_factor().unwrap_or(1.0);
        let serial_owned = serial.to_string();
        let label_owned = window_label.to_string();
        let (tx, rx) = tokio::sync::oneshot::channel::<Result<(), String>>();
        let win_for_main = win.clone();
        win.run_on_main_thread(move || {
            let _ = win_for_main;
            let scrcpy_hwnd = HWND(scrcpy_hwnd_raw as *mut _);
            let tauri_hwnd = HWND(tauri_hwnd_raw as *mut _);
            unsafe {
                if !is_window_responsive(scrcpy_hwnd) {
                    let _ = tx.send(Err("scrcpy window is unresponsive".to_string()));
                    return;
                }

                // Reparent window on the host UI thread so child messages, WndProc
                // subclassing, and thread input attachment stay coherent.
                let _ = SetParent(scrcpy_hwnd, Some(tauri_hwnd));
                let parent_style = GetWindowLongPtrW(tauri_hwnd, GWL_STYLE);
                SetWindowLongPtrW(
                    tauri_hwnd,
                    GWL_STYLE,
                    parent_style | WS_CLIPCHILDREN.0 as isize,
                );
                // Update window styles: remove popups/captions/thickframe, make it child + visible
                let mut style = GetWindowLongPtrW(scrcpy_hwnd, GWL_STYLE);
                style &= !(WS_POPUP.0 as isize | WS_CAPTION.0 as isize | WS_THICKFRAME.0 as isize);
                style |= WS_CHILD.0 as isize | WS_VISIBLE.0 as isize;
                SetWindowLongPtrW(scrcpy_hwnd, GWL_STYLE, style);

                // Ensure clicks inside scrcpy deliver WM_PARENTNOTIFY to the host window.
                let ex_style = GetWindowLongPtrW(scrcpy_hwnd, GWL_EXSTYLE);
                if (ex_style & (WS_EX_NOPARENTNOTIFY.0 as isize)) != 0 {
                    SetWindowLongPtrW(
                        scrcpy_hwnd,
                        GWL_EXSTYLE,
                        ex_style & !(WS_EX_NOPARENTNOTIFY.0 as isize),
                    );
                }

                install_or_update_host_subclass(
                    tauri_hwnd,
                    scrcpy_hwnd,
                    &serial_owned,
                    &label_owned,
                );
                if let Ok(hosts) = get_host_states().lock() {
                    if let Some(st) = hosts.get(&tauri_hwnd_raw).cloned() {
                        drop(hosts);
                        clear_overlay_hole(tauri_hwnd, scrcpy_hwnd, &st);
                    }
                }

                // Initial bounds: full client area minus right sidebar (60px * scale)
                let mut rect = RECT::default();
                let _ = GetClientRect(tauri_hwnd, &mut rect);
                let title_h = (36.0 * scale) as i32;
                let sidebar_w = (60.0 * scale) as i32;
                let width = rect.right - rect.left - sidebar_w;
                let height = rect.bottom - rect.top - title_h;

                let minimized = IsIconic(tauri_hwnd).as_bool();
                let (flags, size) = match super::safe_embed_size(width, height, minimized) {
                    Some(sz) => (SWP_FRAMECHANGED | SWP_SHOWWINDOW, sz),
                    None => (SWP_FRAMECHANGED | SWP_SHOWWINDOW | SWP_NOSIZE, (0, 0)),
                };
                let _ = SetWindowPos(
                    scrcpy_hwnd,
                    Some(HWND_TOP),
                    0,
                    title_h,
                    size.0,
                    size.1,
                    flags,
                );

                // Move focus into the embedded child right away if the host window is active.
                if let Ok(hosts) = get_host_states().lock() {
                    if let Some(st) = hosts.get(&tauri_hwnd_raw).cloned() {
                        drop(hosts);
                        focus_scrcpy_child(tauri_hwnd, scrcpy_hwnd, &st, false);
                    }
                }
                let _ = PostMessageW(Some(tauri_hwnd), WM_APP_FOCUS_SCRCPY, WPARAM(0), LPARAM(0));
            }
            let _ = tx.send(Ok(()));
        })
        .map_err(|e| e.to_string())?;

        rx.await.map_err(|e| e.to_string())??;

        let still_active = state
            .sessions
            .lock()
            .map(|map| {
                map.values()
                    .any(|s| s.serial == serial && s.pid == target_pid)
            })
            .unwrap_or(false);
        if !still_active {
            return Err(format!("Session for '{}' exited during embed", serial));
        }

        if let Ok(mut map) = get_embedded_map().lock() {
            map.insert(
                serial.to_string(),
                EmbeddedEntry {
                    hwnd: scrcpy_hwnd_raw,
                    pid: target_pid,
                    host_hwnd: tauri_hwnd_raw,
                },
            );
            HAS_EMBEDDED_MIRROR.store(!map.is_empty(), Ordering::Release);
        }

        Ok(())
    }

    pub fn resize_embedded_mirror_impl(
        app: &AppHandle,
        window_label: &str,
        serial: &str,
        width: u32,
        height: u32,
        x: Option<i32>,
        y: Option<i32>,
    ) -> Result<(), String> {
        let win = app
            .get_webview_window(window_label)
            .ok_or_else(|| format!("Window '{}' not found", window_label))?;
        let tauri_hwnd_raw = win.hwnd().map_err(|e| e.to_string())?.0 as isize;

        let state = app.state::<AppState>();
        let active_pid = {
            let map = state.sessions.lock().map_err(|e| e.to_string())?;
            crate::session_windows::embed_pid(
                map.values()
                    .filter(|s| s.serial == serial)
                    .map(|s| (s.mode.as_str(), s.window, s.pid)),
            )
        };

        let cached = get_embedded_map()
            .lock()
            .ok()
            .and_then(|map| map.get(serial).copied());
        let cached_valid = match cached {
            Some(entry) => unsafe {
                let h = HWND(entry.hwnd as *mut _);
                !h.0.is_null() && IsWindow(Some(h)).as_bool()
            },
            None => false,
        };

        let scrcpy_hwnd_raw =
            if is_cached_embed_valid_for_resize(cached, active_pid, tauri_hwnd_raw, cached_valid) {
                cached.unwrap().hwnd
            } else {
                if cached.is_some() {
                    remove_embedded_hwnd_for_serial_if_pid(serial, None);
                }
                let pid = active_pid
                    .ok_or_else(|| format!("No active session found for serial '{}'", serial))?;
                find_hwnd_by_pid(pid, tauri_hwnd_raw)
                    .ok_or_else(|| format!("scrcpy HWND not found for pid {}", pid))?
            };

        if scrcpy_hwnd_raw == tauri_hwnd_raw {
            return Err("Target window is host window".to_string());
        }

        let scrcpy_hwnd = HWND(scrcpy_hwnd_raw as *mut _);
        unsafe {
            if !IsWindow(Some(scrcpy_hwnd)).as_bool() || IsHungAppWindow(scrcpy_hwnd).as_bool() {
                return Ok(());
            }
        }

        let scale = win.scale_factor().unwrap_or(1.0);
        let pos_x = x.unwrap_or(0);
        let pos_y = y.unwrap_or((36.0 * scale) as i32);
        let minimized = unsafe { IsIconic(HWND(tauri_hwnd_raw as *mut _)) }.as_bool();
        let Some((w, h)) = super::safe_embed_size(
            i32::try_from(width).unwrap_or(i32::MAX),
            i32::try_from(height).unwrap_or(i32::MAX),
            minimized,
        ) else {
            return Ok(());
        };

        unsafe {
            let tauri_hwnd = HWND(tauri_hwnd_raw as *mut _);
            let mut cur_rect = RECT::default();
            let mut host_origin = POINT { x: 0, y: 0 };
            let bounds_changed = if GetWindowRect(scrcpy_hwnd, &mut cur_rect).is_ok()
                && ClientToScreen(tauri_hwnd, &mut host_origin).as_bool()
            {
                let cur_x = cur_rect.left - host_origin.x;
                let cur_y = cur_rect.top - host_origin.y;
                let cur_w = cur_rect.right - cur_rect.left;
                let cur_h = cur_rect.bottom - cur_rect.top;
                (cur_x, cur_y, cur_w, cur_h) != (pos_x, pos_y, w, h)
            } else {
                false
            };

            if bounds_changed {
                if let Ok(hosts) = get_host_states().lock() {
                    if let Some(st) = hosts.get(&tauri_hwnd_raw).cloned() {
                        drop(hosts);
                        clear_overlay_hole(tauri_hwnd, scrcpy_hwnd, &st);
                    }
                }
            }

            let _ = SetWindowPos(
                scrcpy_hwnd,
                Some(HWND_TOP),
                pos_x,
                pos_y,
                w,
                h,
                SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }

        Ok(())
    }

    pub fn set_mirror_overlay_hole_impl(
        window: &WebviewWindow,
        rect: Option<OverlayHoleRect>,
    ) -> Result<(), String> {
        let tauri_hwnd_raw = window.hwnd().map_err(|e| e.to_string())?.0 as isize;
        let state = get_host_states()
            .lock()
            .ok()
            .and_then(|map| map.get(&tauri_hwnd_raw).cloned());
        let Some(state) = state else {
            // Outside an embedded mirror window (main window, floating bar) or before embed: no-op.
            return Ok(());
        };
        let scrcpy_raw = state.scrcpy_hwnd.load(Ordering::Acquire);
        if scrcpy_raw == 0 {
            return Ok(());
        }

        let win_clone = window.clone();
        window
            .run_on_main_thread(move || {
                let _ = win_clone;
                let tauri_hwnd = HWND(tauri_hwnd_raw as *mut _);
                let scrcpy_hwnd = HWND(state.scrcpy_hwnd.load(Ordering::Acquire) as *mut _);
                unsafe {
                    apply_overlay_hole_on_hwnd(tauri_hwnd, scrcpy_hwnd, &state, rect);
                }
            })
            .map_err(|e| e.to_string())
    }

    pub fn focus_embedded_mirror_impl(window: &WebviewWindow) -> Result<(), String> {
        let tauri_hwnd_raw = window.hwnd().map_err(|e| e.to_string())?.0 as isize;
        let state = get_host_states()
            .lock()
            .ok()
            .and_then(|map| map.get(&tauri_hwnd_raw).cloned());
        let Some(state) = state else {
            return Ok(());
        };
        let win_clone = window.clone();
        window
            .run_on_main_thread(move || {
                let _ = win_clone;
                let tauri_hwnd = HWND(tauri_hwnd_raw as *mut _);
                let scrcpy_hwnd = HWND(state.scrcpy_hwnd.load(Ordering::Acquire) as *mut _);
                if scrcpy_hwnd.0.is_null() {
                    return;
                }
                state.prefer_scrcpy_focus.store(true, Ordering::Release);
                unsafe {
                    if !IsWindow(Some(tauri_hwnd)).as_bool() {
                        return;
                    }
                    focus_scrcpy_child(tauri_hwnd, scrcpy_hwnd, &state, true);
                }
            })
            .map_err(|e| e.to_string())
    }
}

#[tauri::command]
pub fn focus_embedded_mirror(window: tauri::WebviewWindow) -> Result<(), String> {
    #[cfg(windows)]
    {
        win_embed::focus_embedded_mirror_impl(&window)
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        Ok(())
    }
}

#[tauri::command]
pub fn set_mirror_overlay_hole(
    window: tauri::WebviewWindow,
    rect: Option<OverlayHoleRect>,
) -> Result<(), String> {
    #[cfg(windows)]
    {
        win_embed::set_mirror_overlay_hole_impl(&window, rect)
    }
    #[cfg(not(windows))]
    {
        let _ = (window, rect);
        Ok(())
    }
}

#[tauri::command]
pub async fn embed_mirror(
    app: AppHandle,
    window_label: String,
    serial: String,
) -> Result<(), String> {
    #[cfg(windows)]
    {
        win_embed::embed_mirror_impl(&app, &window_label, &serial).await
    }
    #[cfg(not(windows))]
    {
        let _ = (app, window_label, serial);
        Err("Embedded mirror is only supported on Windows".to_string())
    }
}

#[tauri::command]
pub fn resize_embedded_mirror(
    app: AppHandle,
    window_label: String,
    serial: String,
    width: u32,
    height: u32,
    x: Option<i32>,
    y: Option<i32>,
) -> Result<(), String> {
    #[cfg(windows)]
    {
        win_embed::resize_embedded_mirror_impl(&app, &window_label, &serial, width, height, x, y)
    }
    #[cfg(not(windows))]
    {
        let _ = (app, window_label, serial, width, height, x, y);
        Err("Embedded mirror is only supported on Windows".to_string())
    }
}

#[cfg(windows)]
pub(crate) use win_embed::window_of_pid;

pub fn get_embedded_scrcpy_hwnd(serial: &str) -> Option<isize> {
    #[cfg(windows)]
    {
        win_embed::get_embedded_hwnd_for_serial(serial)
    }
    #[cfg(not(windows))]
    {
        let _ = serial;
        None
    }
}

pub fn get_embedded_scrcpy_hwnd_for_pid(serial: &str, pid: u32) -> Option<isize> {
    #[cfg(windows)]
    {
        win_embed::get_embedded_hwnd_for_serial_pid(serial, pid)
    }
    #[cfg(not(windows))]
    {
        let _ = (serial, pid);
        None
    }
}

pub fn remove_embedded_scrcpy_hwnd(serial: &str) {
    #[cfg(windows)]
    {
        win_embed::remove_embedded_hwnd_for_serial(serial);
    }
    #[cfg(not(windows))]
    {
        let _ = serial;
    }
}

pub fn remove_embedded_scrcpy_hwnd_for_pid(serial: &str, pid: u32) {
    #[cfg(windows)]
    {
        win_embed::remove_embedded_hwnd_for_serial_if_pid(serial, Some(pid));
    }
    #[cfg(not(windows))]
    {
        let _ = (serial, pid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_zero_negative_and_minimized() {
        assert_eq!(safe_embed_size(0, 500, false), None);
        assert_eq!(safe_embed_size(500, 0, false), None);
        assert_eq!(safe_embed_size(-5, 500, false), None);
        assert_eq!(safe_embed_size(800, 600, true), None);
    }

    #[test]
    fn clamps_tiny_to_min() {
        assert_eq!(safe_embed_size(150, 150, false), Some((320, 320)));
        assert_eq!(safe_embed_size(1, 1, false), Some((320, 320)));
    }

    #[test]
    fn clamps_extreme_aspect_by_growing_short_side() {
        assert_eq!(safe_embed_size(1919, 99, false), Some((1919, 480)));
        assert_eq!(safe_embed_size(333, 1777, false), Some((445, 1777)));
        assert_eq!(safe_embed_size(2000, 500, false), Some((2000, 500)));
    }

    #[test]
    fn normal_unchanged() {
        assert_eq!(safe_embed_size(1001, 601, false), Some((1001, 601)));
        assert_eq!(safe_embed_size(1859, 1043, false), Some((1859, 1043)));
    }

    #[test]
    fn click_focus_routing_respects_rect_visibility_and_minimize() {
        assert_eq!(
            decide_click_focus(true, true, false),
            EmbedFocusAction::FocusScrcpy
        );
        assert_eq!(
            decide_click_focus(false, true, false),
            EmbedFocusAction::KeepWebview
        );
        assert_eq!(
            decide_click_focus(true, false, false),
            EmbedFocusAction::None
        );
        assert_eq!(decide_click_focus(true, true, true), EmbedFocusAction::None);
    }

    #[test]
    fn rect_hit_test_uses_half_open_bounds() {
        assert!(is_point_in_rect(10, 20, 10, 20, 100, 200));
        assert!(is_point_in_rect(99, 199, 10, 20, 100, 200));
        assert!(!is_point_in_rect(100, 199, 10, 20, 100, 200));
        assert!(!is_point_in_rect(99, 200, 10, 20, 100, 200));
        assert!(!is_point_in_rect(9, 20, 10, 20, 100, 200));
    }

    #[test]
    fn foreground_guard_never_steals_from_other_apps() {
        // Other app in foreground: never focus scrcpy even on direct click.
        assert!(!should_focus_scrcpy_for_foreground(999, 100, false, true));
        assert!(!should_focus_scrcpy_for_foreground(999, 100, false, false));
        // Host or its child in foreground: allow.
        assert!(should_focus_scrcpy_for_foreground(100, 100, false, false));
        assert!(should_focus_scrcpy_for_foreground(200, 100, true, false));
        // No foreground window (e.g. desktop transition): allow only on direct click.
        assert!(!should_focus_scrcpy_for_foreground(0, 100, false, false));
        assert!(should_focus_scrcpy_for_foreground(0, 100, false, true));
        // Invalid host HWND: never.
        assert!(!should_focus_scrcpy_for_foreground(100, 0, false, true));
    }

    #[test]
    fn ctrl_v_image_intercept_prefers_text_and_requires_scrcpy_focus() {
        assert!(should_intercept_ctrl_v_image(true, false, true));
        assert!(!should_intercept_ctrl_v_image(true, true, true));
        assert!(!should_intercept_ctrl_v_image(false, false, true));
        assert!(!should_intercept_ctrl_v_image(true, false, false));
    }

    #[test]
    fn scroll_step_shortcut_matches_ctrl_left_alt_plus_minus_only() {
        assert_eq!(
            decide_scroll_step_key(0xBB, true, true, false, false, false),
            Some(1)
        );
        assert_eq!(
            decide_scroll_step_key(0x6B, true, true, false, false, false),
            Some(1)
        );
        assert_eq!(
            decide_scroll_step_key(0xBD, true, true, false, false, false),
            Some(-1)
        );
        assert_eq!(
            decide_scroll_step_key(0x6D, true, true, false, false, false),
            Some(-1)
        );
        // Reject AltGr (Right Alt), Win, Shift, or missing Ctrl/Alt.
        assert_eq!(
            decide_scroll_step_key(0xBB, true, false, true, false, false),
            None
        );
        assert_eq!(
            decide_scroll_step_key(0xBB, true, true, false, true, false),
            None
        );
        assert_eq!(
            decide_scroll_step_key(0xBB, true, true, false, false, true),
            None
        );
        assert_eq!(
            decide_scroll_step_key(0xBB, false, true, false, false, false),
            None
        );
        assert_eq!(
            decide_scroll_step_key(0x41, true, true, false, false, false),
            None
        );
    }

    #[test]
    fn dib_to_png_converts_2x2_bgr_dib_and_rejects_invalid() {
        assert!(dib_to_png(&[0u8; 10]).is_err());

        // Minimal 2x2 24-bit BI_RGB DIB (each row padded to 4 bytes: 6 -> 8 bytes/row)
        let mut dib = Vec::new();
        dib.extend_from_slice(&40u32.to_le_bytes()); // biSize
        dib.extend_from_slice(&2i32.to_le_bytes()); // biWidth
        dib.extend_from_slice(&2i32.to_le_bytes()); // biHeight
        dib.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
        dib.extend_from_slice(&24u16.to_le_bytes()); // biBitCount
        dib.extend_from_slice(&0u32.to_le_bytes()); // biCompression = BI_RGB
        dib.extend_from_slice(&16u32.to_le_bytes()); // biSizeImage
        dib.extend_from_slice(&[0u8; 16]); // pels/clrUsed/clrImportant
                                           // 2 rows x 8 bytes (BGRBGR + 2 pad bytes)
        dib.extend_from_slice(&[0xFF, 0x00, 0x00, 0x00, 0xFF, 0x00, 0x00, 0x00]);
        dib.extend_from_slice(&[0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x00]);

        let png = dib_to_png(&dib).expect("valid 24-bit DIB should encode to PNG");
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        let decoded = image::load_from_memory_with_format(&png, image::ImageFormat::Png).unwrap();
        assert_eq!(decoded.width(), 2);
        assert_eq!(decoded.height(), 2);
    }

    #[test]
    fn embed_cache_evicts_stale_entries_and_reuses_live_same_pid_and_host() {
        let entry = EmbeddedEntry {
            hwnd: 111,
            pid: 42,
            host_hwnd: 900,
        };

        assert_eq!(
            decide_embed_cache(None, 42, 900, false, false),
            EmbedCacheAction::EmbedFresh { evict_stale: false }
        );
        assert_eq!(
            decide_embed_cache(Some(entry), 42, 900, true, true),
            EmbedCacheAction::AlreadyEmbedded(111)
        );
        // Old session PID -> stale.
        assert_eq!(
            decide_embed_cache(Some(entry), 43, 900, true, true),
            EmbedCacheAction::EmbedFresh { evict_stale: true }
        );
        // Reopened mirror window (different host HWND) -> stale.
        assert_eq!(
            decide_embed_cache(Some(entry), 42, 901, true, false),
            EmbedCacheAction::EmbedFresh { evict_stale: true }
        );
        // Dead HWND or not reparented -> stale.
        assert_eq!(
            decide_embed_cache(Some(entry), 42, 900, false, false),
            EmbedCacheAction::EmbedFresh { evict_stale: true }
        );
        assert_eq!(
            decide_embed_cache(Some(entry), 42, 900, true, false),
            EmbedCacheAction::EmbedFresh { evict_stale: true }
        );

        assert!(is_cached_embed_valid_for_resize(
            Some(entry),
            Some(42),
            900,
            true
        ));
        assert!(!is_cached_embed_valid_for_resize(
            Some(entry),
            Some(43),
            900,
            true
        ));
        assert!(!is_cached_embed_valid_for_resize(
            Some(entry),
            Some(42),
            901,
            true
        ));
        assert!(!is_cached_embed_valid_for_resize(
            Some(entry),
            Some(42),
            900,
            false
        ));
        assert!(!is_cached_embed_valid_for_resize(
            Some(entry),
            None,
            900,
            true
        ));

        assert!(should_remove_embed_for_pid(Some(entry), Some(42)));
        assert!(!should_remove_embed_for_pid(Some(entry), Some(43)));
        assert!(should_remove_embed_for_pid(Some(entry), None));
        assert!(!should_remove_embed_for_pid(None, Some(42)));

        assert_eq!(embedded_hwnd_for_pid(Some(entry), 42), Some(111));
        assert_eq!(embedded_hwnd_for_pid(Some(entry), 43), None);
        assert_eq!(embedded_hwnd_for_pid(None, 42), None);
    }

    #[test]
    fn overlay_hole_region_subtraction_splits_and_clamps_correctly() {
        // Non-intersecting hole (e.g. in sidebar or above titlebar) -> None (keep full region).
        assert_eq!(
            subtract_hole_from_bounds(
                800,
                600,
                0,
                36,
                OverlayHoleRect {
                    x: 810,
                    y: 100,
                    width: 50,
                    height: 200,
                },
            ),
            None
        );
        assert_eq!(
            subtract_hole_from_bounds(
                800,
                600,
                0,
                36,
                OverlayHoleRect {
                    x: 100,
                    y: 0,
                    width: 200,
                    height: 36,
                },
            ),
            None
        );

        // Interior hole in host client coords (scrcpy at (0, 36), size 800x600):
        // Hole at (490, 386, 296, 240) -> local (490, 350)..(786, 590).
        let strips = subtract_hole_from_bounds(
            800,
            600,
            0,
            36,
            OverlayHoleRect {
                x: 490,
                y: 386,
                width: 296,
                height: 240,
            },
        )
        .unwrap();
        assert_eq!(
            strips,
            vec![
                LocalRect {
                    left: 0,
                    top: 0,
                    right: 800,
                    bottom: 350
                },
                LocalRect {
                    left: 0,
                    top: 590,
                    right: 800,
                    bottom: 600
                },
                LocalRect {
                    left: 0,
                    top: 350,
                    right: 490,
                    bottom: 590
                },
                LocalRect {
                    left: 786,
                    top: 350,
                    right: 800,
                    bottom: 590
                },
            ]
        );
        let strip_area: i32 = strips
            .iter()
            .map(|r| (r.right - r.left) * (r.bottom - r.top))
            .sum();
        assert_eq!(strip_area + 296 * 240, 800 * 600);

        // Partial overlap spanning right/bottom edges: hole (500, 400, 400, 300) -> local (500, 364)..(800, 600)
        let edge_strips = subtract_hole_from_bounds(
            800,
            600,
            0,
            36,
            OverlayHoleRect {
                x: 500,
                y: 400,
                width: 400,
                height: 300,
            },
        )
        .unwrap();
        assert_eq!(
            edge_strips,
            vec![
                LocalRect {
                    left: 0,
                    top: 0,
                    right: 800,
                    bottom: 364
                },
                LocalRect {
                    left: 0,
                    top: 364,
                    right: 500,
                    bottom: 600
                },
            ]
        );

        // Full coverage -> empty strip list (empty region).
        assert_eq!(
            subtract_hole_from_bounds(
                400,
                300,
                0,
                36,
                OverlayHoleRect {
                    x: 0,
                    y: 0,
                    width: 500,
                    height: 500,
                },
            ),
            Some(vec![])
        );

        // Zero/invalid bounds -> None.
        assert_eq!(
            subtract_hole_from_bounds(
                0,
                300,
                0,
                36,
                OverlayHoleRect {
                    x: 10,
                    y: 50,
                    width: 100,
                    height: 100,
                },
            ),
            None
        );
    }

    #[test]
    fn host_activate_action_forwards_activation_to_embedded_child() {
        // WA_INACTIVE (0) detaches thread input and notifies child to reset latched modifiers.
        assert_eq!(
            decide_host_activate_action(0, true, true),
            HostActivateAction::Detach { notify_child: true }
        );
        assert_eq!(
            decide_host_activate_action(0, false, true),
            HostActivateAction::Detach { notify_child: true }
        );
        assert_eq!(
            decide_host_activate_action(0, true, false),
            HostActivateAction::Detach {
                notify_child: false
            }
        );

        // WA_ACTIVE (1) / WA_CLICKACTIVE (2) focus and activate child only when scrcpy owns focus.
        assert_eq!(
            decide_host_activate_action(1, true, true),
            HostActivateAction::FocusAndActivateChild(1)
        );
        assert_eq!(
            decide_host_activate_action(2, true, true),
            HostActivateAction::FocusAndActivateChild(2)
        );
        assert_eq!(
            decide_host_activate_action(1, false, true),
            HostActivateAction::None
        );
        assert_eq!(
            decide_host_activate_action(1, true, false),
            HostActivateAction::None
        );
    }

    #[test]
    fn overlay_hole_hit_test_excludes_popover_area_from_scrcpy_focus() {
        let hole = Some(OverlayHoleRect {
            x: 490,
            y: 386,
            width: 296,
            height: 240,
        });
        assert!(is_point_in_overlay_hole(490, 386, hole));
        assert!(is_point_in_overlay_hole(785, 625, hole));
        assert!(!is_point_in_overlay_hole(786, 625, hole));
        assert!(!is_point_in_overlay_hole(489, 386, hole));
        assert!(!is_point_in_overlay_hole(500, 400, None));
    }

    #[test]
    fn deferred_activate_waits_for_modifier_release_or_timeout() {
        assert_eq!(
            decide_deferred_activate(true, 0, ACTIVATE_MAX_WAIT_MS),
            ActivateForwardDecision::Defer
        );
        assert_eq!(
            decide_deferred_activate(true, 499, ACTIVATE_MAX_WAIT_MS),
            ActivateForwardDecision::Defer
        );
        assert_eq!(
            decide_deferred_activate(false, 0, ACTIVATE_MAX_WAIT_MS),
            ActivateForwardDecision::ForwardReleased
        );
        assert_eq!(
            decide_deferred_activate(false, 45, ACTIVATE_MAX_WAIT_MS),
            ActivateForwardDecision::ForwardReleased
        );
        assert_eq!(
            decide_deferred_activate(true, 500, ACTIVATE_MAX_WAIT_MS),
            ActivateForwardDecision::ForwardTimeout
        );
        assert_eq!(
            decide_deferred_activate(true, 750, ACTIVATE_MAX_WAIT_MS),
            ActivateForwardDecision::ForwardTimeout
        );
    }
}
