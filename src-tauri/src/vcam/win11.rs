//! Windows 11 `MFCreateVirtualCamera`, `HKLM` registration helper, and test-card feeder.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyleap_vcam_ipc::win_ipc::{now_100ns, to_wide_null, SharedFrameWriter, TelemetryHost};
use anyleap_vcam_ipc::{
    nv12_frame_size, render_test_card_nv12, FitMode, SharedFrameState, DEFAULT_FPS, DEFAULT_HEIGHT,
    DEFAULT_WIDTH, VCAM_CLSID_STR, VCAM_DIR, VCAM_FRIENDLY_NAME,
};
use tauri::{AppHandle, Emitter, Manager};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Media::MediaFoundation::{
    IMFActivate, IMFVirtualCamera, MFCreateAttributes, MFCreateVirtualCamera, MFEnumDeviceSources,
    MFShutdown, MFStartup, MFVirtualCameraAccess_CurrentUser, MFVirtualCameraLifetime_Session,
    MFVirtualCameraType_SoftwareCameraSource, MFSTARTUP_FULL, MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID, MF_VERSION,
};
use windows::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_MULTITHREADED,
};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
use windows::Win32::UI::Shell::ShellExecuteExW;
use windows::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

use crate::commands::{CameraSettings, SessionInfo};

use super::pipeline::LiveVcamSession;
use super::{
    build_register_ps_script, build_unregister_ps_script, is_build_supported, CameraSource,
    VcamStatus,
};

#[repr(C)]
struct OsVersionInfoExW {
    os_version_info_size: u32,
    major_version: u32,
    minor_version: u32,
    build_number: u32,
    platform_id: u32,
    sz_csd_version: [u16; 128],
    service_pack_major: u16,
    service_pack_minor: u16,
    suite_mask: u16,
    product_type: u8,
    reserved: u8,
}

#[link(name = "ntdll")]
extern "system" {
    fn RtlGetVersion(lpVersionInformation: *mut OsVersionInfoExW) -> i32;
}

pub fn windows_build_number() -> u32 {
    let mut info = OsVersionInfoExW {
        os_version_info_size: std::mem::size_of::<OsVersionInfoExW>() as u32,
        major_version: 0,
        minor_version: 0,
        build_number: 0,
        platform_id: 0,
        sz_csd_version: [0; 128],
        service_pack_major: 0,
        service_pack_minor: 0,
        suite_mask: 0,
        product_type: 0,
        reserved: 0,
    };
    let status = unsafe { RtlGetVersion(&mut info) };
    if status == 0 {
        info.build_number
    } else {
        0
    }
}

pub fn is_mf_vcam_supported() -> bool {
    is_build_supported(windows_build_number())
}

pub fn registered_dll_path() -> Option<String> {
    let subkey = format!(r"SOFTWARE\Classes\CLSID\{VCAM_CLSID_STR}\InprocServer32");
    let subkey_w = to_wide_null(&subkey);
    let mut size_bytes = 0u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey_w.as_ptr()),
            PCWSTR::null(),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size_bytes),
        )
    };
    if status.is_err() || size_bytes < 2 {
        return None;
    }
    let mut buf = vec![0u16; (size_bytes as usize) / 2 + 1];
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey_w.as_ptr()),
            PCWSTR::null(),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut size_bytes),
        )
    };
    if status.is_err() {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let path = String::from_utf16_lossy(&buf[..len]);
    if path.is_empty() {
        None
    } else {
        Some(path)
    }
}

pub fn is_vcam_registered() -> bool {
    registered_dll_path()
        .map(|p| Path::new(&p).exists())
        .unwrap_or(false)
}

/// Probes Windows Media Foundation (`MFEnumDeviceSources`) to check whether
/// `"AnyLeap Camera"` is currently visible to Windows video-call / browser apps.
pub fn probe_vcam_enumerable() -> bool {
    unsafe {
        let co_ok = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        if MFStartup(MF_VERSION, MFSTARTUP_FULL).is_err() {
            if co_ok {
                CoUninitialize();
            }
            return false;
        }
        let mut found = false;
        let mut attrs = None;
        if MFCreateAttributes(&mut attrs, 1).is_ok() {
            if let Some(attrs) = attrs {
                if attrs
                    .SetGUID(
                        &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
                        &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
                    )
                    .is_ok()
                {
                    let mut raw_ptr: *mut Option<IMFActivate> = std::ptr::null_mut();
                    let mut count = 0u32;
                    if MFEnumDeviceSources(&attrs, &mut raw_ptr, &mut count).is_ok()
                        && !raw_ptr.is_null()
                    {
                        let slice = std::slice::from_raw_parts(raw_ptr, count as usize);
                        for act in slice.iter().flatten() {
                            let mut pwstr = PWSTR::null();
                            let mut len = 0u32;
                            if act
                                .GetAllocatedString(
                                    &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME,
                                    &mut pwstr,
                                    &mut len,
                                )
                                .is_ok()
                                && !pwstr.0.is_null()
                            {
                                let name = String::from_utf16_lossy(std::slice::from_raw_parts(
                                    pwstr.0,
                                    len as usize,
                                ));
                                CoTaskMemFree(Some(pwstr.0 as *const _));
                                // Windows appends " (Windows Virtual Camera)" to the name.
                                if name.starts_with(VCAM_FRIENDLY_NAME) {
                                    found = true;
                                }
                            }
                        }
                        CoTaskMemFree(Some(raw_ptr as *const _));
                    }
                }
            }
        }
        let _ = MFShutdown();
        if co_ok {
            CoUninitialize();
        }
        found
    }
}

fn resolve_bundled_vcam_dll(app: &AppHandle) -> Result<PathBuf, String> {
    let mut candidates = Vec::new();
    if let Ok(res_dir) = app.path().resource_dir() {
        candidates.push(res_dir.join("vcam").join("anyleap_vcam.dll"));
        candidates.push(res_dir.join("anyleap_vcam.dll"));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            candidates.push(parent.join("vcam").join("anyleap_vcam.dll"));
            candidates.push(parent.join("anyleap_vcam.dll"));
        }
    }
    // Dev-mode fallback inside Cargo workspace `target/{debug,release}`.
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    if let Some(root) = manifest_dir.parent() {
        candidates.push(root.join("target").join("release").join("anyleap_vcam.dll"));
        candidates.push(root.join("target").join("debug").join("anyleap_vcam.dll"));
    }

    candidates
        .into_iter()
        .find(|p| p.exists())
        .ok_or_else(|| "Bundled anyleap_vcam.dll was not found".to_string())
}

fn run_elevated_powershell(script: &str) -> Result<(), String> {
    let tmp_path = std::env::temp_dir().join(format!("anyleap-vcam-{}.ps1", std::process::id()));
    std::fs::write(&tmp_path, script)
        .map_err(|e| format!("Failed to write temporary setup script: {e}"))?;

    let verb = to_wide_null("runas");
    let exe = to_wide_null("powershell.exe");
    let params = format!(
        "-NoProfile -ExecutionPolicy Bypass -File \"{}\"",
        tmp_path.display()
    );
    let params_w = to_wide_null(&params);

    let mut sei = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: PCWSTR(params_w.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };

    let launch_res = unsafe { ShellExecuteExW(&mut sei) };
    if let Err(e) = launch_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!("UAC elevation declined or failed: {e:?}"));
    }

    if !sei.hProcess.is_invalid() && !sei.hProcess.0.is_null() {
        unsafe {
            let _ = windows::Win32::System::Threading::WaitForSingleObject(sei.hProcess, 30_000);
            let mut exit_code = 1u32;
            let _ =
                windows::Win32::System::Threading::GetExitCodeProcess(sei.hProcess, &mut exit_code);
            let _ = windows::Win32::Foundation::CloseHandle(sei.hProcess);
            let _ = std::fs::remove_file(&tmp_path);
            if exit_code != 0 {
                return Err(format!(
                    "Elevated registration exited with code {exit_code}"
                ));
            }
        }
    } else {
        let _ = std::fs::remove_file(&tmp_path);
    }
    Ok(())
}

pub fn register_vcam(app: &AppHandle) -> Result<(), String> {
    if !is_mf_vcam_supported() {
        return Err("Windows 11 (build 22000+) is required for native virtual camera".to_string());
    }
    let src_dll = resolve_bundled_vcam_dll(app)?;
    let script = build_register_ps_script(&src_dll.to_string_lossy(), VCAM_DIR, VCAM_CLSID_STR);
    run_elevated_powershell(&script)?;
    if !is_vcam_registered() {
        return Err("Virtual camera registration did not complete".to_string());
    }
    Ok(())
}

pub fn unregister_vcam() -> Result<(), String> {
    if registered_dll_path().is_none() && !Path::new(VCAM_DIR).exists() {
        return Ok(());
    }
    let script = build_unregister_ps_script(VCAM_DIR, VCAM_CLSID_STR);
    run_elevated_powershell(&script)
}

struct ActiveTestSession {
    vcam: SendVirtualCamera,
    telemetry: TelemetryHost,
    stop_flag: Arc<AtomicBool>,
    feeder: Option<JoinHandle<()>>,
}

struct SendVirtualCamera(IMFVirtualCamera);
unsafe impl Send for SendVirtualCamera {}
unsafe impl Sync for SendVirtualCamera {}

enum ActiveVcamKind {
    Test(ActiveTestSession),
    Live(Box<LiveVcamSession>),
}

#[derive(Default)]
pub struct VcamState {
    session: Mutex<Option<ActiveVcamKind>>,
    /// Why the last session ended by itself, until the next start or stop.
    ended: Mutex<Option<String>>,
}

impl VcamState {
    pub fn status(&self) -> VcamStatus {
        let supported = is_mf_vcam_supported();
        let dll_path = registered_dll_path();
        let registered = dll_path
            .as_deref()
            .map(|p| Path::new(p).exists())
            .unwrap_or(false);

        let guard = self.session.lock().unwrap();
        match *guard {
            Some(ActiveVcamKind::Test(ref active)) => {
                let consumer_count = active
                    .telemetry
                    .snapshot()
                    .map(|s| s.consumer_count)
                    .unwrap_or(0);
                VcamStatus {
                    supported,
                    registered,
                    active: true,
                    enumerable: probe_vcam_enumerable(),
                    in_use: consumer_count > 0,
                    paused: false,
                    consumer_count,
                    state: "test".to_string(),
                    last_error: None,
                    dll_path,
                }
            }
            Some(ActiveVcamKind::Live(ref live)) => {
                let consumer_count = live.consumer_count();
                VcamStatus {
                    supported,
                    registered,
                    active: true,
                    enumerable: probe_vcam_enumerable(),
                    in_use: consumer_count > 0,
                    paused: live.is_paused(),
                    consumer_count,
                    state: live.state_str(),
                    last_error: live.last_error(),
                    dll_path,
                }
            }
            None => VcamStatus {
                supported,
                registered,
                active: false,
                enumerable: false,
                in_use: false,
                paused: false,
                consumer_count: 0,
                state: if supported { "stopped" } else { "unsupported" }.to_string(),
                last_error: self.ended.lock().unwrap().clone(),
                dll_path,
            },
        }
    }

    pub fn start_live_camera(
        &self,
        app: &AppHandle,
        source: CameraSource,
        serial: &str,
        settings: &CameraSettings,
    ) -> Result<SessionInfo, String> {
        if !is_mf_vcam_supported() {
            return Err("Windows 11 (build 22000+) is required".to_string());
        }
        if !is_vcam_registered() {
            return Err(match source {
                CameraSource::Adb => "Virtual camera is not registered yet".to_string(),
                CameraSource::Link { .. } => {
                    "Set up the virtual camera in Camera Studio first, then press Start Camera."
                        .to_string()
                }
            });
        }
        let old = self.session.lock().unwrap().take();
        if let Some(ActiveVcamKind::Live(ref live)) = old {
            live.replaced_by(&source);
        }
        // Joined with the lock free.
        shut_down(old);
        *self.ended.lock().unwrap() = None;

        let session_id = format!("vcam-{}", uuid::Uuid::new_v4());
        // Held until the session is in place, so that one that ends at once is found.
        // Nothing in `start` waits for a phone.
        let mut guard = self.session.lock().unwrap();
        let live = LiveVcamSession::start(app, source, serial, settings, session_id.clone())?;
        let started_at = live.started_at;
        let raced = guard.replace(ActiveVcamKind::Live(Box::new(live)));

        let info = SessionInfo {
            id: session_id,
            serial: serial.to_string(),
            pid: std::process::id(),
            started_at,
            mode: "camera".to_string(),
            recording_path: None,
            turn_screen_off: false,
        };
        let _ = app.emit("session-started", &info);
        drop(guard);
        shut_down(raced);
        Ok(info)
    }

    pub fn active_session_info(&self) -> Option<SessionInfo> {
        let guard = self.session.lock().unwrap();
        if let Some(ActiveVcamKind::Live(ref live)) = *guard {
            Some(SessionInfo {
                id: live.session_id.clone(),
                serial: live.serial.clone(),
                pid: std::process::id(),
                started_at: live.started_at,
                mode: "camera".to_string(),
                recording_path: None,
                turn_screen_off: false,
            })
        } else {
            None
        }
    }

    /// A link session that is over by itself: refused, or stopped on the phone.
    pub(super) fn finish(&self, app: &AppHandle, session_id: &str, why: &str) {
        let mut guard = self.session.lock().unwrap();
        let mine = matches!(
            *guard,
            Some(ActiveVcamKind::Live(ref live)) if live.session_id == session_id
        );
        let Some(ActiveVcamKind::Live(live)) = mine.then(|| guard.take()).flatten() else {
            return;
        };
        *self.ended.lock().unwrap() = Some(why.to_string());
        drop(guard);
        let info = SessionInfo {
            id: live.session_id.clone(),
            serial: live.serial.clone(),
            pid: std::process::id(),
            started_at: live.started_at,
            mode: "camera".to_string(),
            recording_path: None,
            turn_screen_off: false,
        };
        // This thread has no COM of its own yet, and stopping leaves it.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        drop(live);
        let _ = app.emit(
            "session-exited",
            serde_json::json!({
                "id": info.id,
                "serial": info.serial,
                "code": 1,
                "signal": null,
                "last_error": why
            }),
        );
        crate::activity::session_ended(app, &info, crate::activity::End::Died(why));
    }

    pub fn stop_if_session(&self, app: &AppHandle, session_id: &str) -> bool {
        let mut guard = self.session.lock().unwrap();
        let matches = matches!(
            *guard,
            Some(ActiveVcamKind::Live(ref live)) if live.session_id == session_id
        );
        if !matches {
            return false;
        }
        if let Some(ActiveVcamKind::Live(mut live)) = guard.take() {
            let sid = live.session_id.clone();
            let serial = live.serial.clone();
            let info = SessionInfo {
                id: sid.clone(),
                serial: serial.clone(),
                pid: std::process::id(),
                started_at: live.started_at,
                mode: "camera".to_string(),
                recording_path: None,
                turn_screen_off: false,
            };
            drop(guard);
            live.stop();
            let _ = app.emit(
                "session-exited",
                serde_json::json!({
                    "id": sid,
                    "serial": serial,
                    "code": 0,
                    "signal": null
                }),
            );
            crate::activity::session_ended(app, &info, crate::activity::End::Stopped);
        }
        true
    }

    pub fn handle_shortcut(&self, serial: &str, action: &str) -> Option<Result<(), String>> {
        let guard = self.session.lock().unwrap();
        let Some(ActiveVcamKind::Live(ref live)) = *guard else {
            return None;
        };
        if live.serial != serial {
            return None;
        }
        let res = match action {
            "torch_on" => {
                live.set_torch(true);
                Ok(())
            }
            "torch_off" => {
                live.set_torch(false);
                Ok(())
            }
            "zoom_in" => {
                live.zoom_in();
                Ok(())
            }
            "zoom_out" => {
                live.zoom_out();
                Ok(())
            }
            "rotate" | "rotate_cw" => {
                live.rotate_cw();
                Ok(())
            }
            "rotate_ccw" => {
                live.rotate_ccw();
                Ok(())
            }
            _ => Err(format!("unknown camera shortcut action: {action}")),
        };
        Some(res)
    }

    pub fn set_mirror_horizontal(&self, enabled: bool) {
        let guard = self.session.lock().unwrap();
        if let Some(ActiveVcamKind::Live(ref live)) = *guard {
            live.set_mirror_horizontal(enabled);
        }
    }

    pub fn set_framing(
        &self,
        rotation_deg: u16,
        mirror_horizontal: bool,
        fit_mode: FitMode,
        zoom_x: f32,
        pan_x: f32,
        pan_y: f32,
    ) {
        let guard = self.session.lock().unwrap();
        if let Some(ActiveVcamKind::Live(ref live)) = *guard {
            live.set_framing(
                rotation_deg,
                mirror_horizontal,
                fit_mode,
                zoom_x,
                pan_x,
                pan_y,
            );
        }
    }

    pub fn set_paused(&self, paused: bool) {
        let guard = self.session.lock().unwrap();
        if let Some(ActiveVcamKind::Live(ref live)) = *guard {
            live.set_paused(paused);
        }
    }

    pub fn preview_jpeg_base64(&self) -> Option<String> {
        let guard = self.session.lock().unwrap();
        if let Some(ActiveVcamKind::Live(ref live)) = *guard {
            live.snapshot_preview_jpeg_base64()
        } else {
            None
        }
    }

    pub fn update_stream_settings(&self, settings: CameraSettings) -> Result<(), String> {
        let guard = self.session.lock().unwrap();
        if let Some(ActiveVcamKind::Live(ref live)) = *guard {
            live.update_stream_settings(settings);
            Ok(())
        } else {
            Err("No live virtual camera session active".to_string())
        }
    }

    pub fn capture_photo(&self) -> Result<String, String> {
        let bytes = {
            let guard = self.session.lock().unwrap();
            let Some(ActiveVcamKind::Live(ref live)) = *guard else {
                return Err("Start Camera Studio before capturing a photo".to_string());
            };
            live.snapshot_preview_jpeg_bytes(95)?
        };
        let dir = crate::transfer_paths::resolve_configured_receive_dir();
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("Failed to create AnyLeap folder {}: {e}", dir.display()))?;
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let dest =
            crate::transfer_paths::unique_dest_path(&dir, &format!("AnyLeap_Camera_{secs}.jpg"));
        std::fs::write(&dest, &bytes)
            .map_err(|e| format!("Failed to write photo {}: {e}", dest.display()))?;
        Ok(dest.to_string_lossy().to_string())
    }

    pub fn start_test_camera(&self) -> Result<VcamStatus, String> {
        if !is_mf_vcam_supported() {
            return Err("Windows 11 (build 22000+) is required".to_string());
        }
        if !is_vcam_registered() {
            return Err("Virtual camera is not registered yet".to_string());
        }
        self.stop();

        std::fs::create_dir_all(VCAM_DIR)
            .map_err(|e| format!("Failed to prepare {VCAM_DIR}: {e}"))?;

        let mut writer = SharedFrameWriter::create(DEFAULT_WIDTH, DEFAULT_HEIGHT, DEFAULT_FPS)?;
        let telemetry = TelemetryHost::create()?;

        let vcam = unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_FULL)
                .map_err(|e| format!("MFStartup failed: {e:?}"))?;
            let friendly_w = to_wide_null(VCAM_FRIENDLY_NAME);
            let clsid_w = to_wide_null(VCAM_CLSID_STR);
            let cam = MFCreateVirtualCamera(
                MFVirtualCameraType_SoftwareCameraSource,
                MFVirtualCameraLifetime_Session,
                MFVirtualCameraAccess_CurrentUser,
                PCWSTR(friendly_w.as_ptr()),
                PCWSTR(clsid_w.as_ptr()),
                None,
            )
            .map_err(|e| format!("MFCreateVirtualCamera failed: {e:?}"))?;
            cam.Start(None)
                .map_err(|e| format!("IMFVirtualCamera::Start failed: {e:?}"))?;
            cam
        };

        let stop_flag = Arc::new(AtomicBool::new(false));
        let feeder_stop = Arc::clone(&stop_flag);
        let feeder = std::thread::spawn(move || {
            let mut buf = vec![0u8; nv12_frame_size(DEFAULT_WIDTH, DEFAULT_HEIGHT)];
            let mut seq = 0u64;
            let interval = Duration::from_nanos(1_000_000_000 / DEFAULT_FPS as u64);
            let mut next_tick = Instant::now();
            while !feeder_stop.load(Ordering::Acquire) {
                seq = seq.wrapping_add(1);
                render_test_card_nv12(&mut buf, DEFAULT_WIDTH, DEFAULT_HEIGHT, seq);
                let _ = writer.write_frame(&buf, seq, now_100ns(), SharedFrameState::Streaming);
                next_tick += interval;
                let now = Instant::now();
                if next_tick > now {
                    std::thread::sleep(next_tick - now);
                } else {
                    next_tick = now;
                }
            }
        });

        *self.session.lock().unwrap() = Some(ActiveVcamKind::Test(ActiveTestSession {
            vcam: SendVirtualCamera(vcam),
            telemetry,
            stop_flag,
            feeder: Some(feeder),
        }));

        Ok(self.status())
    }

    pub fn stop(&self) {
        let active = self.session.lock().unwrap().take();
        *self.ended.lock().unwrap() = None;
        shut_down(active);
    }
}

/// Stops a session taken out of the state; never with the state's lock held.
fn shut_down(active: Option<ActiveVcamKind>) {
    match active {
        Some(ActiveVcamKind::Test(mut session)) => {
            session.stop_flag.store(true, Ordering::Release);
            if let Some(handle) = session.feeder.take() {
                let _ = handle.join();
            }
            unsafe {
                let _ = session.vcam.0.Stop();
                let _ = session.vcam.0.Shutdown();
                drop(session.vcam);
                let _ = MFShutdown();
                CoUninitialize();
            }
        }
        Some(ActiveVcamKind::Live(mut live)) => {
            live.stop();
        }
        None => {}
    }
}
