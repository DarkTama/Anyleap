//! Native Windows 11 Media Foundation virtual camera lifecycle & registration (`SPEC-32`).

#[cfg(windows)]
pub mod link_stream;
#[cfg(windows)]
pub mod mf_decoder;
#[cfg(windows)]
pub mod pipeline;
pub mod preview;
pub mod scrcpy_stream;
#[cfg(windows)]
mod win11;

use serde::Serialize;
use std::time::Instant;
use tauri::{AppHandle, Manager};

use crate::commands::CameraSettings;
#[cfg(not(windows))]
use crate::commands::SessionInfo;
use crate::device_identity::DeviceInfo;
use crate::phone_link::linking::{companion_serial, SERIAL_PREFIX};
use crate::phone_link::server::VideoRefusal;
use anyleap_proto::video::CameraWant;

pub const WIN11_MIN_BUILD: u32 = 22000;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct VcamStatus {
    pub supported: bool,
    pub registered: bool,
    pub active: bool,
    pub enumerable: bool,
    pub in_use: bool,
    pub paused: bool,
    pub consumer_count: u32,
    pub state: String,
    /// Set when the phone records slower than it was asked to (SPEC-42).
    pub lowered_fps: Option<u32>,
    pub last_error: Option<String>,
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
Stop-Service -Name FrameServer -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 300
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
Start-Service -Name FrameServer -ErrorAction SilentlyContinue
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
            enumerable: false,
            in_use: false,
            paused: false,
            consumer_count: 0,
            state: "unsupported".to_string(),
            lowered_fps: None,
            last_error: None,
            dll_path: None,
        }
    }

    pub fn active_session_info(&self) -> Option<SessionInfo> {
        None
    }

    pub fn stop_if_session(&self, _app: &AppHandle, _session_id: &str) -> bool {
        false
    }

    pub fn handle_shortcut(&self, _serial: &str, _action: &str) -> Option<Result<(), String>> {
        None
    }

    pub fn set_mirror_horizontal(&self, _enabled: bool) {}

    pub fn set_framing(
        &self,
        _rotation_deg: u16,
        _mirror_horizontal: bool,
        _fit_mode: anyleap_vcam_ipc::FitMode,
        _zoom_x: f32,
        _pan_x: f32,
        _pan_y: f32,
    ) {
    }

    pub fn set_paused(&self, _paused: bool) {}

    pub fn stop(&self) {}
}

/// Where a camera start goes, decided from the device list at each start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CameraRoad {
    Adb { serial: String },
    Link { device_id: String },
    Nothing { old_companion: bool },
}

pub fn choose_camera_road(serial: &str, devices: &[DeviceInfo]) -> CameraRoad {
    let listed = devices.iter().find(|d| {
        let stand_in = d.companion.as_ref();
        stand_in.is_some_and(|c| companion_serial(&c.device_id) == serial)
            || [Some(&d.serial), d.hw_serial.as_ref()]
                .into_iter()
                .chain([d.transports.usb.as_ref(), d.transports.wifi.as_ref()])
                .any(|s| s.is_some_and(|s| s == serial))
    });
    let adb = |serial: &str| CameraRoad::Adb {
        serial: serial.to_string(),
    };
    let nothing = |old_companion| CameraRoad::Nothing { old_companion };
    let stand_in = serial.starts_with(SERIAL_PREFIX);
    match listed.and_then(|d| Some((d, d.companion.as_ref()?))) {
        // Adb reaches it now: today's path, under the serial adb knows.
        Some((d, _)) if d.state == "device" => {
            let known = [
                Some(&d.serial),
                d.transports.usb.as_ref(),
                d.transports.wifi.as_ref(),
            ];
            let adbs = known.into_iter().any(|s| s.is_some_and(|s| s == serial));
            adb(if adbs { serial } else { &d.serial })
        }
        Some((_, c)) if c.camera => CameraRoad::Link {
            device_id: c.device_id.clone(),
        },
        Some((_, c)) if c.connected => nothing(true),
        _ if stand_in => nothing(false),
        // No Companion to go by: left to adb, as before.
        _ => adb(serial),
    }
}

/// What the phone is asked for over the link, held to the limits of the wire.
#[cfg_attr(not(windows), allow(dead_code))] // only the Windows pipeline streams
pub fn want_from_settings(settings: &CameraSettings, torch: bool) -> CameraWant {
    let (width, height) = settings
        .size
        .as_deref()
        .and_then(|s| s.split_once('x'))
        .and_then(|(w, h)| Some((w.trim().parse::<u32>().ok()?, h.trim().parse::<u32>().ok()?)))
        .filter(|&(w, h)| w > 0 && h > 0)
        .unwrap_or((1280, 720));
    // Scaled down, its shape kept, when it is above 1920x1080.
    let scale = (1920.0 / f64::from(width))
        .min(1080.0 / f64::from(height))
        .min(1.0);
    let side =
        |v: u32, min: u32, max: u32| ((f64::from(v) * scale).round() as u32).clamp(min, max) & !1;
    CameraWant {
        camera_id: settings
            .camera_id
            .clone()
            .filter(|id| !id.is_empty() && id.len() <= 64),
        facing: match settings.facing.as_str() {
            f @ ("front" | "back" | "external") => f.to_string(),
            _ => String::new(),
        },
        width: side(width, 160, 1920),
        height: side(height, 120, 1080),
        fps: settings.fps.filter(|&f| f > 0).unwrap_or(30).min(60),
        bit_rate: settings
            .video_bit_rate
            .filter(|&b| b > 0)
            .map(|b| b.clamp(500_000, 20_000_000)),
        torch,
    }
}

/// Whether the phone is told that the camera was stopped. A replacement on the same phone
/// keeps the phone's service, so that no new tap is needed.
#[cfg_attr(not(windows), allow(dead_code))] // only the Windows pipeline streams
pub fn tells_phone_on_stop(old: &str, replaced_by: Option<&str>) -> bool {
    replaced_by != Some(old)
}

/// Seconds to wait before the next try for a lost stream; `None`: give up. A camera in use
/// is asked for until just before the phone stops waiting, so that no new question comes up.
#[cfg_attr(not(windows), allow(dead_code))] // only the Windows pipeline streams
pub fn retry_wait(attempt: usize, since_loss: u64, busy: bool) -> Option<u64> {
    // The phone waits 60 s from the loss.
    const BUSY_UNTIL: u64 = 55;
    let listed = crate::phone_link::server::RETRY_SECS.get(attempt).copied();
    listed.or_else(|| {
        let left = BUSY_UNTIL
            .checked_sub(since_loss)
            .filter(|&l| busy && l > 0)?;
        Some(left.min(10))
    })
}

/// What ends a link session once the retries are used up; `None`: it stays for Stop.
fn retries_over(busy: bool) -> Option<&'static str> {
    busy.then(|| VideoRefusal::Busy.message())
}

/// What a link session does when its retries are used up.
#[cfg_attr(not(windows), allow(dead_code))] // only the Windows pipeline streams
#[derive(Debug, PartialEq, Eq)]
pub struct OutOfRetries {
    /// Why the session ends; `None`: it stays for Stop.
    pub final_text: Option<&'static str>,
    pub why: &'static str,
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn out_of_retries(busy: bool) -> OutOfRetries {
    // The camera another app keeps ends the session (SPEC-42); a lost link waits for Stop.
    let final_text = retries_over(busy);
    OutOfRetries {
        final_text,
        why: final_text.unwrap_or("Phone camera disconnected and did not reconnect"),
    }
}

/// The reason a session whose pictures are over ends by itself; `None`: it waits for Stop.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn ends_itself(final_text: Option<&'static str>, stopped: bool) -> Option<&'static str> {
    final_text.filter(|_| !stopped)
}

/// Whether two serials name one phone; `device_of` gives the Companion behind a serial.
pub fn same_phone(a: &str, b: &str, device_of: impl Fn(&str) -> Option<String>) -> bool {
    a == b || device_of(a).is_some_and(|id| device_of(b) == Some(id))
}

/// `same_phone` with the paired phones of this PC.
pub(crate) fn is_same_phone(app: &AppHandle, a: &str, b: &str) -> bool {
    same_phone(a, b, |serial| {
        let link = crate::phone_link::state(app).ok()?;
        link.device_of(serial)
    })
}

/// The loss of a link camera stream that no new one has made good yet.
#[cfg_attr(not(windows), allow(dead_code))] // only the Windows pipeline streams
#[derive(Default)]
pub struct Loss(Option<Instant>);

#[cfg_attr(not(windows), allow(dead_code))]
impl Loss {
    pub fn lost(&mut self) {
        self.0.get_or_insert_with(Instant::now);
    }

    pub fn made_good(&mut self) {
        self.0 = None;
    }

    /// Seconds since it, which counts as now if nothing was noted.
    pub fn seconds(&mut self) -> u64 {
        self.0.get_or_insert_with(Instant::now).elapsed().as_secs()
    }

    /// Whether the next request is the PC asking again by itself.
    pub fn marks_retry(&self, had_picture: bool) -> bool {
        had_picture && self.0.is_some()
    }
}

/// The serial of the live camera that a shortcut sent for `serial` belongs to.
pub fn shortcut_camera(
    live: Option<String>,
    serial: &str,
    device_of: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    live.filter(|camera| same_phone(camera, serial, device_of))
}

/// Where a live session takes its pictures from.
#[cfg_attr(not(windows), allow(dead_code))] // only the Windows pipeline streams
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CameraSource {
    Adb,
    Link { device_id: String },
}

/// How a link camera stream, or the request for one, ended.
#[cfg_attr(not(windows), allow(dead_code))] // only the Windows pipeline streams
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkEnd {
    Refused(VideoRefusal),
    Clean,
    Lost,
}

/// The text for the end of a link camera stream that is final; `None`: try again.
#[cfg_attr(not(windows), allow(dead_code))] // only the Windows pipeline streams
pub fn link_end_is_final(end: LinkEnd, had_picture: bool) -> Option<&'static str> {
    match end {
        // Busy after a picture: the phone took its camera for a moment.
        LinkEnd::Refused(VideoRefusal::Offline | VideoRefusal::Busy) | LinkEnd::Lost
            if had_picture =>
        {
            None
        }
        LinkEnd::Refused(why) => Some(why.message()),
        LinkEnd::Clean => Some("The camera was stopped on the phone, or another app took it."),
        LinkEnd::Lost => {
            Some("No picture came from the phone. Check the Wi-Fi, then press Start Camera again.")
        }
    }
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

#[tauri::command]
pub fn set_vcam_framing(
    app: AppHandle,
    rotation_deg: u16,
    mirror_horizontal: bool,
    fit_mode: String,
    zoom: f32,
    pan_x: f32,
    pan_y: f32,
) -> Result<(), String> {
    let mode = if fit_mode.eq_ignore_ascii_case("fit") {
        anyleap_vcam_ipc::FitMode::Fit
    } else {
        anyleap_vcam_ipc::FitMode::Fill
    };
    app.state::<VcamState>()
        .set_framing(rotation_deg, mirror_horizontal, mode, zoom, pan_x, pan_y);
    Ok(())
}

#[tauri::command]
pub fn set_vcam_paused(app: AppHandle, paused: bool) -> VcamStatus {
    let state = app.state::<VcamState>();
    state.set_paused(paused);
    state.status()
}

#[tauri::command]
pub fn capture_vcam_photo(app: AppHandle) -> Result<String, String> {
    #[cfg(windows)]
    {
        app.state::<VcamState>().capture_photo()
    }
    #[cfg(not(windows))]
    {
        let _ = app;
        Err("Virtual camera is only supported on Windows 11".to_string())
    }
}

#[tauri::command]
pub fn update_vcam_settings(
    app: AppHandle,
    settings: crate::commands::CameraSettings,
) -> Result<(), String> {
    #[cfg(windows)]
    {
        app.state::<VcamState>().update_stream_settings(settings)
    }
    #[cfg(not(windows))]
    {
        let _ = (app, settings);
        Ok(())
    }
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
            enumerable: false,
            in_use: false,
            paused: false,
            consumer_count: 0,
            state: "stopped".to_string(),
            lowered_fps: None,
            last_error: None,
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

    use crate::device_identity::DeviceTransports;
    use crate::phone_link::linking::{merge_companions, CompanionInfo, CompanionPhone};
    use crate::phone_link::store::PairedPhone;
    use anyleap_proto::video::check_want;

    fn companion(connected: bool, camera: bool) -> CompanionPhone {
        CompanionPhone {
            record: PairedPhone {
                device_id: "abc".into(),
                name: "Phone".into(),
                fingerprint: "fp".into(),
                last_address: None,
                paired_at_ms: 1,
                hw_serial: Some("HW1".into()),
                not_same: Vec::new(),
            },
            info: CompanionInfo {
                device_id: "abc".into(),
                name: "Phone".into(),
                connected,
                camera,
                ..Default::default()
            },
            model: None,
        }
    }

    fn adb(state: &str) -> DeviceInfo {
        DeviceInfo {
            serial: "USB1".into(),
            hw_serial: Some("HW1".into()),
            state: state.into(),
            transports: DeviceTransports {
                usb: Some("USB1".into()),
                wifi: None,
            },
            ..Default::default()
        }
    }

    const LINK: fn() -> CameraRoad = || CameraRoad::Link {
        device_id: "abc".into(),
    };

    fn over_adb(serial: &str) -> CameraRoad {
        CameraRoad::Adb {
            serial: serial.into(),
        }
    }

    fn road(serial: &str, adb: Vec<DeviceInfo>, phone: CompanionPhone) -> CameraRoad {
        choose_camera_road(serial, &merge_companions(adb, &[phone]))
    }

    #[test]
    fn a_phone_adb_reaches_keeps_the_adb_road() {
        assert_eq!(
            choose_camera_road("USB1", &[adb("device")]),
            over_adb("USB1")
        );
        // With the Companion connected too, under any of its names.
        for serial in ["USB1", "HW1", "companion-abc"] {
            assert_eq!(
                road(serial, vec![adb("device")], companion(true, true)),
                over_adb("USB1"),
                "{serial}"
            );
        }
        // A serial the list does not know is left to adb, as before.
        assert_eq!(
            choose_camera_road("10.0.0.2:5555", &[]),
            over_adb("10.0.0.2:5555")
        );
    }

    #[test]
    fn a_phone_without_adb_takes_the_link() {
        assert_eq!(road("companion-abc", vec![], companion(true, true)), LINK());
        // A saved phone with debugging off: its dead adb entry is not used.
        for serial in ["companion-abc", "HW1"] {
            assert_eq!(
                road(serial, vec![adb("offline")], companion(true, true)),
                LINK(),
                "{serial}"
            );
        }
        // Still listed by adb, but not usable.
        assert_eq!(
            road("USB1", vec![adb("unauthorized")], companion(true, true)),
            LINK()
        );
    }

    #[test]
    fn an_old_or_absent_companion_is_nothing() {
        let old = CameraRoad::Nothing {
            old_companion: true,
        };
        assert_eq!(road("companion-abc", vec![], companion(true, false)), old);
        let none = CameraRoad::Nothing {
            old_companion: false,
        };
        assert_eq!(road("companion-abc", vec![], companion(false, false)), none);
        assert_eq!(choose_camera_road("companion-abc", &[]), none);
    }

    fn settings() -> CameraSettings {
        serde_json::from_str(r#"{"facing":"back"}"#).unwrap()
    }

    #[test]
    fn settings_become_a_wish_within_the_limits() {
        let want = want_from_settings(&settings(), true);
        assert_eq!(
            (want.width, want.height, want.fps, want.bit_rate, want.torch),
            (1280, 720, 30, None, true)
        );
        assert_eq!((want.facing.as_str(), want.camera_id), ("back", None));

        // 4K, high speed and a huge bit rate from the adb path.
        let mut s = settings();
        s.size = Some("3840x2160".into());
        s.fps = Some(240);
        s.high_speed = true;
        s.video_bit_rate = Some(50_000_000);
        s.camera_id = Some("2".into());
        let want = want_from_settings(&s, false);
        assert_eq!((want.width, want.height, want.fps), (1920, 1080, 60));
        assert_eq!(want.bit_rate, Some(20_000_000));
        assert_eq!(want.camera_id.as_deref(), Some("2"));
        assert!(check_want(want).is_some());

        for size in ["4080x3072", "100x100", "1281x721", "", "nonsense", "0x0"] {
            let mut s = settings();
            s.size = Some(size.into());
            s.fps = Some(0);
            s.video_bit_rate = Some(1);
            s.camera_id = Some(String::new());
            s.facing = "sideways".into();
            let want = want_from_settings(&s, false);
            assert!(want.camera_id.is_none(), "{size}");
            assert!(check_want(want).is_some(), "{size}");
        }
        // The shape is kept when a size is scaled down.
        let mut s = settings();
        s.size = Some("4080x3072".into());
        let want = want_from_settings(&s, false);
        assert_eq!((want.width, want.height), (1434, 1080));
    }

    #[test]
    fn only_a_replacement_on_the_same_phone_keeps_quiet() {
        assert!(tells_phone_on_stop("abc", None));
        assert!(tells_phone_on_stop("abc", Some("def")));
        assert!(!tells_phone_on_stop("abc", Some("abc")));
    }

    #[test]
    fn a_refusal_and_a_clean_end_are_final_and_a_lost_link_is_not() {
        use VideoRefusal::*;
        for why in [TooOld, Declined, NobodyTapped, Failed] {
            for had in [false, true] {
                assert_eq!(
                    link_end_is_final(LinkEnd::Refused(why), had),
                    Some(why.message())
                );
            }
        }
        for had in [false, true] {
            let text = link_end_is_final(LinkEnd::Clean, had).unwrap();
            assert!(text.contains("stopped on the phone"), "{text}");
        }
        assert_eq!(link_end_is_final(LinkEnd::Refused(Offline), true), None);
        assert_eq!(
            link_end_is_final(LinkEnd::Refused(Offline), false),
            Some(Offline.message())
        );
        assert_eq!(link_end_is_final(LinkEnd::Lost, true), None);
        assert!(link_end_is_final(LinkEnd::Lost, false).is_some());
        // A first request finds the camera in use and ends; a retry goes on.
        assert_eq!(
            link_end_is_final(LinkEnd::Refused(Busy), false),
            Some(Busy.message())
        );
        assert_eq!(link_end_is_final(LinkEnd::Refused(Busy), true), None);
    }

    #[test]
    fn a_camera_in_use_is_asked_for_until_just_before_the_phone_gives_up() {
        for busy in [false, true] {
            let waits: Vec<_> = (0..4).map(|n| retry_wait(n, 0, busy)).collect();
            assert_eq!(waits, [Some(2), Some(5), Some(10), Some(20)]);
        }
        assert_eq!(retry_wait(4, 37, false), None);
        assert_eq!(retry_wait(4, 37, true), Some(10));
        assert_eq!(retry_wait(5, 47, true), Some(8));
        assert_eq!(retry_wait(6, 55, true), None);
    }

    #[test]
    fn a_camera_another_app_keeps_ends_the_session() {
        let busy = out_of_retries(true);
        assert_eq!(busy.final_text, Some(VideoRefusal::Busy.message()));
        assert_eq!(ends_itself(busy.final_text, false), busy.final_text);
        // The user pressed Stop meanwhile: that is what ends it.
        assert_eq!(ends_itself(busy.final_text, true), None);
        // A lost link stays as before: the user presses Stop.
        let lost = out_of_retries(false);
        assert_eq!(ends_itself(lost.final_text, false), None);
    }

    #[test]
    fn one_phone_is_known_by_its_adb_serial_and_its_companion_one() {
        let device = |serial: &str| match serial {
            "USB1" | "companion-d1" => Some("d1".to_string()),
            "USB2" => Some("d2".to_string()),
            _ => None,
        };
        assert!(same_phone("companion-d1", "USB1", device));
        assert!(same_phone("SER9", "SER9", device));
        assert!(!same_phone("companion-d1", "USB2", device));
        assert!(!same_phone("SER8", "SER9", device));
    }

    #[test]
    fn only_asking_again_after_a_picture_is_marked_as_a_retry() {
        let mut loss = Loss::default();
        assert!(!loss.marks_retry(false), "the user's start");
        // Failed before any picture: the phone may never have had the user's request.
        loss.lost();
        assert!(!loss.marks_retry(false));
        assert!(loss.marks_retry(true));
        loss.made_good();
        assert!(!loss.marks_retry(true), "a new setting while it streams");
    }

    #[test]
    fn a_shortcut_finds_the_camera_under_the_phones_other_serial() {
        let device = |serial: &str| match serial {
            "USB1" | "companion-d1" => Some("d1".to_string()),
            "USB2" => Some("d2".to_string()),
            _ => None,
        };
        let live = || Some("companion-d1".to_string());
        assert_eq!(shortcut_camera(live(), "USB1", device), live());
        assert_eq!(shortcut_camera(live(), "USB2", device), None);
        assert_eq!(shortcut_camera(None, "USB1", device), None);
    }
}
