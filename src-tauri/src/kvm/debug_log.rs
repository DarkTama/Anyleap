use super::input_logic::{Edge, TrackedKey};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Mutex, Once, OnceLock};
use std::time::{Duration, SystemTime};

pub const DEBUG_LOG_FILE_NAME: &str = "kvm-debug.log";
pub const DEBUG_LOG_BACKUP_FILE_NAME: &str = "kvm-debug.log.1";
pub const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;
pub const MAX_LOG_AGE: Duration = Duration::from_secs(7 * 24 * 3600);
const CHANNEL_CAPACITY: usize = 2048;

#[allow(clippy::large_enum_variant)] // Kept unboxed so hook callbacks enqueue events without heap allocation.
enum LogCommand {
    Event(DebugEvent),
    Flush(mpsc::SyncSender<()>),
    ResetWriter(mpsc::SyncSender<()>),
}

static DEBUG_LOG_ENABLED: AtomicBool = AtomicBool::new(false);
static DROPPED_EVENTS: AtomicU64 = AtomicU64::new(0);
static SENDER: OnceLock<mpsc::SyncSender<LogCommand>> = OnceLock::new();
static LOG_PATH_STATE: OnceLock<Mutex<(PathBuf, u64)>> = OnceLock::new();
static PANIC_HOOK_ONCE: Once = Once::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyDecision {
    Pass,
    Block,
    Forward,
}

impl KeyDecision {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Block => "block",
            Self::Forward => "forward",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyClass {
    Letter,
    Digit,
    Punct,
    Space,
    Nav,
    Fn,
    Modifier,
    Media,
    Other,
}

impl KeyClass {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Letter => "letter",
            Self::Digit => "digit",
            Self::Punct => "punct",
            Self::Space => "space",
            Self::Nav => "nav",
            Self::Fn => "fn",
            Self::Modifier => "modifier",
            Self::Media => "media",
            Self::Other => "other",
        }
    }
}

/// Classify a Windows virtual-key code into a privacy-safe key class.
pub fn classify_vk(vk: u16) -> KeyClass {
    match vk {
        0x41..=0x5A => KeyClass::Letter,
        0x30..=0x39 | 0x60..=0x69 => KeyClass::Digit,
        0x6A..=0x6F | 0xBA..=0xC0 | 0xDB..=0xDF | 0xE2 => KeyClass::Punct,
        0x20 => KeyClass::Space,
        0x21..=0x28 | 0x2D | 0x2E => KeyClass::Nav,
        0x70..=0x87 => KeyClass::Fn,
        0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5 => KeyClass::Modifier,
        0xA6..=0xB7 => KeyClass::Media,
        _ => KeyClass::Other,
    }
}

/// Exact vk/scan codes are logged ONLY for modifiers, Esc, Enter, Tab,
/// Backspace, function keys, media/volume keys, and Windows keys.
pub fn should_log_exact_vk(vk: u16) -> bool {
    matches!(
        vk,
        0x08 // VK_BACK
        | 0x09 // VK_TAB
        | 0x0D // VK_RETURN
        | 0x10..=0x12 // VK_SHIFT, VK_CONTROL, VK_MENU
        | 0x1B // VK_ESCAPE
        | 0x5B..=0x5C // VK_LWIN, VK_RWIN
        | 0x70..=0x87 // VK_F1..=VK_F24
        | 0xA0..=0xA5 // VK_LSHIFT..=VK_RMENU
        | 0xAD..=0xB3 // VK_VOLUME_MUTE..=VK_MEDIA_PLAY_PAUSE
    )
}

fn format_key_vk_field(vk: u16) -> String {
    if should_log_exact_vk(vk) {
        format!("0x{vk:02X}")
    } else {
        "redacted".to_string()
    }
}

fn format_key_scan_field(vk: u16, scan_code: u16) -> String {
    if should_log_exact_vk(vk) {
        format!("0x{scan_code:02X}")
    } else {
        "redacted".to_string()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookKind {
    Keyboard,
    Mouse,
}

impl HookKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Keyboard => "keyboard",
            Self::Mouse => "mouse",
        }
    }
}

pub const KEY_SNAPSHOT_CAP: usize = 16;

#[derive(Debug, Clone, Copy)]
pub struct KeySnapshot {
    pub lock_ok: bool,
    pub total_count: usize,
    pub len: u8,
    pub keys: [TrackedKey; KEY_SNAPSHOT_CAP],
}

impl KeySnapshot {
    pub fn lock_failed() -> Self {
        Self {
            lock_ok: false,
            total_count: 0,
            len: 0,
            keys: [TrackedKey {
                key_code: 0,
                scan_code: 0,
                extended: false,
            }; KEY_SNAPSHOT_CAP],
        }
    }

    pub fn from_slice(slice: &[TrackedKey]) -> Self {
        let mut keys = [TrackedKey {
            key_code: 0,
            scan_code: 0,
            extended: false,
        }; KEY_SNAPSHOT_CAP];
        let count = slice.len().min(KEY_SNAPSHOT_CAP);
        keys[..count].copy_from_slice(&slice[..count]);
        Self {
            lock_ok: true,
            total_count: slice.len(),
            len: count as u8,
            keys,
        }
    }

    pub fn format_vks(&self) -> String {
        if !self.lock_ok {
            return "lock_failed".to_string();
        }
        let mut parts: Vec<String> = self.keys[..self.len as usize]
            .iter()
            .map(|k| {
                if should_log_exact_vk(k.key_code) {
                    format!("0x{:02X}", k.key_code)
                } else {
                    classify_vk(k.key_code).as_str().to_string()
                }
            })
            .collect();
        if self.total_count > self.len as usize {
            parts.push(format!("...+{}", self.total_count - self.len as usize));
        }
        format!("[{}]", parts.join(","))
    }

    pub fn format_detailed(&self) -> String {
        if !self.lock_ok {
            return "lock_failed".to_string();
        }
        let mut parts: Vec<String> = self.keys[..self.len as usize]
            .iter()
            .map(|k| {
                if should_log_exact_vk(k.key_code) {
                    format!(
                        "0x{:02X}(scan=0x{:02X},ext={})",
                        k.key_code,
                        k.scan_code,
                        u8::from(k.extended)
                    )
                } else {
                    format!(
                        "{}(ext={})",
                        classify_vk(k.key_code).as_str(),
                        u8::from(k.extended)
                    )
                }
            })
            .collect();
        if self.total_count > self.len as usize {
            parts.push(format!("...+{}", self.total_count - self.len as usize));
        }
        format!("[{}]", parts.join(","))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElevationState {
    Elevated,
    NotElevated,
    Unknown,
    Err(u32),
}

impl ElevationState {
    pub fn format_val(self) -> String {
        match self {
            Self::Elevated => "1".to_string(),
            Self::NotElevated => "0".to_string(),
            Self::Unknown => "na".to_string(),
            Self::Err(code) => format!("err({code})"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct WindowDetails {
    pub proc_name: String,
    pub elevation: ElevationState,
}

#[allow(clippy::large_enum_variant)] // Kept unboxed to avoid heap allocation inside low-level hook callbacks.
#[derive(Debug, Clone)]
pub enum DebugEvent {
    Key {
        ts_us: u64,
        vk: u16,
        scan_code: u16,
        is_down: bool,
        extended: bool,
        injected: bool,
        is_trapped: bool,
        decision: KeyDecision,
        hwnd: isize,
    },
    Engage {
        ts_us: u64,
        phase: &'static str,
        edge: Edge,
        relative_y: f32,
        hwnd: isize,
    },
    EngagePerform {
        ts_us: u64,
        edge: Edge,
        relative_y: f32,
        hwnd: isize,
        tracker_before: KeySnapshot,
        released: KeySnapshot,
        send_input_us: u64,
    },
    Return {
        ts_us: u64,
        relative_y: f32,
        was_trapped: bool,
        prev_phase: &'static str,
        target: Option<(i32, i32)>,
        hwnd: isize,
    },
    Release {
        ts_us: u64,
        reason: &'static str,
    },
    SlowHook {
        ts_us: u64,
        kind: HookKind,
        duration_us: u64,
    },
    HookGap {
        ts_us: u64,
        kind: HookKind,
        gap_us: u64,
    },
    ReceiverEnter {
        ts_us: u64,
        edge: Edge,
        relative_y: f32,
        pos_x: i32,
        pos_y: i32,
        hwnd: isize,
    },
    ReturnSent {
        ts_us: u64,
        edge: Edge,
        relative_y: f32,
        released_keys: usize,
        released_buttons: usize,
    },
    ReleaseAll {
        ts_us: u64,
        reason: &'static str,
        released_keys: usize,
        released_buttons: usize,
    },
    RemoteKey {
        ts_us: u64,
        vk: u16,
        scan_code: u16,
        is_down: bool,
        extended: bool,
        sent: u32,
        last_err: u32,
        hwnd: isize,
        focus_hwnd: Option<isize>,
    },
    RemoteMouseButton {
        ts_us: u64,
        button: u8,
        is_down: bool,
        sent: u32,
        last_err: u32,
        hwnd: isize,
        focus_hwnd: Option<isize>,
    },
    Note {
        ts_us: u64,
        hwnd: isize,
        text: String,
    },
}

pub fn log_path_for_dir(log_dir: &Path) -> PathBuf {
    log_dir.join(DEBUG_LOG_FILE_NAME)
}

#[inline]
pub fn is_enabled() -> bool {
    DEBUG_LOG_ENABLED.load(Ordering::Relaxed)
}

pub fn now_us() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros() as u64
}

#[inline]
pub fn foreground_hwnd_raw() -> isize {
    #[cfg(windows)]
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow().0 as isize
    }
    #[cfg(not(windows))]
    {
        0
    }
}

#[inline]
pub fn note(build: impl FnOnce() -> String) {
    if is_enabled() {
        record_event(DebugEvent::Note {
            ts_us: now_us(),
            hwnd: foreground_hwnd_raw(),
            text: build(),
        });
        flush();
    }
}

/// [`note`] for an audio thread: queued only, never waits for the writer.
pub fn note_unflushed(build: impl FnOnce() -> String) {
    if is_enabled() {
        record_event(DebugEvent::Note {
            ts_us: now_us(),
            hwnd: 0,
            text: build(),
        });
    }
}

/// Synchronously waits (up to 50 ms) for the background log writer to write and
/// flush all previously queued events to disk. Safe to call on shutdown or panic.
pub fn flush() {
    if !is_enabled() {
        return;
    }
    if let Some(tx) = SENDER.get() {
        let (ack_tx, ack_rx) = mpsc::sync_channel::<()>(1);
        if tx.try_send(LogCommand::Flush(ack_tx)).is_ok() {
            let _ = ack_rx.recv_timeout(std::time::Duration::from_millis(50));
        }
    }
}

fn install_panic_hook() {
    PANIC_HOOK_ONCE.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if is_enabled() {
                note(|| redact_paths_in_text(&format!("PANIC {info}")));
            }
            prev(info);
        }));
    });
}

#[inline]
pub fn foreground_focus_hwnd_raw(fg_hwnd_raw: isize) -> Option<isize> {
    #[cfg(windows)]
    unsafe {
        if fg_hwnd_raw == 0 {
            return Some(0);
        }
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            GetGUIThreadInfo, GetWindowThreadProcessId, GUITHREADINFO,
        };
        let fg_hwnd = HWND(fg_hwnd_raw as *mut core::ffi::c_void);
        let tid = GetWindowThreadProcessId(fg_hwnd, None);
        if tid == 0 {
            return None;
        }
        let mut info = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        if GetGUIThreadInfo(tid, &mut info).is_ok() {
            Some(info.hwndFocus.0 as isize)
        } else {
            None
        }
    }
    #[cfg(not(windows))]
    {
        let _ = fg_hwnd_raw;
        None
    }
}

fn path_state() -> &'static Mutex<(PathBuf, u64)> {
    LOG_PATH_STATE.get_or_init(|| Mutex::new((PathBuf::new(), 0)))
}

fn ensure_sender() -> &'static mpsc::SyncSender<LogCommand> {
    SENDER.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<LogCommand>(CHANNEL_CAPACITY);
        let _ = std::thread::Builder::new()
            .name("kvm-debug-log".into())
            .spawn(move || writer_loop(rx));
        tx
    })
}

pub fn set_enabled(enabled: bool, log_path: PathBuf) {
    if enabled {
        if let Some(parent) = log_path.parent() {
            let _ = std::fs::create_dir_all(parent);
            let _ = prune_expired_logs(parent, MAX_LOG_AGE, SystemTime::now());
        }
        if let Ok(mut guard) = path_state().lock() {
            guard.0 = log_path;
            guard.1 = guard.1.wrapping_add(1);
        }
        install_panic_hook();
        let _ = ensure_sender();
        DEBUG_LOG_ENABLED.store(true, Ordering::Release);
    } else {
        flush();
        DEBUG_LOG_ENABLED.store(false, Ordering::Release);
    }
}

fn reset_writer_handles() {
    if let Some(tx) = SENDER.get() {
        let (ack_tx, ack_rx) = mpsc::sync_channel::<()>(1);
        if tx.try_send(LogCommand::ResetWriter(ack_tx)).is_ok() {
            let _ = ack_rx.recv_timeout(Duration::from_millis(100));
        }
    }
}

/// Remove `kvm-debug.log` and `kvm-debug.log.1` if their modified time is older than `max_age`.
pub fn prune_expired_logs(log_dir: &Path, max_age: Duration, now: SystemTime) -> usize {
    let mut removed = 0usize;
    let mut need_reset = true;
    for name in [DEBUG_LOG_FILE_NAME, DEBUG_LOG_BACKUP_FILE_NAME] {
        let path = log_dir.join(name);
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        let Ok(modified) = meta.modified() else {
            continue;
        };
        if now.duration_since(modified).is_ok_and(|age| age > max_age) {
            if need_reset {
                reset_writer_handles();
                need_reset = false;
            }
            if std::fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
    }
    removed
}

/// Delete all diagnostics log files (`kvm-debug.log` and `kvm-debug.log.1`) in `log_dir`.
pub fn delete_logs_in_dir(log_dir: &Path) -> Result<usize, String> {
    reset_writer_handles();
    let mut removed = 0usize;
    for name in [DEBUG_LOG_FILE_NAME, DEBUG_LOG_BACKUP_FILE_NAME] {
        let path = log_dir.join(name);
        if path.exists() {
            std::fs::remove_file(&path).map_err(|e| format!("Failed to delete {}: {e}", name))?;
            removed += 1;
        }
    }
    Ok(removed)
}

/// Non-blocking enqueue from hook callbacks or hook thread.
#[inline]
pub fn record_event(event: DebugEvent) {
    if !is_enabled() {
        return;
    }
    if let Some(tx) = SENDER.get() {
        if tx.try_send(LogCommand::Event(event)).is_err() {
            DROPPED_EVENTS.fetch_add(1, Ordering::Relaxed);
        }
    }
}

fn sanitize_log_str(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\r' | '\n' | '\t' => ' ',
            '"' => '\'',
            _ => c,
        })
        .collect()
}

/// Deterministic 8-hex-char SHA-256 prefix for correlating filenames/paths in
/// diagnostics without writing identifying names to disk.
pub fn short_hash(s: &str) -> String {
    let digest = Sha256::digest(s.as_bytes());
    format!(
        "{:02x}{:02x}{:02x}{:02x}",
        digest[0], digest[1], digest[2], digest[3]
    )
}

fn find_path_prefix(bytes: &[u8], i: usize) -> bool {
    let prev_ok = i == 0
        || matches!(
            bytes[i - 1],
            b' ' | b'\t' | b'\n' | b'\r' | b'"' | b'\'' | b'(' | b'[' | b'=' | b':' | b',' | b';'
        );
    if !prev_ok {
        return false;
    }
    if i + 2 < bytes.len()
        && bytes[i].is_ascii_alphabetic()
        && bytes[i + 1] == b':'
        && (bytes[i + 2] == b'\\' || bytes[i + 2] == b'/')
    {
        return true;
    }
    if i + 2 < bytes.len()
        && bytes[i] == b'\\'
        && bytes[i + 1] == b'\\'
        && !bytes[i + 2].is_ascii_whitespace()
    {
        return true;
    }
    let rest = &bytes[i..];
    rest.starts_with(b"/Users/")
        || rest.starts_with(b"/home/")
        || rest.starts_with(b"/storage/")
        || rest.starts_with(b"/sdcard/")
}

/// Sanitize a log string and replace filesystem paths (Windows drive/UNC or
/// user/device POSIX roots) with non-identifying `<path:hash>` tokens.
pub fn redact_paths_in_text(s: &str) -> String {
    let clean = sanitize_log_str(s);
    let bytes = clean.as_bytes();
    let mut out = String::with_capacity(clean.len());
    let mut i = 0;

    while i < bytes.len() {
        if find_path_prefix(bytes, i) {
            let quoted = i > 0 && (bytes[i - 1] == b'"' || bytes[i - 1] == b'\'');
            let quote_char = if quoted { bytes[i - 1] } else { 0 };
            let start = i;
            if quoted {
                while i < bytes.len() && bytes[i] != quote_char {
                    i += 1;
                }
            } else {
                while i < bytes.len() {
                    let b = bytes[i];
                    if b == b'"' || b == b'\'' || b == b',' || b == b';' || b == b')' || b == b']' {
                        break;
                    }
                    if b == b':' && i > start + 1 && i + 1 < bytes.len() && bytes[i + 1] == b' ' {
                        break;
                    }
                    if b == b' ' && i + 1 < bytes.len() && bytes[i + 1] == b'(' {
                        break;
                    }
                    i += 1;
                }
            }
            let raw_path = clean[start..i].trim_end();
            out.push_str("<path:");
            out.push_str(&short_hash(raw_path));
            out.push('>');
            let trimmed_trailing_ws = clean[start..i].len() - raw_path.len();
            if trimmed_trailing_ws > 0 {
                out.push(' ');
            }
            continue;
        }
        let ch = clean[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

/// Class, process, ownership and elevation of a window. No titles, no paths.
#[cfg(windows)]
pub(crate) fn window_summary(hwnd_raw: isize) -> String {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetWindowThreadProcessId};

    let mut buf = [0u16; 128];
    let mut pid = 0u32;
    let len = unsafe {
        let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        GetClassNameW(hwnd, &mut buf)
    };
    let class = sanitize_log_str(&String::from_utf16_lossy(&buf[..len.max(0) as usize]));
    let details = resolve_window_details(hwnd_raw, true);
    format!(
        "class={} proc={} ours={} elevated={}",
        if class.is_empty() { "none" } else { &class },
        details.proc_name,
        pid == std::process::id(),
        details.elevation.format_val(),
    )
}

#[cfg(windows)]
fn query_process_elevation(handle: windows::Win32::Foundation::HANDLE) -> ElevationState {
    use windows::Win32::Foundation::{CloseHandle, GetLastError, HANDLE};
    use windows::Win32::Security::{
        GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
    };
    use windows::Win32::System::Threading::OpenProcessToken;

    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(handle, TOKEN_QUERY, &mut token).is_err() {
            return ElevationState::Err(GetLastError().0);
        }
        let mut elev = TOKEN_ELEVATION::default();
        let mut ret_len = 0u32;
        let res = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elev as *mut _ as *mut core::ffi::c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        );
        let err = if res.is_err() { GetLastError().0 } else { 0 };
        let _ = CloseHandle(token);
        if res.is_ok() {
            if elev.TokenIsElevated != 0 {
                ElevationState::Elevated
            } else {
                ElevationState::NotElevated
            }
        } else {
            ElevationState::Err(err)
        }
    }
}

#[cfg(windows)]
fn resolve_window_details(hwnd_raw: isize, check_elevation: bool) -> WindowDetails {
    if hwnd_raw == 0 {
        return WindowDetails {
            proc_name: "none".to_string(),
            elevation: ElevationState::Unknown,
        };
    }
    use windows::Win32::Foundation::{CloseHandle, GetLastError, HWND};
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

    unsafe {
        let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
        let mut pid: u32 = 0;
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return WindowDetails {
                proc_name: "unknown".to_string(),
                elevation: ElevationState::Unknown,
            };
        }

        match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            Ok(handle) => {
                let mut path_buf = [0u16; 512];
                let mut len = path_buf.len() as u32;
                let ok = QueryFullProcessImageNameW(
                    handle,
                    PROCESS_NAME_FORMAT(0),
                    windows::core::PWSTR(path_buf.as_mut_ptr()),
                    &mut len,
                )
                .is_ok();
                let elevation = if check_elevation {
                    query_process_elevation(handle)
                } else {
                    ElevationState::Unknown
                };
                let _ = CloseHandle(handle);
                let proc_name = if ok && len > 0 {
                    let full = String::from_utf16_lossy(&path_buf[..len as usize]);
                    Path::new(&full)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .map(sanitize_log_str)
                        .unwrap_or_else(|| format!("pid:{pid}"))
                } else {
                    format!("pid:{pid}")
                };
                WindowDetails {
                    proc_name,
                    elevation,
                }
            }
            Err(_) => {
                let err = GetLastError().0;
                WindowDetails {
                    proc_name: format!("pid:{pid}"),
                    elevation: if check_elevation {
                        ElevationState::Err(err)
                    } else {
                        ElevationState::Unknown
                    },
                }
            }
        }
    }
}

#[cfg(not(windows))]
fn resolve_window_details(_hwnd_raw: isize, _check_elevation: bool) -> WindowDetails {
    WindowDetails {
        proc_name: "non-windows".to_string(),
        elevation: ElevationState::Unknown,
    }
}

fn format_focus_hwnd(focus_hwnd: Option<isize>) -> String {
    match focus_hwnd {
        Some(h) => format!("0x{h:X}"),
        None => "err".to_string(),
    }
}

fn format_event_line(
    event: &DebugEvent,
    window_resolver: impl Fn(isize, bool) -> WindowDetails,
) -> String {
    match event {
        DebugEvent::Key {
            ts_us,
            vk,
            scan_code,
            is_down,
            extended,
            injected,
            is_trapped,
            decision,
            hwnd,
        } => {
            let w = window_resolver(*hwnd, false);
            let key_class = classify_vk(*vk).as_str();
            let vk_field = format_key_vk_field(*vk);
            let scan_field = format_key_scan_field(*vk, *scan_code);
            format!(
                "ts_us={ts_us} event=KEY key_class={key_class} vk={vk_field} scan={scan_field} state={} ext={} injected={} trapped={} decision={} hwnd=0x{hwnd:X} proc=\"{}\"\n",
                if *is_down { "DOWN" } else { "UP" },
                u8::from(*extended),
                u8::from(*injected),
                u8::from(*is_trapped),
                decision.as_str(),
                w.proc_name,
            )
        }
        DebugEvent::Engage {
            ts_us,
            phase,
            edge,
            relative_y,
            hwnd,
        } => {
            let w = window_resolver(*hwnd, false);
            format!(
                "ts_us={ts_us} event=ENGAGE phase={phase} edge={} rel_y={relative_y:.4} hwnd=0x{hwnd:X} proc=\"{}\"\n",
                edge.as_str(),
                w.proc_name,
            )
        }
        DebugEvent::EngagePerform {
            ts_us,
            edge,
            relative_y,
            hwnd,
            tracker_before,
            released,
            send_input_us,
        } => {
            let w = window_resolver(*hwnd, false);
            format!(
                "ts_us={ts_us} event=ENGAGE phase=perform edge={} rel_y={relative_y:.4} released_count={} released_vks={} tracker_before={} send_input_us={send_input_us} hwnd=0x{hwnd:X} proc=\"{}\"\n",
                edge.as_str(),
                released.total_count,
                released.format_vks(),
                tracker_before.format_detailed(),
                w.proc_name,
            )
        }
        DebugEvent::Return {
            ts_us,
            relative_y,
            was_trapped,
            prev_phase,
            target,
            hwnd,
        } => {
            let w = window_resolver(*hwnd, false);
            let target_str = match target {
                Some((x, y)) => format!("{x},{y}"),
                None => "none".to_string(),
            };
            format!(
                "ts_us={ts_us} event=RETURN rel_y={relative_y:.4} was_trapped={} prev_phase={prev_phase} target={target_str} hwnd=0x{hwnd:X} proc=\"{}\"\n",
                u8::from(*was_trapped),
                w.proc_name,
            )
        }
        DebugEvent::Release { ts_us, reason } => {
            format!("ts_us={ts_us} event=RELEASE reason={reason}\n")
        }
        DebugEvent::SlowHook {
            ts_us,
            kind,
            duration_us,
        } => {
            format!(
                "ts_us={ts_us} event=SLOW_HOOK kind={} duration_us={duration_us}\n",
                kind.as_str(),
            )
        }
        DebugEvent::HookGap {
            ts_us,
            kind,
            gap_us,
        } => {
            format!(
                "ts_us={ts_us} event=HOOK_GAP kind={} gap_us={gap_us}\n",
                kind.as_str(),
            )
        }
        DebugEvent::ReceiverEnter {
            ts_us,
            edge,
            relative_y,
            pos_x,
            pos_y,
            hwnd,
        } => {
            let w = window_resolver(*hwnd, false);
            format!(
                "ts_us={ts_us} event=ENTER edge={} rel_y={relative_y:.4} x={pos_x} y={pos_y} hwnd=0x{hwnd:X} proc=\"{}\"\n",
                edge.as_str(),
                w.proc_name,
            )
        }
        DebugEvent::ReturnSent {
            ts_us,
            edge,
            relative_y,
            released_keys,
            released_buttons,
        } => {
            format!(
                "ts_us={ts_us} event=RETURN_SENT edge={} rel_y={relative_y:.4} released_keys={released_keys} released_buttons={released_buttons}\n",
                edge.as_str(),
            )
        }
        DebugEvent::ReleaseAll {
            ts_us,
            reason,
            released_keys,
            released_buttons,
        } => {
            format!(
                "ts_us={ts_us} event=RELEASE_ALL reason={reason} released_keys={released_keys} released_buttons={released_buttons}\n",
            )
        }
        DebugEvent::RemoteKey {
            ts_us,
            vk,
            scan_code,
            is_down,
            extended,
            sent,
            last_err,
            hwnd,
            focus_hwnd,
        } => {
            let w = window_resolver(*hwnd, true);
            let key_class = classify_vk(*vk).as_str();
            let vk_field = format_key_vk_field(*vk);
            let scan_field = format_key_scan_field(*vk, *scan_code);
            format!(
                "ts_us={ts_us} event=REMOTE_KEY key_class={key_class} vk={vk_field} scan={scan_field} state={} ext={} sent={sent} last_err={last_err} hwnd=0x{hwnd:X} focus_hwnd={} elevated={} proc=\"{}\"\n",
                if *is_down { "DOWN" } else { "UP" },
                u8::from(*extended),
                format_focus_hwnd(*focus_hwnd),
                w.elevation.format_val(),
                w.proc_name,
            )
        }
        DebugEvent::RemoteMouseButton {
            ts_us,
            button,
            is_down,
            sent,
            last_err,
            hwnd,
            focus_hwnd,
        } => {
            let w = window_resolver(*hwnd, true);
            format!(
                "ts_us={ts_us} event=REMOTE_MOUSE_BTN button={button} state={} sent={sent} last_err={last_err} hwnd=0x{hwnd:X} focus_hwnd={} elevated={} proc=\"{}\"\n",
                if *is_down { "DOWN" } else { "UP" },
                format_focus_hwnd(*focus_hwnd),
                w.elevation.format_val(),
                w.proc_name,
            )
        }
        DebugEvent::Note { ts_us, hwnd, text } => {
            let w = window_resolver(*hwnd, false);
            let clean = redact_paths_in_text(text);
            format!(
                "ts_us={ts_us} event=NOTE text=\"{clean}\" hwnd=0x{hwnd:X} proc=\"{}\"\n",
                w.proc_name,
            )
        }
    }
}

struct RotatingLogWriter {
    path: PathBuf,
    writer: Option<BufWriter<File>>,
    written_bytes: u64,
    max_bytes: u64,
}

impl RotatingLogWriter {
    fn new(path: PathBuf, max_bytes: u64) -> Self {
        Self {
            path,
            writer: None,
            written_bytes: 0,
            max_bytes,
        }
    }

    fn set_path(&mut self, path: PathBuf) {
        if self.path != path {
            if let Some(ref mut w) = self.writer {
                let _ = w.flush();
            }
            self.writer = None;
            self.written_bytes = 0;
            self.path = path;
        }
    }

    fn ensure_open(&mut self) -> std::io::Result<()> {
        if self.writer.is_some() {
            return Ok(());
        }
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let existing_len = std::fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        self.written_bytes = existing_len;
        self.writer = Some(BufWriter::new(file));
        Ok(())
    }

    fn rotate(&mut self) -> std::io::Result<()> {
        if let Some(mut w) = self.writer.take() {
            let _ = w.flush();
        }
        let backup = self.path.with_extension("log.1");
        let _ = std::fs::remove_file(&backup);
        if std::fs::rename(&self.path, &backup).is_err() {
            let _ = File::create(&self.path);
        }
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        self.written_bytes = 0;
        self.writer = Some(BufWriter::new(file));
        Ok(())
    }

    fn write_line(&mut self, line: &str) -> std::io::Result<()> {
        if self.path.as_os_str().is_empty() {
            return Ok(());
        }
        self.ensure_open()?;
        if self.written_bytes > 0 && self.written_bytes + line.len() as u64 > self.max_bytes {
            self.rotate()?;
        }
        if let Some(ref mut w) = self.writer {
            w.write_all(line.as_bytes())?;
            w.flush()?;
            self.written_bytes += line.len() as u64;
        }
        Ok(())
    }

    fn flush(&mut self) {
        if let Some(ref mut w) = self.writer {
            let _ = w.flush();
        }
    }

    fn reset_writer(&mut self) {
        if let Some(mut w) = self.writer.take() {
            let _ = w.flush();
        }
        self.written_bytes = 0;
    }
}

#[cfg(windows)]
fn resolve_proc_name_for_pid(pid: u32) -> String {
    if pid == 0 {
        return "none".to_string();
    }
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return format!("pid:{pid}");
        };
        let mut path_buf = [0u16; 512];
        let mut len = path_buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_FORMAT(0),
            windows::core::PWSTR(path_buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if ok && len > 0 {
            let full = String::from_utf16_lossy(&path_buf[..len as usize]);
            Path::new(&full)
                .file_name()
                .and_then(|n| n.to_str())
                .map(sanitize_log_str)
                .unwrap_or_else(|| format!("pid:{pid}"))
        } else {
            format!("pid:{pid}")
        }
    }
}

#[cfg(windows)]
pub(crate) fn query_capture_snapshot() -> (isize, u32, String, u32, isize) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
    };
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetGUIThreadInfo, GetWindowThreadProcessId, GUITHREADINFO,
    };

    unsafe {
        let mut fg_info = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let (cap_hwnd, cap_pid, cap_proc) =
            if GetGUIThreadInfo(0, &mut fg_info).is_ok() && !fg_info.hwndCapture.0.is_null() {
                let h = fg_info.hwndCapture;
                let mut pid = 0u32;
                let _ = GetWindowThreadProcessId(h, Some(&mut pid));
                let proc_name = resolve_proc_name_for_pid(pid);
                (h.0 as isize, pid, proc_name)
            } else {
                (0, 0, "none".to_string())
            };

        let our_pid = GetCurrentProcessId();
        let mut own_tid = 0u32;
        let mut own_hwnd = 0isize;
        if let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) {
            let mut entry = THREADENTRY32 {
                dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
                ..Default::default()
            };
            if Thread32First(snap, &mut entry).is_ok() {
                loop {
                    if entry.th32OwnerProcessID == our_pid {
                        let mut t_info = GUITHREADINFO {
                            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
                            ..Default::default()
                        };
                        if GetGUIThreadInfo(entry.th32ThreadID, &mut t_info).is_ok()
                            && !t_info.hwndCapture.0.is_null()
                        {
                            own_tid = entry.th32ThreadID;
                            own_hwnd = t_info.hwndCapture.0 as isize;
                            break;
                        }
                    }
                    if Thread32Next(snap, &mut entry).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
        }

        (cap_hwnd, cap_pid, cap_proc, own_tid, own_hwnd)
    }
}

#[cfg(not(windows))]
fn query_capture_snapshot() -> (isize, u32, String, u32, isize) {
    (0, 0, "none".to_string(), 0, 0)
}

fn format_dnd_state_payload() -> String {
    let snap = super::dragdrop::dnd_state_snapshot();
    let (cap_hwnd, cap_pid, cap_proc, own_tid, own_hwnd) = query_capture_snapshot();
    format!(
        "DND_STATE target_tid={} local_src_active={} leap_in_progress={} catcher_visible={} remote_btn_down={} capture_hwnd=0x{:X} capture_pid={} capture_proc=\"{}\" own_capture_tid={} own_capture_hwnd=0x{:X}",
        snap.target_tid,
        snap.local_src_active,
        snap.leap_in_progress,
        snap.catcher_visible,
        snap.remote_btn_down,
        cap_hwnd,
        cap_pid,
        cap_proc,
        own_tid,
        own_hwnd,
    )
}

pub fn should_emit_dnd_state_line(last_line: &mut Option<String>, current: &str) -> bool {
    if last_line.as_deref() == Some(current) {
        false
    } else {
        *last_line = Some(current.to_string());
        true
    }
}

fn writer_loop(rx: mpsc::Receiver<LogCommand>) {
    let mut writer = RotatingLogWriter::new(PathBuf::new(), MAX_LOG_BYTES);
    let mut seen_gen = 0u64;
    let mut last_dnd_sample = std::time::Instant::now();
    let mut last_dnd_line: Option<String> = None;

    loop {
        let recv_res = rx.recv_timeout(std::time::Duration::from_secs(5));

        if let Ok(guard) = path_state().lock() {
            if guard.1 != seen_gen {
                seen_gen = guard.1;
                writer.set_path(guard.0.clone());
                last_dnd_line = None;
            }
        }

        let mut wrote_any = false;
        let mut acks: Vec<mpsc::SyncSender<()>> = Vec::new();
        match recv_res {
            Ok(first) => {
                match first {
                    LogCommand::Event(ev) => {
                        let line = format_event_line(&ev, resolve_window_details);
                        let _ = writer.write_line(&line);
                        wrote_any = true;
                    }
                    LogCommand::Flush(ack) => {
                        acks.push(ack);
                    }
                    LogCommand::ResetWriter(ack) => {
                        writer.reset_writer();
                        acks.push(ack);
                    }
                }

                while let Ok(cmd) = rx.try_recv() {
                    match cmd {
                        LogCommand::Event(ev) => {
                            let line = format_event_line(&ev, resolve_window_details);
                            let _ = writer.write_line(&line);
                            wrote_any = true;
                        }
                        LogCommand::Flush(ack) => {
                            acks.push(ack);
                        }
                        LogCommand::ResetWriter(ack) => {
                            writer.reset_writer();
                            acks.push(ack);
                        }
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }

        if is_enabled() {
            if last_dnd_sample.elapsed() >= std::time::Duration::from_secs(5) {
                last_dnd_sample = std::time::Instant::now();
                let payload = format_dnd_state_payload();
                if should_emit_dnd_state_line(&mut last_dnd_line, &payload) {
                    let ev = DebugEvent::Note {
                        ts_us: now_us(),
                        hwnd: foreground_hwnd_raw(),
                        text: payload,
                    };
                    let line = format_event_line(&ev, resolve_window_details);
                    let _ = writer.write_line(&line);
                    wrote_any = true;
                }
            }
        } else {
            last_dnd_line = None;
        }

        let dropped = DROPPED_EVENTS.swap(0, Ordering::Relaxed);
        if dropped > 0 {
            let note = format!("ts_us={} event=DROPPED count={dropped}\n", now_us());
            let _ = writer.write_line(&note);
            wrote_any = true;
        }
        if wrote_any || !acks.is_empty() {
            writer.flush();
        }
        for ack in acks {
            let _ = ack.try_send(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stub_window(_hwnd: isize, check_elevation: bool) -> WindowDetails {
        WindowDetails {
            proc_name: "notepad.exe".into(),
            elevation: if check_elevation {
                ElevationState::NotElevated
            } else {
                ElevationState::Unknown
            },
        }
    }

    #[test]
    fn format_event_lines_include_expected_fields() {
        let key_line = format_event_line(
            &DebugEvent::Key {
                ts_us: 123456,
                vk: 0x41,
                scan_code: 0x1E,
                is_down: true,
                extended: false,
                injected: false,
                is_trapped: true,
                decision: KeyDecision::Forward,
                hwnd: 0x1234,
            },
            stub_window,
        );
        assert!(key_line.contains("ts_us=123456"));
        assert!(key_line.contains("event=KEY"));
        assert!(key_line.contains("key_class=letter"));
        assert!(key_line.contains("vk=redacted"));
        assert!(key_line.contains("scan=redacted"));
        assert!(!key_line.contains("0x41"));
        assert!(!key_line.contains("0x1E"));
        assert!(key_line.contains("state=DOWN"));
        assert!(key_line.contains("injected=0"));
        assert!(key_line.contains("trapped=1"));
        assert!(key_line.contains("decision=forward"));
        assert!(key_line.contains("hwnd=0x1234"));
        assert!(key_line.contains("proc=\"notepad.exe\""));

        let allowlisted_key = format_event_line(
            &DebugEvent::Key {
                ts_us: 123457,
                vk: 0x1B, // Esc
                scan_code: 0x01,
                is_down: true,
                extended: false,
                injected: false,
                is_trapped: true,
                decision: KeyDecision::Forward,
                hwnd: 0x1234,
            },
            stub_window,
        );
        assert!(allowlisted_key.contains("key_class=other"));
        assert!(allowlisted_key.contains("vk=0x1B"));
        assert!(allowlisted_key.contains("scan=0x01"));

        let slow_line = format_event_line(
            &DebugEvent::SlowHook {
                ts_us: 999,
                kind: HookKind::Keyboard,
                duration_us: 25_100,
            },
            |_, _| unreachable!(),
        );
        assert!(slow_line.contains("event=SLOW_HOOK"));
        assert!(slow_line.contains("kind=keyboard"));
        assert!(slow_line.contains("duration_us=25100"));

        let gap_line = format_event_line(
            &DebugEvent::HookGap {
                ts_us: 2000,
                kind: HookKind::Mouse,
                gap_us: 310_000,
            },
            |_, _| unreachable!(),
        );
        assert!(gap_line.contains("event=HOOK_GAP"));
        assert!(gap_line.contains("kind=mouse"));
        assert!(gap_line.contains("gap_us=310000"));

        let snap = KeySnapshot::from_slice(&[TrackedKey {
            key_code: 0x5B,
            scan_code: 0x5B,
            extended: true,
        }]);
        let engage_perform = format_event_line(
            &DebugEvent::EngagePerform {
                ts_us: 3000,
                edge: Edge::Right,
                relative_y: 0.5,
                hwnd: 0xABCD,
                tracker_before: snap,
                released: snap,
                send_input_us: 420,
            },
            stub_window,
        );
        assert!(engage_perform.contains("event=ENGAGE phase=perform"));
        assert!(engage_perform.contains("released_count=1"));
        assert!(engage_perform.contains("released_vks=[0x5B]"));
        assert!(engage_perform.contains("tracker_before=[0x5B(scan=0x5B,ext=1)]"));
        assert!(engage_perform.contains("send_input_us=420"));

        let enter_line = format_event_line(
            &DebugEvent::ReceiverEnter {
                ts_us: 4000,
                edge: Edge::Left,
                relative_y: 0.25,
                pos_x: 2,
                pos_y: 270,
                hwnd: 0x55,
            },
            stub_window,
        );
        assert!(enter_line.contains("event=ENTER edge=left rel_y=0.2500 x=2 y=270 hwnd=0x55"));

        let return_line = format_event_line(
            &DebugEvent::Return {
                ts_us: 4500,
                relative_y: 0.4,
                was_trapped: true,
                prev_phase: "trapped",
                target: Some((2, 432)),
                hwnd: 0x55,
            },
            stub_window,
        );
        assert!(return_line.contains(
            "event=RETURN rel_y=0.4000 was_trapped=1 prev_phase=trapped target=2,432 hwnd=0x55"
        ));

        let return_sent = format_event_line(
            &DebugEvent::ReturnSent {
                ts_us: 5000,
                edge: Edge::Left,
                relative_y: 0.75,
                released_keys: 1,
                released_buttons: 0,
            },
            |_, _| unreachable!(),
        );
        assert!(return_sent.contains(
            "event=RETURN_SENT edge=left rel_y=0.7500 released_keys=1 released_buttons=0"
        ));

        let release_all = format_event_line(
            &DebugEvent::ReleaseAll {
                ts_us: 6000,
                reason: "release_all",
                released_keys: 2,
                released_buttons: 1,
            },
            |_, _| unreachable!(),
        );
        assert!(release_all
            .contains("event=RELEASE_ALL reason=release_all released_keys=2 released_buttons=1"));

        let remote_key = format_event_line(
            &DebugEvent::RemoteKey {
                ts_us: 7000,
                vk: 0x41,
                scan_code: 0x1E,
                is_down: true,
                extended: false,
                sent: 0,
                last_err: 5,
                hwnd: 0x100,
                focus_hwnd: Some(0x200),
            },
            stub_window,
        );
        assert!(remote_key.contains("event=REMOTE_KEY key_class=letter vk=redacted scan=redacted"));
        assert!(!remote_key.contains("0x41"));
        assert!(!remote_key.contains("0x1E"));
        assert!(remote_key.contains("sent=0 last_err=5"));
        assert!(remote_key.contains("hwnd=0x100 focus_hwnd=0x200 elevated=0"));

        let remote_mod = format_event_line(
            &DebugEvent::RemoteKey {
                ts_us: 7001,
                vk: 0xA2, // VK_LCONTROL
                scan_code: 0x1D,
                is_down: true,
                extended: false,
                sent: 1,
                last_err: 0,
                hwnd: 0x100,
                focus_hwnd: Some(0x200),
            },
            stub_window,
        );
        assert!(remote_mod.contains("event=REMOTE_KEY key_class=modifier vk=0xA2 scan=0x1D"));

        let remote_btn = format_event_line(
            &DebugEvent::RemoteMouseButton {
                ts_us: 8000,
                button: 1,
                is_down: true,
                sent: 1,
                last_err: 0,
                hwnd: 0x100,
                focus_hwnd: None,
            },
            stub_window,
        );
        assert!(remote_btn.contains("event=REMOTE_MOUSE_BTN button=1 state=DOWN sent=1 last_err=0"));
        assert!(remote_btn.contains("focus_hwnd=err elevated=0"));

        let note_line = format_event_line(
            &DebugEvent::Note {
                ts_us: 9000,
                hwnd: 0x300,
                text: "HUD_CREATE".into(),
            },
            stub_window,
        );
        assert!(note_line.contains("event=NOTE text=\"HUD_CREATE\" hwnd=0x300"));
    }

    #[test]
    fn rotating_log_writer_rotates_when_exceeding_max_bytes() {
        let dir = std::env::temp_dir().join(format!("anyleap-debuglog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let log_path = log_path_for_dir(&dir);

        let mut writer = RotatingLogWriter::new(log_path.clone(), 64);
        writer
            .write_line("line-1-aaaaaaaaaaaaaaaaaaaaaaaaaaaa\n")
            .unwrap();
        writer
            .write_line("line-2-bbbbbbbbbbbbbbbbbbbbbbbbbbbb\n")
            .unwrap();
        writer.flush();

        let backup = log_path.with_extension("log.1");
        assert!(backup.exists(), "backup log.1 must exist after rotation");
        assert!(log_path.exists(), "active log must exist after rotation");
        let active_content = std::fs::read_to_string(&log_path).unwrap();
        let backup_content = std::fs::read_to_string(&backup).unwrap();
        assert!(backup_content.contains("line-1"));
        assert!(active_content.contains("line-2"));
        assert!(!active_content.contains("line-1"));

        // Second rotation must replace the older .log.1 rather than failing or truncating everything.
        writer
            .write_line("line-3-cccccccccccccccccccccccccccc\n")
            .unwrap();
        writer.flush();
        let active_after = std::fs::read_to_string(&log_path).unwrap();
        let backup_after = std::fs::read_to_string(&backup).unwrap();
        assert!(backup_after.contains("line-2"));
        assert!(!backup_after.contains("line-1"));
        assert!(active_after.contains("line-3"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rotating_log_writer_write_line_flushes_immediately() {
        let dir =
            std::env::temp_dir().join(format!("anyleap-debuglog-flush-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let log_path = log_path_for_dir(&dir);

        let mut writer = RotatingLogWriter::new(log_path.clone(), MAX_LOG_BYTES);
        writer.write_line("immediate-line\n").unwrap();
        // Must already be visible on disk without a separate writer.flush() call.
        let disk = std::fs::read_to_string(&log_path).unwrap();
        assert_eq!(disk, "immediate-line\n");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn key_classifier_covers_classes_and_privacy_allowlist() {
        assert_eq!(classify_vk(0x41), KeyClass::Letter); // A
        assert_eq!(classify_vk(0x5A), KeyClass::Letter); // Z
        assert_eq!(classify_vk(0x30), KeyClass::Digit); // 0
        assert_eq!(classify_vk(0x65), KeyClass::Digit); // Numpad 5
        assert_eq!(classify_vk(0xBA), KeyClass::Punct); // ;
        assert_eq!(classify_vk(0x6B), KeyClass::Punct); // Numpad +
        assert_eq!(classify_vk(0x20), KeyClass::Space); // Space
        assert_eq!(classify_vk(0x25), KeyClass::Nav); // Left
        assert_eq!(classify_vk(0x2E), KeyClass::Nav); // Delete
        assert_eq!(classify_vk(0x70), KeyClass::Fn); // F1
        assert_eq!(classify_vk(0x87), KeyClass::Fn); // F24
        assert_eq!(classify_vk(0x10), KeyClass::Modifier); // Shift
        assert_eq!(classify_vk(0xA2), KeyClass::Modifier); // LCtrl
        assert_eq!(classify_vk(0x5B), KeyClass::Modifier); // LWin
        assert_eq!(classify_vk(0xAD), KeyClass::Media); // Volume Mute
        assert_eq!(classify_vk(0xB3), KeyClass::Media); // Media Play/Pause
        assert_eq!(classify_vk(0x1B), KeyClass::Other); // Esc
        assert_eq!(classify_vk(0x0D), KeyClass::Other); // Enter

        // Redacted non-allowlisted keys
        for vk in [0x41, 0x5A, 0x30, 0x65, 0xBA, 0x20, 0x25, 0x2E, 0x14, 0x2C] {
            assert!(!should_log_exact_vk(vk), "vk 0x{vk:02X} must be redacted");
        }

        // Allowlisted keys
        for vk in [
            0x10, 0x11, 0x12, 0xA0, 0xA2, 0xA5, // modifiers
            0x1B, 0x0D, 0x09, 0x08, // Esc, Enter, Tab, Backspace
            0x70, 0x7B, 0x87, // Function keys
            0xAD, 0xAE, 0xAF, 0xB0, 0xB3, // Media/volume keys
            0x5B, 0x5C, // Windows keys
        ] {
            assert!(should_log_exact_vk(vk), "vk 0x{vk:02X} must be allowlisted");
        }

        // KeySnapshot also redacts non-allowlisted keys while keeping allowlisted ones
        let snap = KeySnapshot::from_slice(&[
            TrackedKey {
                key_code: 0x41,
                scan_code: 0x1E,
                extended: false,
            },
            TrackedKey {
                key_code: 0x5B,
                scan_code: 0x5B,
                extended: true,
            },
        ]);
        assert_eq!(snap.format_vks(), "[letter,0x5B]");
        assert_eq!(
            snap.format_detailed(),
            "[letter(ext=0),0x5B(scan=0x5B,ext=1)]"
        );
    }

    #[test]
    fn dnd_state_dedup_logs_only_on_change() {
        let mut last = None;
        assert!(should_emit_dnd_state_line(
            &mut last,
            "DND_STATE target_tid=0"
        ));
        assert!(!should_emit_dnd_state_line(
            &mut last,
            "DND_STATE target_tid=0"
        ));
        assert!(should_emit_dnd_state_line(
            &mut last,
            "DND_STATE target_tid=42"
        ));
    }

    #[test]
    fn event_lines_omit_window_titles_and_redact_paths() {
        let key_line = format_event_line(
            &DebugEvent::Key {
                ts_us: 1,
                vk: 0x1B,
                scan_code: 0x01,
                is_down: true,
                extended: false,
                injected: false,
                is_trapped: true,
                decision: KeyDecision::Forward,
                hwnd: 0x1234,
            },
            stub_window,
        );
        assert!(!key_line.contains("title="));
        assert!(key_line.contains("proc=\"notepad.exe\""));

        let note_line = format_event_line(
            &DebugEvent::Note {
                ts_us: 2,
                hwnd: 0x1234,
                text: r#"STAGING_FAIL err=Failed to open "C:\Users\Alice\Documents\tax_2026.pdf""#
                    .into(),
            },
            stub_window,
        );
        assert!(!note_line.contains("title="));
        assert!(!note_line.contains("Alice"));
        assert!(!note_line.contains("tax_2026.pdf"));
        assert!(note_line.contains("<path:"));
    }

    #[test]
    fn redaction_helpers_preserve_non_path_debug_info_and_hash_deterministically() {
        assert_eq!(short_hash("secret.pdf").len(), 8);
        assert_eq!(short_hash("secret.pdf"), short_hash("secret.pdf"));
        assert_ne!(short_hash("secret.pdf"), short_hash("other.pdf"));

        let win_unquoted = redact_paths_in_text(
            r"Failed to open C:\Users\Alice Smith\Desktop\my secret.docx: Access denied",
        );
        assert!(!win_unquoted.contains("Alice"));
        assert!(!win_unquoted.contains("my secret.docx"));
        assert!(win_unquoted.contains("Failed to open <path:"));
        assert!(win_unquoted.contains(": Access denied"));

        let unc = redact_paths_in_text(r"Copy from \\fileserver\private\payroll.xlsx (os error 5)");
        assert!(!unc.contains("fileserver"));
        assert!(!unc.contains("payroll.xlsx"));
        assert!(unc.contains("<path:"));
        assert!(unc.contains("(os error 5)"));

        let posix = redact_paths_in_text("Denied /Users/bob/Downloads/bank.csv");
        assert!(!posix.contains("bob"));
        assert!(!posix.contains("bank.csv"));
        assert!(posix.contains("Denied <path:"));

        let safe_url_and_code = "OPEN_URL url=https://github.com/DarkTama/Anyleap err=5";
        assert_eq!(redact_paths_in_text(safe_url_and_code), safe_url_and_code);
    }

    #[test]
    fn delete_and_prune_logs_work_as_expected() {
        let dir =
            std::env::temp_dir().join(format!("anyleap-debuglog-prune-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let main_log = dir.join(DEBUG_LOG_FILE_NAME);
        let backup_log = dir.join(DEBUG_LOG_BACKUP_FILE_NAME);
        std::fs::write(&main_log, b"recent").unwrap();
        std::fs::write(&backup_log, b"old").unwrap();

        // When `now` is 10 days in the future relative to both files, both expire.
        let future = SystemTime::now() + Duration::from_secs(10 * 24 * 3600);
        assert_eq!(prune_expired_logs(&dir, MAX_LOG_AGE, future), 2);
        assert!(!main_log.exists());
        assert!(!backup_log.exists());

        // Delete logs clears both files cleanly.
        std::fs::write(&main_log, b"a").unwrap();
        std::fs::write(&backup_log, b"b").unwrap();
        assert_eq!(delete_logs_in_dir(&dir).unwrap(), 2);
        assert!(!main_log.exists());
        assert!(!backup_log.exists());
        assert_eq!(delete_logs_in_dir(&dir).unwrap(), 0);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
