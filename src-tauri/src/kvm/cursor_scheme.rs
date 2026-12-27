//! Pointer scheme synchronization (SPEC-25a).
//! Main PC reads its `HKCU\Control Panel\Cursors` `.cur`/`.ani` files once per link.
//! Linked PC caches them in staging (never writes to Linked PC's registry), applies
//! them via `SetSystemCursor` while entered, and restores via `SPI_SETCURSORS` on
//! return, unlink, or crash recovery.

use super::files::sanitize_name;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

pub const MAX_CURSOR_FILE_BYTES: u64 = 2 * 1024 * 1024;
const APPLIED_MARKER_NAME: &str = ".applied";

/// Standard Windows cursor registry role names mapped to `OCR_*` `SYSTEM_CURSOR_ID` values.
pub const CURSOR_ROLES: &[(&str, u32)] = &[
    ("Arrow", 32512),       // OCR_NORMAL
    ("IBeam", 32513),       // OCR_IBEAM
    ("Wait", 32514),        // OCR_WAIT
    ("Crosshair", 32515),   // OCR_CROSS
    ("UpArrow", 32516),     // OCR_UP
    ("SizeNWSE", 32642),    // OCR_SIZENWSE
    ("SizeNESW", 32643),    // OCR_SIZENESW
    ("SizeWE", 32644),      // OCR_SIZEWE
    ("SizeNS", 32645),      // OCR_SIZENS
    ("SizeAll", 32646),     // OCR_SIZEALL
    ("No", 32648),          // OCR_NO
    ("Hand", 32649),        // OCR_HAND
    ("AppStarting", 32650), // OCR_APPSTARTING
    ("Help", 32651),        // OCR_HELP
    ("Pin", 32671),         // OCR_PIN
    ("Person", 32672),      // OCR_PERSON
];

/// Map a Windows cursor registry role name to its `OCR_*` system cursor ID.
pub fn cursor_role_to_ocr_id(role: &str) -> Option<u32> {
    CURSOR_ROLES
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(role))
        .map(|(_, id)| *id)
}

/// Canonical role name if `role` is one of the known `CURSOR_ROLES`.
pub fn canonical_cursor_role(role: &str) -> Option<&'static str> {
    CURSOR_ROLES
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(role))
        .map(|(name, _)| *name)
}

/// True only for `.cur` or `.ani` cursor files.
pub fn is_supported_cursor_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cur") || ext.eq_ignore_ascii_case("ani"))
}

#[derive(Debug, Clone)]
pub struct CursorRoleFile {
    pub role: String,
    pub name: String,
    pub data: Vec<u8>,
}

/// Read the local user's configured `.cur`/`.ani` cursor scheme from `HKCU\Control Panel\Cursors`.
pub fn read_local_cursor_scheme() -> Vec<CursorRoleFile> {
    #[cfg(windows)]
    {
        read_local_cursor_scheme_win()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

#[cfg(windows)]
fn read_local_cursor_scheme_win() -> Vec<CursorRoleFile> {
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
        REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
    };

    let mut out = Vec::new();
    let subkey: Vec<u16> = "Control Panel\\Cursors\0".encode_utf16().collect();
    let mut hkey = HKEY::default();
    let open_res = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            Some(0),
            KEY_READ,
            &mut hkey,
        )
    };
    if open_res.is_err() {
        return out;
    }

    for &(role, _) in CURSOR_ROLES {
        let val_name: Vec<u16> = role.encode_utf16().chain(std::iter::once(0)).collect();
        let mut reg_type = REG_VALUE_TYPE(0);
        let mut buf_bytes = [0u8; 1024];
        let mut buf_len = buf_bytes.len() as u32;
        let q_res = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR(val_name.as_ptr()),
                None,
                Some(&mut reg_type),
                Some(buf_bytes.as_mut_ptr()),
                Some(&mut buf_len),
            )
        };
        if q_res.is_err() || (reg_type != REG_SZ && reg_type != REG_EXPAND_SZ) || buf_len < 2 {
            continue;
        }
        let u16_len = (buf_len as usize) / 2;
        let mut raw_u16 = Vec::with_capacity(u16_len);
        for chunk in buf_bytes[..u16_len * 2].as_chunks::<2>().0 {
            raw_u16.push(u16::from_le_bytes([chunk[0], chunk[1]]));
        }
        if raw_u16.last().copied() != Some(0) {
            raw_u16.push(0);
        }

        let mut expanded = vec![0u16; 1024];
        let exp_len =
            unsafe { ExpandEnvironmentStringsW(PCWSTR(raw_u16.as_ptr()), Some(&mut expanded)) };
        let path_str = if exp_len > 0 && (exp_len as usize) <= expanded.len() {
            let s = &expanded[..exp_len as usize];
            let nul = s.iter().position(|&c| c == 0).unwrap_or(s.len());
            String::from_utf16_lossy(&s[..nul])
        } else {
            let nul = raw_u16
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(raw_u16.len());
            String::from_utf16_lossy(&raw_u16[..nul])
        };
        let trimmed = path_str.trim();
        if trimmed.is_empty() {
            continue;
        }
        let p = PathBuf::from(trimmed);
        if !is_supported_cursor_file(&p) || !p.is_file() {
            continue;
        }
        let Ok(meta) = std::fs::metadata(&p) else {
            continue;
        };
        if meta.len() == 0 || meta.len() > MAX_CURSOR_FILE_BYTES {
            continue;
        }
        let Ok(data) = std::fs::read(&p) else {
            continue;
        };
        let name = p
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(sanitize_name)
            .unwrap_or_else(|| format!("{role}.cur"));
        out.push(CursorRoleFile {
            role: role.to_string(),
            name,
            data,
        });
    }

    let _ = unsafe { RegCloseKey(hkey) };
    let _ = PWSTR::null();
    out
}

#[derive(Default)]
struct CursorSchemeCache {
    offered_roles: Vec<String>,
    files: HashMap<String, PathBuf>,
    /// Images that came while this PC does not show the other PC's pointers, by role: their
    /// name and bytes. Memory only.
    held: HashMap<&'static str, (String, Vec<u8>)>,
    applied: bool,
}

static SCHEME_CACHE: OnceLock<Mutex<CursorSchemeCache>> = OnceLock::new();

fn cache() -> &'static Mutex<CursorSchemeCache> {
    SCHEME_CACHE.get_or_init(|| Mutex::new(CursorSchemeCache::default()))
}

/// Times pointers were applied: a restore decided before the latest one stays away.
static APPLIES: AtomicU64 = AtomicU64::new(0);
/// Orders applying and restoring. Held across the system calls, so never take it while
/// `state.kvm` is held.
static SYSTEM_POINTERS: Mutex<()> = Mutex::new(());
/// Keeps two links' pointer images apart, so the late clean-up of one spares the other's.
static STORED: AtomicU64 = AtomicU64::new(0);
/// The cache is one per process: the tests that look at it go one at a time.
#[cfg(test)]
pub(super) static CACHE_TESTS: Mutex<()> = Mutex::new(());

fn system_pointers() -> std::sync::MutexGuard<'static, ()> {
    SYSTEM_POINTERS.lock().unwrap_or_else(|e| e.into_inner())
}

/// What an ended link leaves of the pointers, decided without touching the system.
pub struct PointerLeftovers {
    root: PathBuf,
    files: Vec<PathBuf>,
    applies: u64,
}

/// A restore to run later.
pub fn restore_later(staging_root: &Path) -> PointerLeftovers {
    PointerLeftovers {
        root: staging_root.to_path_buf(),
        files: Vec::new(),
        applies: APPLIES.load(Ordering::SeqCst),
    }
}

/// Forgets the other PC's pointers now; `run` restores ours and deletes the images cached
/// at this moment. The applied marker stays until the restore has happened.
pub fn forget_remote_cursors(staging_root: &Path) -> PointerLeftovers {
    let decided = {
        let mut g = cache().lock().unwrap_or_else(|e| e.into_inner());
        g.offered_roles.clear();
        g.files.clear();
        g.held.clear();
        restore_later(staging_root)
    };
    let files = std::fs::read_dir(cursors_cache_dir(staging_root))
        .map(|dir| {
            dir.flatten()
                .map(|e| e.path())
                .filter(|p| p.file_name().is_none_or(|n| n != APPLIED_MARKER_NAME))
                .collect()
        })
        .unwrap_or_default();
    PointerLeftovers { files, ..decided }
}

impl PointerLeftovers {
    pub fn run(self) {
        self.run_with(reset_system_cursors);
    }

    fn run_with(self, reset: impl FnOnce()) {
        {
            let _order = system_pointers();
            // A newer link's pointers are up: its own end restores them.
            if APPLIES.load(Ordering::SeqCst) == self.applies {
                restore_with(&self.root, reset);
            }
        }
        for file in &self.files {
            let _ = std::fs::remove_file(file);
        }
    }
}

fn cursors_cache_dir(staging_root: &Path) -> PathBuf {
    staging_root.join("_cursors")
}

pub fn set_offered_roles(staging_root: &Path, roles: Vec<String>) {
    if roles.is_empty() {
        clear_remote_cursors(staging_root);
        return;
    }
    let valid_roles: Vec<String> = roles
        .into_iter()
        .filter_map(|r| canonical_cursor_role(&r).map(str::to_string))
        .collect();
    if let Ok(mut g) = cache().lock() {
        g.offered_roles = valid_roles;
    }
}

/// The role and safe file name of a pointer image from the other PC.
fn checked(role: &str, name: &str, data: &[u8]) -> Result<(&'static str, String), String> {
    let canonical =
        canonical_cursor_role(role).ok_or_else(|| format!("unsupported cursor role {role:?}"))?;
    let safe_name = sanitize_name(name).ok_or_else(|| format!("unsafe cursor name {name:?}"))?;
    if !is_supported_cursor_file(Path::new(&safe_name)) {
        return Err(format!("unsupported cursor extension {safe_name:?}"));
    }
    if data.is_empty() || data.len() as u64 > MAX_CURSOR_FILE_BYTES {
        return Err("invalid cursor file size".into());
    }
    Ok((canonical, safe_name))
}

/// One file per role: the one it replaces goes.
pub fn store_remote_cursor_file(
    staging_root: &Path,
    role: &str,
    name: &str,
    data: &[u8],
) -> Result<(), String> {
    let (canonical, safe_name) = checked(role, name, data)?;
    let dir = cursors_cache_dir(staging_root);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let ext = Path::new(&safe_name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("cur")
        .to_ascii_lowercase();
    let seq = STORED.fetch_add(1, Ordering::Relaxed);
    let dest = dir.join(format!("{canonical}-{seq}.{ext}"));
    std::fs::write(&dest, data).map_err(|e| e.to_string())?;

    // Not while pointers are loaded from the files.
    let _order = system_pointers();
    if let Ok(mut g) = cache().lock() {
        g.held.remove(canonical);
        if let Some(old) = g.files.insert(canonical.to_string(), dest) {
            if old.starts_with(&dir) {
                let _ = std::fs::remove_file(old);
            }
        }
    }
    Ok(())
}

/// A pointer image from the other PC: written only while this PC shows its pointers
/// (`wanted`), else held until it does.
pub fn receive_remote_cursor_file(
    staging_root: &Path,
    role: &str,
    name: &str,
    data: &[u8],
    wanted: bool,
) -> Result<(), String> {
    if wanted {
        return store_remote_cursor_file(staging_root, role, name, data);
    }
    let (canonical, safe_name) = checked(role, name, data)?;
    if let Ok(mut g) = cache().lock() {
        g.held.insert(canonical, (safe_name, data.to_vec()));
    }
    Ok(())
}

/// Writes what was held back while the setting was off.
fn write_held(staging_root: &Path) {
    let held = match cache().lock() {
        Ok(mut g) => std::mem::take(&mut g.held),
        Err(_) => return,
    };
    for (role, (name, data)) in held {
        let _ = store_remote_cursor_file(staging_root, role, &name, &data);
    }
}

/// At start-up: nothing of an earlier run's link stays.
pub fn clear_leftovers_of_an_earlier_run(staging_root: &Path) {
    clear_remote_cursors(staging_root);
}

/// Apply cached remote cursor files using `SetSystemCursor` (never touches registry).
pub fn apply_remote_cursors(staging_root: &Path) {
    write_held(staging_root);
    // Taken before the paths are read, so that none of them is replaced meanwhile.
    let _order = system_pointers();
    let entries: Vec<(u32, PathBuf)> = {
        let Ok(g) = cache().lock() else {
            return;
        };
        if g.files.is_empty() {
            return;
        }
        // With the cache locked: a decision sees the images and this count together.
        APPLIES.fetch_add(1, Ordering::SeqCst);
        g.files
            .iter()
            .filter_map(|(role, path)| cursor_role_to_ocr_id(role).map(|id| (id, path.clone())))
            .collect()
    };
    if entries.is_empty() {
        return;
    }

    let dir = cursors_cache_dir(staging_root);
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join(APPLIED_MARKER_NAME), b"1");

    #[cfg(windows)]
    unsafe {
        use windows::core::PCWSTR;
        use windows::Win32::UI::WindowsAndMessaging::{
            LoadCursorFromFileW, SetSystemCursor, SYSTEM_CURSOR_ID,
        };
        for (ocr_id, path) in entries {
            let wide: Vec<u16> = path
                .to_string_lossy()
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            if let Ok(hcur) = LoadCursorFromFileW(PCWSTR(wide.as_ptr())) {
                let _ = SetSystemCursor(hcur, SYSTEM_CURSOR_ID(ocr_id));
            }
        }
    }

    if let Ok(mut g) = cache().lock() {
        g.applied = true;
    }
}

/// Restore the Linked PC's own system cursors via `SystemParametersInfoW(SPI_SETCURSORS)`.
pub fn restore_system_cursors(staging_root: &Path) {
    let _order = system_pointers();
    restore_with(staging_root, reset_system_cursors);
}

fn restore_with(staging_root: &Path, reset: impl FnOnce()) {
    let was_applied = cache().lock().map(|g| g.applied).unwrap_or(false);
    let marker = cursors_cache_dir(staging_root).join(APPLIED_MARKER_NAME);
    if !was_applied && !marker.exists() {
        return;
    }

    reset();

    let _ = std::fs::remove_file(&marker);
    if let Ok(mut g) = cache().lock() {
        g.applied = false;
    }
}

fn reset_system_cursors() {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{
            SystemParametersInfoW, SPIF_SENDCHANGE, SPI_SETCURSORS,
        };
        let _ = SystemParametersInfoW(SPI_SETCURSORS, 0, None, SPIF_SENDCHANGE);
    }
}

/// Restore cursors if an earlier crashed session left `.applied` on disk.
pub fn restore_if_crash_marker(staging_root: &Path) {
    let marker = cursors_cache_dir(staging_root).join(APPLIED_MARKER_NAME);
    if marker.exists() {
        restore_system_cursors(staging_root);
    }
}

/// Restore system cursors (if applied) and remove cached remote cursor files.
pub fn clear_remote_cursors(staging_root: &Path) {
    restore_system_cursors(staging_root);
    if let Ok(mut g) = cache().lock() {
        g.offered_roles.clear();
        g.files.clear();
        g.held.clear();
        g.applied = false;
    }
    let dir = cursors_cache_dir(staging_root);
    if dir.exists() {
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files_in(root: &Path) -> Vec<Vec<u8>> {
        std::fs::read_dir(cursors_cache_dir(root))
            .map(|dir| {
                dir.flatten()
                    .map(|e| std::fs::read(e.path()).unwrap())
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn a_replaced_pointer_image_does_not_stay_on_disk() {
        let _one = CACHE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = crate::test_dir::TempDir::new("anyleap-cur-replaced");
        for data in [b"ONE", b"TWO", b"SIX"] {
            store_remote_cursor_file(tmp.path(), "Help", "a.cur", data).unwrap();
        }
        assert_eq!(files_in(tmp.path()), [b"SIX".to_vec()]);
    }

    #[test]
    fn with_the_setting_off_nothing_is_written_until_it_is_on() {
        let _one = CACHE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = crate::test_dir::TempDir::new("anyleap-cur-off");
        for data in [b"ONE", b"TWO"] {
            receive_remote_cursor_file(tmp.path(), "Wait", "a.cur", data, false).unwrap();
        }
        assert!(files_in(tmp.path()).is_empty());
        write_held(tmp.path());
        assert_eq!(files_in(tmp.path()), [b"TWO".to_vec()]);
    }

    #[test]
    fn what_an_earlier_run_left_is_gone_at_start_up() {
        let _one = CACHE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = crate::test_dir::TempDir::new("anyleap-cur-earlier");
        std::fs::create_dir_all(cursors_cache_dir(tmp.path())).unwrap();
        std::fs::write(cursors_cache_dir(tmp.path()).join("Arrow-0.cur"), b"OLD").unwrap();
        clear_leftovers_of_an_earlier_run(tmp.path());
        assert!(files_in(tmp.path()).is_empty());
    }

    #[test]
    fn a_late_restore_leaves_a_newer_link_s_pointers_alone() {
        let tmp = crate::test_dir::TempDir::new("anyleap-cur-late");
        let marker = cursors_cache_dir(tmp.path()).join(APPLIED_MARKER_NAME);
        std::fs::create_dir_all(cursors_cache_dir(tmp.path())).unwrap();
        std::fs::write(&marker, b"1").unwrap();
        let resets = std::cell::Cell::new(0);
        let reset = || {
            assert!(marker.exists(), "the marker outlives the restore");
            resets.set(resets.get() + 1);
        };

        let decided = restore_later(tmp.path());
        APPLIES.fetch_add(1, Ordering::SeqCst); // the next link applies its pointers
        decided.run_with(reset);
        assert_eq!(resets.get(), 0);
        assert!(marker.exists(), "crash recovery still needs it");

        restore_later(tmp.path()).run_with(reset);
        assert_eq!(resets.get(), 1);
        assert!(!marker.exists());
    }

    #[test]
    fn cursor_role_mapping_covers_standard_roles_and_rejects_unknown() {
        assert_eq!(cursor_role_to_ocr_id("Arrow"), Some(32512));
        assert_eq!(cursor_role_to_ocr_id("arrow"), Some(32512));
        assert_eq!(cursor_role_to_ocr_id("IBeam"), Some(32513));
        assert_eq!(cursor_role_to_ocr_id("Wait"), Some(32514));
        assert_eq!(cursor_role_to_ocr_id("Crosshair"), Some(32515));
        assert_eq!(cursor_role_to_ocr_id("UpArrow"), Some(32516));
        assert_eq!(cursor_role_to_ocr_id("SizeNWSE"), Some(32642));
        assert_eq!(cursor_role_to_ocr_id("SizeNESW"), Some(32643));
        assert_eq!(cursor_role_to_ocr_id("SizeWE"), Some(32644));
        assert_eq!(cursor_role_to_ocr_id("SizeNS"), Some(32645));
        assert_eq!(cursor_role_to_ocr_id("SizeAll"), Some(32646));
        assert_eq!(cursor_role_to_ocr_id("No"), Some(32648));
        assert_eq!(cursor_role_to_ocr_id("Hand"), Some(32649));
        assert_eq!(cursor_role_to_ocr_id("AppStarting"), Some(32650));
        assert_eq!(cursor_role_to_ocr_id("Help"), Some(32651));
        assert_eq!(cursor_role_to_ocr_id("UnknownRole"), None);
        assert_eq!(canonical_cursor_role("hand"), Some("Hand"));
        assert_eq!(canonical_cursor_role("../evil"), None);
    }

    #[test]
    fn cursor_file_extension_filter_accepts_cur_and_ani_only() {
        assert!(is_supported_cursor_file(Path::new(
            "C:\\Windows\\Cursors\\arrow.cur"
        )));
        assert!(is_supported_cursor_file(Path::new("busy.ANI")));
        assert!(!is_supported_cursor_file(Path::new("evil.exe")));
        assert!(!is_supported_cursor_file(Path::new("noext")));
    }

    #[test]
    fn store_remote_cursor_file_validates_role_extension_and_writes_cache() {
        let _one = CACHE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let root = std::env::temp_dir().join(format!("anyleap-cur-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);

        assert!(store_remote_cursor_file(&root, "InvalidRole", "a.cur", b"CUR").is_err());
        assert!(store_remote_cursor_file(&root, "Arrow", "a.exe", b"CUR").is_err());
        assert!(store_remote_cursor_file(&root, "Arrow", "../a.cur", b"CUR").is_ok()); // sanitize_name strips path to a.cur
        let stored = std::fs::read_dir(root.join("_cursors")).unwrap().count();
        assert_eq!(stored, 1);

        clear_remote_cursors(&root);
        assert!(!root.join("_cursors").exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
