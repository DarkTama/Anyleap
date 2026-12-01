//! Native Windows 11 Media Foundation virtual camera lifecycle & registration (`SPEC-32`).

#[cfg(windows)]
pub mod mf_decoder;
#[cfg(windows)]
pub mod pipeline;
pub mod scrcpy_stream;
#[cfg(windows)]
mod win11;

use serde::Serialize;
use tauri::{AppHandle, Manager};

use crate::commands::CameraSettings;
#[cfg(not(windows))]
use crate::commands::SessionInfo;

pub const WIN11_MIN_BUILD: u32 = 22000;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct VcamStatus {
    pub supported: bool,
    pub registered: bool,
    pub active: bool,
    pub in_use: bool,
    pub consumer_count: u32,
    pub state: String,
    pub dll_path: Option<String>,
}

/// Returns `true` when the Windows build number supports `MFCreateVirtualCamera` (22000+).
pub const fn is_build_supported(build: u32) -> bool {
    build >= WIN11_MIN_BUILD
}

/// Builds the elevated PowerShell script that provisions `%ProgramData%\AnyLeap\vcam`,
/// rename-swaps a locked `anyleap_vcam.dll` if needed, and registers `HKLM\...\InprocServer32`.
pub fn build_register_ps_script(src_dll: &str, dst_dir: &str, clsid: &str) -> String {
    let src = src_dll.replace('\'', "''");
    let dir = dst_dir.replace('\'', "''");
    let clsid_esc = clsid.replace('\'', "''");
    format!(
        r#"$ErrorActionPreference = 'Stop'
$dir = '{dir}'
$src = '{src}'
$dst = Join-Path $dir 'anyleap_vcam.dll'
$old = Join-Path $dir 'anyleap_vcam.old'
New-Item -ItemType Directory -Force -Path $dir | Out-Null
& icacls $dir /grant '*S-1-5-19:(OI)(CI)(RX)' '*S-1-15-2-1:(OI)(CI)(RX)' '*S-1-5-32-545:(OI)(CI)(RX)' | Out-Null
if (Test-Path $old) {{ Remove-Item -Force $old -ErrorAction SilentlyContinue }}
if (Test-Path $dst) {{
  try {{ Remove-Item -Force $dst }} catch {{
    Move-Item -Force $dst $old
  }}
}}
Copy-Item -Force $src $dst
& icacls $dst /grant '*S-1-5-19:(RX)' '*S-1-15-2-1:(RX)' '*S-1-5-32-545:(RX)' | Out-Null
$regPath = 'Registry::HKEY_LOCAL_MACHINE\SOFTWARE\Classes\CLSID\{clsid_esc}\InprocServer32'
New-Item -Path $regPath -Force | Out-Null
Set-ItemProperty -Path $regPath -Name '(default)' -Value $dst
Set-ItemProperty -Path $regPath -Name 'ThreadingModel' -Value 'Both'
"#
    )
}

/// Builds the elevated PowerShell script that unregisters `HKLM` CLSID and removes `%ProgramData%\AnyLeap\vcam`.
pub fn build_unregister_ps_script(dst_dir: &str, clsid: &str) -> String {
    let dir = dst_dir.replace('\'', "''");
    let clsid_esc = clsid.replace('\'', "''");
    format!(
        r#"$ErrorActionPreference = 'SilentlyContinue'
$clsidPath = 'Registry::HKEY_LOCAL_MACHINE\SOFTWARE\Classes\CLSID\{clsid_esc}'
if (Test-Path $clsidPath) {{ Remove-Item -Path $clsidPath -Recurse -Force }}
$dir = '{dir}'
if (Test-Path $dir) {{ Remove-Item -Path $dir -Recurse -Force }}
"#
    )
}

#[cfg(windows)]
pub use win11::VcamState;

#[cfg(not(windows))]
#[derive(Default)]
pub struct VcamState;

/// Pure decision helper: native virtual camera is used only on Win11+ when registered and enabled.
pub fn decide_native_vcam(
    supported: bool,
    registered: bool,
    virtual_camera_pref: Option<bool>,
) -> bool {
    supported && registered && virtual_camera_pref.unwrap_or(true)
}

pub fn should_use_native_vcam(settings: &CameraSettings) -> bool {
    #[cfg(windows)]
    {
        decide_native_vcam(
            win11::is_mf_vcam_supported(),
            win11::is_vcam_registered(),
            settings.virtual_camera,
        )
    }
    #[cfg(not(windows))]
    {
        let _ = settings;
        false
    }
}

#[cfg(not(windows))]
impl VcamState {
    pub fn status(&self) -> VcamStatus {
        VcamStatus {
            supported: false,
            registered: false,
            active: false,
            in_use: false,
            consumer_count: 0,
            state: "unsupported".to_string(),
            dll_path: None,
        }
    }

    pub fn active_session_info(&self) -> Option<SessionInfo> {
        None
    }

    pub fn stop_if_session(&self, _session_id: &str) -> bool {
        false
    }

    pub fn handle_shortcut(&self, _serial: &str, _action: &str) -> Option<Result<(), String>> {
        None
    }

    pub fn set_mirror_horizontal(&self, _enabled: bool) {}

    pub fn stop(&self) {}
}

#[tauri::command]
pub fn get_vcam_status(app: AppHandle) -> VcamStatus {
    app.state::<VcamState>().status()
}

#[tauri::command]
pub fn register_vcam(app: AppHandle) -> Result<VcamStatus, String> {
    #[cfg(windows)]
    {
        win11::register_vcam(&app)?;
        Ok(app.state::<VcamState>().status())
    }
    #[cfg(not(windows))]
    {
        let _ = app;
        Err("Native virtual camera is only supported on Windows 11".to_string())
    }
}

#[tauri::command]
pub fn unregister_vcam(app: AppHandle) -> Result<VcamStatus, String> {
    #[cfg(windows)]
    {
        app.state::<VcamState>().stop();
        win11::unregister_vcam()?;
        Ok(app.state::<VcamState>().status())
    }
    #[cfg(not(windows))]
    {
        let _ = app;
        Err("Native virtual camera is only supported on Windows 11".to_string())
    }
}

#[tauri::command]
pub fn start_vcam_test(app: AppHandle) -> Result<VcamStatus, String> {
    #[cfg(windows)]
    {
        app.state::<VcamState>().start_test_camera()
    }
    #[cfg(not(windows))]
    {
        let _ = app;
        Err("Native virtual camera is only supported on Windows 11".to_string())
    }
}

#[tauri::command]
pub fn stop_vcam(app: AppHandle) -> VcamStatus {
    let state = app.state::<VcamState>();
    state.stop();
    state.status()
}

#[tauri::command]
pub fn set_vcam_mirror(app: AppHandle, enabled: bool) -> Result<(), String> {
    app.state::<VcamState>().set_mirror_horizontal(enabled);
    Ok(())
}

pub fn on_app_exit(app: &AppHandle) {
    if let Some(state) = app.try_state::<VcamState>() {
        state.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn win11_build_gate_checks_22000() {
        assert!(!is_build_supported(19045));
        assert!(!is_build_supported(21999));
        assert!(is_build_supported(22000));
        assert!(is_build_supported(26100));
    }

    #[test]
    fn vcam_status_serializes_camel_case() {
        let status = VcamStatus {
            supported: true,
            registered: false,
            active: false,
            in_use: false,
            consumer_count: 0,
            state: "stopped".to_string(),
            dll_path: None,
        };
        let json = serde_json::to_string(&status).unwrap();
        assert!(json.contains("\"consumerCount\":0"));
        assert!(json.contains("\"inUse\":false"));
        assert!(json.contains("\"dllPath\":null"));
    }

    #[test]
    fn register_and_unregister_scripts_reference_expected_paths() {
        let reg = build_register_ps_script(
            r"C:\Users\Test\AppData\Local\AnyLeap\vcam\anyleap_vcam.dll",
            r"C:\ProgramData\AnyLeap\vcam",
            "{B8F5C21D-6E3B-4A9F-8D42-9C3F5E2A9B10}",
        );
        assert!(reg.contains("S-1-5-19"));
        assert!(reg.contains("S-1-15-2-1"));
        assert!(reg.contains("anyleap_vcam.old"));
        assert!(reg.contains("ThreadingModel"));

        let unreg = build_unregister_ps_script(
            r"C:\ProgramData\AnyLeap\vcam",
            "{B8F5C21D-6E3B-4A9F-8D42-9C3F5E2A9B10}",
        );
        assert!(unreg.contains("HKEY_LOCAL_MACHINE"));
        assert!(unreg.contains("Remove-Item"));
    }

    #[test]
    fn native_vcam_selection_respects_win11_registration_and_pref() {
        assert!(!decide_native_vcam(false, true, Some(true)));
        assert!(!decide_native_vcam(true, false, Some(true)));
        assert!(!decide_native_vcam(true, true, Some(false)));
        assert!(decide_native_vcam(true, true, None));
        assert!(decide_native_vcam(true, true, Some(true)));
    }
}
