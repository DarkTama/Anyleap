//! "Start with Windows": the per-user `Run` entry. The registry is the only record of it.

use serde::Serialize;
use std::path::Path;
use tauri::{AppHandle, Manager};

/// Start in the tray, window hidden.
pub const FLAG: &str = "--autostart";

/// Where the entry and Windows' own Startup apps switch live; tests use keys of their own.
pub struct Keys {
    pub run: String,
    pub approved: String,
}

#[derive(Serialize, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct State {
    /// The entry exists and starts this exe.
    pub enabled: bool,
    pub disabled_by_windows: bool,
}

pub fn command_line(exe: &str) -> String {
    format!("\"{exe}\" {FLAG}")
}

fn target_of(data: &str) -> Option<&str> {
    Some(data.strip_prefix('"')?.split_once('"')?.0)
}

fn points_to(data: &str, exe: &str) -> bool {
    // Windows paths ignore case.
    target_of(data).is_some_and(|t| t.to_lowercase() == exe.to_lowercase())
}

/// `StartupApproved` starts with 2 or 6 for an allowed entry, 3 or 7 for one turned off.
fn disabled_by_windows(approved: Option<&[u8]>) -> bool {
    approved.and_then(<[u8]>::first).is_some_and(|b| b & 1 == 1)
}

/// Whether the entry at start is rewritten to this exe. A debug build never does; a portable
/// copy only when the exe the entry names is gone.
fn should_correct(data: &str, exe: &str, debug: bool, installed: bool, old_exists: bool) -> bool {
    !debug && !points_to(data, exe) && (installed || !old_exists)
}

pub fn has_flag(args: &[String]) -> bool {
    args.iter().any(|a| a == FLAG)
}

pub fn state(keys: &Keys, exe: &str) -> Result<State, String> {
    let enabled = registry::read_string(&keys.run)?.is_some_and(|d| points_to(&d, exe));
    let approved = registry::read_binary(&keys.approved)?;
    Ok(State {
        enabled,
        disabled_by_windows: enabled && disabled_by_windows(approved.as_deref()),
    })
}

/// Switching on also clears what Windows' Startup apps switch stored.
pub fn set(keys: &Keys, exe: &str, on: bool) -> Result<(), String> {
    if on {
        registry::write_string(&keys.run, &command_line(exe))?;
        registry::delete_value(&keys.approved)
    } else {
        registry::delete_value(&keys.run)
    }
}

/// At start: an existing entry with an old path is pointed here. Windows' switch is left alone.
pub fn correct(keys: &Keys, exe: &str, debug: bool, installed: bool) -> Result<(), String> {
    let Some(data) = registry::read_string(&keys.run)? else {
        return Ok(());
    };
    let old_exists = target_of(&data).is_some_and(|t| Path::new(t).exists());
    if should_correct(&data, exe, debug, installed, old_exists) {
        registry::write_string(&keys.run, &command_line(exe))?;
    }
    Ok(())
}

/// Tauri's uninstaller removes the `Run` value of this name, and keeps it on an update.
const VALUE: &str = "AnyLeap";

fn user_keys() -> Keys {
    const BASE: &str = r"Software\Microsoft\Windows\CurrentVersion";
    Keys {
        run: format!(r"{BASE}\Run"),
        approved: format!(r"{BASE}\Explorer\StartupApproved\Run"),
    }
}

fn current_exe() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok(exe.to_string_lossy().into_owned())
}

/// Left by an update the user asked for: the installer restarts with the old arguments, so an
/// app that began in the tray would otherwise come back hidden.
const SHOW_MARKER: &str = "show-on-next-start";

fn take_show_marker(dir: &Path) -> bool {
    std::fs::remove_file(dir.join(SHOW_MARKER)).is_ok()
}

fn leave_show_marker(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join(SHOW_MARKER), b"")
}

/// Run once at start: corrects the entry and says whether the window stays hidden.
pub fn init(app: &AppHandle) -> bool {
    if let Ok(exe) = current_exe() {
        // Only an installed copy has the uninstaller beside it.
        let installed = Path::new(&exe).with_file_name("uninstall.exe").exists();
        let _ = correct(&user_keys(), &exe, cfg!(debug_assertions), installed);
    }
    let asked_to_show = app
        .path()
        .app_local_data_dir()
        .is_ok_and(|dir| take_show_marker(&dir));
    let args: Vec<String> = std::env::args().collect();
    has_flag(&args) && !asked_to_show
}

#[tauri::command]
pub fn autostart_state() -> Result<State, String> {
    state(&user_keys(), &current_exe()?)
}

#[tauri::command]
pub fn autostart_set(on: bool) -> Result<State, String> {
    let (keys, exe) = (user_keys(), current_exe()?);
    set(&keys, &exe, on)?;
    state(&keys, &exe)
}

#[tauri::command]
pub fn show_on_next_start(app: AppHandle) -> Result<(), String> {
    let dir = app.path().app_local_data_dir().map_err(|e| e.to_string())?;
    leave_show_marker(&dir).map_err(|e| e.to_string())
}

/// One named value (`VALUE`) under a key of the current user.
#[cfg(windows)]
mod registry {
    use super::VALUE;
    use windows::core::HSTRING;
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{
        RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_ROUTINE_FLAGS,
        REG_SZ, REG_VALUE_TYPE, RRF_RT_REG_BINARY, RRF_RT_REG_SZ,
    };

    fn read(key: &str, flags: REG_ROUTINE_FLAGS) -> Result<Option<Vec<u8>>, String> {
        // Longer than any path Windows accepts in a `Run` value.
        let mut buf = vec![0u8; 66_000];
        let mut len = buf.len() as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                &HSTRING::from(key),
                &HSTRING::from(VALUE),
                flags,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut len),
            )
        };
        match status {
            ERROR_SUCCESS => {
                buf.truncate(len as usize);
                Ok(Some(buf))
            }
            ERROR_FILE_NOT_FOUND => Ok(None),
            e => Err(format!("Reading the registry failed: {e:?}")),
        }
    }

    pub fn read_string(key: &str) -> Result<Option<String>, String> {
        Ok(read(key, RRF_RT_REG_SZ)?.map(|bytes| {
            let wide: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .take_while(|&c| c != 0)
                .collect();
            String::from_utf16_lossy(&wide)
        }))
    }

    pub fn read_binary(key: &str) -> Result<Option<Vec<u8>>, String> {
        read(key, RRF_RT_REG_BINARY)
    }

    fn write(key: &str, kind: REG_VALUE_TYPE, data: &[u8]) -> Result<(), String> {
        let status = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                &HSTRING::from(key),
                &HSTRING::from(VALUE),
                kind.0,
                Some(data.as_ptr().cast()),
                data.len() as u32,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(format!("Writing the registry failed: {status:?}"));
        }
        Ok(())
    }

    pub fn write_string(key: &str, value: &str) -> Result<(), String> {
        let bytes: Vec<u8> = value
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        write(key, REG_SZ, &bytes)
    }

    #[cfg(test)]
    pub fn write_binary(key: &str, data: &[u8]) -> Result<(), String> {
        write(key, windows::Win32::System::Registry::REG_BINARY, data)
    }

    pub fn delete_value(key: &str) -> Result<(), String> {
        let status = unsafe {
            RegDeleteKeyValueW(
                HKEY_CURRENT_USER,
                &HSTRING::from(key),
                &HSTRING::from(VALUE),
            )
        };
        match status {
            ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
            e => Err(format!("Removing from the registry failed: {e:?}")),
        }
    }

    #[cfg(test)]
    pub fn delete_tree(key: &str) {
        use windows::core::PCWSTR;
        use windows::Win32::System::Registry::{RegDeleteKeyW, RegDeleteTreeW};
        let name = HSTRING::from(key);
        let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(name.as_ptr())) };
        // Deletes the shared parent only once no other test key is under it.
        let parent = HSTRING::from(r"Software\AnyLeapTest");
        let _ = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(parent.as_ptr())) };
    }
}

#[cfg(not(windows))]
mod registry {
    pub fn read_string(_key: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
    pub fn read_binary(_key: &str) -> Result<Option<Vec<u8>>, String> {
        Ok(None)
    }
    pub fn write_string(_key: &str, _value: &str) -> Result<(), String> {
        Err("Start with Windows needs Windows".to_string())
    }
    pub fn delete_value(_key: &str) -> Result<(), String> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = r"C:\Users\A B\AppData\Local\AnyLeap\anyleap.exe";

    #[test]
    fn the_command_line_quotes_the_path_and_carries_the_flag() {
        assert_eq!(
            command_line(EXE),
            r#""C:\Users\A B\AppData\Local\AnyLeap\anyleap.exe" --autostart"#
        );
    }

    #[test]
    fn an_entry_is_compared_by_its_quoted_path_without_case() {
        assert!(points_to(&command_line(EXE), &EXE.to_uppercase()));
        assert!(!points_to(&command_line(r"D:\old\anyleap.exe"), EXE));
        assert!(!points_to("anyleap.exe --autostart", EXE));
        assert_eq!(target_of(&command_line(EXE)), Some(EXE));
        assert_eq!(target_of("no quotes"), None);
    }

    #[test]
    fn an_odd_first_byte_means_windows_turned_it_off() {
        assert!(!disabled_by_windows(None));
        assert!(!disabled_by_windows(Some(&[])));
        assert!(!disabled_by_windows(Some(&[2, 0, 0, 0])));
        assert!(!disabled_by_windows(Some(&[6, 0, 0, 0])));
        assert!(disabled_by_windows(Some(&[3, 0, 0, 0])));
        assert!(disabled_by_windows(Some(&[7, 0, 0, 0])));
    }

    #[test]
    fn only_a_release_build_takes_over_an_old_path() {
        let old = command_line(r"D:\old\anyleap.exe");
        // An installed copy takes it over; a portable one only when the old exe is gone.
        assert!(should_correct(&old, EXE, false, true, true));
        assert!(should_correct(&old, EXE, false, false, false));
        assert!(!should_correct(&old, EXE, false, false, true));
        assert!(!should_correct(&old, EXE, true, true, false));
        assert!(!should_correct(&command_line(EXE), EXE, false, true, true));
    }

    /// Keys of this test's own, removed again when it ends.
    #[cfg(windows)]
    struct TestKeys(Keys, String);

    #[cfg(windows)]
    impl TestKeys {
        fn new(name: &str) -> Self {
            let root = format!(r"Software\AnyLeapTest\{}-{name}", std::process::id());
            let keys = Keys {
                run: format!(r"{root}\Run"),
                approved: format!(r"{root}\Approved"),
            };
            Self(keys, root)
        }
    }

    #[cfg(windows)]
    impl Drop for TestKeys {
        fn drop(&mut self) {
            registry::delete_tree(&self.1);
        }
    }

    #[cfg(windows)]
    #[test]
    fn the_entry_is_written_read_and_removed() {
        let t = TestKeys::new("set");
        assert_eq!(state(&t.0, EXE).unwrap(), State::default());

        set(&t.0, EXE, true).unwrap();
        assert!(state(&t.0, EXE).unwrap().enabled);
        assert!(!state(&t.0, r"D:\other\anyleap.exe").unwrap().enabled);

        set(&t.0, EXE, false).unwrap();
        assert_eq!(state(&t.0, EXE).unwrap(), State::default());
        set(&t.0, EXE, false).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn windows_turning_it_off_is_reported_and_switching_on_clears_it() {
        let t = TestKeys::new("approved");
        set(&t.0, EXE, true).unwrap();
        registry::write_binary(&t.0.approved, &[3, 0, 0, 0]).unwrap();
        assert_eq!(
            state(&t.0, EXE).unwrap(),
            State {
                enabled: true,
                disabled_by_windows: true
            }
        );

        set(&t.0, EXE, true).unwrap();
        assert!(!state(&t.0, EXE).unwrap().disabled_by_windows);
    }

    #[cfg(windows)]
    #[test]
    fn a_start_corrects_an_existing_entry_only() {
        let t = TestKeys::new("correct");
        correct(&t.0, EXE, false, true).unwrap();
        assert!(!state(&t.0, EXE).unwrap().enabled);

        set(&t.0, r"D:\gone\anyleap.exe", true).unwrap();
        registry::write_binary(&t.0.approved, &[3, 0, 0, 0]).unwrap();
        correct(&t.0, EXE, false, true).unwrap();
        let now = state(&t.0, EXE).unwrap();
        assert!(now.enabled && now.disabled_by_windows);
    }

    #[test]
    fn a_marker_for_showing_the_window_is_used_once() {
        let dir = crate::test_dir::TempDir::new("autostart-marker");
        assert!(!take_show_marker(dir.path()));
        leave_show_marker(dir.path()).unwrap();
        assert!(take_show_marker(dir.path()));
        assert!(!take_show_marker(dir.path()));
    }

    #[test]
    fn only_the_flag_starts_hidden() {
        assert!(has_flag(&["anyleap.exe".into(), FLAG.into()]));
        assert!(!has_flag(&["anyleap.exe".into()]));
    }
}
