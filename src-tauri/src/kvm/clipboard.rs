use super::protocol::{KvmPacket, Outbound};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

static ECHO: Mutex<EchoGuard> = Mutex::new(EchoGuard::new());
static SYNC_TEXT: AtomicBool = AtomicBool::new(true);
static SYNC_IMAGE: AtomicBool = AtomicBool::new(true);
static SYNC_FILES: AtomicBool = AtomicBool::new(true);

const ECHO_WINDOW: Duration = Duration::from_millis(600);

/// Until when the clipboard changes this PC sees are its own writes for the other PC.
struct EchoGuard {
    writing: u32,
    until: Option<Instant>,
}

impl EchoGuard {
    const fn new() -> Self {
        Self {
            writing: 0,
            until: None,
        }
    }

    fn begin(&mut self) {
        self.writing += 1;
    }

    fn end(&mut self, now: Instant, written: bool) {
        self.writing -= 1;
        if written {
            self.until = self.until.max(Some(now + ECHO_WINDOW));
        }
    }

    fn suppressed(&self, now: Instant) -> bool {
        self.writing > 0 || self.until.is_some_and(|until| now < until)
    }
}

fn echo() -> std::sync::MutexGuard<'static, EchoGuard> {
    ECHO.lock().unwrap_or_else(|e| e.into_inner())
}

/// Runs one write for the other PC, so the sync loop does not send it back.
fn without_echo(write: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    echo().begin();
    let written = write();
    echo().end(Instant::now(), written.is_ok());
    written
}

pub fn sync_text_enabled() -> bool {
    SYNC_TEXT.load(Ordering::Relaxed)
}

pub fn sync_image_enabled() -> bool {
    SYNC_IMAGE.load(Ordering::Relaxed)
}

pub fn sync_files_enabled() -> bool {
    SYNC_FILES.load(Ordering::Relaxed)
}

pub fn set_sync_settings(text: bool, image: bool, files: bool) {
    SYNC_TEXT.store(text, Ordering::SeqCst);
    SYNC_IMAGE.store(image, Ordering::SeqCst);
    SYNC_FILES.store(files, Ordering::SeqCst);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardSyncAction {
    SendText,
    SendImage,
    // --- SPEC-25a ---
    SendFiles,
    // --- end SPEC-25a ---
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboundClipboardKind {
    Text,
    Image,
}

pub fn should_apply_inbound(kind: InboundClipboardKind, sync_text: bool, sync_image: bool) -> bool {
    match kind {
        InboundClipboardKind::Text => sync_text,
        InboundClipboardKind::Image => sync_image,
    }
}

/// Prefer `CF_UNICODETEXT` over images when both formats are on the clipboard.
pub fn choose_clipboard_action(
    has_text: bool,
    has_image: bool,
    sync_text: bool,
    sync_image: bool,
) -> ClipboardSyncAction {
    if has_text {
        if sync_text {
            ClipboardSyncAction::SendText
        } else {
            ClipboardSyncAction::None
        }
    } else if has_image && sync_image {
        ClipboardSyncAction::SendImage
    } else {
        ClipboardSyncAction::None
    }
}

// --- SPEC-25a ---
/// Priority: `CF_HDROP` files (when `sync_files`) -> `CF_UNICODETEXT` -> `CF_DIB`.
pub fn choose_clipboard_action_v2(
    has_files: bool,
    has_text: bool,
    has_image: bool,
    sync_files: bool,
    sync_text: bool,
    sync_image: bool,
) -> ClipboardSyncAction {
    if has_files && sync_files {
        ClipboardSyncAction::SendFiles
    } else {
        choose_clipboard_action(has_text, has_image, sync_text, sync_image)
    }
}

/// Build a Win32 `CF_HDROP` (`DROPFILES` + UTF-16 double-null-terminated paths) payload.
pub fn build_dropfiles_bytes(paths: &[std::path::PathBuf]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + paths.len() * 64);
    // DROPFILES { pFiles: 20, pt: (0,0), fNC: 0, fWide: 1 }
    out.extend_from_slice(&20u32.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&1i32.to_le_bytes());
    for p in paths {
        let wide: Vec<u16> = p.as_os_str().to_string_lossy().encode_utf16().collect();
        for u in wide {
            out.extend_from_slice(&u.to_le_bytes());
        }
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

/// # Safety
///
/// `hdrop` must be a valid `HDROP` handle obtained from an open clipboard or drop event.
#[cfg(windows)]
pub unsafe fn read_hdrop_paths(hdrop: windows::Win32::UI::Shell::HDROP) -> Vec<std::path::PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::UI::Shell::DragQueryFileW;

    let count = DragQueryFileW(hdrop, 0xFFFF_FFFF, None);
    let mut out = Vec::with_capacity(count as usize);
    for i in 0..count {
        let len = DragQueryFileW(hdrop, i, None);
        if len == 0 {
            continue;
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let copied = DragQueryFileW(hdrop, i, Some(&mut buf));
        if copied > 0 {
            let os = OsString::from_wide(&buf[..copied as usize]);
            out.push(std::path::PathBuf::from(os));
        }
    }
    out
}

pub fn set_clipboard_files(paths: &[std::path::PathBuf]) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    if !super::dragdrop::file_clipboard_enabled() || !sync_files_enabled() {
        return Ok(());
    }
    without_echo(|| {
        #[cfg(windows)]
        unsafe {
            use windows::Win32::Foundation::HANDLE;
            use windows::Win32::System::DataExchange::*;
            use windows::Win32::System::Memory::*;

            let payload = build_dropfiles_bytes(paths);
            let ok = with_clipboard_retry(|| {
                let _ = EmptyClipboard();
                if let Ok(h) = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, payload.len()) {
                    let ptr = GlobalLock(h);
                    if !ptr.is_null() {
                        std::ptr::copy_nonoverlapping(
                            payload.as_ptr(),
                            ptr as *mut u8,
                            payload.len(),
                        );
                        let _ = GlobalUnlock(h);
                        let _ = SetClipboardData(15, Some(HANDLE(h.0))); // CF_HDROP = 15
                        return Some(());
                    }
                }
                None
            });

            if ok.is_none() {
                return Err("Failed to open clipboard for files".to_string());
            }
        }

        Ok(())
    })
}

pub fn get_clipboard_files() -> Option<Vec<std::path::PathBuf>> {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::DataExchange::*;
        use windows::Win32::UI::Shell::HDROP;

        if IsClipboardFormatAvailable(15).is_ok() {
            return with_clipboard_retry(|| {
                if let Ok(handle) = GetClipboardData(15) {
                    let paths = read_hdrop_paths(HDROP(handle.0));
                    if !paths.is_empty() {
                        return Some(paths);
                    }
                }
                None
            });
        }
        None
    }

    #[cfg(not(windows))]
    None
}
// --- end SPEC-25a ---

#[cfg(windows)]
unsafe fn with_clipboard_retry<F, R>(f: F) -> Option<R>
where
    F: Fn() -> Option<R>,
{
    use windows::Win32::System::DataExchange::*;

    for _ in 0..5 {
        if OpenClipboard(None).is_ok() {
            let res = f();
            let _ = CloseClipboard();
            return res;
        }
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    None
}

pub fn set_clipboard_text(text: &str) -> Result<(), String> {
    if !should_apply_inbound(
        InboundClipboardKind::Text,
        sync_text_enabled(),
        sync_image_enabled(),
    ) {
        return Ok(());
    }
    without_echo(|| {
        #[cfg(windows)]
        unsafe {
            use windows::Win32::Foundation::HANDLE;
            use windows::Win32::System::DataExchange::*;
            use windows::Win32::System::Memory::*;

            let ok = with_clipboard_retry(|| {
                let _ = EmptyClipboard();
                let utf16: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
                let bytes_len = utf16.len() * 2;

                if let Ok(h) = GlobalAlloc(GMEM_MOVEABLE, bytes_len) {
                    let ptr = GlobalLock(h);
                    if !ptr.is_null() {
                        std::ptr::copy_nonoverlapping(
                            utf16.as_ptr() as *const u8,
                            ptr as *mut u8,
                            bytes_len,
                        );
                        let _ = GlobalUnlock(h);
                        let _ = SetClipboardData(13, Some(HANDLE(h.0)));
                        return Some(());
                    }
                }
                None
            });

            if ok.is_none() {
                return Err("Failed to open clipboard".to_string());
            }
        }

        Ok(())
    })
}

/// The formats that ask monitors, clipboard history and the cloud clipboard to leave the
/// content alone. Password managers set them too, so they say nothing about where the text
/// came from, and the sync loop does not read them.
const PUBLIC_FORMATS: [&str; 3] = [
    "ExcludeClipboardContentFromMonitorProcessing",
    "CanIncludeInClipboardHistory",
    "CanUploadToCloudClipboard",
];
/// Our own format: only sensitive text from a phone carries it, so the sync loop can tell it
/// from a text a password manager copied on this PC (that one is still shared as before).
const PRIVATE_FORMAT: &str = "AnyLeap.PhoneSensitiveText";

#[derive(Debug, PartialEq, Eq)]
enum ClipPart {
    Text,
    Named(&'static str),
}

/// What goes on the clipboard, in the order it is set: the formats first, the text last, so
/// the text is never there without them.
fn clip_plan(sensitive: bool) -> Vec<ClipPart> {
    let mut plan = Vec::new();
    if sensitive {
        plan.push(ClipPart::Named(PRIVATE_FORMAT));
        plan.extend(PUBLIC_FORMATS.map(ClipPart::Named));
    }
    plan.push(ClipPart::Text);
    plan
}

/// Sets every part, emptying the clipboard first and again when one cannot be set: what was
/// set so far is never left behind without the rest.
fn fill_clipboard<T>(
    plan: &[T],
    mut put: impl FnMut(&T) -> bool,
    mut empty: impl FnMut(),
) -> Option<()> {
    empty();
    for part in plan {
        if !put(part) {
            empty();
            return None;
        }
    }
    Some(())
}

/// Sets one format on the open clipboard.
#[cfg(windows)]
unsafe fn put_clipboard(format: u32, bytes: &[u8]) -> bool {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::DataExchange::SetClipboardData;
    use windows::Win32::System::Memory::*;

    let Ok(h) = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes.len().max(1)) else {
        return false;
    };
    let ptr = GlobalLock(h);
    if ptr.is_null() {
        return false;
    }
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
    let _ = GlobalUnlock(h);
    SetClipboardData(format, Some(HANDLE(h.0))).is_ok()
}

/// A file the user copied in the app, with its picture when it has one, both at once. Like
/// any copy on this PC it ignores the computer-to-computer switches and sets no echo
/// suppression.
pub fn set_clipboard_media(file: &std::path::Path, dib: Option<&[u8]>) -> Result<(), String> {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::DataExchange::EmptyClipboard;

        let drop_files = build_dropfiles_bytes(&[file.to_path_buf()]);
        let mut plan: Vec<(u32, &[u8])> = Vec::new();
        if let Some(dib) = dib {
            plan.push((8, dib)); // CF_DIB
        }
        plan.push((15, &drop_files)); // CF_HDROP
        let ok = with_clipboard_retry(|| {
            fill_clipboard(
                &plan,
                |(format, bytes)| put_clipboard(*format, bytes),
                || {
                    let _ = EmptyClipboard();
                },
            )
        });
        if ok.is_none() {
            return Err("Failed to open clipboard".to_string());
        }
    }
    #[cfg(not(windows))]
    let _ = (file, dib);
    Ok(())
}

/// Text a phone shared. Unlike `set_clipboard_text` it ignores the computer-to-computer
/// switches and sets no echo suppression: it is passed on like a text copied on this PC.
/// Sensitive text carries the public formats that keep it out of clipboard history and the
/// cloud clipboard, and our private one that keeps it out of the sync loop
/// (`clip_is_phone_private`).
pub fn set_clipboard_text_from_phone(text: &str, sensitive: bool) -> Result<(), String> {
    #[cfg(windows)]
    unsafe {
        use windows::core::PCWSTR;
        use windows::Win32::System::DataExchange::*;

        let utf16: Vec<u8> = text
            .encode_utf16()
            .chain(std::iter::once(0))
            .flat_map(u16::to_le_bytes)
            .collect();
        let plan = clip_plan(sensitive);
        let ok = with_clipboard_retry(|| {
            fill_clipboard(
                &plan,
                |part| match part {
                    ClipPart::Text => put_clipboard(13, &utf16),
                    ClipPart::Named(name) => {
                        let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
                        let id = RegisterClipboardFormatW(PCWSTR(wide.as_ptr()));
                        // The public formats are a DWORD 0; ours only has to be there.
                        let value: &[u8] = if *name == PRIVATE_FORMAT {
                            &[1]
                        } else {
                            &[0, 0, 0, 0]
                        };
                        id != 0 && put_clipboard(id, value)
                    }
                },
                || {
                    let _ = EmptyClipboard();
                },
            )
        });
        if ok.is_none() {
            return Err("Failed to open clipboard".to_string());
        }
    }
    #[cfg(not(windows))]
    let _ = (text, sensitive);
    Ok(())
}

/// Whether the clipboard carries our private format: text a phone marked sensitive, which is
/// not passed on to the other computer. The public formats are not looked at.
#[cfg(windows)]
fn clip_is_phone_private() -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::System::DataExchange::{
        IsClipboardFormatAvailable, RegisterClipboardFormatW,
    };
    let wide: Vec<u16> = PRIVATE_FORMAT.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let id = RegisterClipboardFormatW(PCWSTR(wide.as_ptr()));
        id != 0 && IsClipboardFormatAvailable(id).is_ok()
    }
}

/// The offer decision of the sync loop: a connected peer, and content that did not ask to be
/// left alone.
pub fn should_offer_content(peer_connected: bool, excluded: bool) -> bool {
    should_offer_clip(peer_connected) && !excluded
}

pub fn set_clipboard_image(data: &[u8]) -> Result<(), String> {
    if !should_apply_inbound(
        InboundClipboardKind::Image,
        sync_text_enabled(),
        sync_image_enabled(),
    ) {
        return Ok(());
    }
    if data.len() > 15_000_000 {
        return Err("Image too large".to_string());
    }

    let started = super::debug_log::is_enabled().then(std::time::Instant::now);
    let kb = data.len() as u64 / 1024;
    let result = without_echo(|| {
        #[cfg(windows)]
        unsafe {
            use windows::Win32::Foundation::HANDLE;
            use windows::Win32::System::DataExchange::*;
            use windows::Win32::System::Memory::*;

            let ok = with_clipboard_retry(|| {
                let _ = EmptyClipboard();
                let bytes_len = data.len();

                if let Ok(h) = GlobalAlloc(GMEM_MOVEABLE, bytes_len) {
                    let ptr = GlobalLock(h);
                    if !ptr.is_null() {
                        std::ptr::copy_nonoverlapping(data.as_ptr(), ptr as *mut u8, bytes_len);
                        let _ = GlobalUnlock(h);
                        let _ = SetClipboardData(8, Some(HANDLE(h.0))); // CF_DIB = 8
                        return Some(());
                    }
                }
                None
            });

            if ok.is_none() {
                return Err("Failed to open clipboard for image".to_string());
            }
        }

        Ok(())
    });
    if let Some(started) = started {
        let elapsed_ms = started.elapsed().as_millis() as u64;
        super::debug_log::note(|| format!("KVM_CLIP_IMG dir=recv kb={kb} elapsed_ms={elapsed_ms}"));
    }
    result
}

pub fn get_clipboard_text() -> Option<String> {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::HGLOBAL;
        use windows::Win32::System::DataExchange::*;
        use windows::Win32::System::Memory::*;

        if IsClipboardFormatAvailable(13).is_ok() {
            return with_clipboard_retry(|| {
                if let Ok(handle) = GetClipboardData(13) {
                    let h_global = HGLOBAL(handle.0);
                    let ptr = GlobalLock(h_global) as *const u16;
                    if !ptr.is_null() {
                        let mut len = 0;
                        while *ptr.add(len) != 0 {
                            len += 1;
                        }
                        let slice = std::slice::from_raw_parts(ptr, len);
                        let text = String::from_utf16_lossy(slice);
                        let _ = GlobalUnlock(h_global);
                        return Some(text);
                    }
                }
                None
            });
        }
        None
    }

    #[cfg(not(windows))]
    None
}

pub fn get_clipboard_image() -> Option<Vec<u8>> {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::HGLOBAL;
        use windows::Win32::System::DataExchange::*;
        use windows::Win32::System::Memory::*;

        if IsClipboardFormatAvailable(8).is_ok() {
            return with_clipboard_retry(|| {
                if let Ok(handle) = GetClipboardData(8) {
                    let h_global = HGLOBAL(handle.0);
                    let size = GlobalSize(h_global);
                    if size > 0 && size < 15_000_000 {
                        let ptr = GlobalLock(h_global) as *const u8;
                        if !ptr.is_null() {
                            let bytes = std::slice::from_raw_parts(ptr, size).to_vec();
                            let _ = GlobalUnlock(h_global);
                            return Some(bytes);
                        }
                    }
                }
                None
            });
        }
        None
    }

    #[cfg(not(windows))]
    None
}

pub fn should_suppress_echo() -> bool {
    echo().suppressed(Instant::now())
}

#[cfg(windows)]
fn has_clipboard_text() -> bool {
    unsafe { windows::Win32::System::DataExchange::IsClipboardFormatAvailable(13).is_ok() }
}

#[cfg(windows)]
fn has_clipboard_image() -> bool {
    unsafe { windows::Win32::System::DataExchange::IsClipboardFormatAvailable(8).is_ok() }
}

// --- SPEC-25a ---
#[cfg(windows)]
fn has_clipboard_files() -> bool {
    unsafe { windows::Win32::System::DataExchange::IsClipboardFormatAvailable(15).is_ok() }
}
// --- end SPEC-25a ---

/// Pure gate: clipboard content is offered only while a peer session is connected.
pub fn should_offer_clip(peer_connected: bool) -> bool {
    peer_connected
}

/// Evaluated at each clipboard change; true while a peer session is connected.
pub type PeerConnectedFn = Arc<dyn Fn() -> bool + Send + Sync>;

pub fn start_clipboard_sync(
    tx: mpsc::Sender<Outbound>,
    is_running: Arc<AtomicBool>,
    peer_connected: PeerConnectedFn,
) {
    tokio::spawn(async move {
        #[cfg(windows)]
        unsafe {
            use windows::Win32::System::DataExchange::GetClipboardSequenceNumber;

            let mut last_seq = GetClipboardSequenceNumber();

            while is_running.load(Ordering::Relaxed) {
                tokio::time::sleep(tokio::time::Duration::from_millis(300)).await;

                let cur_seq = GetClipboardSequenceNumber();
                if cur_seq != last_seq {
                    last_seq = cur_seq;

                    if !should_suppress_echo() {
                        if !should_offer_content(peer_connected(), clip_is_phone_private()) {
                            super::debug_log::note(|| {
                                "CLIP_OFFER_SKIPPED reason=no_peer_or_excluded".to_string()
                            });
                            continue;
                        }
                        let tx_clone = tx.clone();
                        tokio::task::spawn_blocking(move || {
                            match choose_clipboard_action_v2(
                                has_clipboard_files(),
                                has_clipboard_text(),
                                has_clipboard_image(),
                                super::dragdrop::file_clipboard_enabled() && sync_files_enabled(),
                                sync_text_enabled(),
                                sync_image_enabled(),
                            ) {
                                ClipboardSyncAction::SendFiles => {
                                    if let Some(paths) = get_clipboard_files() {
                                        if let Ok((files, sources)) =
                                            super::staging::collect_paths_to_file_meta(&paths)
                                        {
                                            if !files.is_empty() {
                                                let offer_id = uuid::Uuid::new_v4().to_string();
                                                let total_bytes: u64 = files
                                                    .iter()
                                                    .filter(|f| !f.is_dir)
                                                    .map(|f| f.size)
                                                    .sum();
                                                let prefetch =
                                                    super::staging::decide_clip_offer_mode(
                                                        total_bytes,
                                                        super::staging::clip_prefetch_limit_mb(),
                                                    ) == super::staging::ClipOfferMode::Prefetch;
                                                let sources_for_stream = if prefetch {
                                                    Some(sources)
                                                } else {
                                                    let summary = files
                                                        .first()
                                                        .map(|f| f.rel_path.clone())
                                                        .unwrap_or_else(|| "Files".to_string());
                                                    super::staging::insert_pending_outbound_clip(
                                                        super::staging::PendingOutboundClip {
                                                            offer_id: offer_id.clone(),
                                                            files: files.clone(),
                                                            sources,
                                                            summary,
                                                            total_bytes,
                                                            created_at: std::time::Instant::now(),
                                                        },
                                                    );
                                                    None
                                                };
                                                let _ = tx_clone.blocking_send(Outbound::Packet(
                                                    KvmPacket::FileClipOffer {
                                                        offer_id: offer_id.clone(),
                                                        files,
                                                    },
                                                ));
                                                if let Some(sources) = sources_for_stream {
                                                    for (rel_path, disk_path) in sources {
                                                        let size = std::fs::metadata(&disk_path)
                                                            .map(|m| m.len())
                                                            .unwrap_or(0);
                                                        let _ = tx_clone.blocking_send(
                                                            Outbound::ClipFile {
                                                                offer_id: offer_id.clone(),
                                                                rel_path,
                                                                path: disk_path,
                                                                size,
                                                            },
                                                        );
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                ClipboardSyncAction::SendText => {
                                    if let Some(text) = get_clipboard_text() {
                                        if !text.is_empty() {
                                            let _ = tx_clone.blocking_send(Outbound::Packet(
                                                KvmPacket::ClipboardText { text },
                                            ));
                                        }
                                    }
                                }
                                ClipboardSyncAction::SendImage => {
                                    if let Some(img_data) = get_clipboard_image() {
                                        let _ = tx_clone.blocking_send(Outbound::Image {
                                            format: "dib".to_string(),
                                            data: img_data,
                                        });
                                    }
                                }
                                ClipboardSyncAction::None => {}
                            }
                        });
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_at(guard: &mut EchoGuard, at: Instant, written: bool) {
        guard.begin();
        guard.end(at, written);
    }

    #[test]
    fn a_second_write_keeps_its_own_echo_window() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut guard = EchoGuard::new();
        write_at(&mut guard, t0, true);
        write_at(&mut guard, ms(400), true);
        assert!(guard.suppressed(ms(700)));
        assert!(guard.suppressed(ms(999)));
        assert!(!guard.suppressed(ms(1001)));
    }

    #[test]
    fn a_failed_write_leaves_the_earlier_window() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut guard = EchoGuard::new();
        write_at(&mut guard, t0, true);
        write_at(&mut guard, ms(100), false);
        assert!(guard.suppressed(ms(500)));
        assert!(!guard.suppressed(ms(601)));

        let mut alone = EchoGuard::new();
        alone.begin();
        assert!(alone.suppressed(t0), "while the write runs");
        alone.end(t0, false);
        assert!(!alone.suppressed(t0));
    }

    #[test]
    fn clipboard_priority_prefers_text_over_image() {
        assert_eq!(
            choose_clipboard_action(true, true, true, true),
            ClipboardSyncAction::SendText
        );
        assert_eq!(
            choose_clipboard_action(true, false, true, true),
            ClipboardSyncAction::SendText
        );
        assert_eq!(
            choose_clipboard_action(false, true, true, true),
            ClipboardSyncAction::SendImage
        );
        assert_eq!(
            choose_clipboard_action(false, false, true, true),
            ClipboardSyncAction::None
        );
    }

    #[test]
    fn sync_settings_gate_outbound_and_inbound_clipboard() {
        // Outbound gating via choose_clipboard_action
        assert_eq!(
            choose_clipboard_action(true, true, false, true),
            ClipboardSyncAction::None
        );
        assert_eq!(
            choose_clipboard_action(false, true, true, false),
            ClipboardSyncAction::None
        );

        // Inbound gating via should_apply_inbound (pure, no global state mutation)
        assert!(should_apply_inbound(
            InboundClipboardKind::Text,
            true,
            false
        ));
        assert!(!should_apply_inbound(
            InboundClipboardKind::Text,
            false,
            true
        ));
        assert!(should_apply_inbound(
            InboundClipboardKind::Image,
            false,
            true
        ));
        assert!(!should_apply_inbound(
            InboundClipboardKind::Image,
            true,
            false
        ));
    }

    #[test]
    fn the_formats_are_set_before_the_text_and_only_a_phone_text_carries_ours() {
        use super::ClipPart::*;
        assert_eq!(clip_plan(false), [Text]);
        let plan = clip_plan(true);
        assert_eq!(plan.last(), Some(&Text));
        assert!(plan.contains(&Named(PRIVATE_FORMAT)));
        for public in PUBLIC_FORMATS {
            assert!(plan.contains(&Named(public)), "{public}");
            // A password manager sets these too: they must not be what the sync loop reads.
            assert_ne!(public, PRIVATE_FORMAT);
        }
    }

    #[test]
    fn a_format_that_cannot_be_set_leaves_the_clipboard_empty_and_no_text() {
        use super::ClipPart::*;
        let plan = clip_plan(true);
        for fail_at in 0..plan.len() {
            let (mut set, mut empties) = (Vec::new(), 0);
            let mut n = 0;
            let done = fill_clipboard(
                &plan,
                |part| {
                    n += 1;
                    if n - 1 == fail_at {
                        return false;
                    }
                    set.push(format!("{part:?}"));
                    true
                },
                || empties += 1,
            );
            assert_eq!(done, None);
            assert!(empties >= 2, "emptied before and after the failure");
            // The text is the last part: a failure anywhere leaves it unset.
            assert!(!set.contains(&format!("{:?}", Text)));
        }
        let mut puts = 0;
        assert_eq!(
            fill_clipboard(
                &plan,
                |_| {
                    puts += 1;
                    true
                },
                || {}
            ),
            Some(())
        );
        assert_eq!(puts, plan.len());
    }

    #[test]
    fn content_that_asks_to_be_left_alone_is_not_offered() {
        assert!(should_offer_content(true, false));
        assert!(!should_offer_content(true, true));
        assert!(!should_offer_content(false, false));
        assert!(!should_offer_content(false, true));
    }

    #[test]
    fn should_offer_clip_requires_peer() {
        assert!(!should_offer_clip(false));
        assert!(should_offer_clip(true));
    }

    // --- SPEC-25a ---
    #[test]
    fn clipboard_v2_prioritizes_files_when_enabled_and_builds_dropfiles() {
        assert_eq!(
            choose_clipboard_action_v2(true, true, true, true, true, true),
            ClipboardSyncAction::SendFiles
        );
        assert_eq!(
            choose_clipboard_action_v2(true, true, false, false, true, true),
            ClipboardSyncAction::SendText
        );
        assert_eq!(
            choose_clipboard_action_v2(true, false, false, false, true, true),
            ClipboardSyncAction::None
        );

        let bytes = build_dropfiles_bytes(&[
            std::path::PathBuf::from("C:\\tmp\\a.txt"),
            std::path::PathBuf::from("C:\\tmp\\b.txt"),
        ]);
        assert_eq!(u32::from_le_bytes(bytes[0..4].try_into().unwrap()), 20);
        assert_eq!(i32::from_le_bytes(bytes[16..20].try_into().unwrap()), 1); // fWide = 1
        assert!(bytes.ends_with(&[0, 0, 0, 0])); // double-null UTF-16 terminator
    }
    // --- end SPEC-25a ---
}
