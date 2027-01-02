use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::path::BaseDirectory;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_shell::process::CommandEvent;
use tauri_plugin_shell::ShellExt;

use crate::activity::End;
#[cfg(test)]
pub use crate::device_identity::SVC_PAIRING;
pub use crate::device_identity::{
    connect_candidates, decide_reconnect, finalize_reconnect_result, is_auth_connect_error,
    is_wifi_serial, mdns_connect_instance, merge_devices, parse_adb_devices,
    parse_hw_serial_shell_output, parse_mdns_services, split_wifi_serial, stale_address,
    wireless_endpoint, ConnectCandidate, DeviceInfo, MdnsService, ReconnectDecision,
    ReconnectResult, ReconnectTarget, HW_SERIAL_PROP_SEP, MSG_UNREACHABLE,
};
use crate::flex_home::{AnyFlexPlan, ComponentProbe, FlexHome};
use crate::phone_link::server::VideoRefusal;
use crate::secure_watch::{SessionWake, WakeOpts};
use crate::session_windows::{Preset, WindowSpec};
use crate::state::{poison_error, AppState, Session};
#[cfg(windows)]
use crate::vcam::CameraSource;
use crate::vcam::{choose_camera_road, CameraRoad};
use anyleap_proto::video::CameraWire;

/// Filename of the bundled adb sidecar (target-triple suffixed by Tauri).
/// Kept Windows-only for M1; extend per-platform when we add macOS/Linux.
#[cfg(target_os = "windows")]
const ADB_SIDECAR: &str = concat!("adb-", env!("TARGET"), ".exe");
#[cfg(not(target_os = "windows"))]
const ADB_SIDECAR: &str = concat!("adb-", env!("TARGET"));

#[derive(Serialize, Clone)]
pub struct SessionInfo {
    pub id: String,
    pub serial: String,
    pub pid: u32,
    pub started_at: i64,
    pub mode: String,
    pub recording_path: Option<String>,
    pub turn_screen_off: bool,
    /// Shown in a mirror window of its phone, which may then stop it.
    pub embedded: bool,
    /// An app in its own window that has no window of ours.
    pub windowless: bool,
}

#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CameraSettings {
    pub facing: String,
    #[serde(default)]
    pub camera_id: Option<String>,
    #[serde(default)]
    pub size: Option<String>,
    #[serde(default)]
    pub fps: Option<u32>,
    #[serde(default)]
    pub high_speed: bool,
    #[serde(default)]
    pub torch: bool,
    #[serde(default)]
    pub no_audio: bool,
    #[serde(default)]
    pub embedded: bool,
    #[serde(default)]
    pub orientation: Option<String>,
    #[serde(default)]
    pub video_bit_rate: Option<u32>,
    #[serde(default)]
    pub video_buffer: Option<u32>,
    #[serde(default)]
    pub virtual_camera: Option<bool>,
    #[serde(default)]
    pub mirror_horizontal: bool,
    #[serde(default)]
    pub fit_mode: Option<String>,
    #[serde(default)]
    pub zoom: Option<f32>,
    #[serde(default)]
    pub pan_x: Option<f32>,
    #[serde(default)]
    pub pan_y: Option<f32>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CameraDeviceOption {
    pub id: String,
    pub facing: String,
    pub resolution: String,
    pub fps: Vec<u32>,
    pub zoom_range: Option<(f32, f32)>,
    #[serde(default)]
    pub sizes: Vec<String>,
    /// Over the link only: the ratio of an ultrawide entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zoom: Option<f32>,
    /// Over the link only; `None` over `adb`, which does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub torch: Option<bool>,
    /// Over the link only: the sizes that reach 60 frames a second although `fps` ends below.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub high_speed: Vec<String>,
}

/// An id `adb` knows: one with `@` is an entry of the Companion's list (SPEC-42), kept in the
/// settings from a session over the link.
pub(crate) fn adb_camera_id(id: Option<&str>) -> Option<&str> {
    id.filter(|id| !id.contains('@'))
}

#[derive(Serialize, Clone)]
struct SessionExited {
    id: String,
    serial: String,
    code: Option<i32>,
    signal: Option<i32>,
    last_error: String,
    stderr: String,
}

#[derive(Serialize, Clone)]
struct SessionRestarting {
    id: String,
    serial: String,
    reason: String,
    /// Shown in a mirror window of its phone.
    embedded: bool,
}

pub(crate) fn mirror_label_for_serial(serial: &str) -> String {
    format!(
        "mirror-{}",
        serial
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            })
            .collect::<String>()
    )
}

pub(crate) fn has_active_or_restarting_session_for_serial(app: &AppHandle, serial: &str) -> bool {
    app.try_state::<AppState>()
        .map(|st| {
            let active = st
                .sessions
                .lock()
                .ok()
                .map(|map| map.values().any(|s| s.serial == serial))
                .unwrap_or(false);
            active || st.is_restarting_serial(serial)
        })
        .unwrap_or(false)
}

/// Per-mode audio buffer configuration (`"auto"` or explicit `50 | 100 | 200` ms).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum AudioBufferSetting {
    #[default]
    Auto,
    Ms(u32),
}

impl serde::Serialize for AudioBufferSetting {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        match self {
            AudioBufferSetting::Auto => serializer.serialize_str("auto"),
            AudioBufferSetting::Ms(ms) => serializer.serialize_u32(*ms),
        }
    }
}

impl<'de> serde::Deserialize<'de> for AudioBufferSetting {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct Visitor;

        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = AudioBufferSetting;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str(r#""auto" or 50, 100, 200"#)
            }

            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                match v {
                    "auto" => Ok(AudioBufferSetting::Auto),
                    "50" => Ok(AudioBufferSetting::Ms(50)),
                    "100" => Ok(AudioBufferSetting::Ms(100)),
                    "200" => Ok(AudioBufferSetting::Ms(200)),
                    _ => Ok(AudioBufferSetting::Auto),
                }
            }

            fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Self::Value, E> {
                match v {
                    50 | 100 | 200 => Ok(AudioBufferSetting::Ms(v as u32)),
                    _ => Ok(AudioBufferSetting::Auto),
                }
            }

            fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Self::Value, E> {
                if let Ok(u) = u64::try_from(v) {
                    self.visit_u64(u)
                } else {
                    Ok(AudioBufferSetting::Auto)
                }
            }

            fn visit_f64<E: serde::de::Error>(self, v: f64) -> Result<Self::Value, E> {
                if v == 50.0 || v == 100.0 || v == 200.0 {
                    Ok(AudioBufferSetting::Ms(v as u32))
                } else {
                    Ok(AudioBufferSetting::Auto)
                }
            }

            fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(AudioBufferSetting::Auto)
            }

            fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(AudioBufferSetting::Auto)
            }
        }

        deserializer.deserialize_any(Visitor)
    }
}

/// Resolve the `--audio-buffer` delay (ms) for a scrcpy session.
/// `Auto` uses 50 ms on USB and 150 ms on wireless (`IP:port`).
pub fn resolve_audio_buffer_ms(serial: &str, setting: AudioBufferSetting) -> u32 {
    match setting {
        AudioBufferSetting::Ms(ms) if matches!(ms, 50 | 100 | 200) => ms,
        AudioBufferSetting::Auto | AudioBufferSetting::Ms(_) => {
            if crate::device_identity::is_wifi_serial(serial) {
                150
            } else {
                50
            }
        }
    }
}

fn default_true() -> bool {
    true
}

/// Core (Tier-1) settings, mirrored from the TypeScript `CoreSettings` type.
/// Field names arrive camelCase over the IPC boundary.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoreSettings {
    pub max_size: u32,
    pub video_bit_rate: u64,
    pub max_fps: u32,
    pub video_codec: String,
    pub stay_awake: bool,
    pub turn_screen_off: bool,
    pub fullscreen: bool,
    pub show_touches: bool,
    pub no_audio: bool,
    pub no_control: bool,
    pub no_keyboard_ime: bool,
    pub flex_display: bool,
    pub flex_display_size: String,
    pub no_window_aspect_ratio_lock: bool,
    pub render_fit: String,
    #[serde(default)]
    pub embedded: bool,
    #[serde(default)]
    pub hide_virtual_taskbar: bool,
    #[serde(default)]
    pub flex_home: FlexHome,
    #[serde(default)]
    pub audio_buffer: AudioBufferSetting,
    #[serde(default = "default_true")]
    pub restore_launcher_after_flex: bool,
    #[serde(default = "default_true")]
    pub keep_mirror_on_power_press: bool,
    #[serde(default = "default_true")]
    pub keep_flex_on: bool,
}

pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Locate the bundled adb across dev (`adb.exe`, sidecar staged unsuffixed) and
/// production (`adb-<triple>.exe` in the install root) layouts.
pub(crate) fn adb_path() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let exe_name = if cfg!(windows) { "adb.exe" } else { "adb" };
    let candidates = [
        dir.join(exe_name),
        dir.join(ADB_SIDECAR),
        dir.join("..").join("Resources").join(ADB_SIDECAR),
        dir.join("..").join("Resources").join(exe_name),
        dir.join("..").join("..").join("binaries").join(ADB_SIDECAR),
        dir.join("..").join("..").join("binaries").join(exe_name),
    ];
    candidates.into_iter().find(|c| c.exists())
}

/// Shared mutex serializing `adb start-server` across concurrent callers.
///
/// Android platform-tools `adb.exe` spawns a detached `fork-server` whenever no
/// daemon is listening on port 5037. If two or more `adb` clients race on cold
/// launch, losing `fork-server` processes fail to bind `127.0.0.1:5037` and
/// `abort()` in `ucrtbase.dll` (`0xc0000409`). Serializing server startup here
/// guarantees at most one `adb start-server` runs before any other `adb` call.
static ADB_SERVER_START_LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> =
    std::sync::OnceLock::new();

const DEFAULT_ADB_SERVER_PORT: u16 = 5037;

pub(crate) fn parse_adb_server_port(raw: Option<&str>) -> u16 {
    raw.and_then(|s| s.trim().parse::<u16>().ok())
        .filter(|&p| p > 0)
        .unwrap_or(DEFAULT_ADB_SERVER_PORT)
}

fn adb_server_port() -> u16 {
    let raw = std::env::var("ANDROID_ADB_SERVER_PORT").ok();
    parse_adb_server_port(raw.as_deref())
}

async fn adb_server_listening(port: u16) -> bool {
    matches!(
        tokio::time::timeout(
            std::time::Duration::from_millis(150),
            tokio::net::TcpStream::connect(("127.0.0.1", port)),
        )
        .await,
        Ok(Ok(_))
    )
}

pub(crate) fn format_adb_start_error(
    port: u16,
    exit_code: Option<i32>,
    stderr: &str,
    stdout: &str,
    timed_out: bool,
) -> String {
    if timed_out {
        return format!(
            "ADB server did not start in time on port {port}. Close any conflicting ADB tool using port {port} and click Refresh."
        );
    }
    let detail = [stderr.trim(), stdout.trim()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if !detail.is_empty() {
        format!(
            "Could not start ADB server: {detail}. Check that port {port} is not blocked by another ADB tool and click Refresh."
        )
    } else if let Some(code) = exit_code {
        format!(
            "Could not start ADB server (exit code {code}). Check that port {port} is not blocked by another ADB tool and click Refresh."
        )
    } else {
        format!(
            "Could not start ADB server on port {port}. Check that port {port} is not blocked by another ADB tool and click Refresh."
        )
    }
}

/// Build an `adb` sidecar command with the working mDNS backend forced on.
///
/// platform-tools r37 defaults to the Openscreen mDNS backend, which discovers
/// nothing on Windows; the legacy backend (`ADB_MDNS_OPENSCREEN=0`) works. The
/// backend is fixed when the adb *server* starts, so we set it on every adb call
/// — whichever invocation starts the server configures it correctly.
pub(crate) fn adb_cmd_raw(app: &AppHandle) -> Result<tauri_plugin_shell::process::Command, String> {
    app.shell()
        .sidecar("adb")
        .map(|cmd| {
            // Working mDNS backend (Openscreen discovers nothing on Windows), and
            // disable mDNS auto-connect — we manage connections explicitly, which
            // avoids duplicate/auto-connected device entries.
            cmd.env("ADB_MDNS_OPENSCREEN", "0")
                .env("ADB_MDNS_AUTO_CONNECT", "0")
        })
        .map_err(|e| e.to_string())
}

pub(crate) async fn ensure_adb_server_with<P, PFut, S, SFut>(
    lock: &tokio::sync::Mutex<()>,
    is_listening: P,
    start_server: S,
) -> Result<(), String>
where
    P: FnOnce() -> PFut,
    PFut: std::future::Future<Output = bool>,
    S: FnOnce() -> SFut,
    SFut: std::future::Future<Output = Result<(), String>>,
{
    let _guard = lock.lock().await;
    if is_listening().await {
        return Ok(());
    }
    start_server().await
}

/// Ensure the bundled ADB server is running (serialized across all callers)
/// before issuing any client `adb` or `scrcpy` invocation.
pub(crate) async fn ensure_adb_server(app: &AppHandle) -> Result<(), String> {
    let lock = ADB_SERVER_START_LOCK.get_or_init(|| tokio::sync::Mutex::new(()));
    let port = adb_server_port();
    ensure_adb_server_with(
        lock,
        || adb_server_listening(port),
        || async {
            let cmd = adb_cmd_raw(app)?;
            match tokio::time::timeout(
                std::time::Duration::from_secs(10),
                cmd.args(["start-server"]).output(),
            )
            .await
            {
                Ok(Ok(out)) if out.status.success() => Ok(()),
                Ok(Ok(out)) => Err(format_adb_start_error(
                    port,
                    out.status.code(),
                    &String::from_utf8_lossy(&out.stderr),
                    &String::from_utf8_lossy(&out.stdout),
                    false,
                )),
                Ok(Err(e)) => Err(format_adb_start_error(
                    port,
                    None,
                    &e.to_string(),
                    "",
                    false,
                )),
                Err(_) => Err(format_adb_start_error(port, None, "", "", true)),
            }
        },
    )
    .await
}

/// Shared spawn path for all `adb` invocations: ensures the daemon is running
/// once before returning a configured sidecar command.
pub(crate) async fn adb_cmd(
    app: &AppHandle,
) -> Result<tauri_plugin_shell::process::Command, String> {
    ensure_adb_server(app).await?;
    adb_cmd_raw(app)
}

/// Locate the scrcpy-server jar across production (bundled resource) and dev layouts.
pub(crate) fn resolve_server_path(app: &AppHandle) -> Option<std::path::PathBuf> {
    // Production: bundled as a resource under scrcpy-res/ (kept out of scrcpy/ so
    // it does not collide with the scrcpy sidecar binary on Linux/macOS).
    // Keep scrcpy/scrcpy-server as a fallback for older installs.
    for rel in ["scrcpy-res/scrcpy-server", "scrcpy/scrcpy-server"] {
        if let Ok(p) = app.path().resolve(rel, BaseDirectory::Resource) {
            if p.exists() {
                return Some(p);
            }
        }
    }
    // Dev / fallback: relative to the executable.
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let candidates = [
                dir.join("scrcpy-server"),
                dir.join("scrcpy-res").join("scrcpy-server"),
                // Fallback for older installs that placed the jar under scrcpy/.
                dir.join("scrcpy").join("scrcpy-server"),
                // dev: src-tauri/target/debug -> src-tauri/binaries/scrcpy-server
                dir.join("..")
                    .join("..")
                    .join("binaries")
                    .join("scrcpy-server"),
            ];
            for cand in candidates {
                if cand.exists() {
                    return Some(cand);
                }
            }
        }
    }
    None
}

/// Scrcpy client shortcut modifier. Using right-side Ctrl keeps left Alt
/// (Alt+Tab / Alt+arrow habits) and Super from accidentally triggering
/// client-side rotation or other scrcpy shortcuts while reading in Flex.
pub(crate) const SCRCPY_SHORTCUT_MOD_ARG: &str = "--shortcut-mod=rctrl";

/// Build the scrcpy argument vector from typed settings (single source of truth
/// for version-sensitive flag names; the frontend never injects raw flags).
fn build_scrcpy_args(serial: &str, s: &CoreSettings) -> Vec<String> {
    let mut a: Vec<String> = vec!["--serial".into(), serial.into()];
    if s.max_size > 0 {
        a.push(format!("--max-size={}", s.max_size));
    }
    if s.video_bit_rate > 0 {
        a.push(format!("--video-bit-rate={}", s.video_bit_rate));
    }
    if s.max_fps > 0 {
        a.push(format!("--max-fps={}", s.max_fps));
    }
    if matches!(s.video_codec.as_str(), "h264" | "h265" | "av1") {
        a.push(format!("--video-codec={}", s.video_codec));
    }
    if s.stay_awake {
        a.push("--stay-awake".into());
    }
    if s.turn_screen_off {
        a.push("--turn-screen-off".into());
    }
    if s.fullscreen {
        a.push("--fullscreen".into());
    }
    if s.show_touches {
        a.push("--show-touches".into());
    }
    if s.no_audio {
        a.push("--no-audio".into());
    } else {
        a.push(format!(
            "--audio-buffer={}",
            resolve_audio_buffer_ms(serial, s.audio_buffer)
        ));
    }
    if s.no_control {
        a.push("--no-control".into());
    }
    if s.no_keyboard_ime && !s.flex_display {
        a.push("--keyboard=uhid".into());
    }
    if s.flex_display {
        if s.flex_display_size.is_empty() {
            a.push("--new-display".into());
        } else {
            a.push(format!("--new-display={}", s.flex_display_size));
        }
        a.push("--flex-display".into());
        a.push("--print-fps".into());
        if s.hide_virtual_taskbar {
            a.push("--no-vd-system-decorations".into());
        }
    }
    if s.embedded {
        a.push("--window-borderless".into());
    }
    if s.no_window_aspect_ratio_lock || s.embedded {
        a.push("--no-window-aspect-ratio-lock".into());
    }
    // Always sent explicitly: with --flex-display scrcpy's default flips to
    // "unscaled", so a "letterbox" selection must not be omitted.
    if !s.render_fit.is_empty() {
        a.push(format!("--render-fit={}", s.render_fit));
    }
    a.push(SCRCPY_SHORTCUT_MOD_ARG.into());
    a.push(format!(
        "--push-target={}",
        crate::transfer_paths::phone_upload_dir()
    ));
    a.push(format!("--window-title=AnyLeap — {}", serial));
    a
}

/// Scrcpy arguments for a session that is actually launched: AnyFlex on a Flex
/// display is made without system decorations, once. Everything else is today's
/// arguments (`--new-display`, `--flex-display`, `--no-vd-system-decorations`
/// only from `hide_virtual_taskbar`).
fn build_scrcpy_args_for_home(
    serial: &str,
    s: &CoreSettings,
    probe: Option<ComponentProbe>,
) -> Vec<String> {
    let mut a = build_scrcpy_args(serial, s);
    // Flex sessions only: the display stays on while the phone is locked.
    if s.flex_display && s.keep_flex_on {
        a.push("--keep-active".into());
    }
    let anyflex = s.flex_display
        && s.flex_home == FlexHome::Anyflex
        && probe == Some(ComponentProbe::Present);
    if anyflex && !a.iter().any(|x| x == "--no-vd-system-decorations") {
        if let Some(pos) = a.iter().position(|x| x == "--print-fps") {
            a.insert(pos + 1, "--no-vd-system-decorations".into());
        } else {
            a.push("--no-vd-system-decorations".into());
        }
    }
    a
}

pub fn build_scrcpy_camera_args(serial: &str, s: &CameraSettings) -> Vec<String> {
    let mut a: Vec<String> = vec![
        "--serial".into(),
        serial.into(),
        "--video-source=camera".into(),
    ];
    if let Some(id) = adb_camera_id(s.camera_id.as_deref()) {
        if !id.is_empty() {
            a.push(format!("--camera-id={}", id));
        }
    } else if !s.facing.is_empty() {
        a.push(format!("--camera-facing={}", s.facing));
    }
    if let Some(ref size) = s.size {
        if !size.is_empty() {
            a.push(format!("--camera-size={}", size));
        } else {
            a.push("--camera-size=1280x720".into());
        }
    } else {
        a.push("--camera-size=1280x720".into());
    }
    if let Some(fps) = s.fps {
        if fps > 0 {
            a.push(format!("--camera-fps={}", fps));
        }
    }
    if let Some(ref ori) = s.orientation {
        if !ori.is_empty() && ori != "auto" {
            a.push(format!("--capture-orientation={}", ori));
        }
    }
    if let Some(br) = s.video_bit_rate {
        if br > 0 {
            a.push(format!("--video-bit-rate={}", br));
        }
    }
    if let Some(buf) = s.video_buffer {
        if buf > 0 {
            a.push(format!("--video-buffer={}", buf));
        }
    }
    if s.high_speed {
        a.push("--camera-high-speed".into());
    }
    if s.torch {
        a.push("--camera-torch".into());
    }
    if s.no_audio {
        a.push("--no-audio".into());
    }
    if s.embedded {
        a.push("--window-borderless".into());
        a.push("--no-window-aspect-ratio-lock".into());
    }
    a.push(SCRCPY_SHORTCUT_MOD_ARG.into());
    // handled above
    a.push(format!("--window-title=AnyLeap Camera — {}", serial));
    a
}

pub fn parse_list_cameras_output(stdout: &str) -> Vec<CameraDeviceOption> {
    let mut results = Vec::new();
    for line in stdout.lines() {
        let line = line.trim();
        if !line.contains("--camera-id=") {
            continue;
        }
        // e.g. "--camera-id=0    (back, 4096x3072, fps={10, 15, 20, 24, 30}, zoom-range=[1, 15])"
        let id_part = match line.split_whitespace().next() {
            Some(part) => part,
            None => continue,
        };
        let id = match id_part.strip_prefix("--camera-id=") {
            Some(id) => id.to_string(),
            None => continue,
        };

        let open_paren = match line.find('(') {
            Some(pos) => pos,
            None => continue,
        };
        let close_paren = match line.rfind(')') {
            Some(pos) => pos,
            None => continue,
        };
        if close_paren <= open_paren {
            continue;
        }
        let details = &line[open_paren + 1..close_paren];

        // Parse fields: facing, resolution, fps={...}, zoom-range=[...]
        let mut facing = String::new();
        let mut resolution = String::new();
        let mut fps = Vec::new();
        let mut zoom_range = None;

        // Extract fps={...}
        let mut details_rem = details.to_string();
        if let Some(fps_start) = details_rem.find("fps={") {
            if let Some(fps_end) = details_rem[fps_start..].find('}') {
                let fps_inner = &details_rem[fps_start + 5..fps_start + fps_end];
                fps = fps_inner
                    .split(',')
                    .filter_map(|s| s.trim().parse::<u32>().ok())
                    .collect();
                let before = &details_rem[..fps_start];
                let after = &details_rem[fps_start + fps_end + 1..];
                details_rem = format!("{},{}", before, after);
            }
        }

        // Extract zoom-range=[min, max]
        if let Some(zoom_start) = details_rem.find("zoom-range=[") {
            if let Some(zoom_end) = details_rem[zoom_start..].find(']') {
                let zoom_inner = &details_rem[zoom_start + 12..zoom_start + zoom_end];
                let parts: Vec<f32> = zoom_inner
                    .split(',')
                    .filter_map(|s| s.trim().parse::<f32>().ok())
                    .collect();
                if parts.len() == 2 {
                    zoom_range = Some((parts[0], parts[1]));
                }
                let before = &details_rem[..zoom_start];
                let after = &details_rem[zoom_start + zoom_end + 1..];
                details_rem = format!("{},{}", before, after);
            }
        }

        // The remaining comma-separated items include facing and resolution
        for item in details_rem.split(',') {
            let item = item.trim();
            if item.is_empty() {
                continue;
            }
            if item == "back" || item == "front" || item == "external" || item == "unknown" {
                facing = item.to_string();
            } else if item.contains('x') && item.chars().all(|c| c.is_ascii_digit() || c == 'x') {
                resolution = item.to_string();
            }
        }

        results.push(CameraDeviceOption {
            id,
            facing,
            resolution,
            fps,
            zoom_range,
            sizes: Vec::new(),
            zoom: None,
            torch: None,
            high_speed: Vec::new(),
        });
    }
    results
}

pub fn parse_list_camera_sizes_output(stdout: &str) -> Vec<CameraDeviceOption> {
    let mut results = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.contains("--camera-id=") {
            results.extend(parse_list_cameras_output(trimmed));
            continue;
        }
        if let Some(size_raw) = trimmed.strip_prefix("- ") {
            let size_token = size_raw.split_whitespace().next().unwrap_or("");
            if let Some((w_str, h_str)) = size_token.split_once('x') {
                if w_str.parse::<u32>().is_ok() && h_str.parse::<u32>().is_ok() {
                    if let Some(last) = results.last_mut() {
                        let s = format!("{w_str}x{h_str}");
                        if !last.sizes.contains(&s) {
                            last.sizes.push(s);
                        }
                    }
                }
            }
        }
    }
    results
}

pub(crate) fn spec27_hw_serial_query_script() -> String {
    format!(
        "getprop ro.serialno; echo {}; getprop ro.boot.serialno",
        HW_SERIAL_PROP_SEP
    )
}

async fn query_hw_serial_for_device(app: &AppHandle, serial: &str) -> Option<String> {
    let cmd = adb_cmd(app).await.ok()?;
    let script = spec27_hw_serial_query_script();
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        cmd.args(["-s", serial, "shell", &script]).output(),
    )
    .await
    .ok()?
    .ok()?;
    if !out.status.success() {
        return None;
    }
    parse_hw_serial_shell_output(&String::from_utf8_lossy(&out.stdout))
}

async fn list_devices_with_mdns(
    app: &AppHandle,
) -> Result<(Vec<DeviceInfo>, Vec<MdnsService>), String> {
    let output = adb_cmd(app)
        .await?
        .args(["devices", "-l"])
        .output()
        .await
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!("adb devices failed: {}", err.trim()));
    }
    let raw = parse_adb_devices(&String::from_utf8_lossy(&output.stdout));
    let mdns = match adb_cmd(app).await {
        Ok(cmd) => match tokio::time::timeout(
            std::time::Duration::from_secs(2),
            cmd.args(["mdns", "services"]).output(),
        )
        .await
        {
            Ok(Ok(out)) if out.status.success() => {
                parse_mdns_services(&String::from_utf8_lossy(&out.stdout))
            }
            _ => Vec::new(),
        },
        Err(_) => Vec::new(),
    };
    if raw.is_empty() {
        // --- SPEC-27a ---
        crate::phone_hub::feed::reconcile_connected_serials(app, &[]);
        // --- end SPEC-27a ---
        return Ok((Vec::new(), mdns));
    }

    let mut join_set = tokio::task::JoinSet::new();
    for dev in &raw {
        if dev.state == "device" {
            let app_c = app.clone();
            let serial_c = dev.serial.clone();
            join_set.spawn(async move {
                let hw = query_hw_serial_for_device(&app_c, &serial_c).await;
                (serial_c, hw)
            });
        }
    }
    let mut hw_serials = HashMap::new();
    while let Some(res) = join_set.join_next().await {
        if let Ok((serial, Some(hw))) = res {
            hw_serials.insert(serial, hw);
        }
    }

    let live_transports: Vec<String> = raw
        .iter()
        .filter(|d| d.state == "device")
        .map(|d| d.serial.clone())
        .collect();
    let merged = merge_devices(raw, &hw_serials, &mdns);
    // --- SPEC-27a ---
    let live_serials: Vec<String> = merged
        .devices
        .iter()
        .filter(|d| d.state == "device")
        .map(|d| d.serial.clone())
        .collect();
    crate::phone_hub::feed::reconcile_connected_serials(app, &live_serials);
    // --- end SPEC-27a ---
    for dead in &merged.dead_serials {
        let targets = disconnect_candidates(dead, &mdns, &live_transports);
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            adb_disconnect(dead, targets, |t| run_adb_disconnect(app.clone(), t)),
        )
        .await;
    }
    Ok((merged.devices, mdns))
}

/// List USB/TCP devices known to adb, merged by hardware serial (preferring live USB).
#[tauri::command]
pub async fn list_devices(app: AppHandle) -> Result<Vec<DeviceInfo>, String> {
    let (devices, mdns) = list_devices_with_mdns(&app).await?;
    // --- SPEC-35 ---
    Ok(crate::phone_link::with_companions(&app, devices, mdns))
}

/// scrcpy stderr patterns that suggest a (possibly transient) encoder/connection
/// failure worth retrying once on conservative flags. Seen on some OEM Android 10
/// devices where the default codec/fps combination is rejected.
fn stderr_suggests_encoder_failure(s: &str) -> bool {
    let low = s.to_lowercase();
    low.contains("could not create")
        || low.contains("encoding error")
        || low.contains("server connection failed")
        || low.contains("demuxer 'video'")
        || low.contains("demuxer error")
        || low.contains("camera configuration error")
        || low.contains("connection error")
        || low.contains("failed to start")
}

/// scrcpy 5.0 `Size.constrain` crash when the Flex window is tiny/extreme. The
/// embedded window is now clamped, so a plain restart (same args) recovers.
fn stderr_is_size_constrain_failure(s: &str) -> bool {
    let low = s.to_lowercase();
    low.contains("unsupported width") || low.contains("unsupported height")
}

/// Conservative arg set for a one-shot retry: drop --max-fps, force h264, no audio.
fn degrade_args(args: &[String]) -> Vec<String> {
    let mut out: Vec<String> = args
        .iter()
        .filter(|a| {
            !a.starts_with("--max-fps")
                && !a.starts_with("--video-codec")
                && !a.starts_with("--camera-size")
                && !a.starts_with("--camera-fps")
                && !a.starts_with("--audio-buffer=")
                && a.as_str() != "--no-audio"
        })
        .cloned()
        .collect();
    out.push("--video-codec=h264".to_string());
    if args.iter().any(|a| a.starts_with("--video-source=camera")) {
        out.push("--camera-size=1280x720".to_string());
        out.push("--camera-fps=30".to_string());
    }
    out.push("--no-audio".to_string());
    out
}

/// Pick a human-useful one-liner from scrcpy stderr. scrcpy prints the real cause
/// as an `ERROR:` line, then a terse final "killed"/"aborted" — so we surface the
/// ERROR (or a device WARN), not the last line.
/// adb push/progress output (success noise), e.g. "1 file pushed, 0 skipped. 13.3 MB/s".
fn is_adb_progress_line(line: &str) -> bool {
    let low = line.to_lowercase();
    if low.contains("file pushed") || low.contains("files pushed") {
        return true;
    }
    let mut from = 0;
    while let Some(i) = low[from..].find("mb/s") {
        let pos = from + i;
        if low[..pos]
            .trim_end()
            .chars()
            .last()
            .is_some_and(|c| c.is_ascii_digit())
        {
            return true;
        }
        from = pos + 4;
    }
    false
}

pub(crate) const UNEXPECTED_EXIT_BANNER: &str = "Mirror stopped unexpectedly";

/// Format the technical log shown under "Show technical log" when scrcpy exits unexpectedly.
pub(crate) fn format_scrcpy_technical_log(
    code: Option<i32>,
    signal: Option<i32>,
    stderr_lines: &[String],
    command_error: Option<&str>,
) -> String {
    let mut parts = Vec::new();
    let code_str = code
        .map(|c| c.to_string())
        .unwrap_or_else(|| "unknown".to_string());
    if let Some(sig) = signal {
        parts.push(format!("exit code: {code_str}, signal: {sig}"));
    } else {
        parts.push(format!("exit code: {code_str}"));
    }
    if let Some(err) = command_error.map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(format!(
            "error: {}",
            crate::state::strip_notification_text_from_stderr_line(err)
        ));
    }
    if stderr_lines.is_empty() {
        parts.push("(no stderr output)".to_string());
    } else {
        parts.extend(stderr_lines.iter().cloned());
    }
    parts.join("\n")
}

/// Format the concise debug log note for an unexpected scrcpy exit (exit code + last 5 lines).
pub(crate) fn format_unexpected_exit_debug_note(
    serial: &str,
    session_id: &str,
    pid: u32,
    code: Option<i32>,
    signal: Option<i32>,
    last_5_lines: &[String],
) -> String {
    let code_str = code
        .map(|c| c.to_string())
        .unwrap_or_else(|| "none".to_string());
    let sig_str = signal
        .map(|s| s.to_string())
        .unwrap_or_else(|| "none".to_string());
    let tail = if last_5_lines.is_empty() {
        "none".to_string()
    } else {
        last_5_lines.join(" | ")
    };
    format!(
        "SCRCPY_UNEXPECTED_EXIT serial={serial} id={session_id} pid={pid} code={code_str} signal={sig_str} last_stderr={tail}"
    )
}

/// Banner message surfaced when a mirror session stops unexpectedly.
pub(crate) fn unexpected_exit_summary(
    stderr_lines: &[String],
    _command_error: Option<&str>,
) -> String {
    if stderr_lines.iter().any(|l| is_input_blocked(l)) {
        return INPUT_BLOCKED_GUIDANCE.to_string();
    }
    UNEXPECTED_EXIT_BANNER.to_string()
}

/// Error text for a session exit: empty when the user stopped it on purpose.
#[cfg(test)]
fn exit_error_summary(user_stopped: bool, stderr: &str, command_error: Option<&str>) -> String {
    if user_stopped {
        String::new()
    } else {
        summarize_scrcpy_error(stderr, command_error)
    }
}

fn summarize_scrcpy_error(stderr: &str, command_error: Option<&str>) -> String {
    if is_input_blocked(stderr) {
        return INPUT_BLOCKED_GUIDANCE.to_string();
    }
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !is_adb_progress_line(l))
        .collect();
    if let Some(err) = lines.iter().find(|l| l.contains("ERROR:")) {
        return err.to_string();
    }
    if let Some(w) = lines
        .iter()
        .find(|l| l.contains("WARN:") && l.to_lowercase().contains("device"))
    {
        return w.to_string();
    }
    if let Some(last) = lines.iter().rev().find(|l| {
        let low = l.to_lowercase();
        low != "killed" && low != "aborted" && low != "terminated"
    }) {
        return last.to_string();
    }
    command_error
        .map(str::to_string)
        .or_else(|| lines.last().map(|s| s.to_string()))
        .unwrap_or_else(|| "scrcpy exited without output".to_string())
}

/// Parse scrcpy's virtual-display announcement, e.g.
/// `[server] INFO: New display: 1080x2436/440 (id=123)` → (123, (1080, 2436)).
pub(crate) fn parse_new_display_line(line: &str) -> Option<(u32, (u32, u32))> {
    let rest = line.split("New display: ").nth(1)?;
    let size_tok = rest.split_whitespace().next()?;
    let wh = size_tok.split('/').next()?;
    let (w, h) = wh.split_once('x')?;
    let w: u32 = w.trim().parse().ok()?;
    let h: u32 = h.trim().parse().ok()?;
    let id_part = rest.split("(id=").nth(1)?;
    let id: u32 = id_part.split(')').next()?.trim().parse().ok()?;
    Some((id, (w, h)))
}

/// Find the scrcpy virtual display in `dumpsys display` output: id + current
/// size (flex mode resizes the display, so the size here is live). Matches the
/// `DisplayInfo{"scrcpy", displayId N, ... real W x H, ...}` block.
pub(crate) fn parse_virtual_display(dumpsys: &str) -> Option<(u32, (u32, u32))> {
    for line in dumpsys.lines() {
        if !line.contains("DisplayInfo{\"scrcpy\"") {
            continue;
        }
        let Some(rest) = line.split("displayId ").nth(1) else {
            continue;
        };
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        let Ok(id) = digits.parse::<u32>() else {
            continue;
        };
        let Some(real) = line.split(" real ").nth(1) else {
            continue;
        };
        let Some((w_str, h_rest)) = real.split_once(" x ") else {
            continue;
        };
        let h_digits: String = h_rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        let Ok(w) = w_str.trim().parse::<u32>() else {
            continue;
        };
        let Ok(h) = h_digits.parse::<u32>() else {
            continue;
        };
        return Some((id, (w, h)));
    }
    None
}

/// Record a discovered virtual display id/size on a tracked session.
fn note_virtual_display(
    app: &AppHandle,
    session_id: &str,
    id: u32,
    size: (u32, u32),
) -> Result<(), String> {
    if let Some(st) = app.try_state::<AppState>() {
        if let Some(s) = st
            .sessions
            .lock()
            .map_err(poison_error)?
            .get_mut(session_id)
        {
            s.display_id = Some(id);
            s.virtual_size = Some(size);
        }
    }
    Ok(())
}

/// Spawn scrcpy with a prepared arg vector and register a tracked session.
/// On an early encoder/connection failure, retries once with conservative flags
/// (`retried` guards against an infinite retry loop).
/// Build a base scrcpy sidecar command with pinned environment.
fn scrcpy_cmd_raw(app: &AppHandle) -> Result<tauri_plugin_shell::process::Command, String> {
    let server = resolve_server_path(app)
        .ok_or_else(|| "scrcpy-server not found (run scripts/fetch-binaries.ps1)".to_string())?;
    let mut cmd = app
        .shell()
        .sidecar("scrcpy")
        .map_err(|e| e.to_string())?
        .env("SCRCPY_SERVER_PATH", server.to_string_lossy().to_string())
        .env("ADB_MDNS_OPENSCREEN", "0")
        .env("ADB_MDNS_AUTO_CONNECT", "0");
    if let Some(adb) = adb_path() {
        cmd = cmd.env("ADB", adb.to_string_lossy().to_string());
    }
    Ok(cmd)
}

async fn scrcpy_cmd(app: &AppHandle) -> Result<tauri_plugin_shell::process::Command, String> {
    ensure_adb_server(app).await?;
    scrcpy_cmd_raw(app)
}

pub(crate) fn args_is_flex(args: &[String]) -> bool {
    crate::state::args_is_flex_display(args)
}

/// Update `--new-display` args with the live window viewport `(w, h)` so in-place
/// Flex restarts never resurrect a stale launch-time size or orientation.
pub(crate) fn update_new_display_args(
    args: &[String],
    live_size: Option<(u32, u32)>,
) -> Vec<String> {
    let Some((w, h)) = live_size.filter(|&(w, h)| w > 0 && h > 0) else {
        return args.to_vec();
    };
    args.iter()
        .map(|a| {
            if a == "--new-display" {
                format!("--new-display={}x{}", w, h)
            } else if let Some(rest) = a.strip_prefix("--new-display=") {
                if let Some((_, dpi)) = rest.split_once('/') {
                    format!("--new-display={}x{}/{}", w, h, dpi)
                } else {
                    format!("--new-display={}x{}", w, h)
                }
            } else {
                a.clone()
            }
        })
        .collect()
}

fn resolve_flex_restart_args(
    app: &AppHandle,
    serial: &str,
    args: &[String],
    window: Option<crate::flex_orientation::FlexWindow>,
) -> Vec<String> {
    if !args_is_flex(args) {
        return args.to_vec();
    }
    let live_size = window.and_then(|window| {
        crate::flex_orientation::get_flex_window_viewport_size(app, serial, window)
    });
    update_new_display_args(args, live_size)
}

async fn stop_stale_sessions_for_serial(app: &AppHandle, serial: &str, new_is_flex: bool) -> bool {
    let stale = app
        .try_state::<AppState>()
        .and_then(|st| {
            st.end_sessions_matching(
                |s| s.serial == serial,
                crate::state::FlexEndPath::Replaced,
                new_is_flex,
                true,
            )
            .ok()
        })
        .unwrap_or_default();
    let mut had_recording = false;
    for (old, flex_req) in stale {
        if recording_path_from_args(&old.args).is_some() {
            had_recording = true;
            let _ = stop_child_gracefully(old.child, old.pid, serial).await;
        } else {
            let _ = old.child.kill();
            wait_for_pid_exit(old.pid, 2000).await;
        }
        crate::embed::remove_embedded_scrcpy_hwnd_for_pid(serial, old.pid);
        if let Some(req) = flex_req {
            run_flex_end_cleanup(app, req).await;
        }
    }
    had_recording
}

#[allow(clippy::too_many_arguments)] // What one spawn needs; the retry and restart paths pass it on as it is.
async fn spawn_session(
    app: &AppHandle,
    serial: String,
    mut args: Vec<String>,
    retried: bool,
    mode: &str,
    opts: WakeOpts,
    window: WindowSpec,
    flex_home: Option<AnyFlexPlan>,
) -> Result<SessionInfo, String> {
    let new_is_flex = args_is_flex(&args);
    if stop_stale_sessions_for_serial(app, &serial, new_is_flex).await {
        args = toggle_record_args(&args, None);
    }
    // --- SPEC-27a ---
    if !args
        .iter()
        .any(|a| a == "--no-audio" || a == "--no-audio-playback")
    {
        crate::phone_hub::audio_only::stop_for_serial(app, &serial);
    }
    // --- end SPEC-27a ---
    spawn_session_inner(
        app, serial, args, retried, mode, true, opts, window, flex_home,
    )
    .await
}

fn recording_path_from_args(args: &[String]) -> Option<String> {
    args.iter()
        .find_map(|a| a.strip_prefix("--record=").map(|s| s.to_string()))
}

pub(crate) fn turn_screen_off_from_args(args: &[String]) -> bool {
    args.iter().any(|a| a == "--turn-screen-off")
}

#[allow(clippy::too_many_arguments)] // What one spawn needs; the retry and restart paths pass it on as it is.
pub(crate) fn spawn_session_inner<'a>(
    app: &'a AppHandle,
    serial: String,
    args: Vec<String>,
    retried: bool,
    mode: &'a str,
    destroy_mirror_window: bool,
    opts: WakeOpts,
    window: WindowSpec,
    flex_home: Option<AnyFlexPlan>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<SessionInfo, String>> + Send + 'a>> {
    Box::pin(async move {
        check_session_args_vs_pc_sound(
            mode,
            &args,
            window.preset.conflict_label(),
            crate::phone_link::sound::is_pc_sound_active_for_serial(app, &serial),
            crate::phone_link::phone_sound::active_for_serial(app, &serial),
        )?;
        if destroy_mirror_window {
            crate::embed::remove_embedded_scrcpy_hwnd(&serial);
            let mirror_label = mirror_label_for_serial(&serial);
            if let Some(w) = app.get_webview_window(&mirror_label) {
                let _ = w.destroy();
                for _ in 0..16 {
                    if app.get_webview_window(&mirror_label).is_none() {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                }
            }
        }
        let (mut rx, child) = scrcpy_cmd(app)
            .await?
            .args(args.clone())
            .spawn()
            .map_err(|e| e.to_string())?;

        let id = uuid::Uuid::new_v4().to_string();
        let pid = child.pid();
        let started_at = now_ms();
        let turn_screen_off = turn_screen_off_from_args(&args);
        let stderr_tail =
            std::sync::Arc::new(std::sync::Mutex::new(crate::state::StderrTail::default()));
        let info = SessionInfo {
            id: id.clone(),
            serial: serial.clone(),
            pid,
            started_at,
            mode: mode.to_string(),
            recording_path: recording_path_from_args(&args),
            turn_screen_off,
            embedded: window.embedded,
            windowless: window.windowless,
        };

        let is_flex_session = args_is_flex(&args);
        let app_state = app.state::<AppState>();
        let restore_launcher_after_flex = app_state.restore_launcher_for_serial(&serial);
        let keep_mirror_on_power_press = app_state.keep_mirror_on_power_for_serial(&serial);
        if is_flex_session {
            app_state.clear_pending_launcher_restore(&serial);
            app_state.register_flex_cleanup(&id);
        }

        let flex_home_runtime =
            flex_home.map(|plan| std::sync::Arc::new(crate::flex_home::FlexHomeRuntime::new(plan)));
        let flex_home_initial = flex_home_runtime.as_ref().map(|runtime| runtime.notice());
        app_state.sessions.lock().map_err(poison_error)?.insert(
            id.clone(),
            Session {
                id: id.clone(),
                serial: serial.clone(),
                pid,
                started_at,
                child,
                args: args.clone(),
                display_id: None,
                virtual_size: None,
                mode: mode.to_string(),
                window,
                flex_home: flex_home_runtime,
                display_lookup_done: false,
                input_block_notified: false,
                wake: SessionWake::new(
                    crate::secure_watch::args_screen_off(&args),
                    opts.wake_on_secure,
                    opts.secure_detection,
                ),
                watch: None,
                restore_launcher_after_flex,
                keep_mirror_on_power_press,
                stderr_tail: std::sync::Arc::clone(&stderr_tail),
            },
        );

        // SPEC-29: detector task, owned by the session (dropped with it).
        if let Some(h) = crate::secure_watch::start_watch(app, &id, &serial, &args, mode, opts) {
            if let Ok(mut map) = app.state::<AppState>().sessions.lock() {
                if let Some(s) = map.get_mut(&id) {
                    s.watch = Some(h);
                }
            }
        }

        let flex_watch_tx = if args.iter().any(|a| a == "--flex-display") {
            Some(crate::flex_watch::spawn_flex_watcher(
                app.clone(),
                id.clone(),
                serial.clone(),
                turn_screen_off,
            ))
        } else {
            None
        };

        if mode == "display" && !is_flex_session && keep_mirror_on_power_press {
            crate::mirror_keep_alive::spawn_mirror_keep_alive_watcher(
                app.clone(),
                id.clone(),
                serial.clone(),
            );
        }

        let _ = app.emit("session-started", info.clone());
        if let Some(state) = flex_home_initial {
            crate::flex_home::emit_state(app, &id, state);
        }
        let started = info.clone();

        // Drain the child's event stream; accumulate stderr, clean up + notify on exit.
        let app2 = app.clone();
        let id2 = id.clone();
        let serial2 = serial.clone();
        let args2 = args.clone();
        let mode2 = mode.to_string();
        let stderr_tail2 = std::sync::Arc::clone(&stderr_tail);
        tauri::async_runtime::spawn(async move {
            let mut stderr_buf = String::new();
            let mut command_error: Option<String> = None;
            while let Some(ev) = rx.recv().await {
                match ev {
                    CommandEvent::Stdout(bytes) => {
                        // Flex mode: scrcpy announces its virtual display and --print-fps here.
                        let text = String::from_utf8_lossy(&bytes);
                        if let Some((did, size)) = parse_new_display_line(&text) {
                            let _ = note_virtual_display(&app2, &id2, did, size);
                            crate::flex_home::on_display_announced(&app2, &id2, did);
                        }
                        if let Some(tx) = &flex_watch_tx {
                            if crate::flex_watch::is_fps_counter_started(&text) {
                                let _ =
                                    tx.send(crate::flex_watch::FpsWatchEvent::FpsCounterStarted);
                            }
                            for fps in crate::flex_watch::parse_fps_samples(&text) {
                                let _ = tx.send(crate::flex_watch::FpsWatchEvent::FpsSample(fps));
                            }
                        }
                    }
                    CommandEvent::Stderr(bytes) => {
                        let text = String::from_utf8_lossy(&bytes);
                        // scrcpy logs may land on either stream depending on build.
                        if let Some((did, size)) = parse_new_display_line(&text) {
                            let _ = note_virtual_display(&app2, &id2, did, size);
                            crate::flex_home::on_display_announced(&app2, &id2, did);
                        }
                        if let Some(tx) = &flex_watch_tx {
                            if crate::flex_watch::is_fps_counter_started(&text) {
                                let _ =
                                    tx.send(crate::flex_watch::FpsWatchEvent::FpsCounterStarted);
                            }
                            for fps in crate::flex_watch::parse_fps_samples(&text) {
                                let _ = tx.send(crate::flex_watch::FpsWatchEvent::FpsSample(fps));
                            }
                        }
                        if let Ok(mut tail) = stderr_tail2.lock() {
                            tail.push_chunk(&text);
                        }
                        stderr_buf.push_str(&text);
                        // Keep the tail; scrcpy's useful ERROR line is near the end.
                        if stderr_buf.len() > 16_384 {
                            let mut cut = stderr_buf.len() - 16_384;
                            while cut < stderr_buf.len() && !stderr_buf.is_char_boundary(cut) {
                                cut += 1;
                            }
                            stderr_buf.drain(..cut);
                        }
                    }
                    CommandEvent::Error(e) => command_error = Some(e),
                    CommandEvent::Terminated(payload) => {
                        let restarting = app2
                            .try_state::<AppState>()
                            .map(|st| st.take_restarting(&id2))
                            .unwrap_or(false);
                        if restarting {
                            if let Some(st) = app2.try_state::<AppState>() {
                                if let Ok(Some((_, Some(req)))) =
                                    st.end_session_for_exit(&id2, pid, true)
                                {
                                    run_flex_end_cleanup(&app2, req).await;
                                }
                            }
                            crate::embed::remove_embedded_scrcpy_hwnd_for_pid(&serial2, pid);
                            let _ = app2.emit("session-replaced", &id2);
                            crate::activity::session_ended(&app2, &started, End::Replaced);
                            break;
                        }
                        let user_stopped = app2
                            .try_state::<AppState>()
                            .map(|st| st.take_user_stopped(&id2))
                            .unwrap_or(false);
                        if user_stopped {
                            crate::flex_watch::reset_backoff_for_serial(&serial2);
                        }
                        let failed = payload.code.map(|c| c != 0).unwrap_or(true);
                        let early = now_ms() - started_at < 3000;
                        let auto_retry_size = !user_stopped
                            && !retried
                            && failed
                            && stderr_is_size_constrain_failure(&stderr_buf);
                        let auto_retry_encoder = !user_stopped
                            && !retried
                            && failed
                            && early
                            && stderr_suggests_encoder_failure(&stderr_buf);
                        let auto_retry = auto_retry_size || auto_retry_encoder;
                        let _retry_guard = if auto_retry {
                            Some(SerialRestartGuard::new(&app2, &serial2))
                        } else {
                            None
                        };
                        let flex_req = if let Some(st) = app2.try_state::<AppState>() {
                            match st.end_session_for_exit(&id2, pid, auto_retry) {
                                Ok(Some((_, req))) => req,
                                Ok(None) => None,
                                Err(e) => {
                                    eprintln!("Sessions mutex poisoned on session exit: {}", e);
                                    None
                                }
                            }
                        } else {
                            None
                        };
                        crate::embed::remove_embedded_scrcpy_hwnd_for_pid(&serial2, pid);
                        if !auto_retry
                            && !has_active_or_restarting_session_for_serial(&app2, &serial2)
                        {
                            crate::mirror_keep_alive::reset_for_serial(&serial2);
                            if let Some(st) = app2.try_state::<AppState>() {
                                st.clear_woke_by_us(&serial2);
                            }
                            let mirror_label = mirror_label_for_serial(&serial2);
                            if let Some(w) = app2.get_webview_window(&mirror_label) {
                                let _ = w.destroy();
                            }
                            let app_clean = app2.clone();
                            let mirror_label_clean = mirror_label.clone();
                            let serial_clean = serial2.clone();
                            tauri::async_runtime::spawn(async move {
                                for _ in 0..12 {
                                    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                                    if has_active_or_restarting_session_for_serial(
                                        &app_clean,
                                        &serial_clean,
                                    ) {
                                        break;
                                    }
                                    if let Some(w) =
                                        app_clean.get_webview_window(&mirror_label_clean)
                                    {
                                        let _ = w.destroy();
                                        break;
                                    }
                                }
                            });
                        }
                        if let Some(req) = flex_req {
                            if req.skip_for_restart {
                                run_flex_end_cleanup(&app2, req).await;
                            } else {
                                let app_flex = app2.clone();
                                tauri::async_runtime::spawn(async move {
                                    run_flex_end_cleanup(&app_flex, req).await;
                                });
                            }
                        }
                        if auto_retry {
                            let next_args = if auto_retry_size {
                                args2.clone()
                            } else {
                                toggle_record_args(&degrade_args(&args2), None)
                            };
                            let _ = app2.emit(
                                "session-restarting",
                                SessionRestarting {
                                    id: id2.clone(),
                                    serial: serial2.clone(),
                                    reason: "auto-retry".into(),
                                    embedded: window.embedded,
                                },
                            );
                            let _ = app2.emit("session-replaced", &id2);
                            if let Err(err) = spawn_session_inner(
                                &app2,
                                serial2.clone(),
                                next_args,
                                true,
                                &mode2,
                                false,
                                opts,
                                window,
                                flex_home,
                            )
                            .await
                            {
                                drop(_retry_guard);
                                let clean_err =
                                    crate::state::strip_notification_text_from_stderr_line(&err);
                                let last_error = if clean_err.is_empty() {
                                    UNEXPECTED_EXIT_BANNER.to_string()
                                } else {
                                    clean_err.clone()
                                };
                                let tech = format_scrcpy_technical_log(
                                    payload.code,
                                    payload.signal,
                                    &[clean_err],
                                    Some(&err),
                                );
                                let _ = app2.emit(
                                    "session-exited",
                                    SessionExited {
                                        id: id2.clone(),
                                        serial: serial2.clone(),
                                        code: payload.code,
                                        signal: payload.signal,
                                        last_error,
                                        stderr: tech,
                                    },
                                );
                                let end = End::RestartFailed;
                                crate::activity::session_ended(&app2, &started, end);
                            }
                            break;
                        }
                        if user_stopped {
                            let _ = app2.emit(
                                "session-exited",
                                SessionExited {
                                    id: id2.clone(),
                                    serial: serial2.clone(),
                                    code: payload.code,
                                    signal: payload.signal,
                                    last_error: String::new(),
                                    stderr: String::new(),
                                },
                            );
                            crate::activity::session_ended(&app2, &started, End::Stopped);
                            break;
                        }
                        let (lines_50, last_5) = stderr_tail2
                            .lock()
                            .map(|mut tail| {
                                tail.finish();
                                (
                                    tail.last_lines(crate::state::MAX_STDERR_LINES),
                                    tail.last_lines(5),
                                )
                            })
                            .unwrap_or_default();
                        crate::kvm::debug_log::note(|| {
                            format_unexpected_exit_debug_note(
                                &serial2,
                                &id2,
                                pid,
                                payload.code,
                                payload.signal,
                                &last_5,
                            )
                        });
                        let technical_log = format_scrcpy_technical_log(
                            payload.code,
                            payload.signal,
                            &lines_50,
                            command_error.as_deref(),
                        );
                        let summary = unexpected_exit_summary(&lines_50, command_error.as_deref());
                        crate::activity::session_ended(&app2, &started, End::Died(&summary));
                        let _ = app2.emit(
                            "session-exited",
                            SessionExited {
                                id: id2.clone(),
                                serial: serial2.clone(),
                                code: payload.code,
                                signal: payload.signal,
                                last_error: summary,
                                stderr: technical_log,
                            },
                        );
                        break;
                    }
                    _ => {}
                }
            }
        });

        Ok(info)
    })
}

/// Ensure the target Android shared-storage upload folder exists (best-effort).
async fn ensure_phone_upload_dir_on_device(app: &AppHandle, serial: &str, dir: &str) {
    if let Ok(cmd) = adb_cmd(app).await {
        let shell_cmd = format!("mkdir -p {}", crate::phone_files::sh_quote(dir));
        let _ = cmd.args(["-s", serial, "shell", &shell_cmd]).output().await;
    }
}

pub fn check_mirror_vs_pc_sound(
    no_audio: bool,
    pc_sound_active: bool,
    phone_sound_active: bool,
    label: &str,
) -> Result<(), String> {
    if !no_audio && pc_sound_active {
        return Err(format!(
            "Stop PC sound on this phone first before starting {label} with sound."
        ));
    }
    if !no_audio && phone_sound_active {
        return Err(format!(
            "Stop the phone's sound on this PC first before starting {label} with sound."
        ));
    }
    Ok(())
}

pub fn check_session_args_vs_pc_sound(
    mode: &str,
    args: &[String],
    label: &str,
    pc_sound_active: bool,
    phone_sound_active: bool,
) -> Result<(), String> {
    if mode == "camera" {
        return Ok(());
    }
    let no_audio = args
        .iter()
        .any(|a| a == "--no-audio" || a == "--no-audio-playback");
    check_mirror_vs_pc_sound(no_audio, pc_sound_active, phone_sound_active, label)
}

/// Launch scrcpy for a device and track the session.
#[tauri::command]
pub async fn start_mirror(
    app: AppHandle,
    serial: String,
    settings: CoreSettings,
    wake_on_secure: Option<bool>,
    secure_detection: Option<bool>,
    preset: Option<String>,
) -> Result<SessionInfo, String> {
    let preset_kind = Preset::of(preset.as_deref(), settings.flex_display);
    check_mirror_vs_pc_sound(
        settings.no_audio,
        crate::phone_link::sound::is_pc_sound_active_for_serial(&app, &serial),
        crate::phone_link::phone_sound::active_for_serial(&app, &serial),
        preset_kind.conflict_label(),
    )?;
    let app_state = app.state::<AppState>();
    app_state.set_restore_launcher_for_serial(&serial, settings.restore_launcher_after_flex);
    app_state.set_keep_mirror_on_power_for_serial(&serial, settings.keep_mirror_on_power_press);
    let upload_dir = crate::transfer_paths::phone_upload_dir();
    ensure_phone_upload_dir_on_device(&app, &serial, &upload_dir).await;
    let flex_home_plan = if settings.flex_display && settings.flex_home == FlexHome::Anyflex {
        let probe = crate::flex_home::probe_component(&app, &serial).await;
        Some(AnyFlexPlan {
            enabled: true,
            probe,
        })
    } else {
        None
    };
    let args =
        build_scrcpy_args_for_home(&serial, &settings, flex_home_plan.map(|plan| plan.probe));
    let opts = WakeOpts {
        wake_on_secure: wake_on_secure.unwrap_or(true),
        secure_detection: secure_detection.unwrap_or(true),
    };
    let window = WindowSpec {
        preset: Preset::of(preset.as_deref(), settings.flex_display),
        embedded: settings.embedded,
        windowless: false,
    };
    spawn_session(
        &app,
        serial,
        args,
        false,
        "display",
        opts,
        window,
        flex_home_plan,
    )
    .await
}

/// Where this serial's camera is reached right now.
fn camera_road(app: &AppHandle, serial: &str) -> CameraRoad {
    let devices = crate::phone_link::known_devices(app).unwrap_or_default();
    choose_camera_road(serial, &devices)
}

fn no_camera_road(old_companion: bool) -> String {
    let why = if old_companion {
        VideoRefusal::TooOld
    } else {
        VideoRefusal::Offline
    };
    why.message().to_string()
}

async fn link_cameras(app: &AppHandle, device_id: &str) -> Result<Vec<CameraDeviceOption>, String> {
    let server = crate::phone_link::state(app)
        .ok()
        .and_then(|link| link.server())
        .ok_or_else(|| no_camera_road(false))?;
    let cameras = server
        .camera_list(device_id)
        .await
        .map_err(|why| why.message().to_string())?;
    Ok(cameras.into_iter().map(camera_option).collect())
}

fn camera_option(camera: CameraWire) -> CameraDeviceOption {
    let area = |size: &&String| {
        size.split_once('x')
            .and_then(|(w, h)| Some(w.parse::<u64>().ok()? * h.parse::<u64>().ok()?))
            .unwrap_or(0)
    };
    CameraDeviceOption {
        resolution: camera
            .sizes
            .iter()
            .max_by_key(area)
            .cloned()
            .unwrap_or_default(),
        id: camera.id,
        facing: camera.facing,
        fps: camera.fps,
        zoom_range: None,
        sizes: camera.sizes,
        zoom: camera.zoom,
        torch: Some(camera.torch),
        high_speed: camera.high_speed,
    }
}

/// Query cameras and supported sizes available on a device via scrcpy --list-camera-sizes.
#[tauri::command]
pub async fn list_device_cameras(
    app: AppHandle,
    serial: String,
) -> Result<Vec<CameraDeviceOption>, String> {
    let serial = match camera_road(&app, &serial) {
        CameraRoad::Adb { serial } => serial,
        CameraRoad::Link { device_id } => return link_cameras(&app, &device_id).await,
        CameraRoad::Nothing { old_companion } => return Err(no_camera_road(old_companion)),
    };
    let sizes_out = scrcpy_cmd(&app)
        .await?
        .args(["--serial", &serial, "--list-camera-sizes"])
        .output()
        .await
        .map_err(|e| e.to_string())?;
    let sizes_stdout = String::from_utf8_lossy(&sizes_out.stdout);
    let mut cameras = parse_list_camera_sizes_output(&sizes_stdout);
    if !cameras.is_empty() {
        return Ok(cameras);
    }

    let output = scrcpy_cmd(&app)
        .await?
        .args(["--serial", &serial, "--list-cameras"])
        .output()
        .await
        .map_err(|e| e.to_string())?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    cameras = parse_list_cameras_output(&stdout);
    if cameras.is_empty() && !output.status.success() {
        let err = summarize_scrcpy_error(&stderr, None);
        return Err(err);
    }
    Ok(cameras)
}

/// Launch scrcpy camera mode (or native Windows 11 Media Foundation virtual camera) for a device.
#[tauri::command]
pub async fn start_camera_mirror(
    app: AppHandle,
    serial: String,
    settings: CameraSettings,
) -> Result<SessionInfo, String> {
    let serial = match camera_road(&app, &serial) {
        CameraRoad::Adb { serial } => serial,
        // The link has no window to fall back to: the virtual camera or nothing.
        CameraRoad::Link { device_id } => {
            return start_link_camera(&app, device_id, &serial, &settings)
        }
        CameraRoad::Nothing { old_companion } => return Err(no_camera_road(old_companion)),
    };
    #[cfg(windows)]
    if crate::vcam::should_use_native_vcam(&settings) {
        return app.state::<crate::vcam::VcamState>().start_live_camera(
            &app,
            CameraSource::Adb,
            &serial,
            &settings,
        );
    }
    let args = build_scrcpy_camera_args(&serial, &settings);
    let window = WindowSpec {
        preset: Preset::Mirror,
        embedded: settings.embedded,
        windowless: false,
    };
    let opts = WakeOpts::default();
    spawn_session(&app, serial, args, false, "camera", opts, window, None).await
}

#[cfg(windows)]
fn start_link_camera(
    app: &AppHandle,
    device_id: String,
    serial: &str,
    settings: &CameraSettings,
) -> Result<SessionInfo, String> {
    let camera = app.state::<crate::vcam::VcamState>();
    if !camera.status().supported {
        return Err("Using the camera without Wireless Debugging needs Windows 11. Turn Wireless Debugging on on the phone instead.".to_string());
    }
    if settings.virtual_camera == Some(false) {
        return Err("Turn on the virtual camera in Settings > Phone mirroring > Camera to use the camera without Wireless Debugging.".to_string());
    }
    camera.start_live_camera(app, CameraSource::Link { device_id }, serial, settings)
}

#[cfg(not(windows))]
fn start_link_camera(
    _app: &AppHandle,
    _device_id: String,
    _serial: &str,
    _settings: &CameraSettings,
) -> Result<SessionInfo, String> {
    Err("Using the camera without Wireless Debugging needs Windows 11. Turn Wireless Debugging on on the phone instead.".to_string())
}

#[cfg(windows)]
struct ShortcutFocusGuard {
    current_thread: u32,
    target_thread: u32,
    attached: bool,
}

#[cfg(windows)]
impl Drop for ShortcutFocusGuard {
    fn drop(&mut self) {
        if self.attached {
            extern "system" {
                fn AttachThreadInput(id_attach: u32, id_attach_to: u32, f_attach: i32) -> i32;
            }
            unsafe {
                let _ = AttachThreadInput(self.current_thread, self.target_thread, 0);
            }
        }
    }
}

/// Focus an embedded or standalone scrcpy window before synthesizing a shortcut.
/// Always calls `SetForegroundWindow` on the root top-level window (required when
/// `hwnd` is a reparented `WS_CHILD`) and `SetFocus` on `hwnd` itself.
#[cfg(windows)]
unsafe fn focus_scrcpy_for_shortcut(
    hwnd: windows::Win32::Foundation::HWND,
) -> (ShortcutFocusGuard, bool) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetAncestor, GetForegroundWindow, GetWindowThreadProcessId, SetForegroundWindow, GA_ROOT,
    };
    extern "system" {
        fn AttachThreadInput(id_attach: u32, id_attach_to: u32, f_attach: i32) -> i32;
        fn GetCurrentThreadId() -> u32;
        fn SetFocus(hWnd: HWND) -> HWND;
    }

    let root = GetAncestor(hwnd, GA_ROOT);
    let fg_target = if !root.0.is_null() { root } else { hwnd };
    let target_thread = GetWindowThreadProcessId(hwnd, None);
    let current_thread = GetCurrentThreadId();
    let attached = target_thread != 0
        && target_thread != current_thread
        && AttachThreadInput(current_thread, target_thread, 1) != 0;

    let _ = SetForegroundWindow(fg_target);
    let _ = SetFocus(hwnd);
    std::thread::sleep(std::time::Duration::from_millis(50));
    let fg_ok = GetForegroundWindow() == fg_target;
    (
        ShortcutFocusGuard {
            current_thread,
            target_thread,
            attached,
        },
        fg_ok,
    )
}

/// Synthesize a scrcpy client shortcut chord (`RCtrl [+ Shift] + key`)
/// matching `--shortcut-mod=rctrl`.
#[cfg(windows)]
unsafe fn inject_scrcpy_mod_chord(vk: u8, scan: u8, key_flags: u32, shift: bool) {
    extern "system" {
        fn keybd_event(b_vk: u8, b_scan: u8, dw_flags: u32, dw_extra_info: usize);
    }
    const VK_RCONTROL: u8 = 0xA3;
    const VK_SHIFT: u8 = 0x10;
    const KEYEVENTF_EXTENDEDKEY: u32 = 0x0001;
    const KEYEVENTF_KEYUP: u32 = 0x0002;

    keybd_event(VK_RCONTROL, 0x1D, KEYEVENTF_EXTENDEDKEY, 0);
    if shift {
        keybd_event(VK_SHIFT, 0x2A, 0, 0);
    }
    keybd_event(vk, scan, key_flags, 0);
    keybd_event(vk, scan, key_flags | KEYEVENTF_KEYUP, 0);
    if shift {
        keybd_event(VK_SHIFT, 0x2A, KEYEVENTF_KEYUP, 0);
    }
    keybd_event(
        VK_RCONTROL,
        0x1D,
        KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP,
        0,
    );
}

#[tauri::command]
pub fn send_camera_shortcut(
    app: AppHandle,
    serial: String,
    action: String,
    session_id: Option<String>,
) -> Result<(), String> {
    // The session keeps the serial it started under; adb may name the phone since then.
    let vcam = app.state::<crate::vcam::VcamState>();
    let camera = crate::vcam::shortcut_camera(
        vcam.active_session_info().map(|s| s.serial),
        &serial,
        |serial| crate::phone_link::state(&app).ok()?.device_of(serial),
    );
    if let Some(res) = camera.and_then(|camera| vcam.handle_shortcut(&camera, &action)) {
        return res;
    }
    // No window and no adb behind a phone only the link reaches.
    let link = app.try_state::<std::sync::Arc<crate::phone_link::PhoneLink>>();
    if link.map_or_else(
        || serial.starts_with(crate::phone_link::linking::SERIAL_PREFIX),
        |link| link.no_adb(&serial),
    ) {
        return Err("Start the camera first.".to_string());
    }
    #[cfg(windows)]
    {
        use windows::core::BOOL;
        use windows::Win32::Foundation::{HWND, LPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{
            EnumWindows, GetWindowThreadProcessId, IsWindowVisible,
        };

        struct EnumData {
            target_pid: u32,
            hwnd: Option<HWND>,
        }

        unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
            if IsWindowVisible(hwnd).as_bool() {
                let mut pid = 0u32;
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
                let data = &mut *(lparam.0 as *mut EnumData);
                if pid == data.target_pid {
                    data.hwnd = Some(hwnd);
                    return BOOL(0);
                }
            }
            BOOL(1)
        }

        let embedded_hwnd = if let Some(sid) = session_id.as_deref() {
            let pid = {
                let state = app.state::<AppState>();
                let map = state.sessions.lock().map_err(poison_error)?;
                map.get(sid)
                    .filter(|s| s.serial == serial)
                    .map(|s| s.pid)
                    .ok_or_else(|| "Session is no longer running".to_string())?
            };
            crate::embed::get_embedded_scrcpy_hwnd_for_pid(&serial, pid).map(|h| HWND(h as *mut _))
        } else {
            crate::embed::get_embedded_scrcpy_hwnd(&serial).map(|h| HWND(h as *mut _))
        };

        let hwnd = if let Some(h) = embedded_hwnd {
            Some(h)
        } else {
            let target_pid = {
                let state = app.state::<AppState>();
                let map = state.sessions.lock().map_err(poison_error)?;
                if let Some(sid) = session_id.as_deref() {
                    map.get(sid).filter(|s| s.serial == serial).map(|s| s.pid)
                } else {
                    map.values()
                        .find(|s| s.serial == serial && s.mode == "camera")
                        .or_else(|| map.values().find(|s| s.serial == serial))
                        .map(|s| s.pid)
                }
            };

            let mut by_pid = None;
            if let Some(pid) = target_pid {
                let mut data = EnumData {
                    target_pid: pid,
                    hwnd: None,
                };
                let _ = unsafe {
                    EnumWindows(Some(enum_proc), LPARAM(&mut data as *mut EnumData as isize))
                };
                by_pid = data.hwnd;
            }

            by_pid
        };

        let hwnd = hwnd.ok_or_else(|| format!("scrcpy camera window for {} not found", serial))?;
        unsafe {
            let _focus_guard = focus_scrcpy_for_shortcut(hwnd);

            const VK_T: u8 = 0x54;
            const VK_LEFT: u8 = 0x25;
            const VK_UP: u8 = 0x26;
            const VK_RIGHT: u8 = 0x27;
            const VK_DOWN: u8 = 0x28;
            const KEYEVENTF_EXTENDEDKEY: u32 = 0x0001;

            let (vk, key_flags, shift) = match action.as_str() {
                "torch_on" => (VK_T, 0, false),
                "torch_off" => (VK_T, 0, true),
                "zoom_in" => (VK_UP, KEYEVENTF_EXTENDEDKEY, false),
                "zoom_out" => (VK_DOWN, KEYEVENTF_EXTENDEDKEY, false),
                "rotate" | "rotate_cw" => (VK_RIGHT, KEYEVENTF_EXTENDEDKEY, false),
                "rotate_ccw" => (VK_LEFT, KEYEVENTF_EXTENDEDKEY, false),
                _ => {
                    return Err(format!("unknown camera shortcut action: {}", action));
                }
            };
            inject_scrcpy_mod_chord(vk, 0, key_flags, shift);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (app, serial, action, session_id);
    }
    Ok(())
}

/// Mutate scrcpy argument list to add or remove `--turn-screen-off`.
fn toggle_screen_off_args(args: &[String], off: bool) -> Vec<String> {
    let mut out: Vec<String> = args
        .iter()
        .filter(|a| a.as_str() != "--turn-screen-off")
        .cloned()
        .collect();
    if off {
        out.push("--turn-screen-off".to_string());
    }
    out
}

pub(crate) fn restart_screen_off_args(args: &[String], off: bool) -> Vec<String> {
    let toggled = toggle_screen_off_args(args, off);
    toggle_record_args(&toggled, None)
}

/// Preserve standalone scrcpy window position and client size across in-place
/// restarts (`--window-x`, `--window-y`, `--window-width`, `--window-height`).
/// No-op for embedded (`--window-borderless`), fullscreen, or minimized windows.
pub(crate) fn apply_window_geometry_args(
    args: &[String],
    rect: Option<&MirrorRect>,
) -> Vec<String> {
    if args
        .iter()
        .any(|a| a == "--window-borderless" || a == "--fullscreen")
    {
        return args.to_vec();
    }
    let Some(r) = rect else {
        return args.to_vec();
    };
    if r.minimized
        || r.client_width <= 0
        || r.client_height <= 0
        || r.x <= -30_000
        || r.y <= -30_000
    {
        return args.to_vec();
    }
    let mut out: Vec<String> = args
        .iter()
        .filter(|a| {
            !a.starts_with("--window-x=")
                && !a.starts_with("--window-y=")
                && !a.starts_with("--window-width=")
                && !a.starts_with("--window-height=")
        })
        .cloned()
        .collect();
    out.push(format!("--window-x={}", r.x));
    out.push(format!("--window-y={}", r.y));
    out.push(format!("--window-width={}", r.client_width));
    out.push(format!("--window-height={}", r.client_height));
    out
}

/// True when `dumpsys power` reports the device is asleep or dozing (physical screen off
/// at the OS power layer, which scrcpy's display-power shortcut alone cannot wake).
pub(crate) fn is_phone_asleep(dumpsys_power: &str) -> bool {
    dumpsys_power.lines().any(|line| {
        let t = line.trim();
        t.contains("mWakefulness=Asleep") || t.contains("mWakefulness=Dozing")
    })
}

/// Choose the adb keyevent args for the control bar's Power button: when asleep/dozing,
/// wake the default display (`-d 0`) via `KEYCODE_WAKEUP` (224); otherwise `KEYCODE_POWER` (26).
pub(crate) fn resolve_power_key_args(serial: &str, dumpsys_power: &str) -> Vec<String> {
    if is_phone_asleep(dumpsys_power) {
        keyevent_args(serial, 224, Some(0))
    } else {
        keyevent_args(serial, 26, None)
    }
}

async fn query_phone_wakefulness_asleep(app: &AppHandle, serial: &str) -> bool {
    let Ok(cmd) = adb_cmd(app).await else {
        return false;
    };
    let Ok(out) = cmd
        .args(["-s", serial, "shell", "dumpsys", "power"])
        .output()
        .await
    else {
        return false;
    };
    is_phone_asleep(&String::from_utf8_lossy(&out.stdout))
}

pub(crate) async fn wake_phone_default_display(
    app: &AppHandle,
    serial: &str,
) -> Result<(), String> {
    let args = keyevent_args(serial, 224, Some(0));
    let out = adb_cmd(app)
        .await?
        .args(args)
        .output()
        .await
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

static IN_PLACE_RESTART_LOCKS: std::sync::OnceLock<
    std::sync::Mutex<HashMap<String, std::sync::Arc<tokio::sync::Mutex<()>>>>,
> = std::sync::OnceLock::new();

fn in_place_restart_lock(serial: &str) -> std::sync::Arc<tokio::sync::Mutex<()>> {
    let map = IN_PLACE_RESTART_LOCKS.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .entry(serial.to_string())
        .or_insert_with(|| std::sync::Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

struct SerialRestartGuard {
    app: AppHandle,
    serial: String,
}

impl SerialRestartGuard {
    fn new(app: &AppHandle, serial: &str) -> Self {
        if let Some(st) = app.try_state::<AppState>() {
            st.begin_serial_restart(serial);
        }
        Self {
            app: app.clone(),
            serial: serial.to_string(),
        }
    }

    fn from_already_begun(app: &AppHandle, serial: &str) -> Self {
        Self {
            app: app.clone(),
            serial: serial.to_string(),
        }
    }
}

impl Drop for SerialRestartGuard {
    fn drop(&mut self) {
        if let Some(st) = self.app.try_state::<AppState>() {
            st.finish_serial_restart(&self.serial);
        }
        // A restart that failed leaves no session, and its windows have to go.
        crate::session_windows::changed(&self.app);
    }
}

struct InPlaceRestartOptions<'a> {
    serial: &'a str,
    expected_session_id: Option<&'a str>,
    reason: &'a str,
    missing_err: &'a str,
    wake_display_first: bool,
}

/// Single race-free choke point for all in-place session restarts (screen-off toggle,
/// recording start/stop, audio buffer, Flex idle/orientation recovery).
async fn restart_session_in_place<P, F>(
    app: &AppHandle,
    opts: InPlaceRestartOptions<'_>,
    pred: P,
    transform_args: F,
) -> Result<SessionInfo, String>
where
    P: FnMut(&Session) -> bool,
    F: FnOnce(&[String]) -> Result<Vec<String>, String>,
{
    let InPlaceRestartOptions {
        serial,
        expected_session_id,
        reason,
        missing_err,
        wake_display_first,
    } = opts;
    let lock = in_place_restart_lock(serial);
    let _restart_guard = lock.lock().await;

    if wake_display_first {
        let _ = wake_phone_default_display(app, serial).await;
    }

    let pc_sound_active = crate::phone_link::sound::is_pc_sound_active_for_serial(app, serial);
    let phone_sound_active = crate::phone_link::phone_sound::active_for_serial(app, serial);
    if pc_sound_active || phone_sound_active {
        let conflict = {
            let state = app.state::<AppState>();
            let map = state.sessions.lock().map_err(crate::state::poison_error)?;
            let target = if let Some(sid) = expected_session_id {
                map.get(sid).filter(|s| s.serial == serial)
            } else {
                crate::session_windows::default_session(
                    map.iter()
                        .filter(|(_, s)| s.serial == serial)
                        .map(|(k, s)| (k.clone(), s.mode.as_str(), s.window, s.started_at)),
                )
                .and_then(|id| map.get(&id))
            };
            target.map(|s| {
                (
                    s.mode.clone(),
                    s.args.clone(),
                    s.window.preset.conflict_label(),
                )
            })
        };
        if let Some((mode, args, label)) = conflict {
            check_session_args_vs_pc_sound(
                &mode,
                &args,
                label,
                pc_sound_active,
                phone_sound_active,
            )?;
        }
    }

    let ended = {
        let state = app.state::<AppState>();
        state.begin_in_place_restart(serial, expected_session_id, pred)?
    };
    let Some((old, flex_req)) = ended else {
        return Err(missing_err.to_string());
    };
    let _serial_guard = SerialRestartGuard::from_already_begun(app, serial);

    let old_id = old.id.clone();
    let old_pid = old.pid;
    let old_mode = old.mode.clone();
    let old_window = old.window;
    let old_flex_home = old.flex_home.as_ref().map(|runtime| runtime.plan());
    let opts = WakeOpts {
        wake_on_secure: old.wake.wake_on_secure,
        secure_detection: old.wake.secure_detection,
    };

    let live_rect = if !old
        .args
        .iter()
        .any(|a| a == "--window-borderless" || a == "--fullscreen")
    {
        mirror_rect(format!("AnyLeap \u{2014} {}", serial))
    } else {
        None
    };

    let base_args = transform_args(&old.args)?;
    // The restarting session's own window: its process still runs here.
    let flex_window =
        crate::flex_orientation::flex_window_of(&old.args, old_window.embedded, old_pid);
    let flex_args = resolve_flex_restart_args(app, serial, &base_args, flex_window);
    let new_args = apply_window_geometry_args(&flex_args, live_rect.as_ref());

    let _ = app.emit(
        "session-restarting",
        SessionRestarting {
            id: old_id.clone(),
            serial: serial.to_string(),
            reason: reason.to_string(),
            embedded: old_window.embedded,
        },
    );

    let _ = stop_child_gracefully(old.child, old_pid, serial).await;
    crate::embed::remove_embedded_scrcpy_hwnd_for_pid(serial, old_pid);
    if let Some(req) = flex_req {
        run_flex_end_cleanup(app, req).await;
    }

    match spawn_session_inner(
        app,
        serial.to_string(),
        new_args,
        false,
        &old_mode,
        false,
        opts,
        old_window,
        old_flex_home,
    )
    .await
    {
        Ok(info) => Ok(info),
        Err(err) => {
            let clean_err = crate::state::strip_notification_text_from_stderr_line(&err);
            let last_error = if clean_err.is_empty() {
                UNEXPECTED_EXIT_BANNER.to_string()
            } else {
                clean_err.clone()
            };
            crate::kvm::debug_log::note(|| {
                format!("SCRCPY_RESTART_FAILED serial={serial} id={old_id} reason={reason} err={clean_err}")
            });
            let tech = format_scrcpy_technical_log(None, None, &[clean_err], Some(&err));
            // Nothing is logged for it: the session was being replaced.
            let _ = app.emit(
                "session-exited",
                SessionExited {
                    id: old_id,
                    serial: serial.to_string(),
                    code: None,
                    signal: None,
                    last_error,
                    stderr: tech,
                },
            );
            Err(err)
        }
    }
}

pub(crate) async fn restart_with_screen_off_for_session(
    app: AppHandle,
    serial: String,
    expected_session_id: Option<&str>,
    off: bool,
) -> Result<SessionInfo, String> {
    let res = restart_session_in_place(
        &app,
        InPlaceRestartOptions {
            serial: &serial,
            expected_session_id,
            reason: "screen-off",
            missing_err: "no active mirror for this device",
            wake_display_first: !off,
        },
        |_| true,
        |args| Ok(restart_screen_off_args(args, off)),
    )
    .await;

    if let Some(st) = app.try_state::<AppState>() {
        st.clear_woke_by_us(&serial);
    }
    if res.is_ok() {
        let _ = app.emit(
            "screen-power",
            serde_json::json!({ "serial": serial, "off": off }),
        );
    }
    res
}

/// Toggle scrcpy screen power mode deterministically by restarting the session
/// in place with `--turn-screen-off` added or removed, keeping the current
/// window, size, and embed.
///
/// Shortcut injection (`keybd_event` / `PostMessageW`) is not deterministic for
/// an embedded `WS_CHILD` scrcpy window: WebView2 owns focus inside the
/// foreground host window so `keybd_event` routes to WebView2, and SDL3
/// ignores posted `WM_KEYDOWN` messages without matching keyboard state.
///
/// Never sends `KEYCODE_POWER` (26) or `KEYCODE_SLEEP` (223).
#[tauri::command]
pub async fn restart_with_screen_off(
    app: AppHandle,
    serial: String,
    off: bool,
    session_id: Option<String>,
) -> Result<SessionInfo, String> {
    restart_with_screen_off_for_session(app, serial, session_id.as_deref(), off).await
}

async fn wait_for_pid_exit(pid: u32, timeout_ms: u32) -> bool {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
        use windows::Win32::System::Threading::{
            OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
        };
        tokio::task::spawn_blocking(move || unsafe {
            if let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
                let wait = WaitForSingleObject(handle, timeout_ms);
                let _ = CloseHandle(handle);
                wait == WAIT_OBJECT_0
            } else {
                true
            }
        })
        .await
        .unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        let _ = (pid, timeout_ms);
        true
    }
}

/// Stop a scrcpy child gracefully on Windows (WM_CLOSE -> wait -> fallback kill)
/// so active recordings finalize their MP4 container cleanly.
async fn stop_child_gracefully(
    child: tauri_plugin_shell::process::CommandChild,
    pid: u32,
    serial: &str,
) -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows::core::BOOL;
        use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{
            EnumWindows, GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
        };

        struct EnumPids {
            target_pid: u32,
            hwnds: Vec<isize>,
        }

        unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let mut win_pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut win_pid));
            let data = &mut *(lparam.0 as *mut EnumPids);
            if win_pid == data.target_pid {
                data.hwnds.push(hwnd.0 as isize);
            }
            BOOL(1)
        }

        let mut data = EnumPids {
            target_pid: pid,
            hwnds: Vec::new(),
        };
        let _ =
            unsafe { EnumWindows(Some(enum_proc), LPARAM(&mut data as *mut EnumPids as isize)) };
        if let Some(emb) = crate::embed::get_embedded_scrcpy_hwnd_for_pid(serial, pid) {
            if !data.hwnds.contains(&emb) {
                data.hwnds.push(emb);
            }
        }

        if !data.hwnds.is_empty() {
            for h in &data.hwnds {
                let _ = unsafe {
                    PostMessageW(Some(HWND(*h as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0))
                };
            }
            if wait_for_pid_exit(pid, 4000).await {
                drop(child);
                return Ok(());
            }
        }
    }
    #[cfg(not(windows))]
    let _ = (pid, serial);

    let res = child.kill().map_err(|e| e.to_string());
    let _ = wait_for_pid_exit(pid, 2000).await;
    res
}

fn cleanup_mirror_window_after_end(app: &AppHandle, serial: &str, pid: u32) {
    crate::flex_watch::reset_backoff_for_serial(serial);
    crate::embed::remove_embedded_scrcpy_hwnd_for_pid(serial, pid);
    if !has_active_or_restarting_session_for_serial(app, serial) {
        crate::mirror_keep_alive::reset_for_serial(serial);
        if let Some(st) = app.try_state::<AppState>() {
            st.clear_woke_by_us(serial);
        }
        let mirror_label = mirror_label_for_serial(serial);
        if let Some(w) = app.get_webview_window(&mirror_label) {
            let _ = w.destroy();
        }
        let app_clean = app.clone();
        let mirror_label_clean = mirror_label.clone();
        let serial_clean = serial.to_string();
        tauri::async_runtime::spawn(async move {
            for _ in 0..12 {
                tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                if has_active_or_restarting_session_for_serial(&app_clean, &serial_clean) {
                    break;
                }
                if let Some(w) = app_clean.get_webview_window(&mirror_label_clean) {
                    let _ = w.destroy();
                    break;
                }
            }
        });
    }
}

/// Stop a running session by gracefully closing its scrcpy child.
#[tauri::command]
pub async fn stop_mirror(
    app: AppHandle,
    state: State<'_, AppState>,
    session_id: String,
) -> Result<(), String> {
    if app
        .state::<crate::vcam::VcamState>()
        .stop_if_session(&app, &session_id)
    {
        return Ok(());
    }
    // Take ownership out of the map through the single choke point, then stop outside the lock.
    let ended = state.end_session(&session_id, crate::state::FlexEndPath::UserStop, false)?;
    if let Some((s, flex_req)) = ended {
        state.mark_user_stopped(&session_id);
        let serial = s.serial.clone();
        let pid = s.pid;
        cleanup_mirror_window_after_end(&app, &serial, pid);
        if !has_active_or_restarting_session_for_serial(&app, &serial) {
            crate::mirror_keep_alive::reset_for_serial(&serial);
            state.clear_woke_by_us(&serial);
        }
        let stop_res = stop_child_gracefully(s.child, pid, &serial).await;
        if let Some(req) = flex_req {
            run_flex_end_cleanup(&app, req).await;
        }
        stop_res
    } else {
        Err("no such session".into())
    }
}
/// Parse `cmd package resolve-activity --brief -a android.intent.action.MAIN -c android.intent.category.HOME`:
/// reads the last non-empty line containing `/` and returns the package name before `/`.
pub(crate) fn parse_resolved_home_package(stdout: &str) -> Option<String> {
    let last_line = stdout
        .lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty() && l.contains('/'))?;
    let (pkg, _) = last_line.split_once('/')?;
    let pkg = pkg.trim();
    if pkg.is_empty() || pkg.contains(' ') || !pkg.contains('.') {
        return None;
    }
    Some(pkg.to_string())
}

/// True when the phone screen is awake/on and not locked (keyguard dismissed).
pub(crate) fn is_screen_on_and_unlocked(power_out: &str, window_out: &str) -> bool {
    crate::flex_watch::parse_phone_power_state(power_out, window_out, false)
        == crate::flex_watch::PhonePowerState::Active
}

async fn query_phone_screen_ready(app: &AppHandle, serial: &str) -> Option<bool> {
    let cmd = adb_cmd(app).await.ok()?;
    let out = tokio::time::timeout(
        crate::flex_watch::power_probe_timeout(),
        cmd.args(["-s", serial, "shell", crate::flex_watch::POWER_PROBE_SCRIPT])
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    if !out.status.success() && out.stdout.is_empty() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let (power, window) = stdout.split_once("__FL_WIN__").unwrap_or((&stdout, ""));
    if power.trim().is_empty() && window.trim().is_empty() {
        return None;
    }
    Some(is_screen_on_and_unlocked(power, window))
}

async fn is_adb_device_connected(app: &AppHandle, serial: &str) -> bool {
    let Ok(cmd) = adb_cmd(app).await else {
        return false;
    };
    match tokio::time::timeout(
        std::time::Duration::from_secs(2),
        cmd.args(["-s", serial, "get-state"]).output(),
    )
    .await
    {
        Ok(Ok(out)) => {
            out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "device"
        }
        _ => false,
    }
}

async fn restore_home_launcher(
    app: &AppHandle,
    serial: &str,
) -> crate::state::LauncherRestoreResult {
    use crate::state::LauncherRestoreResult;

    let res = async {
        let cmd = adb_cmd(app)
            .await
            .map_err(|_| LauncherRestoreResult::AdbErr)?;
        let out = cmd
            .args([
                "-s",
                serial,
                "shell",
                "cmd",
                "package",
                "resolve-activity",
                "--brief",
                "-a",
                "android.intent.action.MAIN",
                "-c",
                "android.intent.category.HOME",
            ])
            .output()
            .await
            .map_err(|_| LauncherRestoreResult::AdbErr)?;
        if !out.status.success() {
            return Err(LauncherRestoreResult::AdbErr);
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        let Some(pkg) = parse_resolved_home_package(&stdout) else {
            return Err(LauncherRestoreResult::NoHomePkg);
        };
        let cmd = adb_cmd(app)
            .await
            .map_err(|_| LauncherRestoreResult::AdbErr)?;
        let stop_out = cmd
            .args(["-s", serial, "shell", "am", "force-stop", &pkg])
            .output()
            .await
            .map_err(|_| LauncherRestoreResult::AdbErr)?;
        if !stop_out.status.success() {
            return Err(LauncherRestoreResult::AdbErr);
        }
        let cmd = adb_cmd(app)
            .await
            .map_err(|_| LauncherRestoreResult::AdbErr)?;
        let home_out = cmd
            .args(["-s", serial, "shell", "input", "-d", "0", "keyevent", "3"])
            .output()
            .await
            .map_err(|_| LauncherRestoreResult::AdbErr)?;
        if !home_out.status.success() {
            return Err(LauncherRestoreResult::AdbErr);
        }
        Ok(LauncherRestoreResult::Ok)
    }
    .await;

    let result = match res {
        Ok(r) | Err(r) => r,
    };
    crate::kvm::debug_log::note(|| format!("LAUNCHER_RESTORE result={}", result.as_str()));
    result
}

/// Core testable executor for the Flex session end choke point.
pub(crate) async fn execute_flex_end_cleanup_with<
    FReset,
    FutReset,
    FQuery,
    FutQuery,
    FRestore,
    FutRestore,
    FDefer,
>(
    req: &crate::state::FlexCleanupRequest,
    reset_display: FReset,
    query_ready: FQuery,
    run_restore: FRestore,
    defer_restore: FDefer,
) -> crate::state::FlexRestoreOutcome
where
    FReset: FnOnce() -> FutReset,
    FutReset: std::future::Future<Output = ()>,
    FQuery: FnOnce() -> FutQuery,
    FutQuery: std::future::Future<Output = Option<bool>>,
    FRestore: FnOnce() -> FutRestore,
    FutRestore: std::future::Future<Output = crate::state::LauncherRestoreResult>,
    FDefer: FnOnce(),
{
    use crate::state::{decide_flex_restore_outcome, FlexRestoreOutcome};

    if req.skip_for_restart {
        let outcome = FlexRestoreOutcome::SkippedRestart;
        crate::kvm::debug_log::note(|| {
            format!(
                "FLEX_END path={} restore={}",
                req.path.as_str(),
                outcome.as_str()
            )
        });
        return outcome;
    }

    reset_display().await;

    if !req.restore_launcher {
        let outcome = FlexRestoreOutcome::SkippedSetting;
        crate::kvm::debug_log::note(|| {
            format!(
                "FLEX_END path={} restore={}",
                req.path.as_str(),
                outcome.as_str()
            )
        });
        return outcome;
    }

    let screen_ready = query_ready().await;
    let outcome = decide_flex_restore_outcome(false, true, screen_ready);
    crate::kvm::debug_log::note(|| {
        format!(
            "FLEX_END path={} restore={}",
            req.path.as_str(),
            outcome.as_str()
        )
    });

    match outcome {
        FlexRestoreOutcome::Run => {
            let _ = run_restore().await;
        }
        FlexRestoreOutcome::Deferred => {
            defer_restore();
        }
        FlexRestoreOutcome::SkippedSetting | FlexRestoreOutcome::SkippedRestart => {}
    }
    outcome
}

async fn reset_flex_display_metrics(app: &AppHandle, serial: &str) {
    if let Ok(cmd) = adb_cmd(app).await {
        let _ = cmd
            .args(["-s", serial, "shell", "wm", "density", "reset"])
            .output()
            .await;
    }
    if let Ok(cmd) = adb_cmd(app).await {
        let _ = cmd
            .args(["-s", serial, "shell", "wm", "size", "reset"])
            .output()
            .await;
    }
}

fn spawn_deferred_launcher_restore(app: &AppHandle, serial: &str) {
    // Screen is off or phone is locked: defer launcher force-stop until the screen wakes
    // & unlocks during the connection so we never yank a sleeping/busy user to home.
    let already_pending = app
        .try_state::<AppState>()
        .map(|st| {
            let had = st.has_pending_launcher_restore(serial);
            st.mark_pending_launcher_restore(serial);
            had
        })
        .unwrap_or(true);
    if already_pending {
        return;
    }

    let app_w = app.clone();
    let serial_w = serial.to_string();
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            let still_pending = app_w
                .try_state::<AppState>()
                .map(|st| st.has_pending_launcher_restore(&serial_w))
                .unwrap_or(false);
            if !still_pending {
                break;
            }
            if !is_adb_device_connected(&app_w, &serial_w).await {
                if let Some(st) = app_w.try_state::<AppState>() {
                    st.clear_pending_launcher_restore(&serial_w);
                }
                break;
            }
            if query_phone_screen_ready(&app_w, &serial_w).await == Some(true) {
                if let Some(st) = app_w.try_state::<AppState>() {
                    st.clear_pending_launcher_restore(&serial_w);
                }
                let _ = restore_home_launcher(&app_w, &serial_w).await;
                break;
            }
        }
    });
}

/// Single choke point for Flex virtual display cleanup and home launcher restore.
pub async fn run_flex_end_cleanup(app: &AppHandle, req: crate::state::FlexCleanupRequest) {
    let serial = req.serial.clone();
    execute_flex_end_cleanup_with(
        &req,
        || reset_flex_display_metrics(app, &serial),
        || async {
            let ready = query_phone_screen_ready(app, &serial).await;
            if ready.is_none() && !is_adb_device_connected(app, &serial).await {
                // Device is already unreachable over ADB: run restore path immediately so
                // `LAUNCHER_RESTORE result=adb_err` is logged without leaking a 3s poll loop.
                return Some(true);
            }
            ready
        },
        || async {
            if let Some(st) = app.try_state::<AppState>() {
                st.clear_pending_launcher_restore(&serial);
            }
            restore_home_launcher(app, &serial).await
        },
        || spawn_deferred_launcher_restore(app, &serial),
    )
    .await;
}

/// Clean up virtual display remnants on Android: reset density & size, and restore the
/// default home launcher when `restore_launcher` is enabled and the phone is awake and unlocked
/// (or defer until the next time the screen turns on while connected).
pub async fn cleanup_flex_display_with_restore(
    app: &AppHandle,
    serial: &str,
    restore_launcher: bool,
) {
    run_flex_end_cleanup(
        app,
        crate::state::FlexCleanupRequest {
            serial: serial.to_string(),
            restore_launcher,
            path: crate::state::FlexEndPath::UserStop,
            skip_for_restart: false,
        },
    )
    .await;
}

/// Clean up virtual display remnants on Android: reset density & size, and restart the home launcher
/// so physical phone display icons and grid layout are restored to native metrics.
pub async fn cleanup_flex_display(app: &AppHandle, serial: &str) {
    cleanup_flex_display_with_restore(app, serial, true).await;
}

/// Reset any display overrides on the physical device (wm density/size reset + launcher restart).
#[tauri::command]
pub async fn reset_device_display(app: AppHandle, serial: String) -> Result<(), String> {
    cleanup_flex_display(&app, &serial).await;
    Ok(())
}

/// List currently running sessions.
#[tauri::command]
pub fn list_sessions(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Vec<SessionInfo>, String> {
    let mut sessions: Vec<SessionInfo> = state
        .sessions
        .lock()
        .map_err(poison_error)?
        .values()
        .map(|s| SessionInfo {
            id: s.id.clone(),
            serial: s.serial.clone(),
            pid: s.pid,
            started_at: s.started_at,
            mode: s.mode.clone(),
            recording_path: recording_path_from_args(&s.args),
            turn_screen_off: turn_screen_off_from_args(&s.args),
            embedded: s.window.embedded,
            windowless: s.window.windowless,
        })
        .collect();
    if let Some(vcam_session) = app.state::<crate::vcam::VcamState>().active_session_info() {
        sessions.push(vcam_session);
    }
    Ok(sessions)
}

/// Discover wireless adb services on the LAN via `adb mdns services`.
#[tauri::command]
pub async fn discover_wireless(app: AppHandle) -> Result<Vec<MdnsService>, String> {
    let output = adb_cmd(&app)
        .await?
        .args(["mdns", "services"])
        .output()
        .await
        .map_err(|e| e.to_string())?;
    // Empty discovery is normal (not an error); only surface a real failure.
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        let err = err.trim();
        if !err.is_empty() {
            return Err(format!("adb mdns services failed: {err}"));
        }
    }
    Ok(parse_mdns_services(&String::from_utf8_lossy(
        &output.stdout,
    )))
}

/// Pair with a device using a 6-digit pairing code (Android 11+ wireless debugging).
#[tauri::command]
pub async fn pair_device(
    app: AppHandle,
    host: String,
    port: u16,
    code: String,
) -> Result<String, String> {
    let target = format!("{host}:{port}");
    let output = adb_cmd(&app)
        .await?
        .args(["pair", &target, &code])
        .output()
        .await
        .map_err(|e| e.to_string())?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let combined = format!("{stdout}\n{}", String::from_utf8_lossy(&output.stderr));
    if combined.to_lowercase().contains("successfully paired") {
        Ok(stdout.trim().to_string())
    } else {
        let msg = combined.trim();
        Err(if msg.is_empty() {
            "adb pair failed (no output)".to_string()
        } else {
            msg.to_string()
        })
    }
}

async fn try_adb_connect(app: &AppHandle, host: &str, port: u16) -> Result<String, String> {
    let target = format!("{host}:{port}");
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(4),
        adb_cmd(app).await?.args(["connect", &target]).output(),
    )
    .await
    .map_err(|_| format!("adb connect {target} timed out"))?
    .map_err(|e| e.to_string())?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let combined = format!("{stdout}\n{}", String::from_utf8_lossy(&output.stderr));
    let low = combined.to_lowercase();
    if low.contains("connected to") && !low.contains("failed") && !low.contains("cannot") {
        Ok(stdout.trim().to_string())
    } else {
        let msg = combined.trim();
        Err(if msg.is_empty() {
            "adb connect failed (no output)".to_string()
        } else {
            msg.to_string()
        })
    }
}

/// Port 0: `host` is a whole adb serial, such as an mDNS service name.
fn disconnect_target(host: String, port: u16) -> String {
    if port == 0 {
        host
    } else {
        format!("{host}:{port}")
    }
}

const MSG_CANNOT_DISCONNECT: &str = "adb could not disconnect this wireless debugging connection. Turn Wireless debugging off on the phone to end it.";

/// What to hand `adb disconnect`, in order. adb appends `:5555` to a target without a
/// port, so a service name is tried by its advertised address first, unless that address
/// is a `live` transport of its own.
fn disconnect_candidates(serial: &str, mdns: &[MdnsService], live: &[String]) -> Vec<String> {
    // A live transport may itself be listed by a name, so compare where each one connects.
    let in_use = |endpoint: &(String, u16)| {
        live.iter()
            .any(|l| wireless_endpoint(l, mdns).as_ref() == Some(endpoint))
    };
    let address = mdns_connect_instance(serial)
        .and_then(|_| wireless_endpoint(serial, mdns))
        .filter(|endpoint| !in_use(endpoint))
        .map(|(host, port)| format!("{host}:{port}"));
    address.into_iter().chain([serial.to_string()]).collect()
}

/// `run` is one `adb disconnect`: whether it succeeded, and its output in lower case.
/// "no such device" means already gone for an address, but nothing matched for a name.
async fn adb_disconnect<F, Fut>(serial: &str, targets: Vec<String>, run: F) -> Result<(), String>
where
    F: Fn(String) -> Fut,
    Fut: std::future::Future<Output = Result<(bool, String), String>>,
{
    for target in targets {
        let (ok, out) = run(target).await?;
        if ok || out.contains("disconnected") {
            return Ok(());
        }
        if !out.contains("no such device") {
            return Err(out.trim().to_string());
        }
    }
    match mdns_connect_instance(serial) {
        Some(_) => Err(MSG_CANNOT_DISCONNECT.to_string()),
        None => Ok(()),
    }
}

async fn run_adb_disconnect(app: AppHandle, target: String) -> Result<(bool, String), String> {
    let output = adb_cmd(&app)
        .await?
        .args(["disconnect", &target])
        .output()
        .await
        .map_err(|e| e.to_string())?;
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok((output.status.success(), combined.to_lowercase()))
}

/// Connect to a wireless device (`adb connect host:port`).
#[tauri::command]
pub async fn connect_device(app: AppHandle, host: String, port: u16) -> Result<String, String> {
    try_adb_connect(&app, &host, port).await
}

/// Smart wireless reconnect: checks live devices and `_adb-tls-connect` mDNS
/// entries matching `hw_serial` before falling back to stored `host:port`.
/// Returns `"needs_repair"` only when adb refuses the authentication, and `"unreachable"`
/// when nothing answers.
#[tauri::command]
pub async fn reconnect_wireless(
    app: AppHandle,
    target: ReconnectTarget,
) -> Result<ReconnectResult, String> {
    let _one = crate::phone_reconnect::ONE_AT_A_TIME.lock().await;
    // An adb that never answers must not keep the lock.
    tokio::time::timeout(RECONNECT_LIMIT, reconnect_wireless_now(app, target))
        .await
        .unwrap_or_else(|_| Err("adb did not answer".to_string()))
}

/// Longer than every wait inside a reconnect that works.
const RECONNECT_LIMIT: std::time::Duration = std::time::Duration::from_secs(60);

/// No further address is tried this close to `RECONNECT_LIMIT`: running into it would lose
/// what the earlier ones answered.
const LAST_ATTEMPT_ROOM: std::time::Duration = std::time::Duration::from_secs(15);

/// Tries the candidates until one works. `connect` is one attempt, `Ok` only when the address
/// is connected and authorized. `rediscover` is asked once, when nothing was advertised.
async fn connect_phone<C, CF, D, DF, R, RF>(
    target: &ReconnectTarget,
    candidates: Vec<ConnectCandidate>,
    until: tokio::time::Instant,
    connect: C,
    disconnect: D,
    rediscover: R,
) -> ReconnectResult
where
    C: Fn(String, u16) -> CF,
    CF: std::future::Future<Output = Result<(), String>>,
    D: Fn(String) -> DF,
    DF: std::future::Future<Output = ()>,
    R: FnOnce() -> RF,
    RF: std::future::Future<Output = Vec<MdnsService>>,
{
    let mut queue = candidates;
    let mut rediscover = (!queue.iter().any(|c| c.listed)).then_some(rediscover);
    let mut tried: Vec<String> = Vec::new();
    let mut disconnected = false;
    // What to report when none works: a refusal before anything else.
    let mut failed: Option<(ConnectCandidate, String)> = None;
    loop {
        let stale = stale_address(target, &queue);
        for c in queue {
            let address = c.address();
            if tried.contains(&address) {
                continue;
            }
            if !tried.is_empty() && tokio::time::Instant::now() >= until {
                break;
            }
            if let Some(stale) = stale.as_ref().filter(|s| **s != address && !disconnected) {
                disconnect(stale.clone()).await;
                disconnected = true;
            }
            tried.push(address);
            match connect(c.host.clone(), c.port).await {
                Ok(()) => {
                    return finalize_reconnect_result(Ok(()), c.host, c.port, c.hw_serial);
                }
                Err(err) => {
                    let refused_before = failed
                        .as_ref()
                        .is_some_and(|(_, e)| is_auth_connect_error(e));
                    if failed.is_none() || (!refused_before && is_auth_connect_error(&err)) {
                        failed = Some((c, err));
                    }
                }
            }
        }
        match rediscover.take() {
            Some(ask) => queue = connect_candidates(target, &ask().await),
            None => break,
        }
    }
    match failed {
        Some((c, err)) => finalize_reconnect_result(Err(err), c.host, c.port, c.hw_serial),
        // Not reached: a decision to connect always has a candidate.
        None => finalize_reconnect_result(
            Err(String::new()),
            target.host.clone(),
            target.port,
            target.hw_serial.clone(),
        ),
    }
}

async fn reconnect_wireless_now(
    app: AppHandle,
    target: ReconnectTarget,
) -> Result<ReconnectResult, String> {
    let started = tokio::time::Instant::now();
    let (live_devices, mdns) = list_devices_with_mdns(&app).await?;
    match decide_reconnect(&target, &live_devices, &mdns) {
        ReconnectDecision::AlreadyConnected {
            serial,
            hw_serial,
            host,
            port,
        } => Ok(ReconnectResult {
            status: "already_connected".to_string(),
            serial: Some(serial),
            hw_serial,
            host,
            port,
            message: None,
        }),
        ReconnectDecision::Connect { candidates } => {
            let connect = |host: String, port: u16| {
                let app = app.clone();
                async move {
                    try_adb_connect(&app, &host, port).await?;
                    if is_endpoint_unauthorized(&app, &format!("{host}:{port}")).await {
                        return Err("unauthorized".to_string());
                    }
                    Ok(())
                }
            };
            let disconnect = |stale: String| {
                let app = app.clone();
                async move {
                    if let Ok(cmd) = adb_cmd(&app).await {
                        let _ = tokio::time::timeout(
                            std::time::Duration::from_secs(1),
                            cmd.args(["disconnect", &stale]).output(),
                        )
                        .await;
                    }
                }
            };
            let rediscover = || async {
                tokio::time::timeout(
                    std::time::Duration::from_secs(2),
                    discover_wireless(app.clone()),
                )
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default()
            };
            let until = started + RECONNECT_LIMIT - LAST_ATTEMPT_ROOM;
            let mut result =
                connect_phone(&target, candidates, until, connect, disconnect, rediscover).await;
            if result.hw_serial.is_none() {
                if let Some(ref serial) = result.serial {
                    result.hw_serial = query_hw_serial_for_device(&app, serial).await;
                }
            }
            Ok(result)
        }
        decision @ (ReconnectDecision::NeedsRepair { .. } | ReconnectDecision::Unreachable) => {
            let (status, message) = match decision {
                ReconnectDecision::NeedsRepair { message } => ("needs_repair", message),
                _ => ("unreachable", MSG_UNREACHABLE.to_string()),
            };
            Ok(ReconnectResult {
                status: status.to_string(),
                serial: None,
                hw_serial: target.hw_serial,
                host: if target.host.is_empty() {
                    None
                } else {
                    Some(target.host)
                },
                port: if target.port > 0 {
                    Some(target.port)
                } else {
                    None
                },
                message: Some(message),
            })
        }
    }
}

async fn is_endpoint_unauthorized(app: &AppHandle, endpoint: &str) -> bool {
    let Ok(cmd) = adb_cmd(app).await else {
        return false;
    };
    let Ok(Ok(out)) = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        cmd.args(["devices", "-l"]).output(),
    )
    .await
    else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    parse_adb_devices(&String::from_utf8_lossy(&out.stdout))
        .into_iter()
        .any(|d| d.serial == endpoint && d.state == "unauthorized")
}

pub(crate) fn end_sessions_for_unexpected_disconnect(app: &AppHandle, serial: &str) {
    let ended = app
        .try_state::<AppState>()
        .and_then(|st| {
            st.end_sessions_matching(
                |s| s.serial == serial,
                crate::state::FlexEndPath::Disconnect,
                false,
                false,
            )
            .ok()
        })
        .unwrap_or_default();
    for (s, flex_req) in ended {
        cleanup_mirror_window_after_end(app, &s.serial, s.pid);
        let _ = s.child.kill();
        if let Some(req) = flex_req {
            let app_flex = app.clone();
            tauri::async_runtime::spawn(async move {
                run_flex_end_cleanup(&app_flex, req).await;
            });
        }
    }
}

/// Disconnect a wireless device (idempotent).
#[tauri::command]
pub async fn disconnect_device(app: AppHandle, host: String, port: u16) -> Result<(), String> {
    let target = disconnect_target(host, port);
    let ended = app
        .try_state::<AppState>()
        .and_then(|st| {
            st.end_sessions_matching(
                |s| s.serial == target,
                crate::state::FlexEndPath::Disconnect,
                false,
                true,
            )
            .ok()
        })
        .unwrap_or_default();
    for (s, flex_req) in ended {
        cleanup_mirror_window_after_end(&app, &s.serial, s.pid);
        if recording_path_from_args(&s.args).is_some() {
            let _ = stop_child_gracefully(s.child, s.pid, &s.serial).await;
        } else {
            let _ = s.child.kill();
        }
        if let Some(req) = flex_req {
            run_flex_end_cleanup(&app, req).await;
        }
    }
    // Only a service name needs the advertised address.
    let mdns = match mdns_connect_instance(&target) {
        Some(_) => discover_wireless(app.clone()).await.unwrap_or_default(),
        None => Vec::new(),
    };
    let targets = disconnect_candidates(&target, &mdns, &[]);
    adb_disconnect(&target, targets, |t| run_adb_disconnect(app.clone(), t)).await?;
    // --- SPEC-27a ---
    crate::phone_hub::feed::on_disconnect(&app, &target);
    // --- end SPEC-27a ---
    Ok(())
}

/// Keycodes that act on a specific display and must be `-d`-targeted when the
/// session mirrors a virtual display: HOME(3), BACK(4), APP_SWITCH/Recents(187).
/// Volume/power/sleep/screenshot are global and stay untargeted.
const DISPLAY_TARGETED_KEYCODES: [u32; 5] = [3, 4, 187, 82, 111];

/// Where a display-targeted key must be injected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NavTarget {
    /// No `-d`: Mirror session, untargeted key, or Flex lookup already failed.
    Default,
    /// `input -d <id>`.
    Display(u32),
    /// Flex session, id unknown: do one `dumpsys` lookup and cache it.
    Lookup,
}

/// Pure decision for the `input -d` target. Mirror (no id, no Flex args) never
/// gets `-d`; Flex with an id uses it; Flex without an id looks up once.
pub(crate) fn nav_target(
    targeted_key: bool,
    display_id: Option<u32>,
    flex_args: bool,
    lookup_done: bool,
) -> NavTarget {
    if !targeted_key {
        return NavTarget::Default;
    }
    match display_id {
        Some(id) => NavTarget::Display(id),
        None if flex_args && !lookup_done => NavTarget::Lookup,
        None => NavTarget::Default,
    }
}

pub(crate) const INPUT_BLOCKED_MARKER: &str = "Injecting input events requires the caller";

pub(crate) const INPUT_BLOCKED_GUIDANCE: &str = "This phone blocks input from the PC. On Xiaomi/Redmi/POCO: Developer options \u{2192} turn on \"USB debugging (Security settings)\", then restart mirroring.";

pub(crate) fn is_input_blocked(text: &str) -> bool {
    text.contains(INPUT_BLOCKED_MARKER)
}

/// Build the adb args for a key event.
pub(crate) fn keyevent_args(serial: &str, keycode: u32, display_id: Option<u32>) -> Vec<String> {
    let mut args: Vec<String> = vec!["-s".into(), serial.into(), "shell".into(), "input".into()];
    if let Some(did) = display_id {
        args.push("-d".into());
        args.push(did.to_string());
    }
    args.push("keyevent".into());
    args.push(keycode.to_string());
    args
}

/// Selects the exact session targeted by a control command. When `session_id`
/// is named it must belong to `serial` (never falls back to another session);
/// otherwise the default display session is chosen.
pub(crate) fn resolve_control_session_id<'a>(
    sessions: impl Iterator<Item = (&'a str, &'a str, &'a str, WindowSpec, i64)>,
    serial: &str,
    session_id: Option<&str>,
) -> Result<String, String> {
    let own: Vec<(&'a str, &'a str, WindowSpec, i64)> = sessions
        .filter(|(_, s_serial, ..)| *s_serial == serial)
        .map(|(id, _, mode, spec, started_at)| (id, mode, spec, started_at))
        .collect();
    if let Some(sid) = session_id {
        return own
            .iter()
            .find(|(id, ..)| *id == sid)
            .map(|(id, ..)| (*id).to_string())
            .ok_or_else(|| "Session is no longer running".to_string());
    }
    crate::session_windows::default_session(own.into_iter())
        .map(str::to_string)
        .ok_or_else(|| "No running session for device".to_string())
}

/// Send an Android key event to a device (`adb shell input keyevent`).
/// Only Flex (virtual display) sessions get `input -d <id>`; Mirror sessions
/// send the key to the default display. Power (26) while asleep/dozing wakes
/// the default display via `KEYCODE_WAKEUP` (224).
#[tauri::command]
pub async fn send_keyevent(
    app: AppHandle,
    serial: String,
    keycode: u32,
    session_id: Option<String>,
) -> Result<(), String> {
    // A named session has to be this phone's and running, whatever the key.
    if let Some(sid) = session_id.as_deref() {
        let state = app.state::<AppState>();
        let sessions = state.sessions.lock().map_err(poison_error)?;
        resolve_control_session_id(
            sessions.values().map(|s| {
                (
                    s.id.as_str(),
                    s.serial.as_str(),
                    s.mode.as_str(),
                    s.window,
                    s.started_at,
                )
            }),
            &serial,
            Some(sid),
        )?;
    }
    let mut resolved_session_id = session_id.clone();
    let args = if keycode == 26 && query_phone_wakefulness_asleep(&app, &serial).await {
        resolve_power_key_args(&serial, "mWakefulness=Asleep")
    } else if keycode == 224 {
        keyevent_args(&serial, 224, Some(0))
    } else {
        let targeted = DISPLAY_TARGETED_KEYCODES.contains(&keycode);
        let mut anyflex = false;
        let target = if targeted {
            let state = app.state::<AppState>();
            let sessions = state.sessions.lock().map_err(poison_error)?;
            let chosen_id = match session_id.as_deref() {
                Some(sid) => Some(resolve_control_session_id(
                    sessions.values().map(|s| {
                        (
                            s.id.as_str(),
                            s.serial.as_str(),
                            s.mode.as_str(),
                            s.window,
                            s.started_at,
                        )
                    }),
                    &serial,
                    Some(sid),
                )?),
                None => resolve_control_session_id(
                    sessions.values().map(|s| {
                        (
                            s.id.as_str(),
                            s.serial.as_str(),
                            s.mode.as_str(),
                            s.window,
                            s.started_at,
                        )
                    }),
                    &serial,
                    None,
                )
                .ok(),
            };
            resolved_session_id = chosen_id.clone();
            let session = chosen_id.as_deref().and_then(|id| sessions.get(id));
            // Home on a Flex display whose home is AnyFlex goes to its task.
            anyflex = keycode == 3
                && session
                    .and_then(|s| s.flex_home.as_ref())
                    .map(|runtime| runtime.plan())
                    .is_some_and(|plan| plan.enabled && plan.probe != ComponentProbe::Absent);
            match session {
                Some(s) => nav_target(
                    true,
                    s.display_id,
                    args_is_flex(&s.args),
                    s.display_lookup_done,
                ),
                None => NavTarget::Default,
            }
        } else {
            NavTarget::Default
        };
        let display_id = match target {
            NavTarget::Default => None,
            NavTarget::Display(id) => Some(id),
            NavTarget::Lookup => {
                let found = match adb_path() {
                    Some(adb) => {
                        let serial_c = serial.clone();
                        tokio::task::spawn_blocking(move || query_virtual_display(&adb, &serial_c))
                            .await
                            .map_err(|e| e.to_string())?
                    }
                    None => None,
                };
                if let (Some(sid), Ok(mut sessions)) = (
                    resolved_session_id.as_deref(),
                    app.state::<AppState>().sessions.lock(),
                ) {
                    let virtual_sessions = sessions
                        .values()
                        .filter(|s| {
                            s.serial == serial && s.mode != "camera" && args_is_flex(&s.args)
                        })
                        .count();
                    if let Some(s) = sessions.get_mut(sid) {
                        match found {
                            // Whose display this is cannot be told: keep
                            // nothing, so that it is asked for again.
                            Some((id, _))
                                if !crate::flex_orientation::owns_display_reading(
                                    s.display_id,
                                    id,
                                    virtual_sessions,
                                ) => {}
                            _ => {
                                s.display_lookup_done = true;
                                if let Some((id, size)) = found {
                                    s.display_id = Some(id);
                                    s.virtual_size = Some(size);
                                }
                            }
                        }
                    }
                }
                found.map(|(d, _)| d)
            }
        };
        if let Some(id) = display_id.filter(|_| anyflex) {
            if crate::flex_home::go_home(&app, &serial, id).await {
                return Ok(());
            }
        }
        keyevent_args(&serial, keycode, display_id)
    };

    let woke_from_power = keycode == 26 && args.contains(&"224".to_string());
    eprintln!("send_keyevent: adb {}", args.join(" "));
    let output = adb_cmd(&app)
        .await?
        .args(args)
        .output()
        .await
        .map_err(|e| e.to_string())?;
    if output.status.success() {
        if woke_from_power {
            crate::mirror_keep_alive::on_user_woke_phone(&serial);
            // The session that turned the screen off, not just any of this phone.
            let screen_off = app.try_state::<AppState>().and_then(|st| {
                let map = st.sessions.lock().ok()?;
                map.values()
                    .find(|s| s.serial == serial && s.args.iter().any(|a| a == "--turn-screen-off"))
                    .map(|s| s.id.clone())
            });
            if let Some(id) = screen_off {
                let _ = restart_with_screen_off(app.clone(), serial.clone(), false, Some(id)).await;
            }
            let _ = app.emit(
                "screen-power",
                serde_json::json!({ "serial": serial, "off": false }),
            );
        }
        return Ok(());
    }
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    if is_input_blocked(&text) {
        let first = app
            .state::<AppState>()
            .sessions
            .lock()
            .ok()
            .and_then(|mut ss| {
                let target = if let Some(sid) = resolved_session_id.as_deref() {
                    ss.get_mut(sid)
                } else {
                    ss.values_mut().find(|s| s.serial == serial)
                };
                target.map(|s| {
                    let first = !s.input_block_notified;
                    s.input_block_notified = true;
                    first
                })
            })
            .unwrap_or(true);
        if first {
            return Err(INPUT_BLOCKED_GUIDANCE.to_string());
        }
    }
    Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
}

/// Expand the notification shade on a device.
#[tauri::command]
pub async fn open_notifications(app: AppHandle, serial: String) -> Result<(), String> {
    let output = adb_cmd(&app)
        .await?
        .args([
            "-s",
            &serial,
            "shell",
            "cmd",
            "statusbar",
            "expand-notifications",
        ])
        .output()
        .await
        .map_err(|e| e.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

/// Toggle the device's main display between portrait and landscape via ADB.
/// `user_rotation` is only honored while auto-rotate is off, so auto-rotate is
/// disabled first. Has no effect on a virtual display (flex display mode).
#[tauri::command]
pub async fn toggle_device_orientation(app: AppHandle, serial: String) -> Result<String, String> {
    let auto = adb_cmd(&app)
        .await?
        .args([
            "-s",
            &serial,
            "shell",
            "settings",
            "put",
            "system",
            "accelerometer_rotation",
            "0",
        ])
        .output()
        .await
        .map_err(|e| e.to_string())?;
    if !auto.status.success() {
        return Err(String::from_utf8_lossy(&auto.stderr).trim().to_string());
    }

    let get = adb_cmd(&app)
        .await?
        .args([
            "-s",
            &serial,
            "shell",
            "settings",
            "get",
            "system",
            "user_rotation",
        ])
        .output()
        .await
        .map_err(|e| e.to_string())?;
    if !get.status.success() {
        return Err(String::from_utf8_lossy(&get.stderr).trim().to_string());
    }
    let raw = String::from_utf8_lossy(&get.stdout).trim().to_string();

    // 1/3 = landscape / reverse landscape; anything else (0/2/unset) = portrait.
    let next = if raw == "1" || raw == "3" { "0" } else { "1" };
    let output = adb_cmd(&app)
        .await?
        .args([
            "-s",
            &serial,
            "shell",
            "settings",
            "put",
            "system",
            "user_rotation",
            next,
        ])
        .output()
        .await
        .map_err(|e| e.to_string())?;
    if output.status.success() {
        let label = if next == "0" { "portrait" } else { "landscape" };
        Ok(label.to_string())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

/// Geometry of a scrcpy mirror window + its monitor's work area (for docking).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MirrorRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub minimized: bool,
    pub work_left: i32,
    pub work_top: i32,
    pub work_right: i32,
    pub work_bottom: i32,
    /// Client area in screen coords — the video region without borders and
    /// title bar, so the control strip can overlay *inside* the window edge.
    pub client_x: i32,
    pub client_y: i32,
    pub client_width: i32,
    pub client_height: i32,
    /// Title of the current foreground window (so the strip can follow focus).
    pub foreground: String,
}

/// Find a scrcpy mirror window by exact title and return its screen rect so the
/// floating control strip can dock to it. Windows-only; `None` elsewhere.
#[tauri::command]
pub fn mirror_rect(title: String) -> Option<MirrorRect> {
    #[cfg(windows)]
    {
        use std::mem::size_of;
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::POINT;
        use windows::Win32::Foundation::RECT;
        use windows::Win32::Graphics::Gdi::ClientToScreen;
        use windows::Win32::Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            FindWindowW, GetClientRect, GetForegroundWindow, GetWindowRect, GetWindowTextW,
            IsIconic,
        };

        let wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
        let hwnd = unsafe { FindWindowW(PCWSTR::null(), PCWSTR(wide.as_ptr())) }.ok()?;
        let minimized = unsafe { IsIconic(hwnd) }.as_bool();
        let mut rect = RECT::default();
        unsafe { GetWindowRect(hwnd, &mut rect) }.ok()?;

        let mut client = RECT::default();
        unsafe { GetClientRect(hwnd, &mut client) }.ok()?;
        let mut origin = POINT::default();
        let _ = unsafe { ClientToScreen(hwnd, &mut origin) };

        let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let work = if unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
            mi.rcWork
        } else {
            rect
        };

        let mut buf = [0u16; 512];
        let n = unsafe { GetWindowTextW(GetForegroundWindow(), &mut buf) };
        let foreground = String::from_utf16_lossy(&buf[..n.max(0) as usize]);

        Some(MirrorRect {
            x: rect.left,
            y: rect.top,
            width: rect.right - rect.left,
            height: rect.bottom - rect.top,
            minimized,
            work_left: work.left,
            work_top: work.top,
            work_right: work.right,
            work_bottom: work.bottom,
            client_x: origin.x,
            client_y: origin.y,
            client_width: client.right,
            client_height: client.bottom,
            foreground,
        })
    }
    #[cfg(not(windows))]
    {
        let _ = title;
        None
    }
}
/// Drag-and-drop file/APK push. APKs are installed with `adb install -r`;
/// other files are pushed to the configured phone upload folder.
#[tauri::command]
pub async fn handle_dropped_files(
    app: AppHandle,
    serial: String,
    paths: Vec<String>,
) -> Result<String, String> {
    if paths.is_empty() {
        return Ok("No files provided".to_string());
    }
    let target_dir = crate::transfer_paths::phone_upload_dir();
    let has_non_apk = paths.iter().any(|p| !p.to_lowercase().ends_with(".apk"));
    if has_non_apk {
        ensure_phone_upload_dir_on_device(&app, &serial, &target_dir).await;
    }
    let push_dest = format!("{target_dir}/");
    let mut installed = 0;
    let mut pushed = 0;
    for path in &paths {
        if path.to_lowercase().ends_with(".apk") {
            let out = adb_cmd(&app)
                .await?
                .args(["-s", &serial, "install", "-r", path])
                .output()
                .await
                .map_err(|e| e.to_string())?;
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            let combined = format!("{stdout}\n{stderr}");
            if !out.status.success() || combined.contains("Failure") {
                return Err(format!(
                    "APK install failed for {path}: {}",
                    combined.trim()
                ));
            }
            installed += 1;
        } else {
            let out = adb_cmd(&app)
                .await?
                .args(["-s", &serial, "push", path, &push_dest])
                .output()
                .await
                .map_err(|e| e.to_string())?;
            if !out.status.success() {
                let stdout = String::from_utf8_lossy(&out.stdout);
                let stderr = String::from_utf8_lossy(&out.stderr);
                let combined = format!("{stdout}\n{stderr}");
                return Err(format!("File push failed for {path}: {}", combined.trim()));
            }
            pushed += 1;
        }
    }
    Ok(format!(
        "Installed {installed} APK(s), pushed {pushed} file(s)"
    ))
}

/// Parse package lines from `pm list packages -3` output.
fn parse_installed_packages(text: &str) -> Vec<String> {
    let mut packages: Vec<String> = text
        .lines()
        .map(|line| line.trim())
        .filter(|line| !line.is_empty())
        .filter_map(|line| {
            let pkg = line.strip_prefix("package:")?;
            let p = pkg.trim();
            if !p.is_empty() {
                Some(p.to_string())
            } else {
                None
            }
        })
        .collect();
    packages.sort();
    packages.dedup();
    packages
}

/// List third-party installed packages on the device.
#[tauri::command]
pub async fn list_installed_apps(app: AppHandle, serial: String) -> Result<Vec<String>, String> {
    let output = adb_cmd(&app)
        .await?
        // Without `--user` it asks every user, and a phone with cloned apps refuses that.
        .args([
            "-s", &serial, "shell", "pm", "list", "packages", "--user", "current", "-3",
        ])
        .output()
        .await
        .map_err(|e| e.to_string())?;

    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!("Failed to list packages: {}", err.trim()));
    }

    Ok(parse_installed_packages(&String::from_utf8_lossy(
        &output.stdout,
    )))
}

/// Launch an app by package name via Android's monkey launcher intent.
#[tauri::command]
pub async fn launch_app(
    app: AppHandle,
    serial: String,
    package_name: String,
) -> Result<(), String> {
    let output = adb_cmd(&app)
        .await?
        .args([
            "-s",
            &serial,
            "shell",
            "monkey",
            "-p",
            &package_name,
            "-c",
            "android.intent.category.LAUNCHER",
            "1",
        ])
        .output()
        .await
        .map_err(|e| e.to_string())?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let combined = format!("{stdout}\n{stderr}");

    if !output.status.success()
        || combined.contains("** No activities found")
        || combined.contains("monkey aborted")
    {
        let msg = combined.trim();
        return Err(if msg.is_empty() {
            format!("Failed to launch {package_name}")
        } else {
            format!("Failed to launch {package_name}: {msg}")
        });
    }

    Ok(())
}

async fn capture_screenshot_bytes(app: &AppHandle, serial: &str) -> Result<Vec<u8>, String> {
    let output = adb_cmd(app)
        .await?
        .args(["-s", serial, "exec-out", "screencap", "-p"])
        .output()
        .await
        .map_err(|e| e.to_string())?;

    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!("Failed to take screenshot: {}", err.trim()));
    }

    if output.stdout.is_empty() {
        return Err("Screenshot captured 0 bytes".to_string());
    }

    Ok(output.stdout)
}

/// The largest payloads the frame capture commands accept.
const FRAME_PNG_MAX_BYTES: usize = 32 * 1024 * 1024;
const FRAME_WEBM_MAX_BYTES: usize = 512 * 1024 * 1024;
const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";
const EBML_MAGIC: &[u8] = &[0x1A, 0x45, 0xDF, 0xA3];
/// The longest label taken for a file name.
const MAX_LABEL_CHARS: usize = 64;

fn sanitize_screenshot_serial(serial: &str) -> String {
    let s: String = serial
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = s.trim_matches('_');
    let capped: String = trimmed.chars().take(MAX_LABEL_CHARS).collect();
    if capped.is_empty() {
        "device".to_string()
    } else {
        capped
    }
}

pub(crate) fn save_screenshot_to_dir(
    bytes: &[u8],
    serial: &str,
    dest_file: Option<&str>,
    now_secs: u64,
) -> Result<crate::phone_files::PullResult, String> {
    let trimmed = dest_file.map(str::trim).filter(|s| !s.is_empty());
    let (target_path, fallback_from) = if let Some(explicit) = trimmed {
        let explicit_path = std::path::PathBuf::from(explicit);
        let parent = explicit_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."));
        let resolved = crate::transfer_paths::prepare_receive_dir_at(parent)?;
        if resolved.fallback_from.is_none() {
            (explicit_path, None)
        } else {
            let fname = explicit_path
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|n| !n.is_empty())
                .unwrap_or("Screenshot.png");
            (
                resolved.path.join(fname),
                resolved
                    .fallback_from
                    .map(|p| p.to_string_lossy().into_owned()),
            )
        }
    } else {
        let resolved = crate::transfer_paths::prepare_receive_dir()?;
        let ts = format_timestamp_yyyymmdd_hhmmss(now_secs);
        let filename = format!(
            "Screenshot_{}_{}.png",
            sanitize_screenshot_serial(serial),
            ts
        );
        (
            resolved.path.join(filename),
            resolved
                .fallback_from
                .map(|p| p.to_string_lossy().into_owned()),
        )
    };

    let dir = target_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."))
        .to_path_buf();
    let filename = target_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("Screenshot.png")
        .to_string();
    let name_path = std::path::Path::new(&filename);
    let stem = name_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(&filename)
        .to_string();
    let ext = name_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{e}"))
        .unwrap_or_default();
    let mut saved_path = target_path;
    let mut n = 0u32;
    let mut file = loop {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&saved_path)
        {
            Ok(file) => break file,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                n += 1;
                saved_path = dir.join(format!("{stem} ({n}){ext}"));
            }
            Err(e) => return Err(format!("Failed to save screenshot: {e}")),
        }
    };
    std::io::Write::write_all(&mut file, bytes)
        .map_err(|e| format!("Failed to save screenshot: {e}"))?;

    Ok(crate::phone_files::PullResult {
        saved_path: saved_path.to_string_lossy().into_owned(),
        fallback_from,
    })
}

/// Direct capture of device screen into PNG bytes.
#[tauri::command]
pub async fn take_screenshot(app: AppHandle, serial: String) -> Result<Vec<u8>, String> {
    capture_screenshot_bytes(&app, &serial).await
}

/// Capture device screen PNG and save directly to the resolved receive folder (or explicit file).
#[tauri::command]
pub async fn save_screenshot(
    app: AppHandle,
    serial: String,
    dest_file: Option<String>,
) -> Result<crate::phone_files::PullResult, String> {
    let bytes = capture_screenshot_bytes(&app, &serial).await?;
    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    save_screenshot_to_dir(&bytes, &serial, dest_file.as_deref(), now_secs)
}

/// The raw body and `x-screen-label` header of a frame saved from a mirror or Flex window
/// that uses the phone helper, held to [max_bytes] and [magic]. No path, no serial and no adb
/// takes part.
fn frame_payload<'a>(
    bytes: &'a [u8],
    label: Option<&'a str>,
    what: &str,
    max_bytes: usize,
    magic: &[u8],
) -> Result<(&'a [u8], &'a str), String> {
    if bytes.is_empty() {
        return Err(format!("{what} captured 0 bytes"));
    }
    if bytes.len() > max_bytes {
        return Err(format!("{what} is too large"));
    }
    if !bytes.starts_with(magic) {
        return Err(format!("{what} is not the expected file type"));
    }
    let label = label.filter(|value| !value.is_empty()).unwrap_or("device");
    Ok((bytes, label))
}

/// Saves a PNG frame captured on this PC by a mirror or Flex window (SPEC-45 follow-up).
#[tauri::command]
pub async fn save_frame_screenshot(
    request: tauri::ipc::Request<'_>,
) -> Result<crate::phone_files::PullResult, String> {
    let raw = match request.body() {
        tauri::ipc::InvokeBody::Raw(bytes) => bytes.as_slice(),
        _ => return Err("Expected raw Screenshot bytes".to_string()),
    };
    let header = request
        .headers()
        .get("x-screen-label")
        .and_then(|value| value.to_str().ok());
    let (bytes, label) = frame_payload(raw, header, "Screenshot", FRAME_PNG_MAX_BYTES, PNG_MAGIC)?;
    let bytes = bytes.to_vec();
    let label = label.to_string();
    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    tokio::task::spawn_blocking(move || save_screenshot_to_dir(&bytes, &label, None, now_secs))
        .await
        .map_err(|e| format!("Screenshot save task failed: {e}"))?
}

/// Saves a WebM recording captured on this PC by a mirror or Flex window (SPEC-45 follow-up).
#[tauri::command]
pub async fn save_frame_recording(
    request: tauri::ipc::Request<'_>,
) -> Result<crate::phone_files::PullResult, String> {
    let raw = match request.body() {
        tauri::ipc::InvokeBody::Raw(bytes) => bytes.as_slice(),
        _ => return Err("Expected raw Recording bytes".to_string()),
    };
    let header = request
        .headers()
        .get("x-screen-label")
        .and_then(|value| value.to_str().ok());
    let (bytes, label) = frame_payload(raw, header, "Recording", FRAME_WEBM_MAX_BYTES, EBML_MAGIC)?;
    let bytes = bytes.to_vec();
    let label = label.to_string();
    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    tokio::task::spawn_blocking(move || -> Result<crate::phone_files::PullResult, String> {
        let mut path = build_recording_path(&label, now_secs)?;
        path.set_extension("webm");
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let dir = path
            .parent()
            .ok_or_else(|| "Could not determine the recording folder".to_string())?;
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("recording.webm")
            .to_string();
        let name_path = std::path::Path::new(&name);
        let stem = name_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&name)
            .to_string();
        let ext = name_path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| format!(".{e}"))
            .unwrap_or_default();
        let mut target = dir.join(&name);
        let mut n = 0u32;
        let mut file = loop {
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&target)
            {
                Ok(file) => break file,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    n += 1;
                    target = dir.join(format!("{stem} ({n}){ext}"));
                }
                Err(e) => return Err(format!("Failed to save recording: {e}")),
            }
        };
        std::io::Write::write_all(&mut file, &bytes)
            .map_err(|e| format!("Failed to save recording: {e}"))?;
        Ok(crate::phone_files::PullResult {
            saved_path: target.to_string_lossy().into_owned(),
            fallback_from: None,
        })
    })
    .await
    .map_err(|e| format!("Recording save task failed: {e}"))?
}
/// Get primary monitor resolution (width, height)
#[tauri::command]
pub fn get_system_resolution() -> (u32, u32) {
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
        let w = unsafe { GetSystemMetrics(SM_CXSCREEN) };
        let h = unsafe { GetSystemMetrics(SM_CYSCREEN) };
        if w > 0 && h > 0 {
            return (w as u32, h as u32);
        }
    }
    (1920, 1080)
}

pub(crate) fn query_virtual_display(
    adb: &std::path::Path,
    serial: &str,
) -> Option<(u32, (u32, u32))> {
    let out = crate::proc_util::no_window(
        std::process::Command::new(adb).args(["-s", serial, "shell", "dumpsys", "display"]),
    )
    .output()
    .ok()?;
    if !out.status.success() {
        return None;
    }
    parse_virtual_display(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(test)]
mod tests {
    #[test]
    fn nav_target_cases() {
        assert_eq!(nav_target(true, None, false, false), NavTarget::Default);
        assert_eq!(
            nav_target(true, Some(7), true, false),
            NavTarget::Display(7)
        );
        assert_eq!(nav_target(true, None, true, false), NavTarget::Lookup);
        assert_eq!(nav_target(true, None, true, true), NavTarget::Default);
        assert_eq!(nav_target(false, Some(7), true, false), NavTarget::Default);
    }

    #[test]
    fn control_session_targets_the_named_flex_or_camera_session() {
        let embedded_flex = WindowSpec {
            preset: Preset::Flex,
            embedded: true,
            windowless: false,
        };
        let floating_flex = WindowSpec {
            preset: Preset::Flex,
            embedded: false,
            windowless: false,
        };
        let camera = WindowSpec {
            preset: Preset::Mirror,
            embedded: true,
            windowless: false,
        };
        let sessions = [
            ("cam-1", "SER1", "camera", camera, 30),
            ("flex-1", "SER1", "display", embedded_flex, 10),
            ("flex-2", "SER1", "display", floating_flex, 20),
            ("other-flex", "SER2", "display", embedded_flex, 40),
        ];

        assert_eq!(
            resolve_control_session_id(sessions.into_iter(), "SER1", Some("flex-1")),
            Ok("flex-1".to_string())
        );
        assert_eq!(
            resolve_control_session_id(sessions.into_iter(), "SER1", Some("flex-2")),
            Ok("flex-2".to_string())
        );
        assert_eq!(
            resolve_control_session_id(sessions.into_iter(), "SER1", Some("cam-1")),
            Ok("cam-1".to_string())
        );
        // Never falls back to another session or another phone when explicitly named.
        assert!(
            resolve_control_session_id(sessions.into_iter(), "SER1", Some("other-flex")).is_err()
        );
        assert!(resolve_control_session_id(sessions.into_iter(), "SER1", Some("missing")).is_err());
        // Without a name, display beats camera and newest wins.
        assert_eq!(
            resolve_control_session_id(sessions.into_iter(), "SER1", None),
            Ok("flex-2".to_string())
        );
    }

    #[test]
    fn size_constrain_failure_classified() {
        use super::stderr_is_size_constrain_failure as f;
        assert!(f(
            "ERROR: java.lang.IllegalArgumentException: unsupported height"
        ));
        assert!(f("[server] ERROR: Unsupported Width at Size.constrain"));
        assert!(!f("ERROR: Could not create encoder"));
        assert!(!f(""));
    }

    #[test]
    fn summarizer_ignores_adb_push_lines() {
        let push = "scrcpy-server: 1 file pushed, 0 skipped. 13.3 MB/s (733930 bytes in 0.052s)";
        assert_eq!(
            summarize_scrcpy_error(push, None),
            "scrcpy exited without output"
        );
        let mixed = format!(
            "{push}
ERROR: Device disconnected
{push}"
        );
        assert_eq!(
            summarize_scrcpy_error(&mixed, None),
            "ERROR: Device disconnected"
        );
        assert!(is_adb_progress_line("3 files pushed, 0 skipped"));
        assert!(is_adb_progress_line("5 MB/s"));
        assert!(!is_adb_progress_line("MB/s unknown"));
    }

    #[test]
    fn user_stop_suppresses_error() {
        let stderr = "x: 1 file pushed, 0 skipped. 13.3 MB/s
ERROR: boom";
        assert_eq!(exit_error_summary(true, stderr, None), "");
        assert_eq!(exit_error_summary(false, stderr, None), "ERROR: boom");
    }

    #[test]
    fn user_stopped_flag_is_consumed_once() {
        let st = AppState::default();
        assert!(!st.take_user_stopped("a"));
        st.mark_user_stopped("a");
        assert!(st.take_user_stopped("a"));
        assert!(!st.take_user_stopped("a"));
    }

    use super::*;

    #[test]
    fn parses_canonical_mdns_output() {
        let text = "List of discovered mdns services\n\
adb-ABC123\t_adb._tcp\t192.168.1.10:5555\n\
adb-ABC123-QXjCrW\t_adb-tls-pairing._tcp\t192.168.1.10:33861\n\
adb-ABC123-TnSdi9\t_adb-tls-connect._tcp\t192.168.1.10:42135\n";
        let svcs = parse_mdns_services(text);
        assert_eq!(svcs.len(), 3);
        let pairing = svcs.iter().find(|s| s.service_type == SVC_PAIRING).unwrap();
        assert_eq!(pairing.host, "192.168.1.10");
        assert_eq!(pairing.port, 33861);
    }

    #[test]
    fn handles_empty_and_header_only() {
        assert!(parse_mdns_services("").is_empty());
        assert!(parse_mdns_services("List of discovered mdns services\n").is_empty());
    }

    #[test]
    fn skips_bad_port_and_unknown_service() {
        let text = "name _adb-tls-connect._tcp 10.0.0.5:notaport\n\
other _weird._tcp 10.0.0.6:1234\n";
        assert!(parse_mdns_services(text).is_empty());
    }

    pub(super) fn base_settings() -> CoreSettings {
        CoreSettings {
            max_size: 0,
            video_bit_rate: 0,
            max_fps: 0,
            video_codec: String::new(),
            stay_awake: false,
            turn_screen_off: false,
            fullscreen: false,
            show_touches: false,
            no_audio: false,
            no_control: false,
            no_keyboard_ime: false,
            flex_display: false,
            flex_display_size: String::new(),
            no_window_aspect_ratio_lock: false,
            render_fit: String::new(),
            embedded: false,
            hide_virtual_taskbar: false,
            flex_home: FlexHome::Anyflex,
            audio_buffer: AudioBufferSetting::Auto,
            restore_launcher_after_flex: true,
            keep_mirror_on_power_press: true,
            keep_flex_on: true,
        }
    }

    #[test]
    fn parses_new_display_log_line() {
        // Captured from scrcpy 4.0 against a real device (Android 16).
        let line = "[server] INFO: New display: 1080x2436/440 (id=123)";
        assert_eq!(parse_new_display_line(line), Some((123, (1080, 2436))));
        // Without an explicit dpi suffix.
        assert_eq!(
            parse_new_display_line("[server] INFO: New display: 1920x1080 (id=5)"),
            Some((5, (1920, 1080)))
        );
        // Real scrcpy 5.0.1 output, CRLF, no prefix, and multi-line chunks.
        assert_eq!(
            parse_new_display_line(
                "[server] INFO: New display: 1280x720/240 (id=20)
"
            ),
            Some((20, (1280, 720)))
        );
        assert_eq!(
            parse_new_display_line("INFO: New display: 1920x1080/240 (id=7)"),
            Some((7, (1920, 1080)))
        );
        assert_eq!(
            parse_new_display_line(
                "[server] INFO: Device: x
[server] INFO: New display: 800x600/160 (id=31)
INFO: Texture: 1x1"
            ),
            Some((31, (800, 600)))
        );
        assert!(parse_new_display_line("INFO: Texture: 956x2160").is_none());
        assert!(parse_new_display_line("New display: garbage (id=)").is_none());
    }

    #[test]
    fn parses_virtual_display_from_dumpsys() {
        // Trimmed from a real Android 16 `dumpsys display` line.
        let dump = "    mBaseDisplayInfo=DisplayInfo{\"scrcpy\", displayId 123, displayGroupId 1, \
FLAG_PRESENTATION, FLAG_TRUSTED, real 1080 x 2436, largest app 1080 x 2436, density 440}";
        assert_eq!(parse_virtual_display(dump), Some((123, (1080, 2436))));
        // Non-scrcpy displays are ignored.
        let other = "DisplayInfo{\"Built-in Screen\", displayId 0, real 1080 x 2436}";
        assert!(parse_virtual_display(other).is_none());
        assert!(parse_virtual_display("").is_none());
    }

    #[test]
    fn anyflex_arguments_need_the_component_and_keep_today_otherwise() {
        let mut flex = base_settings();
        flex.flex_display = true;
        flex.keep_flex_on = false; // covered by its own test
        flex.flex_home = FlexHome::Anyflex;

        let present = build_scrcpy_args_for_home("SER", &flex, Some(ComponentProbe::Present));
        assert_eq!(
            present
                .iter()
                .filter(|a| *a == "--no-vd-system-decorations")
                .count(),
            1
        );

        // Absent, unknown, or no answer: exactly today's arguments.
        for probe in [
            Some(ComponentProbe::Absent),
            Some(ComponentProbe::Unknown),
            None,
        ] {
            let args = build_scrcpy_args_for_home("SER", &flex, probe);
            assert_eq!(args, build_scrcpy_args("SER", &flex));
            assert!(!args.iter().any(|a| a == "--no-vd-system-decorations"));
        }

        // Phone's own home: exactly today's arguments, also with the taskbar flag.
        let mut phone = base_settings();
        phone.flex_display = true;
        phone.keep_flex_on = false; // covered by its own test
        phone.flex_home = FlexHome::Phone;
        assert_eq!(
            build_scrcpy_args_for_home("SER", &phone, Some(ComponentProbe::Present)),
            build_scrcpy_args("SER", &phone)
        );
        phone.hide_virtual_taskbar = true;
        let phone_hidden = build_scrcpy_args_for_home("SER", &phone, Some(ComponentProbe::Present));
        assert_eq!(phone_hidden, build_scrcpy_args("SER", &phone));
        assert_eq!(
            phone_hidden
                .iter()
                .filter(|a| *a == "--no-vd-system-decorations")
                .count(),
            1
        );

        // Present and the old taskbar flag both set: still once.
        let mut flex_hidden = base_settings();
        flex_hidden.flex_display = true;
        flex_hidden.flex_home = FlexHome::Anyflex;
        flex_hidden.hide_virtual_taskbar = true;
        let once = build_scrcpy_args_for_home("SER", &flex_hidden, Some(ComponentProbe::Present));
        assert_eq!(
            once.iter()
                .filter(|a| *a == "--no-vd-system-decorations")
                .count(),
            1
        );
    }

    #[test]
    fn old_settings_without_flex_home_load_as_anyflex() {
        let old = r#"{
            "maxSize": 0, "videoBitRate": 0, "maxFps": 0, "videoCodec": "",
            "stayAwake": false, "turnScreenOff": false, "fullscreen": false,
            "showTouches": false, "noAudio": false, "noControl": false,
            "noKeyboardIme": false, "flexDisplay": true, "flexDisplaySize": "",
            "noWindowAspectRatioLock": false, "renderFit": ""
        }"#;
        let parsed: CoreSettings = serde_json::from_str(old).unwrap();
        assert_eq!(parsed.flex_home, FlexHome::Anyflex);
        let unknown = old.trim_end_matches('}');
        let with_unknown = format!(r#"{unknown}, "flexHome": "something-else"}}"#);
        let parsed: CoreSettings = serde_json::from_str(&with_unknown).unwrap();
        assert_eq!(parsed.flex_home, FlexHome::Anyflex);
        let with_phone = format!(r#"{unknown}, "flexHome": "phone"}}"#);
        let parsed: CoreSettings = serde_json::from_str(&with_phone).unwrap();
        assert_eq!(parsed.flex_home, FlexHome::Phone);
        // A retired High fidelity key in an old settings file is ignored.
        let with_legacy =
            format!(r#"{unknown}, "high_fidelity": true, "hifi": {{"maxFps": 60}}}}"#);
        let parsed: CoreSettings = serde_json::from_str(&with_legacy).unwrap();
        assert_eq!(parsed.flex_home, FlexHome::Anyflex);
    }

    #[test]
    fn flex_display_emits_new_display_and_flex_flags() {
        let mut s = base_settings();
        s.flex_display = true;
        let args = build_scrcpy_args("SER", &s);
        assert!(args.contains(&"--new-display".to_string()));
        assert!(args.contains(&"--flex-display".to_string()));
        assert!(args.contains(&"--print-fps".to_string()));
        assert!(!args.iter().any(|a| a.starts_with("--display-ime-policy")));

        s.flex_display_size = "1920x1080/240".into();
        let args = build_scrcpy_args("SER", &s);
        assert!(args.contains(&"--new-display=1920x1080/240".to_string()));
        assert!(!args.contains(&"--new-display".to_string()));
        assert!(args.contains(&"--print-fps".to_string()));
        assert!(!args.iter().any(|a| a.starts_with("--display-ime-policy")));
    }

    #[test]
    fn flex_uses_sdk_keyboard_without_ime_policy_while_mirror_keeps_uhid() {
        // Mirror (`flex_display = false`) keeps today's behaviour.
        let mut mirror_off = base_settings();
        mirror_off.flex_display = false;
        mirror_off.no_keyboard_ime = false;
        let args = build_scrcpy_args("SER", &mirror_off);
        assert!(!args.contains(&"--keyboard=uhid".to_string()));
        assert!(!args.iter().any(|a| a.starts_with("--display-ime-policy")));

        let mut mirror_on = base_settings();
        mirror_on.flex_display = false;
        mirror_on.no_keyboard_ime = true;
        let args = build_scrcpy_args("SER", &mirror_on);
        assert!(args.contains(&"--keyboard=uhid".to_string()));
        assert!(!args.iter().any(|a| a.starts_with("--display-ime-policy")));

        // Flex (`flex_display = true`) always omits `--keyboard=uhid` (SDK keyboard)
        // and omits `--display-ime-policy`, regardless of `no_keyboard_ime`.
        for no_keyboard_ime in [false, true] {
            let mut flex = base_settings();
            flex.flex_display = true;
            flex.no_keyboard_ime = no_keyboard_ime;
            let args = build_scrcpy_args("SER", &flex);
            assert!(
                !args.contains(&"--keyboard=uhid".to_string()),
                "flex should not emit --keyboard=uhid when no_keyboard_ime={no_keyboard_ime}"
            );
            assert!(
                !args.iter().any(|a| a.starts_with("--display-ime-policy")),
                "flex should not emit --display-ime-policy when no_keyboard_ime={no_keyboard_ime}"
            );
        }
    }

    #[test]
    fn mirror_label_sanitizes_wireless_serials() {
        assert_eq!(
            mirror_label_for_serial("192.168.1.24:36431"),
            "mirror-192_168_1_24_36431"
        );
        assert_eq!(mirror_label_for_serial("ABC-123_xyz"), "mirror-ABC-123_xyz");
    }

    #[test]
    fn render_fit_is_explicit_even_for_letterbox() {
        let mut s = base_settings();
        s.render_fit = "letterbox".into();
        let args = build_scrcpy_args("SER", &s);
        assert!(args.contains(&"--render-fit=letterbox".to_string()));

        s.render_fit = String::new();
        let args = build_scrcpy_args("SER", &s);
        assert!(!args.iter().any(|a| a.starts_with("--render-fit")));
    }

    #[test]
    fn tolerates_spaces_in_name() {
        let text = "my phone _adb-tls-connect._tcp 10.0.0.7:5555\n";
        let svcs = parse_mdns_services(text);
        assert_eq!(svcs.len(), 1);
        assert_eq!(svcs[0].name, "my phone");
        assert_eq!(svcs[0].port, 5555);
    }

    #[test]
    fn test_parse_list_cameras_output() {
        let output = r#"
[server] INFO: List of cameras:
    --camera-id=0    (back, 4096x3072, fps={10, 15, 20, 24, 30}, zoom-range=[1, 15])
    --camera-id=1    (front, 4080x3072, fps={10, 15, 20, 24, 30}, zoom-range=[1, 4])
"#;
        let cameras = parse_list_cameras_output(output);
        assert_eq!(cameras.len(), 2);
        assert_eq!(cameras[0].id, "0");
        assert_eq!(cameras[0].facing, "back");
        assert_eq!(cameras[0].resolution, "4096x3072");
        assert_eq!(cameras[0].fps, vec![10, 15, 20, 24, 30]);
        assert_eq!(cameras[0].zoom_range, Some((1.0, 15.0)));

        assert_eq!(cameras[1].id, "1");
        assert_eq!(cameras[1].facing, "front");
    }

    #[test]
    fn test_parse_list_camera_sizes_output() {
        let output = r#"
[server] INFO: List of camera sizes:
    --camera-id=0    (back, 4096x3072, fps={15, 24, 30})
        - 4096x3072
        - 1920x1080
        - 1280x720
        - 640x480
    --camera-id=1    (front, 3264x2448, fps={15, 30})
        - 1280x720
        - 640x480
"#;
        let cameras = parse_list_camera_sizes_output(output);
        assert_eq!(cameras.len(), 2);
        assert_eq!(
            cameras[0].sizes,
            vec!["4096x3072", "1920x1080", "1280x720", "640x480"]
        );
        assert_eq!(cameras[0].fps, vec![15, 24, 30]);
        assert_eq!(cameras[1].sizes, vec!["1280x720", "640x480"]);
        assert_eq!(cameras[1].fps, vec![15, 30]);
    }

    #[test]
    fn link_camera_option_carries_zoom_ratio_and_torch() {
        let wide = camera_option(CameraWire {
            id: "0@0.6".into(),
            facing: "back".into(),
            sizes: vec!["1280x720".into(), "1920x1080".into()],
            fps: vec![15, 30],
            torch: true,
            zoom: Some(0.6),
            high_speed: Vec::new(),
        });
        assert_eq!(wide.id, "0@0.6");
        assert_eq!(wide.resolution, "1920x1080");
        assert_eq!(wide.zoom, Some(0.6));
        assert_eq!(wide.torch, Some(true));

        let front = camera_option(CameraWire {
            id: "1".into(),
            facing: "front".into(),
            sizes: vec!["1280x720".into()],
            fps: vec![30],
            torch: false,
            zoom: None,
            high_speed: vec!["1280x720".into()],
        });
        assert_eq!(front.zoom, None);
        assert_eq!(front.high_speed, ["1280x720"]);
        assert_eq!(front.fps, [30]);
        assert_eq!(front.torch, Some(false));
    }

    #[test]
    fn an_entry_id_of_the_companion_never_reaches_adb() {
        let s: CameraSettings =
            serde_json::from_str(r#"{"facing":"back","cameraId":"0@0.6"}"#).unwrap();
        let args = build_scrcpy_camera_args("SER123", &s);
        assert!(!args.iter().any(|a| a.starts_with("--camera-id")));
        assert!(args.contains(&"--camera-facing=back".to_string()));
    }

    #[test]
    fn test_build_scrcpy_camera_args() {
        let s = CameraSettings {
            facing: "back".into(),
            camera_id: None,
            size: Some("1920x1080".into()),
            fps: Some(30),
            high_speed: false,
            torch: true,
            no_audio: false,
            embedded: true,
            orientation: Some("90".into()),
            video_bit_rate: Some(4_000_000),
            video_buffer: Some(50),
            virtual_camera: None,
            mirror_horizontal: false,
            fit_mode: None,
            zoom: None,
            pan_x: None,
            pan_y: None,
        };
        let args = build_scrcpy_camera_args("SER123", &s);
        assert!(args.contains(&"--video-source=camera".to_string()));
        assert!(args.contains(&"--camera-facing=back".to_string()));
        assert!(args.contains(&"--camera-size=1920x1080".to_string()));
        assert!(args.contains(&"--camera-fps=30".to_string()));
        assert!(args.contains(&"--capture-orientation=90".to_string()));
        assert!(args.contains(&"--video-bit-rate=4000000".to_string()));
        assert!(args.contains(&"--video-buffer=50".to_string()));
        assert!(args.contains(&"--window-borderless".to_string()));
        assert!(args.contains(&"--no-window-aspect-ratio-lock".to_string()));
        assert!(args.contains(&"--camera-torch".to_string()));
        assert!(!args.contains(&"--no-audio".to_string()));
        assert!(args.contains(&"--window-title=AnyLeap Camera — SER123".to_string()));

        // Without size, defaults to 1280x720
        let s_default = CameraSettings {
            facing: "front".into(),
            camera_id: None,
            size: None,
            fps: None,
            high_speed: false,
            torch: false,
            no_audio: true,
            embedded: false,
            orientation: None,
            video_bit_rate: None,
            video_buffer: None,
            virtual_camera: None,
            mirror_horizontal: false,
            fit_mode: None,
            zoom: None,
            pan_x: None,
            pan_y: None,
        };
        let args_default = build_scrcpy_camera_args("SER123", &s_default);
        assert!(args_default.contains(&"--camera-size=1280x720".to_string()));
        assert!(args_default.contains(&"--no-audio".to_string()));

        // degrade_args on camera source falls back to 1280x720 30fps
        let degraded = degrade_args(&args);
        assert!(degraded.contains(&"--camera-size=1280x720".to_string()));
        assert!(degraded.contains(&"--camera-fps=30".to_string()));
        assert!(degraded.contains(&"--no-audio".to_string()));
    }

    #[test]
    fn test_camera_settings_deserialization_defaults() {
        let json = r#"{"facing":"back"}"#;
        let s: CameraSettings =
            serde_json::from_str(json).expect("should deserialize with defaults");
        assert_eq!(s.facing, "back");
        assert_eq!(s.camera_id, None);
        assert_eq!(s.size, None);
        assert_eq!(s.fps, None);
        assert!(!s.high_speed);
        assert!(!s.torch);
        assert!(!s.no_audio);
        assert!(!s.embedded);
        assert_eq!(s.orientation, None);
        assert_eq!(s.video_bit_rate, None);
        assert_eq!(s.video_buffer, None);
    }

    #[test]
    fn toggle_screen_off_adds_and_removes_flag() {
        let base = vec![
            "--serial".to_string(),
            "DEVICE123".to_string(),
            "--max-size=1280".to_string(),
            "--window-title=AnyLeap — DEVICE123".to_string(),
        ];

        let with_off = toggle_screen_off_args(&base, true);
        assert!(with_off.contains(&"--turn-screen-off".to_string()));
        assert_eq!(
            with_off
                .iter()
                .filter(|a| *a == "--turn-screen-off")
                .count(),
            1
        );

        let with_off_again = toggle_screen_off_args(&with_off, true);
        assert_eq!(
            with_off_again
                .iter()
                .filter(|a| *a == "--turn-screen-off")
                .count(),
            1
        );

        let without_off = toggle_screen_off_args(&with_off, false);
        assert!(!without_off.contains(&"--turn-screen-off".to_string()));
        assert_eq!(without_off, base);
        assert!(turn_screen_off_from_args(&with_off));
        assert!(!turn_screen_off_from_args(&without_off));
    }

    #[test]
    fn restart_screen_off_args_toggles_flag_and_preserves_other_flags() {
        let embedded_base = vec![
            "--serial".to_string(),
            "ACME123".to_string(),
            "--window-borderless".to_string(),
            "--no-window-aspect-ratio-lock".to_string(),
            "--shortcut-mod=rctrl".to_string(),
            "--audio-buffer=150".to_string(),
            "--record=C:\\Videos\\AnyLeap\\clip.mp4".to_string(),
        ];

        let with_off = restart_screen_off_args(&embedded_base, true);
        assert!(with_off.contains(&"--turn-screen-off".to_string()));
        assert!(with_off.contains(&"--window-borderless".to_string()));
        assert!(with_off.contains(&"--shortcut-mod=rctrl".to_string()));
        assert!(with_off.contains(&"--audio-buffer=150".to_string()));
        assert!(!with_off.iter().any(|a| a.starts_with("--record=")));
        assert!(turn_screen_off_from_args(&with_off));

        let back_on = restart_screen_off_args(&with_off, false);
        assert!(!back_on.contains(&"--turn-screen-off".to_string()));
        assert!(back_on.contains(&"--window-borderless".to_string()));
        assert!(back_on.contains(&"--audio-buffer=150".to_string()));
        assert!(!turn_screen_off_from_args(&back_on));
    }

    #[test]
    fn apply_window_geometry_args_preserves_standalone_rect_and_skips_embedded() {
        let rect = MirrorRect {
            x: 120,
            y: 80,
            width: 416,
            height: 839,
            minimized: false,
            work_left: 0,
            work_top: 0,
            work_right: 1920,
            work_bottom: 1040,
            client_x: 128,
            client_y: 111,
            client_width: 400,
            client_height: 800,
            foreground: "AnyLeap — SER1".into(),
        };

        let standalone = vec![
            "--serial".to_string(),
            "SER1".to_string(),
            "--window-x=10".to_string(),
        ];
        let preserved = apply_window_geometry_args(&standalone, Some(&rect));
        assert!(preserved.contains(&"--window-x=120".to_string()));
        assert!(preserved.contains(&"--window-y=80".to_string()));
        assert!(preserved.contains(&"--window-width=400".to_string()));
        assert!(preserved.contains(&"--window-height=800".to_string()));
        assert!(!preserved.contains(&"--window-x=10".to_string()));

        let embedded = vec!["--serial".to_string(), "--window-borderless".to_string()];
        assert_eq!(apply_window_geometry_args(&embedded, Some(&rect)), embedded);

        let mut minimized = rect;
        minimized.minimized = true;
        assert_eq!(
            apply_window_geometry_args(&standalone, Some(&minimized)),
            standalone
        );
    }
    #[test]
    fn embedded_mode_emits_borderless_and_no_aspect_ratio_lock() {
        let mut s = base_settings();
        s.embedded = true;
        let args = build_scrcpy_args("SER", &s);
        assert!(args.contains(&"--window-borderless".to_string()));
        assert!(args.contains(&"--no-window-aspect-ratio-lock".to_string()));
    }

    #[test]
    fn all_scrcpy_sessions_pass_rctrl_shortcut_mod() {
        let mirror = build_scrcpy_args("SER", &base_settings());
        assert!(mirror.contains(&"--shortcut-mod=rctrl".to_string()));

        let mut flex_s = base_settings();
        flex_s.flex_display = true;
        let flex = build_scrcpy_args("SER", &flex_s);
        assert!(flex.contains(&"--shortcut-mod=rctrl".to_string()));

        let app_win = build_app_window_args("SER", &flex_s, "com.example.app", "Pixel");
        assert!(app_win.contains(&"--shortcut-mod=rctrl".to_string()));

        let cam = build_scrcpy_camera_args(
            "SER",
            &CameraSettings {
                facing: "back".into(),
                camera_id: None,
                size: None,
                fps: None,
                high_speed: false,
                torch: false,
                no_audio: false,
                embedded: false,
                orientation: None,
                video_bit_rate: None,
                video_buffer: None,
                virtual_camera: None,
                mirror_horizontal: false,
                fit_mode: None,
                zoom: None,
                pan_x: None,
                pan_y: None,
            },
        );
        assert!(cam.contains(&"--shortcut-mod=rctrl".to_string()));
    }

    #[test]
    fn scrcpy_shortcut_mod_has_no_plus_combination() {
        let value = SCRCPY_SHORTCUT_MOD_ARG
            .strip_prefix("--shortcut-mod=")
            .expect("SCRCPY_SHORTCUT_MOD_ARG must start with --shortcut-mod=");
        assert!(
            !value.contains('+'),
            "scrcpy 5.x rejects '+' combinations in --shortcut-mod: {value}"
        );
    }
    #[test]
    fn parses_installed_packages_output() {
        let text =
            "package:com.android.chrome\r\npackage:org.mozilla.firefox\npackage:com.example.app\n";
        let pkgs = parse_installed_packages(text);
        assert_eq!(
            pkgs,
            vec![
                "com.android.chrome",
                "com.example.app",
                "org.mozilla.firefox"
            ]
        );
    }
    #[test]
    fn parses_installed_packages_output_ignores_daemon_and_warning_noise() {
        let text = "\
* daemon not running; starting now at tcp:5037 *\n\
* daemon started successfully *\n\
WARNING: linker: [vdso] is missing\n\
package:com.android.chrome\n\
package:org.mozilla.firefox\n";
        let pkgs = parse_installed_packages(text);
        assert_eq!(pkgs, vec!["com.android.chrome", "org.mozilla.firefox"]);
    }
    #[test]
    fn parses_battery_info() {
        let text = "Current Battery Service state:\n\
  AC powered: false\n\
  USB powered: true\n\
  level: 82\n\
  scale: 100\n";
        let info = parse_battery_info(text);
        assert_eq!(info.level, Some(82));
        assert!(info.charging);
    }

    #[test]
    fn parse_adb_devices_ignores_server_and_daemon_errors() {
        let text = "\
List of devices attached\n\
adb server version (41) doesn't match this client (39); killing...\n\
* daemon started successfully *\n\
cannot connect to daemon at tcp:5037\n\
error: protocol fault (couldn't read status)\n\
emulator-5554          device product:sdk_gphone64 model:Pixel_7 device:emulator64 transport_id:1\n\
192.168.1.50:5555      unauthorized transport_id:2\n";
        let devs = parse_adb_devices(text);
        assert_eq!(devs.len(), 2);
        assert_eq!(devs[0].serial, "emulator-5554");
        assert_eq!(devs[0].state, "device");
        assert_eq!(devs[0].model.as_deref(), Some("Pixel_7"));
        assert_eq!(devs[1].serial, "192.168.1.50:5555");
        assert_eq!(devs[1].state, "unauthorized");
    }

    #[test]
    fn build_scrcpy_args_includes_push_target() {
        let args = build_scrcpy_args("SER", &base_settings());
        assert!(args.iter().any(|a| a.starts_with("--push-target=/sdcard")));
    }

    #[test]
    fn save_screenshot_to_dir_writes_unique_png_and_falls_back_when_unwritable() {
        let base =
            std::env::temp_dir().join(format!("anyleap-screenshot-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dl = base.join("Downloads");
        let custom = base.join("CustomShots");
        std::fs::create_dir_all(&dl).unwrap();
        crate::transfer_paths::init_defaults(Some(dl));
        crate::transfer_paths::set_config(
            Some(custom.to_string_lossy().into_owned()),
            crate::transfer_paths::DEFAULT_PHONE_UPLOAD_DIR,
        )
        .unwrap();

        let r1 = save_screenshot_to_dir(b"png1", "SER:5555", None, 1_700_000_000).unwrap();
        assert_eq!(r1.fallback_from, None);
        assert!(r1.saved_path.starts_with(&*custom.to_string_lossy()));
        assert_eq!(std::fs::read(&r1.saved_path).unwrap(), b"png1");

        // Collision at same second appends (1)
        let r2 = save_screenshot_to_dir(b"png2", "SER:5555", None, 1_700_000_000).unwrap();
        assert_ne!(r2.saved_path, r1.saved_path);
        assert!(r2.saved_path.contains(" (1).png"));
        assert_eq!(std::fs::read(&r2.saved_path).unwrap(), b"png2");

        // An existing explicit file is never overwritten: the write creates a new name.
        let explicit = custom.join("fixed.png");
        std::fs::write(&explicit, b"old").unwrap();
        let r4 = save_screenshot_to_dir(
            b"new",
            "SER1",
            Some(explicit.to_str().unwrap()),
            1_700_000_000,
        )
        .unwrap();
        assert_eq!(
            r4.saved_path,
            custom.join("fixed (1).png").to_string_lossy().into_owned()
        );
        assert_eq!(std::fs::read(&explicit).unwrap(), b"old");
        assert_eq!(std::fs::read(&r4.saved_path).unwrap(), b"new");

        // Regular file as configured dir triggers fallback notice data
        let bad_file = base.join("not_a_dir");
        std::fs::write(&bad_file, b"x").unwrap();
        crate::transfer_paths::set_config(
            Some(bad_file.to_string_lossy().into_owned()),
            crate::transfer_paths::DEFAULT_PHONE_UPLOAD_DIR,
        )
        .unwrap();
        let r3 = save_screenshot_to_dir(b"png3", "SER1", None, 1_700_000_001).unwrap();
        assert_eq!(
            r3.fallback_from.as_deref(),
            Some(bad_file.to_string_lossy().as_ref())
        );
        assert_eq!(std::fs::read(&r3.saved_path).unwrap(), b"png3");

        let _ = crate::transfer_paths::set_config(
            None,
            crate::transfer_paths::DEFAULT_PHONE_UPLOAD_DIR,
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn frame_payload_holds_its_size_and_magic() {
        assert_eq!(FRAME_PNG_MAX_BYTES, 32 * 1024 * 1024);
        assert_eq!(FRAME_WEBM_MAX_BYTES, 512 * 1024 * 1024);
        let png = [&b"\x89PNG\r\n\x1a\n"[..], &[1u8, 2, 3, 4][..]].concat();
        assert!(
            frame_payload(&[], Some("x"), "Screenshot", FRAME_PNG_MAX_BYTES, PNG_MAGIC).is_err()
        );
        let (bytes, label) = frame_payload(
            &png,
            Some("phone"),
            "Screenshot",
            FRAME_PNG_MAX_BYTES,
            PNG_MAGIC,
        )
        .unwrap();
        assert_eq!(bytes, png.as_slice());
        assert_eq!(label, "phone");
        assert_eq!(
            frame_payload(&png, Some(""), "Screenshot", FRAME_PNG_MAX_BYTES, PNG_MAGIC)
                .unwrap()
                .1,
            "device"
        );
        assert!(frame_payload(&png, None, "Screenshot", png.len() - 1, PNG_MAGIC).is_err());
        assert!(frame_payload(&png, None, "Screenshot", png.len(), PNG_MAGIC).is_ok());
        let webm = [&[0x1A, 0x45, 0xDF, 0xA3][..], &[0u8, 1, 2][..]].concat();
        assert!(frame_payload(&webm, None, "Recording", FRAME_WEBM_MAX_BYTES, EBML_MAGIC).is_ok());
        assert!(frame_payload(&png, None, "Recording", FRAME_WEBM_MAX_BYTES, EBML_MAGIC).is_err());
        assert!(frame_payload(&webm, None, "Screenshot", FRAME_PNG_MAX_BYTES, PNG_MAGIC).is_err());
    }

    #[test]
    fn labels_used_as_file_names_are_capped_and_sanitized() {
        let long = "a".repeat(200);
        assert_eq!(sanitize_screenshot_serial(&long).len(), 64);
        assert_eq!(sanitize_screenshot_serial("SER:5555"), "SER_5555");
        assert_eq!(sanitize_screenshot_serial("___"), "device");
        if let Ok(path) = build_recording_path(&long, 1_700_000_000) {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let kept = "a".repeat(64);
            let too_long = "a".repeat(65);
            assert!(name.starts_with(kept.as_str()));
            assert!(!name.starts_with(too_long.as_str()));
        }
    }
}

/// Save and push an image from clipboard directly to the configured phone upload folder
pub(crate) async fn push_clipboard_image_bytes(
    app: &AppHandle,
    serial: &str,
    image_bytes: Vec<u8>,
    filename: Option<String>,
) -> Result<String, String> {
    if image_bytes.is_empty() {
        return Err("No image data provided".into());
    }
    let fname = filename.unwrap_or_else(|| {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        format!("paste_{}.png", ts)
    });

    let temp_dir = std::env::temp_dir();
    let temp_path = temp_dir.join(&fname);
    std::fs::write(&temp_path, &image_bytes)
        .map_err(|e| format!("Failed to write temp file: {e}"))?;

    let target_dir = crate::transfer_paths::phone_upload_dir();
    ensure_phone_upload_dir_on_device(app, serial, &target_dir).await;
    let device_dest = format!("{}/{}", target_dir, fname);
    let push_res = adb_cmd(app)
        .await?
        .args([
            "-s",
            serial,
            "push",
            temp_path.to_str().unwrap_or_default(),
            &device_dest,
        ])
        .output()
        .await
        .map_err(|e| e.to_string())?;

    let _ = std::fs::remove_file(&temp_path);

    if !push_res.status.success() {
        return Err(format!(
            "adb push image failed: {}",
            String::from_utf8_lossy(&push_res.stderr)
        ));
    }

    // Trigger media scanner so Android Gallery picks it up immediately
    let _ = adb_cmd(app)
        .await?
        .args([
            "-s",
            serial,
            "shell",
            "am",
            "broadcast",
            "-a",
            "android.intent.action.MEDIA_SCANNER_SCAN_FILE",
            "-d",
            &format!("file://{}", device_dest),
        ])
        .output()
        .await;

    Ok(device_dest)
}

/// Save and push an image from clipboard directly to the configured phone upload folder
#[tauri::command]
pub async fn push_clipboard_image(
    app: AppHandle,
    serial: String,
    image_bytes: Vec<u8>,
    filename: Option<String>,
) -> Result<String, String> {
    push_clipboard_image_bytes(&app, &serial, image_bytes, filename).await
}
#[derive(serde::Serialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct BatteryInfo {
    pub level: Option<u32>,
    pub charging: bool,
}

pub(crate) fn parse_battery_info(output: &str) -> BatteryInfo {
    let mut level = None;
    let mut charging = false;
    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("level:") {
            if let Ok(lvl) = rest.trim().parse::<u32>() {
                level = Some(lvl);
            }
        } else if trimmed.starts_with("AC powered: true")
            || trimmed.starts_with("USB powered: true")
            || trimmed.starts_with("Wireless powered: true")
        {
            charging = true;
        }
    }
    BatteryInfo { level, charging }
}

#[tauri::command]
pub async fn get_battery_info(app: AppHandle, serial: String) -> Result<BatteryInfo, String> {
    let output = adb_cmd(&app)
        .await?
        .args(["-s", &serial, "shell", "dumpsys", "battery"])
        .output()
        .await
        .map_err(|e| e.to_string())?;

    if !output.status.success() {
        return Ok(BatteryInfo::default());
    }

    Ok(parse_battery_info(&String::from_utf8_lossy(&output.stdout)))
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceDetails {
    pub manufacturer: String,
    pub model: String,
    pub android_version: String,
    pub sdk: u32,
    pub connection: String,
}

pub(crate) fn parse_getprop(output: &str, serial: &str) -> DeviceDetails {
    let mut manufacturer = String::new();
    let mut model = String::new();
    let mut android_version = String::new();
    let mut sdk = 0u32;

    for raw_line in output.lines() {
        let line = raw_line.trim();
        if let Some(rest) = line.strip_prefix('[') {
            if let Some((key, val_part)) = rest.split_once("]: [") {
                if let Some(val) = val_part.strip_suffix(']') {
                    let v = val.trim();
                    match key {
                        "ro.product.manufacturer" => manufacturer = v.to_string(),
                        "ro.product.model" => model = v.to_string(),
                        "ro.build.version.release" => android_version = v.to_string(),
                        "ro.build.version.sdk" => {
                            if let Ok(parsed) = v.parse::<u32>() {
                                sdk = parsed;
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    DeviceDetails {
        manufacturer,
        model,
        android_version,
        sdk,
        connection: if is_wifi_serial(serial) {
            "wifi".to_string()
        } else {
            "usb".to_string()
        },
    }
}

fn validate_serial(serial: &str) -> Result<(), String> {
    if serial.is_empty() || serial.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("Invalid device serial".to_string());
    }
    Ok(())
}

#[tauri::command]
pub async fn get_device_details(app: AppHandle, serial: String) -> Result<DeviceDetails, String> {
    validate_serial(&serial)?;
    let output = adb_cmd(&app)
        .await?
        .args(["-s", &serial, "shell", "getprop"])
        .output()
        .await
        .map_err(|e| e.to_string())?;

    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!("adb getprop failed: {}", err.trim()));
    }

    Ok(parse_getprop(
        &String::from_utf8_lossy(&output.stdout),
        &serial,
    ))
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DoctorCheck {
    pub id: String,
    pub label: String,
    pub status: String,
    pub detail: String,
    pub fix_hint: Option<String>,
}

pub(crate) struct DoctorCheckInput {
    pub adb_version: Result<String, String>,
    pub adb_devices: Option<Result<Vec<DeviceInfo>, String>>,
    pub scrcpy_version: Result<String, String>,
    pub serial: Option<String>,
    pub wireless_tcp: Option<Result<(), String>>,
    pub shell_echo: Option<Result<String, String>>,
    pub device_details: Option<Result<DeviceDetails, String>>,
}

pub(crate) fn sequence_doctor_checks(input: &DoctorCheckInput) -> Vec<DoctorCheck> {
    let mut checks = Vec::with_capacity(7);

    // 1. adb binary resolvable + adb version
    let adb_ok = match &input.adb_version {
        Ok(ver) => {
            checks.push(DoctorCheck {
                id: "adb_binary".into(),
                label: "ADB binary".into(),
                status: "pass".into(),
                detail: ver.clone(),
                fix_hint: None,
            });
            true
        }
        Err(err) => {
            checks.push(DoctorCheck {
                id: "adb_binary".into(),
                label: "ADB binary".into(),
                status: "fail".into(),
                detail: err.clone(),
                fix_hint: Some("Run npm run fetch-binaries or reinstall AnyLeap.".into()),
            });
            false
        }
    };

    // 2. adb server responds
    let mut devices_list: Option<&Vec<DeviceInfo>> = None;
    let server_ok = if !adb_ok {
        checks.push(DoctorCheck {
            id: "adb_server".into(),
            label: "ADB server".into(),
            status: "skip".into(),
            detail: "Skipped because ADB binary check failed.".into(),
            fix_hint: None,
        });
        false
    } else {
        match &input.adb_devices {
            Some(Ok(devs)) => {
                devices_list = Some(devs);
                checks.push(DoctorCheck {
                    id: "adb_server".into(),
                    label: "ADB server".into(),
                    status: "pass".into(),
                    detail: format!("ADB daemon responded ({} device(s) listed)", devs.len()),
                    fix_hint: None,
                });
                true
            }
            Some(Err(err)) => {
                checks.push(DoctorCheck {
                    id: "adb_server".into(),
                    label: "ADB server".into(),
                    status: "fail".into(),
                    detail: err.clone(),
                    fix_hint: Some(
                        "Restart the ADB server or check if port 5037 is blocked.".into(),
                    ),
                });
                false
            }
            None => {
                checks.push(DoctorCheck {
                    id: "adb_server".into(),
                    label: "ADB server".into(),
                    status: "skip".into(),
                    detail: "No ADB server check output.".into(),
                    fix_hint: None,
                });
                false
            }
        }
    };

    // 3. scrcpy binary and scrcpy-server resource present
    match &input.scrcpy_version {
        Ok(ver) => {
            checks.push(DoctorCheck {
                id: "scrcpy_binary".into(),
                label: "scrcpy binary & server".into(),
                status: "pass".into(),
                detail: ver.clone(),
                fix_hint: None,
            });
        }
        Err(err) => {
            checks.push(DoctorCheck {
                id: "scrcpy_binary".into(),
                label: "scrcpy binary & server".into(),
                status: "fail".into(),
                detail: err.clone(),
                fix_hint: Some(
                    "Run npm run fetch-binaries to restore scrcpy and scrcpy-server.".into(),
                ),
            });
        }
    }

    // 4. Device present in adb devices -l
    let target_serial = input.serial.as_deref().filter(|s| !s.is_empty());
    let device_ok = if !server_ok {
        checks.push(DoctorCheck {
            id: "device_present".into(),
            label: "Target device".into(),
            status: "skip".into(),
            detail: "Skipped because ADB server check did not pass.".into(),
            fix_hint: None,
        });
        false
    } else if let Some(serial) = target_serial {
        if let Some(devs) = devices_list {
            if let Some(dev) = devs.iter().find(|d| d.serial == serial) {
                match dev.state.as_str() {
                    "device" => {
                        checks.push(DoctorCheck {
                            id: "device_present".into(),
                            label: "Target device".into(),
                            status: "pass".into(),
                            detail: format!("{} is connected and authorized", serial),
                            fix_hint: None,
                        });
                        true
                    }
                    "unauthorized" => {
                        checks.push(DoctorCheck {
                            id: "device_present".into(),
                            label: "Target device".into(),
                            status: "fail".into(),
                            detail: format!("{} is unauthorized", serial),
                            fix_hint: Some("Accept the USB debugging prompt on the phone".into()),
                        });
                        false
                    }
                    "offline" => {
                        checks.push(DoctorCheck {
                            id: "device_present".into(),
                            label: "Target device".into(),
                            status: "fail".into(),
                            detail: format!("{} is offline", serial),
                            fix_hint: Some("Reconnect cable or re-pair".into()),
                        });
                        false
                    }
                    other => {
                        checks.push(DoctorCheck {
                            id: "device_present".into(),
                            label: "Target device".into(),
                            status: "fail".into(),
                            detail: format!("{} is in state: {}", serial, other),
                            fix_hint: Some("Check USB debugging settings on the device.".into()),
                        });
                        false
                    }
                }
            } else {
                checks.push(DoctorCheck {
                    id: "device_present".into(),
                    label: "Target device".into(),
                    status: "fail".into(),
                    detail: format!("Device {} not found in adb devices", serial),
                    fix_hint: Some(
                        "Check USB cable or wireless ADB connection, then refresh.".into(),
                    ),
                });
                false
            }
        } else {
            checks.push(DoctorCheck {
                id: "device_present".into(),
                label: "Target device".into(),
                status: "skip".into(),
                detail: "Skipped because device list is unavailable.".into(),
                fix_hint: None,
            });
            false
        }
    } else {
        checks.push(DoctorCheck {
            id: "device_present".into(),
            label: "Target device".into(),
            status: "skip".into(),
            detail: "No target device selected.".into(),
            fix_hint: None,
        });
        false
    };

    // 5. Wireless only: TCP connect to host:port within 2 s
    match target_serial {
        Some(serial) if split_wifi_serial(serial).is_some() => match &input.wireless_tcp {
            Some(Ok(())) => {
                checks.push(DoctorCheck {
                    id: "wireless_tcp".into(),
                    label: "Wireless TCP reachability".into(),
                    status: "pass".into(),
                    detail: format!("TCP connection to {} succeeded", serial),
                    fix_hint: None,
                });
            }
            Some(Err(err)) => {
                checks.push(DoctorCheck {
                    id: "wireless_tcp".into(),
                    label: "Wireless TCP reachability".into(),
                    status: "fail".into(),
                    detail: err.clone(),
                    fix_hint: Some("Ensure phone and PC are on the same Wi-Fi network and Wireless Debugging is enabled.".into()),
                });
            }
            None => {
                checks.push(DoctorCheck {
                    id: "wireless_tcp".into(),
                    label: "Wireless TCP reachability".into(),
                    status: "skip".into(),
                    detail: "TCP check not run.".into(),
                    fix_hint: None,
                });
            }
        },
        _ => {
            checks.push(DoctorCheck {
                id: "wireless_tcp".into(),
                label: "Wireless TCP reachability".into(),
                status: "skip".into(),
                detail: "Skipped (not a wireless host:port device).".into(),
                fix_hint: None,
            });
        }
    }

    // 6. Device shell responds
    let shell_ok = if !device_ok {
        checks.push(DoctorCheck {
            id: "device_shell".into(),
            label: "Device shell".into(),
            status: "skip".into(),
            detail: "Skipped because target device is not ready.".into(),
            fix_hint: None,
        });
        false
    } else {
        match &input.shell_echo {
            Some(Ok(out)) if out.trim().contains("ok") => {
                checks.push(DoctorCheck {
                    id: "device_shell".into(),
                    label: "Device shell".into(),
                    status: "pass".into(),
                    detail: "Device shell responded (ok)".into(),
                    fix_hint: None,
                });
                true
            }
            Some(Ok(out)) => {
                checks.push(DoctorCheck {
                    id: "device_shell".into(),
                    label: "Device shell".into(),
                    status: "fail".into(),
                    detail: format!("Unexpected shell output: {}", out.trim()),
                    fix_hint: Some("Reconnect the device or toggle USB debugging.".into()),
                });
                false
            }
            Some(Err(err)) => {
                checks.push(DoctorCheck {
                    id: "device_shell".into(),
                    label: "Device shell".into(),
                    status: "fail".into(),
                    detail: err.clone(),
                    fix_hint: Some("Reconnect the device or toggle USB debugging.".into()),
                });
                false
            }
            None => {
                checks.push(DoctorCheck {
                    id: "device_shell".into(),
                    label: "Device shell".into(),
                    status: "skip".into(),
                    detail: "Skipped.".into(),
                    fix_hint: None,
                });
                false
            }
        }
    };

    // 7. Android version >= 11 for wireless pairing / >= 10 for audio
    if !shell_ok {
        checks.push(DoctorCheck {
            id: "android_version".into(),
            label: "Android version compatibility".into(),
            status: "skip".into(),
            detail: "Skipped because device shell did not respond.".into(),
            fix_hint: None,
        });
    } else {
        match &input.device_details {
            Some(Ok(details)) => {
                if details.sdk >= 30 {
                    checks.push(DoctorCheck {
                        id: "android_version".into(),
                        label: "Android version compatibility".into(),
                        status: "pass".into(),
                        detail: format!(
                            "Android {} (SDK {}) — supports wireless pairing and audio",
                            details.android_version, details.sdk
                        ),
                        fix_hint: None,
                    });
                } else if details.sdk == 29 {
                    checks.push(DoctorCheck {
                        id: "android_version".into(),
                        label: "Android version compatibility".into(),
                        status: "warn".into(),
                        detail: format!(
                            "Android {} (SDK 29) — audio supported, wireless pairing requires Android 11+",
                            details.android_version
                        ),
                        fix_hint: Some("Use USB or legacy adb tcpip for wireless on Android 10.".into()),
                    });
                } else if details.sdk > 0 {
                    checks.push(DoctorCheck {
                        id: "android_version".into(),
                        label: "Android version compatibility".into(),
                        status: "warn".into(),
                        detail: format!(
                            "Android {} (SDK {}) — audio requires Android 10+ and wireless pairing requires Android 11+",
                            details.android_version, details.sdk
                        ),
                        fix_hint: Some("Audio forwarding and QR wireless pairing are unavailable on Android < 10.".into()),
                    });
                } else {
                    checks.push(DoctorCheck {
                        id: "android_version".into(),
                        label: "Android version compatibility".into(),
                        status: "warn".into(),
                        detail: "Could not determine Android SDK version.".into(),
                        fix_hint: None,
                    });
                }
            }
            Some(Err(err)) => {
                checks.push(DoctorCheck {
                    id: "android_version".into(),
                    label: "Android version compatibility".into(),
                    status: "warn".into(),
                    detail: err.clone(),
                    fix_hint: None,
                });
            }
            None => {
                checks.push(DoctorCheck {
                    id: "android_version".into(),
                    label: "Android version compatibility".into(),
                    status: "skip".into(),
                    detail: "Skipped.".into(),
                    fix_hint: None,
                });
            }
        }
    }

    checks
}

#[tauri::command]
pub async fn run_connection_doctor(
    app: AppHandle,
    serial: Option<String>,
) -> Result<Vec<DoctorCheck>, String> {
    if let Some(ref s) = serial {
        if !s.is_empty() {
            validate_serial(s)?;
        }
    }

    // 1. adb binary + version
    let adb_version = match adb_path() {
        None => Err("Bundled adb binary not found".to_string()),
        Some(_) => match adb_cmd_raw(&app) {
            Err(e) => Err(e),
            Ok(cmd) => match cmd.args(["version"]).output().await {
                Ok(out) if out.status.success() => {
                    let line = String::from_utf8_lossy(&out.stdout)
                        .lines()
                        .next()
                        .unwrap_or("adb ready")
                        .trim()
                        .to_string();
                    Ok(line)
                }
                Ok(out) => Err(format!(
                    "adb version exited with error: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                )),
                Err(e) => Err(e.to_string()),
            },
        },
    };

    // 2. adb server responds
    let adb_devices = if adb_version.is_ok() {
        Some(match adb_cmd(&app).await {
            Err(e) => Err(e),
            Ok(cmd) => match cmd.args(["devices", "-l"]).output().await {
                Ok(out) if out.status.success() => {
                    Ok(parse_adb_devices(&String::from_utf8_lossy(&out.stdout)))
                }
                Ok(out) => Err(format!(
                    "adb devices failed: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                )),
                Err(e) => Err(e.to_string()),
            },
        })
    } else {
        None
    };

    // 3. scrcpy binary + scrcpy-server
    let scrcpy_version = match resolve_server_path(&app) {
        None => Err("scrcpy-server resource not found".to_string()),
        Some(_) => match scrcpy_cmd_raw(&app) {
            Err(e) => Err(e),
            Ok(cmd) => match cmd.args(["--version"]).output().await {
                Ok(out) if out.status.success() => {
                    let line = String::from_utf8_lossy(&out.stdout)
                        .lines()
                        .next()
                        .unwrap_or("scrcpy ready")
                        .trim()
                        .to_string();
                    Ok(line)
                }
                Ok(out) => Err(format!(
                    "scrcpy --version failed: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                )),
                Err(e) => Err(e.to_string()),
            },
        },
    };

    // 5. Wireless TCP connect within 2s
    let target_serial = serial.as_deref().filter(|s| !s.is_empty());
    let wireless_tcp = match target_serial {
        Some(s) if split_wifi_serial(s).is_some() => {
            let addr = s.to_string();
            let res = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                tokio::net::TcpStream::connect(&addr),
            )
            .await;
            Some(match res {
                Ok(Ok(_)) => Ok(()),
                Ok(Err(e)) => Err(format!("TCP connect failed: {}", e)),
                Err(_) => Err("TCP connect timed out after 2 s".to_string()),
            })
        }
        _ => None,
    };

    // Check if device is ready before running shell commands
    let device_ready = target_serial.is_some()
        && adb_devices
            .as_ref()
            .and_then(|r| r.as_ref().ok())
            .map(|devs| {
                devs.iter()
                    .any(|d| d.serial == target_serial.unwrap() && d.state == "device")
            })
            .unwrap_or(false);

    // 6. Device shell responds
    let shell_echo = if device_ready {
        let s = target_serial.unwrap();
        Some(match adb_cmd(&app).await {
            Err(e) => Err(e),
            Ok(cmd) => match cmd.args(["-s", s, "shell", "echo", "ok"]).output().await {
                Ok(out) if out.status.success() => {
                    Ok(String::from_utf8_lossy(&out.stdout).to_string())
                }
                Ok(out) => Err(format!(
                    "adb shell failed: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                )),
                Err(e) => Err(e.to_string()),
            },
        })
    } else {
        None
    };

    // 7. Android version via getprop
    let shell_ok = shell_echo
        .as_ref()
        .and_then(|r| r.as_ref().ok())
        .map(|s| s.trim().contains("ok"))
        .unwrap_or(false);

    let device_details = if shell_ok {
        let s = target_serial.unwrap().to_string();
        Some(get_device_details(app, s).await)
    } else {
        None
    };

    Ok(sequence_doctor_checks(&DoctorCheckInput {
        adb_version,
        adb_devices,
        scrcpy_version,
        serial,
        wireless_tcp,
        shell_echo,
        device_details,
    }))
}

#[cfg(test)]
mod spec18_tests {
    use super::*;

    #[test]
    fn parses_getprop_usb_and_wifi() {
        let fixture = "\
[ro.product.manufacturer]: [ACME]\r
[ro.product.model]: [ACME X1]\r
[ro.build.version.release]: [14]\r
[ro.build.version.sdk]: [34]\r
[ro.build.display.id]: [X1-A0001-U-240101V100]\r
";
        let usb = parse_getprop(fixture, "1029384756");
        assert_eq!(usb.manufacturer, "ACME");
        assert_eq!(usb.model, "ACME X1");
        assert_eq!(usb.android_version, "14");
        assert_eq!(usb.sdk, 34);
        assert_eq!(usb.connection, "usb");

        let wifi = parse_getprop(fixture, "192.168.1.42:5555");
        assert_eq!(wifi.connection, "wifi");
    }

    #[test]
    fn doctor_skips_dependents_when_adb_fails() {
        let checks = sequence_doctor_checks(&DoctorCheckInput {
            adb_version: Err("adb not found".into()),
            adb_devices: None,
            scrcpy_version: Ok("scrcpy 3.1".into()),
            serial: Some("ABC123".into()),
            wireless_tcp: None,
            shell_echo: None,
            device_details: None,
        });
        assert_eq!(checks.len(), 7);
        assert_eq!(checks[0].status, "fail");
        assert_eq!(checks[1].status, "skip"); // adb_server
        assert_eq!(checks[2].status, "pass"); // scrcpy_binary (independent)
        assert_eq!(checks[3].status, "skip"); // device_present
        assert_eq!(checks[4].status, "skip"); // wireless_tcp (usb)
        assert_eq!(checks[5].status, "skip"); // device_shell
        assert_eq!(checks[6].status, "skip"); // android_version
    }

    #[test]
    fn disconnect_target_keeps_a_service_name() {
        let named = "adb-HW1-abc123._adb-tls-connect._tcp";
        assert_eq!(disconnect_target(named.into(), 0), named);
        assert_eq!(disconnect_target("10.0.0.5".into(), 5555), "10.0.0.5:5555");
    }

    const NAMED: &str = "adb-HW1-abc123._adb-tls-connect._tcp";

    fn advertised() -> Vec<MdnsService> {
        parse_mdns_services("adb-HW1-abc123\t_adb-tls-connect._tcp\t192.168.1.5:37000\n")
    }

    #[test]
    fn disconnect_argument_per_serial_form() {
        let mdns = advertised();
        // A service name: its address first, then the name.
        assert_eq!(
            disconnect_candidates(NAMED, &mdns, &[]),
            ["192.168.1.5:37000", NAMED]
        );
        // Nothing advertised: only the name is left.
        assert_eq!(disconnect_candidates(NAMED, &[], &[]), [NAMED]);
        // The address belongs to a live connection of its own: it must not be cut.
        let live = ["192.168.1.5:37000".to_string()];
        assert_eq!(disconnect_candidates(NAMED, &mdns, &live), [NAMED]);
        // So is a live transport listed under another service name: a stale name resolves to
        // that same address through its hardware serial.
        let live = ["adb-HW1-abc123._adb-tls-connect._tcp".to_string()];
        let stale = "adb-HW1-old999._adb-tls-connect._tcp";
        assert_eq!(disconnect_candidates(stale, &mdns, &live), [stale]);

        // Every other serial is handed over as it is.
        for serial in ["192.168.1.5:37000", "HW1"] {
            assert_eq!(disconnect_candidates(serial, &mdns, &[]), [serial]);
        }
    }

    /// Answers as the bundled adb (37.0.1) words them; `gone` lists what it knows.
    async fn disconnect_with(serial: &str, gone: &[&str]) -> (Result<(), String>, Vec<String>) {
        let asked = std::sync::Mutex::new(Vec::new());
        let result = adb_disconnect(
            serial,
            disconnect_candidates(serial, &advertised(), &[]),
            |target| {
                asked.lock().unwrap().push(target.clone());
                let answer = if gone.contains(&target.as_str()) {
                    (true, format!("disconnected {target}"))
                } else if target.contains(':') {
                    (false, format!("error: no such device '{target}'"))
                } else {
                    (false, format!("error: no such device '{target}:5555'"))
                };
                async move { Ok(answer) }
            },
        )
        .await;
        (result, asked.into_inner().unwrap())
    }

    #[tokio::test]
    async fn service_named_disconnect_falls_back_and_never_fakes_success() {
        let (result, asked) = disconnect_with(NAMED, &["192.168.1.5:37000"]).await;
        assert_eq!((result, asked.len()), (Ok(()), 1));

        let (result, asked) = disconnect_with(NAMED, &[]).await;
        assert_eq!(asked, ["192.168.1.5:37000", NAMED]);
        assert_eq!(result, Err(MSG_CANNOT_DISCONNECT.to_string()));

        // An address that is already gone is still a success, as before.
        let (result, _) = disconnect_with("10.0.0.9:5555", &[]).await;
        assert_eq!(result, Ok(()));
    }

    #[test]
    fn doctor_reports_unauthorized_and_skips_shell() {
        let checks = sequence_doctor_checks(&DoctorCheckInput {
            adb_version: Ok("Android Debug Bridge version 1.0.41".into()),
            adb_devices: Some(Ok(vec![DeviceInfo {
                serial: "ABC123".into(),
                state: "unauthorized".into(),
                ..Default::default()
            }])),
            scrcpy_version: Ok("scrcpy 3.1".into()),
            serial: Some("ABC123".into()),
            wireless_tcp: None,
            shell_echo: Some(Ok("ok".into())), // even if provided, must skip
            device_details: None,
        });
        assert_eq!(checks[3].id, "device_present");
        assert_eq!(checks[3].status, "fail");
        assert!(checks[3]
            .fix_hint
            .as_deref()
            .unwrap()
            .contains("USB debugging prompt"));
        assert_eq!(checks[5].status, "skip");
        assert_eq!(checks[6].status, "skip");
    }

    #[test]
    fn doctor_warns_on_android_10_and_passes_on_11_plus() {
        let base_dev = vec![DeviceInfo {
            serial: "192.168.1.10:5555".into(),
            state: "device".into(),
            model: Some("Pixel".into()),
            ..Default::default()
        }];
        let a10 = sequence_doctor_checks(&DoctorCheckInput {
            adb_version: Ok("1.0.41".into()),
            adb_devices: Some(Ok(base_dev.clone())),
            scrcpy_version: Ok("3.1".into()),
            serial: Some("192.168.1.10:5555".into()),
            wireless_tcp: Some(Ok(())),
            shell_echo: Some(Ok("ok\n".into())),
            device_details: Some(Ok(DeviceDetails {
                manufacturer: "Google".into(),
                model: "Pixel".into(),
                android_version: "10".into(),
                sdk: 29,
                connection: "wifi".into(),
            })),
        });
        assert_eq!(a10[4].status, "pass"); // wireless_tcp
        assert_eq!(a10[5].status, "pass"); // device_shell
        assert_eq!(a10[6].status, "warn"); // android_version

        let a14 = sequence_doctor_checks(&DoctorCheckInput {
            adb_version: Ok("1.0.41".into()),
            adb_devices: Some(Ok(base_dev)),
            scrcpy_version: Ok("3.1".into()),
            serial: Some("192.168.1.10:5555".into()),
            wireless_tcp: Some(Ok(())),
            shell_echo: Some(Ok("ok\n".into())),
            device_details: Some(Ok(DeviceDetails {
                manufacturer: "Google".into(),
                model: "Pixel".into(),
                android_version: "14".into(),
                sdk: 34,
                connection: "wifi".into(),
            })),
        });
        assert_eq!(a14[6].status, "pass");
    }
}

// ============================================================================
// SPEC-20: ADB Quick Actions Pack
// ============================================================================

use crate::phone_files::sh_quote;

pub(crate) fn validate_device_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("URL cannot be empty".into());
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err("URL contains invalid control characters".into());
    }
    let (scheme, rest) = trimmed
        .split_once(':')
        .ok_or_else(|| "URL must include a scheme (http, https, geo, or mailto)".to_string())?;
    match scheme.to_ascii_lowercase().as_str() {
        "http" | "https" => {
            if !rest.starts_with("//") || rest.len() <= 2 {
                return Err("HTTP/HTTPS URL must include a host".into());
            }
        }
        "geo" | "mailto" => {
            if rest.is_empty() {
                return Err(format!("{} URL cannot be empty", scheme));
            }
        }
        other => {
            return Err(format!("Unsupported URL scheme: {}", other));
        }
    }
    Ok(trimmed.to_string())
}

#[tauri::command]
pub async fn open_url_on_device(app: AppHandle, serial: String, url: String) -> Result<(), String> {
    let valid_url = validate_device_url(&url)?;
    let quoted = sh_quote(&valid_url);
    let output = adb_cmd(&app)
        .await?
        .args([
            "-s",
            &serial,
            "shell",
            "am",
            "start",
            "-a",
            "android.intent.action.VIEW",
            "-d",
            &quoted,
        ])
        .output()
        .await
        .map_err(|e| e.to_string())?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let combined = format!("{}\n{}", stdout, stderr);
    if !output.status.success() || combined.contains("Error:") {
        let msg = combined.trim();
        return Err(if msg.is_empty() {
            "Failed to open URL on device".into()
        } else {
            msg.to_string()
        });
    }
    Ok(())
}

pub(crate) fn validate_package_name(pkg: &str) -> Result<(), String> {
    let mut count = 0usize;
    for seg in pkg.split('.') {
        count += 1;
        let mut chars = seg.chars();
        let Some(first) = chars.next() else {
            return Err("Invalid Android package name".into());
        };
        if !first.is_ascii_alphabetic() {
            return Err("Invalid Android package name".into());
        }
        if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err("Invalid Android package name".into());
        }
    }
    if count < 2 {
        return Err("Invalid Android package name".into());
    }
    Ok(())
}

pub(crate) fn build_app_window_args(
    serial: &str,
    settings: &CoreSettings,
    package: &str,
    device_label: &str,
) -> Vec<String> {
    let mut args = build_scrcpy_args(serial, settings);
    args.retain(|a| !a.starts_with("--window-title=") && a != "--keyboard=uhid");
    if !args
        .iter()
        .any(|a| a == "--new-display" || a.starts_with("--new-display="))
    {
        args.push("--new-display".to_string());
    }
    args.push(format!("--start-app={}", package));
    let label = if device_label.trim().is_empty() {
        serial
    } else {
        device_label.trim()
    };
    args.push(format!("--window-title={} — {}", package, label));
    args
}

async fn query_device_model(app: &AppHandle, serial: &str) -> String {
    if let Ok(cmd) = adb_cmd(app).await {
        if let Ok(out) = cmd
            .args(["-s", serial, "shell", "getprop", "ro.product.model"])
            .output()
            .await
        {
            if out.status.success() {
                let model = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !model.is_empty() {
                    return model;
                }
            }
        }
    }
    serial.to_string()
}

#[tauri::command]
pub async fn launch_app_window(
    app: AppHandle,
    serial: String,
    package: String,
    settings: CoreSettings,
    preset: Option<String>,
) -> Result<crate::phone_hub::apps::OpenAppResult, String> {
    validate_package_name(&package)?;
    crate::phone_hub::apps::open_app(&app, serial, package, settings, preset).await
}

pub(crate) async fn spawn_app_window(
    app: &AppHandle,
    serial: String,
    package: &str,
    mut settings: CoreSettings,
    preset: Option<String>,
) -> Result<SessionInfo, String> {
    let window = WindowSpec::of_app_window(
        Preset::of(preset.as_deref(), settings.flex_display),
        settings.embedded,
    );
    // A per-app window is never an embedded host pane.
    settings.embedded = false;
    let device_label = query_device_model(app, &serial).await;
    let args = build_app_window_args(&serial, &settings, package, &device_label);
    check_session_args_vs_pc_sound(
        "display",
        &args,
        window.preset.conflict_label(),
        crate::phone_link::sound::is_pc_sound_active_for_serial(app, &serial),
        crate::phone_link::phone_sound::active_for_serial(app, &serial),
    )?;
    if !args
        .iter()
        .any(|a| a == "--no-audio" || a == "--no-audio-playback")
    {
        crate::phone_hub::audio_only::stop_for_serial(app, &serial);
    }
    spawn_session_inner(
        app,
        serial,
        args,
        false,
        "display",
        false,
        WakeOpts::default(),
        window,
        None,
    )
    .await
}

pub(crate) fn toggle_record_args(args: &[String], record_path: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = args
        .iter()
        .filter(|a| !a.starts_with("--record="))
        .cloned()
        .collect();
    if let Some(path) = record_path {
        out.push(format!("--record={}", path));
    }
    out
}

fn format_timestamp_yyyymmdd_hhmmss(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;

    // Civil-from-days (Howard Hinnant's algorithm)
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = y + if m <= 2 { 1 } else { 0 };

    format!("{:04}{:02}{:02}-{:02}{:02}{:02}", y, m, d, hour, min, sec)
}

fn build_recording_path(
    model_or_serial: &str,
    now_secs: u64,
) -> Result<std::path::PathBuf, String> {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(std::path::PathBuf::from)
        .ok_or_else(|| "Could not determine user profile directory".to_string())?;
    let dir = home.join("Videos").join("AnyLeap");
    let sanitized: String = model_or_serial
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let model = sanitized.trim_matches('_');
    let capped: String = model.chars().take(MAX_LABEL_CHARS).collect();
    let prefix = if capped.is_empty() {
        "device"
    } else {
        capped.as_str()
    };
    let ts = format_timestamp_yyyymmdd_hhmmss(now_secs);
    Ok(dir.join(format!("{}-{}.mp4", prefix, ts)))
}

#[tauri::command]
pub async fn start_recording(
    app: AppHandle,
    state: State<'_, AppState>,
    serial: String,
    session_id: Option<String>,
) -> Result<SessionInfo, String> {
    {
        let map = state.sessions.lock().map_err(poison_error)?;
        let target = match &session_id {
            Some(id) => map.get(id).filter(|s| s.serial == serial),
            None => crate::session_windows::default_session(
                map.values()
                    .filter(|s| s.serial == serial)
                    .map(|s| (s, s.mode.as_str(), s.window, s.started_at)),
            ),
        };
        let Some(s) = target else {
            return Err("No active mirror session to record".into());
        };
        if let Some(rec) = recording_path_from_args(&s.args) {
            return Ok(SessionInfo {
                id: s.id.clone(),
                serial: s.serial.clone(),
                pid: s.pid,
                started_at: s.started_at,
                mode: s.mode.clone(),
                recording_path: Some(rec),
                turn_screen_off: turn_screen_off_from_args(&s.args),
                embedded: s.window.embedded,
                windowless: s.window.windowless,
            });
        }
    }

    let model = query_device_model(&app, &serial).await;
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let path = build_recording_path(&model, now_secs)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let path_str = path.to_string_lossy().to_string();

    restart_session_in_place(
        &app,
        InPlaceRestartOptions {
            serial: &serial,
            expected_session_id: session_id.as_deref(),
            reason: "recording",
            missing_err: "No active mirror session to record",
            wake_display_first: false,
        },
        |s| recording_path_from_args(&s.args).is_none(),
        move |args| Ok(toggle_record_args(args, Some(&path_str))),
    )
    .await
}

#[tauri::command]
pub async fn stop_recording(
    app: AppHandle,
    _state: State<'_, AppState>,
    serial: String,
    session_id: Option<String>,
) -> Result<SessionInfo, String> {
    restart_session_in_place(
        &app,
        InPlaceRestartOptions {
            serial: &serial,
            expected_session_id: session_id.as_deref(),
            reason: "recording",
            missing_err: "No active recording session",
            wake_display_first: false,
        },
        |s| recording_path_from_args(&s.args).is_some(),
        |args| Ok(toggle_record_args(args, None)),
    )
    .await
}

pub(crate) fn update_audio_buffer_args(args: &[String], buffer_ms: u32) -> Vec<String> {
    let mut out: Vec<String> = args
        .iter()
        .filter(|a| !a.starts_with("--audio-buffer="))
        .cloned()
        .collect();
    if !out
        .iter()
        .any(|a| a == "--no-audio" || a == "--no-audio-playback")
    {
        out.push(format!("--audio-buffer={}", buffer_ms));
    }
    out
}

/// Restart an active display mirror session in place (#93 / #108 / #110) with an
/// updated `--audio-buffer=<ms>` value without closing the embedded mirror window.
#[tauri::command]
pub async fn restart_with_audio_buffer(
    app: AppHandle,
    state: State<'_, AppState>,
    serial: String,
    audio_buffer: AudioBufferSetting,
    session_id: Option<String>,
) -> Result<Option<SessionInfo>, String> {
    let target_ms = resolve_audio_buffer_ms(&serial, audio_buffer);
    let target_arg = format!("--audio-buffer={}", target_ms);
    let needs_restart = |s: &Session| {
        s.serial == serial
            && session_id.as_ref().is_none_or(|id| *id == s.id)
            && s.mode == "display"
            && !s
                .args
                .iter()
                .any(|a| a == "--no-audio" || a == "--no-audio-playback")
            && !s.args.iter().any(|a| a == &target_arg)
    };
    {
        let map = state.sessions.lock().map_err(poison_error)?;
        if !map.values().any(&needs_restart) {
            return Ok(None);
        }
    }

    restart_session_in_place(
        &app,
        InPlaceRestartOptions {
            serial: &serial,
            expected_session_id: session_id.as_deref(),
            reason: "audio-buffer",
            missing_err: "No active mirror session to restart",
            wake_display_first: false,
        },
        needs_restart,
        |args| {
            Ok(toggle_record_args(
                &update_audio_buffer_args(args, target_ms),
                None,
            ))
        },
    )
    .await
    .map(Some)
}

/// Restart a stalled or orientation-mismatched Flex session in place without closing its embedded host window.
pub(crate) async fn restart_flex_session_in_place(
    app: &AppHandle,
    session_id: &str,
) -> Result<SessionInfo, String> {
    let serial = {
        let state = app.state::<AppState>();
        let map = state.sessions.lock().map_err(poison_error)?;
        map.get(session_id)
            .map(|s| s.serial.clone())
            .ok_or_else(|| "Flex session already ended".to_string())?
    };

    restart_session_in_place(
        app,
        InPlaceRestartOptions {
            serial: &serial,
            expected_session_id: Some(session_id),
            reason: "flex-idle",
            missing_err: "Flex session already ended",
            wake_display_first: false,
        },
        |_| true,
        |args| Ok(toggle_record_args(args, None)),
    )
    .await
}

pub(crate) fn validate_phone_number(raw: &str) -> Result<String, String> {
    if !(3..=20).contains(&raw.len()) {
        return Err("Phone number must be 3–20 characters".into());
    }
    if !raw
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '+' | '*' | '#' | '(' | ')' | ' ' | '-'))
    {
        return Err("Phone number contains invalid characters".into());
    }
    let stripped: String = raw
        .chars()
        .filter(|c| !matches!(c, ' ' | '-' | '(' | ')'))
        .collect();
    if stripped.is_empty() || !stripped.chars().any(|c| c.is_ascii_digit()) {
        return Err("Phone number must contain at least one digit".into());
    }
    Ok(stripped)
}

#[tauri::command]
pub async fn place_call(app: AppHandle, serial: String, number: String) -> Result<String, String> {
    let clean = validate_phone_number(&number)?;
    let tel_uri = format!("tel:{}", sh_quote(&clean));
    let out = adb_cmd(&app)
        .await?
        .args([
            "-s",
            &serial,
            "shell",
            "am",
            "start",
            "-a",
            "android.intent.action.CALL",
            "-d",
            &tel_uri,
        ])
        .output()
        .await
        .map_err(|e| e.to_string())?;

    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let combined = format!("{}\n{}", stdout, stderr);
    let lower = combined.to_ascii_lowercase();
    let is_perm_err = lower.contains("permission denial")
        || lower.contains("securityexception")
        || lower.contains("permission");

    if is_perm_err {
        let dial_out = adb_cmd(&app)
            .await?
            .args([
                "-s",
                &serial,
                "shell",
                "am",
                "start",
                "-a",
                "android.intent.action.DIAL",
                "-d",
                &tel_uri,
            ])
            .output()
            .await
            .map_err(|e| e.to_string())?;
        let dial_comb = format!(
            "{}\n{}",
            String::from_utf8_lossy(&dial_out.stdout),
            String::from_utf8_lossy(&dial_out.stderr)
        );
        if !dial_out.status.success() || dial_comb.contains("Error:") {
            return Err(dial_comb.trim().to_string());
        }
        return Ok("Confirm on phone".into());
    }

    if !out.status.success() || combined.contains("Error:") {
        let msg = combined.trim();
        return Err(if msg.is_empty() {
            "Failed to place call".into()
        } else {
            msg.to_string()
        });
    }

    Ok(String::new())
}

#[tauri::command]
pub async fn end_call(
    app: AppHandle,
    serial: String,
    session_id: Option<String>,
) -> Result<(), String> {
    send_keyevent(app, serial, 6, session_id).await
}

/// True when any telephony call-state field in a `dumpsys telephony.registry`
/// dump is non-zero (1 = ringing, 2 = off-hook).
pub(crate) fn parse_call_active(dump: &str) -> bool {
    dump.lines().any(|line| {
        line.trim()
            .strip_prefix("mCallState=")
            .and_then(|v| v.trim().parse::<i32>().ok())
            .is_some_and(|v| v != 0)
    })
}

#[tauri::command]
pub async fn get_call_active(app: AppHandle, serial: String) -> Result<bool, String> {
    let out = adb_cmd(&app)
        .await?
        .args(["-s", &serial, "shell", "dumpsys", "telephony.registry"])
        .output()
        .await
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(parse_call_active(&String::from_utf8_lossy(&out.stdout)))
}

#[cfg(test)]
mod call_state_tests {
    use super::parse_call_active;

    #[test]
    fn detects_active_call_state() {
        assert!(!parse_call_active(
            "  mCallState=0
  mCallState=0
"
        ));
        assert!(parse_call_active(
            "  mCallState=0
  mCallState=2
"
        ));
        assert!(parse_call_active("mCallState=1"));
        assert!(!parse_call_active("garbage"));
    }
}

// --- SPEC-27a ---
pub(crate) async fn spec27_scrcpy_cmd(
    app: &AppHandle,
) -> Result<tauri_plugin_shell::process::Command, String> {
    scrcpy_cmd(app).await
}

pub(crate) async fn spec27_query_hw_serial(app: &AppHandle, serial: &str) -> Option<String> {
    query_hw_serial_for_device(app, serial).await
}
// --- end SPEC-27a ---

#[cfg(test)]
mod spec20_tests {
    use super::*;

    #[test]
    fn sh_quote_handles_special_chars() {
        assert_eq!(sh_quote("plain"), "'plain'");
        assert_eq!(sh_quote("hello world"), "'hello world'");
        assert_eq!(sh_quote("a;rm -rf /"), "'a;rm -rf /'");
        assert_eq!(sh_quote("$(whoami)"), "'$(whoami)'");
        assert_eq!(sh_quote("`id`"), "'`id`'");
        assert_eq!(sh_quote("it's"), "'it'\\''s'");
        assert_eq!(sh_quote(""), "''");
    }

    #[test]
    fn url_scheme_allowlist() {
        assert!(validate_device_url("https://example.com/a?b=1").is_ok());
        assert!(validate_device_url("http://localhost:8080").is_ok());
        assert!(validate_device_url("geo:37.7749,-122.4194").is_ok());
        assert!(validate_device_url("mailto:user@example.com").is_ok());
        assert!(validate_device_url("HTTPS://EXAMPLE.COM").is_ok());

        assert!(validate_device_url("intent://scan/#Intent;end").is_err());
        assert!(validate_device_url("file:///etc/passwd").is_err());
        assert!(validate_device_url("content://settings/system").is_err());
        assert!(validate_device_url("javascript:alert(1)").is_err());
        assert!(validate_device_url("example.com").is_err());
        assert!(validate_device_url("").is_err());
    }

    #[test]
    fn package_name_validator() {
        assert!(validate_package_name("com.example.app").is_ok());
        assert!(validate_package_name("org.mozilla.firefox_beta").is_ok());

        assert!(validate_package_name("single").is_err());
        assert!(validate_package_name("com.123.app").is_err());
        assert!(validate_package_name("com.example.").is_err());
        assert!(validate_package_name("com.example.app;rm").is_err());
        assert!(validate_package_name("").is_err());
    }

    #[test]
    fn phone_number_validator() {
        assert_eq!(
            validate_phone_number("+1 (555) 123-4567").unwrap(),
            "+15551234567"
        );
        assert_eq!(validate_phone_number("*123#").unwrap(), "*123#");
        assert_eq!(validate_phone_number("911").unwrap(), "911");

        assert!(validate_phone_number("12").is_err());
        assert!(validate_phone_number("123456789012345678901").is_err());
        assert!(validate_phone_number("abc123").is_err());
        assert!(validate_phone_number("---").is_err());
    }

    #[test]
    fn scrcpy_arg_builders_app_window_and_recording() {
        let s = CoreSettings {
            max_size: 1280,
            video_bit_rate: 8_000_000,
            max_fps: 60,
            video_codec: "h264".into(),
            stay_awake: true,
            turn_screen_off: false,
            fullscreen: false,
            show_touches: false,
            no_audio: false,
            no_control: false,
            no_keyboard_ime: false,
            flex_display: false,
            flex_display_size: String::new(),
            no_window_aspect_ratio_lock: false,
            render_fit: "letterbox".into(),
            embedded: false,
            hide_virtual_taskbar: false,
            flex_home: FlexHome::Anyflex,
            audio_buffer: AudioBufferSetting::Auto,
            restore_launcher_after_flex: true,
            keep_mirror_on_power_press: true,
            keep_flex_on: true,
        };
        let app_args = build_app_window_args("SER123", &s, "com.example.app", "Pixel 9");
        assert!(app_args.contains(&"--new-display".to_string()));
        assert!(!app_args
            .iter()
            .any(|a| a.starts_with("--display-ime-policy")));
        assert!(!app_args.contains(&"--keyboard=uhid".to_string()));
        assert!(app_args.contains(&"--start-app=com.example.app".to_string()));
        assert!(app_args.contains(&"--window-title=com.example.app — Pixel 9".to_string()));
        assert!(app_args.contains(&"--audio-buffer=50".to_string()));

        // Per-app `--new-display` windows must also avoid UHID even if Mirror defaults set no_keyboard_ime.
        let s_uhid = CoreSettings {
            max_size: 1280,
            video_bit_rate: 8_000_000,
            max_fps: 60,
            video_codec: "h264".into(),
            stay_awake: true,
            turn_screen_off: false,
            fullscreen: false,
            show_touches: false,
            no_audio: false,
            no_control: false,
            no_keyboard_ime: true,
            flex_display: false,
            flex_display_size: String::new(),
            no_window_aspect_ratio_lock: false,
            render_fit: "letterbox".into(),
            embedded: false,
            hide_virtual_taskbar: false,
            flex_home: FlexHome::Anyflex,
            audio_buffer: AudioBufferSetting::Auto,
            restore_launcher_after_flex: true,
            keep_mirror_on_power_press: true,
            keep_flex_on: true,
        };
        let app_args_uhid = build_app_window_args("SER123", &s_uhid, "com.example.app", "Pixel 9");
        assert!(app_args_uhid.contains(&"--new-display".to_string()));
        assert!(!app_args_uhid
            .iter()
            .any(|a| a.starts_with("--display-ime-policy")));
        assert!(!app_args_uhid.contains(&"--keyboard=uhid".to_string()));

        let rec_args = toggle_record_args(&app_args, Some("C:\\Videos\\AnyLeap\\rec.mp4"));
        assert!(rec_args.iter().any(|a| a.starts_with("--record=")));

        let unrec_args = toggle_record_args(&rec_args, None);
        assert!(!unrec_args.iter().any(|a| a.starts_with("--record=")));

        let restarted_args = restart_screen_off_args(&rec_args, true);
        assert!(restarted_args.contains(&"--turn-screen-off".to_string()));
        assert!(!restarted_args.iter().any(|a| a.starts_with("--record=")));
    }

    #[test]
    fn adb_server_port_parsing() {
        assert_eq!(parse_adb_server_port(None), 5037);
        assert_eq!(parse_adb_server_port(Some("")), 5037);
        assert_eq!(parse_adb_server_port(Some("0")), 5037);
        assert_eq!(parse_adb_server_port(Some("notaport")), 5037);
        assert_eq!(parse_adb_server_port(Some(" 5038 ")), 5038);
    }

    #[test]
    fn adb_start_error_formatting_is_helpful() {
        let timeout_msg = format_adb_start_error(5037, None, "", "", true);
        assert!(timeout_msg.contains("5037"));
        assert!(timeout_msg.contains("Refresh"));

        let detail_msg = format_adb_start_error(5037, Some(1), "cannot bind", "", false);
        assert!(detail_msg.contains("cannot bind"));
        assert!(detail_msg.contains("5037"));

        let code_msg = format_adb_start_error(5039, Some(42), "", "", false);
        assert!(code_msg.contains("42"));
        assert!(code_msg.contains("5039"));
    }

    #[tokio::test]
    async fn ensure_adb_server_serializes_concurrent_starters() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use std::sync::Arc;

        let lock = Arc::new(tokio::sync::Mutex::new(()));
        let listening = Arc::new(AtomicBool::new(false));
        let start_calls = Arc::new(AtomicUsize::new(0));

        let mut set = tokio::task::JoinSet::new();
        for _ in 0..8 {
            let l = Arc::clone(&lock);
            let lis = Arc::clone(&listening);
            let sc = Arc::clone(&start_calls);
            set.spawn(async move {
                ensure_adb_server_with(
                    &l,
                    || {
                        let lis = Arc::clone(&lis);
                        async move { lis.load(Ordering::SeqCst) }
                    },
                    || {
                        let lis = Arc::clone(&lis);
                        let sc = Arc::clone(&sc);
                        async move {
                            sc.fetch_add(1, Ordering::SeqCst);
                            tokio::time::sleep(std::time::Duration::from_millis(15)).await;
                            lis.store(true, Ordering::SeqCst);
                            Ok(())
                        }
                    },
                )
                .await
            });
        }

        while let Some(res) = set.join_next().await {
            assert!(res.unwrap().is_ok());
        }
        assert_eq!(start_calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn ensure_adb_server_allows_retry_after_failure() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        let lock = tokio::sync::Mutex::new(());
        let listening = AtomicBool::new(false);
        let attempts = AtomicUsize::new(0);

        let first = ensure_adb_server_with(
            &lock,
            || async { listening.load(Ordering::SeqCst) },
            || async {
                attempts.fetch_add(1, Ordering::SeqCst);
                Err("start failed".to_string())
            },
        )
        .await;
        assert_eq!(first.unwrap_err(), "start failed");

        let second = ensure_adb_server_with(
            &lock,
            || async { listening.load(Ordering::SeqCst) },
            || async {
                attempts.fetch_add(1, Ordering::SeqCst);
                listening.store(true, Ordering::SeqCst);
                Ok(())
            },
        )
        .await;
        assert!(second.is_ok());
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn adb_server_listening_probes_tcp_port() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(adb_server_listening(port).await);
        drop(listener);
        assert!(!adb_server_listening(port).await);
    }

    #[test]
    fn resolve_audio_buffer_ms_handles_auto_and_overrides() {
        for usb in ["SER123", "emulator-5554", "usb:1-2"] {
            assert_eq!(resolve_audio_buffer_ms(usb, AudioBufferSetting::Auto), 50);
            assert_eq!(resolve_audio_buffer_ms(usb, AudioBufferSetting::Ms(50)), 50);
            assert_eq!(
                resolve_audio_buffer_ms(usb, AudioBufferSetting::Ms(100)),
                100
            );
            assert_eq!(
                resolve_audio_buffer_ms(usb, AudioBufferSetting::Ms(200)),
                200
            );
        }
        for wifi in ["192.168.1.24:36431", "[fe80::1]:5555"] {
            assert_eq!(resolve_audio_buffer_ms(wifi, AudioBufferSetting::Auto), 150);
            assert_eq!(
                resolve_audio_buffer_ms(wifi, AudioBufferSetting::Ms(50)),
                50
            );
            assert_eq!(
                resolve_audio_buffer_ms(wifi, AudioBufferSetting::Ms(100)),
                100
            );
            assert_eq!(
                resolve_audio_buffer_ms(wifi, AudioBufferSetting::Ms(200)),
                200
            );
        }
    }

    #[test]
    fn core_settings_deserializes_audio_buffer_with_safe_fallback() {
        let base_json = |extra: &str| {
            format!(
                r#"{{
                    "maxSize": 1280,
                    "videoBitRate": 8000000,
                    "maxFps": 60,
                    "videoCodec": "h264",
                    "stayAwake": true,
                    "turnScreenOff": false,
                    "fullscreen": false,
                    "showTouches": false,
                    "noAudio": false,
                    "noControl": false,
                    "noKeyboardIme": false,
                    "flexDisplay": false,
                    "flexDisplaySize": "",
                    "noWindowAspectRatioLock": false,
                    "renderFit": "letterbox"{extra}
                }}"#
            )
        };

        let missing: CoreSettings = serde_json::from_str(&base_json("")).unwrap();
        assert_eq!(missing.audio_buffer, AudioBufferSetting::Auto);

        let auto: CoreSettings =
            serde_json::from_str(&base_json(r#", "audioBuffer": "auto""#)).unwrap();
        assert_eq!(auto.audio_buffer, AudioBufferSetting::Auto);

        for ms in [50u32, 100, 200] {
            let parsed: CoreSettings =
                serde_json::from_str(&base_json(&format!(r#", "audioBuffer": {ms}"#))).unwrap();
            assert_eq!(parsed.audio_buffer, AudioBufferSetting::Ms(ms));
        }

        for bogus in [r#""bogus""#, "75", "999", "null"] {
            let parsed: CoreSettings =
                serde_json::from_str(&base_json(&format!(r#", "audioBuffer": {bogus}"#))).unwrap();
            assert_eq!(parsed.audio_buffer, AudioBufferSetting::Auto);
        }
    }

    #[test]
    fn build_scrcpy_args_audio_buffer_matrix() {
        let cases = [
            (AudioBufferSetting::Auto, "50", "150"),
            (AudioBufferSetting::Ms(50), "50", "50"),
            (AudioBufferSetting::Ms(100), "100", "100"),
            (AudioBufferSetting::Ms(200), "200", "200"),
        ];

        for (setting, expected_usb, expected_wifi) in cases {
            for (serial, expected) in [
                ("USB123", expected_usb),
                ("192.168.1.24:36431", expected_wifi),
            ] {
                let mut on = super::tests::base_settings();
                on.no_audio = false;
                on.audio_buffer = setting;
                let args_on = build_scrcpy_args(serial, &on);
                assert!(
                    args_on.contains(&format!("--audio-buffer={expected}")),
                    "expected --audio-buffer={expected} for {serial} / {setting:?}, got {args_on:?}"
                );
                assert!(!args_on.contains(&"--no-audio".to_string()));

                let mut off = super::tests::base_settings();
                off.no_audio = true;
                off.audio_buffer = setting;
                let args_off = build_scrcpy_args(serial, &off);
                assert!(args_off.contains(&"--no-audio".to_string()));
                assert!(
                    !args_off.iter().any(|a| a.starts_with("--audio-buffer=")),
                    "unexpected --audio-buffer when no_audio=true for {serial} / {setting:?}"
                );
            }
        }
    }

    #[test]
    fn degrade_args_strips_audio_buffer_and_restart_helpers_preserve_it() {
        let mut s = super::tests::base_settings();
        s.audio_buffer = AudioBufferSetting::Ms(200);
        let args = build_scrcpy_args("192.168.1.24:36431", &s);
        assert!(args.contains(&"--audio-buffer=200".to_string()));

        // #93 restart helpers preserve the chosen --audio-buffer.
        let rec = toggle_record_args(&args, Some("C:\\Videos\\AnyLeap\\rec.mp4"));
        assert!(rec.contains(&"--audio-buffer=200".to_string()));
        let unrec = toggle_record_args(&rec, None);
        assert!(unrec.contains(&"--audio-buffer=200".to_string()));
        let screen_off = restart_screen_off_args(&rec, true);
        assert!(screen_off.contains(&"--audio-buffer=200".to_string()));

        // update_audio_buffer_args replaces existing --audio-buffer and respects --no-audio.
        let updated = update_audio_buffer_args(&args, 100);
        assert_eq!(
            updated
                .iter()
                .filter(|a| a.starts_with("--audio-buffer="))
                .count(),
            1
        );
        assert!(updated.contains(&"--audio-buffer=100".to_string()));

        let mut muted = super::tests::base_settings();
        muted.no_audio = true;
        let muted_args = build_scrcpy_args("192.168.1.24:36431", &muted);
        let muted_updated = update_audio_buffer_args(&muted_args, 200);
        assert!(!muted_updated
            .iter()
            .any(|a| a.starts_with("--audio-buffer=")));
        assert!(muted_updated.contains(&"--no-audio".to_string()));

        // degrade_args strips --audio-buffer=* and emits --no-audio.
        let degraded = degrade_args(&args);
        assert!(degraded.contains(&"--no-audio".to_string()));
        assert!(!degraded.iter().any(|a| a.starts_with("--audio-buffer=")));
    }

    #[test]
    fn parses_resolved_home_package_from_last_line() {
        let out = "\
priority=0 preferredOrder=0 match=0x108000 specificIndex=-1 isDefault=true
com.android.settings/com.android.settings.FallbackHome
com.example.launcher/com.example.launcher.HomeActivity
";
        assert_eq!(
            parse_resolved_home_package(out).as_deref(),
            Some("com.example.launcher")
        );
        assert_eq!(parse_resolved_home_package("No activity found\n"), None);
        assert_eq!(parse_resolved_home_package(""), None);
    }

    #[test]
    fn screen_on_and_unlocked_requires_awake_on_and_no_keyguard() {
        let awake_on = "  mWakefulness=Awake\n  Display Power: state=ON\n";
        let asleep = "  mWakefulness=Asleep\n  Display Power: state=OFF\n";
        let unlocked = "  mShowingLockscreen=false\n  mKeyguardShowing=false\n";
        let locked = "  mShowingLockscreen=true\n  mKeyguardShowing=true\n";
        assert!(is_screen_on_and_unlocked(awake_on, unlocked));
        assert!(!is_screen_on_and_unlocked(awake_on, locked));
        assert!(!is_screen_on_and_unlocked(asleep, unlocked));
    }

    #[test]
    fn power_key_wakes_asleep_or_dozing_on_default_display_only() {
        assert!(is_phone_asleep("  mWakefulness=Asleep\n"));
        assert!(is_phone_asleep("  mWakefulness=Dozing\n"));
        assert!(!is_phone_asleep("  mWakefulness=Awake\n"));

        assert_eq!(
            resolve_power_key_args("SER1", "  mWakefulness=Asleep\n"),
            vec!["-s", "SER1", "shell", "input", "-d", "0", "keyevent", "224"]
        );
        assert_eq!(
            resolve_power_key_args("SER1", "  mWakefulness=Dozing\n"),
            vec!["-s", "SER1", "shell", "input", "-d", "0", "keyevent", "224"]
        );
        assert_eq!(
            resolve_power_key_args("SER1", "  mWakefulness=Awake\n"),
            vec!["-s", "SER1", "shell", "input", "keyevent", "26"]
        );
    }

    #[test]
    fn update_new_display_args_preserves_dpi_and_replaces_stale_size() {
        let base = vec![
            "--serial".to_string(),
            "S1".to_string(),
            "--new-display".to_string(),
            "--flex-display".to_string(),
        ];
        assert_eq!(
            update_new_display_args(&base, Some((524, 1030))),
            vec!["--serial", "S1", "--new-display=524x1030", "--flex-display"]
        );

        let with_dpi = vec![
            "--serial".to_string(),
            "S1".to_string(),
            "--new-display=1920x1080/240".to_string(),
            "--flex-display".to_string(),
        ];
        assert_eq!(
            update_new_display_args(&with_dpi, Some((720, 1280))),
            vec![
                "--serial",
                "S1",
                "--new-display=720x1280/240",
                "--flex-display"
            ]
        );
    }

    #[tokio::test]
    async fn flex_end_cleanup_runs_restore_once_per_end_path_and_skips_restart_setting_or_locked() {
        use crate::state::{
            FlexCleanupRequest, FlexEndPath, FlexRestoreOutcome, LauncherRestoreResult,
        };
        use std::sync::atomic::{AtomicUsize, Ordering};

        let paths = [
            FlexEndPath::UserStop,
            FlexEndPath::WindowClose,
            FlexEndPath::ProcessExit,
            FlexEndPath::Replaced,
            FlexEndPath::Disconnect,
        ];

        for path in paths {
            let resets = AtomicUsize::new(0);
            let restores = AtomicUsize::new(0);
            let defers = AtomicUsize::new(0);
            let req = FlexCleanupRequest {
                serial: "SER1".to_string(),
                restore_launcher: true,
                path,
                skip_for_restart: false,
            };
            let outcome = execute_flex_end_cleanup_with(
                &req,
                || async {
                    resets.fetch_add(1, Ordering::SeqCst);
                },
                || async { Some(true) },
                || async {
                    restores.fetch_add(1, Ordering::SeqCst);
                    LauncherRestoreResult::Ok
                },
                || {
                    defers.fetch_add(1, Ordering::SeqCst);
                },
            )
            .await;
            assert_eq!(outcome, FlexRestoreOutcome::Run);
            assert_eq!(resets.load(Ordering::SeqCst), 1);
            assert_eq!(restores.load(Ordering::SeqCst), 1);
            assert_eq!(defers.load(Ordering::SeqCst), 0);
        }

        // In-place restart skips both display reset and launcher restore.
        let resets = AtomicUsize::new(0);
        let restores = AtomicUsize::new(0);
        let defers = AtomicUsize::new(0);
        let restart_req = FlexCleanupRequest {
            serial: "SER1".to_string(),
            restore_launcher: true,
            path: FlexEndPath::Replaced,
            skip_for_restart: true,
        };
        let outcome = execute_flex_end_cleanup_with(
            &restart_req,
            || async {
                resets.fetch_add(1, Ordering::SeqCst);
            },
            || async { Some(true) },
            || async {
                restores.fetch_add(1, Ordering::SeqCst);
                LauncherRestoreResult::Ok
            },
            || {
                defers.fetch_add(1, Ordering::SeqCst);
            },
        )
        .await;
        assert_eq!(outcome, FlexRestoreOutcome::SkippedRestart);
        assert_eq!(resets.load(Ordering::SeqCst), 0);
        assert_eq!(restores.load(Ordering::SeqCst), 0);
        assert_eq!(defers.load(Ordering::SeqCst), 0);

        // Setting disabled: resets display, skips launcher restore.
        let resets = AtomicUsize::new(0);
        let restores = AtomicUsize::new(0);
        let setting_off = FlexCleanupRequest {
            serial: "SER1".to_string(),
            restore_launcher: false,
            path: FlexEndPath::UserStop,
            skip_for_restart: false,
        };
        let outcome = execute_flex_end_cleanup_with(
            &setting_off,
            || async {
                resets.fetch_add(1, Ordering::SeqCst);
            },
            || async { Some(true) },
            || async {
                restores.fetch_add(1, Ordering::SeqCst);
                LauncherRestoreResult::Ok
            },
            || {},
        )
        .await;
        assert_eq!(outcome, FlexRestoreOutcome::SkippedSetting);
        assert_eq!(resets.load(Ordering::SeqCst), 1);
        assert_eq!(restores.load(Ordering::SeqCst), 0);

        // Screen asleep/locked: resets display, defers launcher restore.
        let resets = AtomicUsize::new(0);
        let restores = AtomicUsize::new(0);
        let defers = AtomicUsize::new(0);
        let locked = FlexCleanupRequest {
            serial: "SER1".to_string(),
            restore_launcher: true,
            path: FlexEndPath::WindowClose,
            skip_for_restart: false,
        };
        let outcome = execute_flex_end_cleanup_with(
            &locked,
            || async {
                resets.fetch_add(1, Ordering::SeqCst);
            },
            || async { Some(false) },
            || async {
                restores.fetch_add(1, Ordering::SeqCst);
                LauncherRestoreResult::Ok
            },
            || {
                defers.fetch_add(1, Ordering::SeqCst);
            },
        )
        .await;
        assert_eq!(outcome, FlexRestoreOutcome::Deferred);
        assert_eq!(resets.load(Ordering::SeqCst), 1);
        assert_eq!(restores.load(Ordering::SeqCst), 0);
        assert_eq!(defers.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn unexpected_exit_formatting_includes_exit_code_banner_and_last_5_lines() {
        let lines = vec![
            "INFO: scrcpy 5.0.1".to_string(),
            "INFO: Device display turned off".to_string(),
            "WARN: Demuxer closed".to_string(),
            "ERROR: Connection lost".to_string(),
            "INFO: Bye".to_string(),
        ];
        assert_eq!(
            unexpected_exit_summary(&lines, None),
            "Mirror stopped unexpectedly"
        );
        let tech = format_scrcpy_technical_log(Some(1), None, &lines, None);
        assert!(tech.starts_with("exit code: 1\n"));
        assert!(tech.contains("ERROR: Connection lost"));

        let empty_tech = format_scrcpy_technical_log(Some(0), None, &[], None);
        assert_eq!(empty_tech, "exit code: 0\n(no stderr output)");

        let note =
            format_unexpected_exit_debug_note("SER1", "sess-1", 28216, Some(1), None, &lines);
        assert!(note.contains("SCRCPY_UNEXPECTED_EXIT"));
        assert!(note.contains("code=1"));
        assert!(note.contains("pid=28216"));
        assert!(note.contains("ERROR: Connection lost"));

        let blocked = vec![INPUT_BLOCKED_MARKER.to_string()];
        assert_eq!(
            unexpected_exit_summary(&blocked, None),
            INPUT_BLOCKED_GUIDANCE
        );
    }
}

#[cfg(test)]
mod reconnect_loop_tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::Duration;

    const REFUSED: &str = "failed to authenticate";
    const DEAD: &str = "cannot connect";

    fn saved(port: u16) -> ReconnectTarget {
        ReconnectTarget {
            hw_serial: Some("HW1".into()),
            host: "192.0.2.10".into(),
            port,
        }
    }

    fn listed(ports: &[u16]) -> Vec<MdnsService> {
        let lines: String = ports
            .iter()
            .enumerate()
            .map(|(i, port)| {
                format!("adb-HW1-abc12{i}\t_adb-tls-connect._tcp\t192.0.2.10:{port}\n")
            })
            .collect();
        parse_mdns_services(&lines)
    }

    /// The result, and every adb step taken. Ports not in `answers` are dead.
    async fn run(
        saved_port: u16,
        first: &[u16],
        later: &[u16],
        answers: &[(u16, Result<(), &str>)],
        room: Duration,
    ) -> (ReconnectResult, Vec<String>) {
        let target = saved(saved_port);
        let steps = Mutex::new(Vec::new());
        let note = |step: String| steps.lock().unwrap().push(step);
        let result = connect_phone(
            &target,
            connect_candidates(&target, &listed(first)),
            tokio::time::Instant::now() + room,
            |_, port| {
                note(format!("connect {port}"));
                let answer = answers
                    .iter()
                    .find(|(p, _)| *p == port)
                    .map_or(Err(DEAD), |(_, a)| *a);
                std::future::ready(answer.map_err(String::from))
            },
            |stale| {
                note(format!("disconnect {stale}"));
                std::future::ready(())
            },
            || std::future::ready(listed(later)),
        )
        .await;
        (result, steps.into_inner().unwrap())
    }

    const ROOM: Duration = Duration::from_secs(30);

    #[tokio::test]
    async fn a_dead_entry_first_does_not_hide_the_working_one() {
        // Saved is the working one.
        let (result, steps) = run(2, &[1, 2], &[], &[(2, Ok(()))], ROOM).await;
        assert_eq!(result.status, "reconnected");
        assert_eq!(result.serial.as_deref(), Some("192.0.2.10:2"));
        assert_eq!(steps, ["connect 2"]);
        // Saved is neither.
        let (result, steps) = run(7, &[1, 2], &[], &[(2, Ok(()))], ROOM).await;
        assert_eq!(
            (result.status.as_str(), result.port),
            ("reconnected", Some(2))
        );
        assert_eq!(result.hw_serial.as_deref(), Some("HW1"));
        assert_eq!(steps, ["disconnect 192.0.2.10:7", "connect 1", "connect 2"]);
    }

    #[tokio::test]
    async fn a_dead_entry_second_is_never_tried() {
        let (result, steps) = run(7, &[1, 2], &[], &[(1, Ok(()))], ROOM).await;
        assert_eq!(result.port, Some(1));
        assert_eq!(steps, ["disconnect 192.0.2.10:7", "connect 1"]);
    }

    #[tokio::test]
    async fn all_dead_is_unreachable_after_trying_the_saved_address_too() {
        let (result, steps) = run(7, &[1, 2], &[], &[], ROOM).await;
        assert_eq!(result.status, "unreachable");
        assert_eq!(result.serial, None);
        assert_eq!(
            steps,
            [
                "disconnect 192.0.2.10:7",
                "connect 1",
                "connect 2",
                "connect 7"
            ]
        );
    }

    #[tokio::test]
    async fn a_listed_saved_address_is_never_disconnected() {
        let (_, steps) = run(2, &[1, 2], &[], &[], ROOM).await;
        assert_eq!(steps, ["connect 2", "connect 1"]);
    }

    #[tokio::test]
    async fn one_refused_and_one_working_reconnects() {
        let answers = [(1, Err(REFUSED)), (2, Ok(()))];
        let (result, _) = run(1, &[1, 2], &[], &answers, ROOM).await;
        assert_eq!(
            (result.status.as_str(), result.port),
            ("reconnected", Some(2))
        );
    }

    #[tokio::test]
    async fn one_refused_and_one_dead_needs_repair() {
        for (port, other) in [(1, 2), (2, 1)] {
            let (result, steps) = run(other, &[1, 2], &[], &[(port, Err(REFUSED))], ROOM).await;
            assert_eq!(result.status, "needs_repair");
            assert_eq!(result.port, Some(port));
            assert_eq!(steps.len(), 2);
        }
    }

    #[tokio::test]
    async fn a_failed_saved_address_is_looked_up_again() {
        let (result, steps) = run(7, &[], &[7, 2], &[(2, Ok(()))], ROOM).await;
        assert_eq!(result.port, Some(2));
        // The saved address is listed by now: tried once, and not disconnected.
        assert_eq!(steps, ["connect 7", "connect 2"]);

        let (result, steps) = run(7, &[], &[1, 2], &[(2, Ok(()))], ROOM).await;
        assert_eq!(result.port, Some(2));
        assert_eq!(
            steps,
            [
                "connect 7",
                "disconnect 192.0.2.10:7",
                "connect 1",
                "connect 2"
            ]
        );
    }

    #[tokio::test]
    async fn a_refusal_stands_after_the_second_discovery() {
        let (result, _) = run(7, &[], &[2], &[(7, Err(REFUSED))], ROOM).await;
        assert_eq!(
            (result.status.as_str(), result.port),
            ("needs_repair", Some(7))
        );
    }

    #[tokio::test]
    async fn no_new_address_is_tried_when_time_is_up() {
        let answers = [(1, Err(REFUSED)), (2, Ok(()))];
        let (result, steps) = run(1, &[1, 2], &[], &answers, Duration::ZERO).await;
        assert_eq!(result.status, "needs_repair");
        assert_eq!(steps, ["connect 1"]);
    }

    #[test]
    fn keep_flex_on_adds_keep_active_to_flex_sessions_only() {
        let json = r#"{"maxSize":0,"videoBitRate":0,"maxFps":0,"videoCodec":"h264",
            "stayAwake":false,"turnScreenOff":false,"fullscreen":false,"showTouches":false,
            "noAudio":true,"noControl":false,"noKeyboardIme":false,"flexDisplay":true,
            "flexDisplaySize":"","noWindowAspectRatioLock":false,"renderFit":""}"#;
        let mut s: CoreSettings = serde_json::from_str(json).unwrap();
        assert!(s.keep_flex_on, "old settings files default to on");
        let launched = |s: &CoreSettings| build_scrcpy_args_for_home("S1", s, None);
        let count = |a: &[String]| a.iter().filter(|x| *x == "--keep-active").count();

        assert_eq!(count(&launched(&s)), 1);
        // App windows keep today's arguments.
        assert_eq!(count(&build_app_window_args("S1", &s, "a.b", "P")), 0);
        let on = launched(&s);
        s.keep_flex_on = false;
        let off = launched(&s);
        assert_eq!(off, build_scrcpy_args("S1", &s));
        assert_eq!(
            off,
            on.into_iter()
                .filter(|a| a != "--keep-active")
                .collect::<Vec<_>>()
        );
        // Mirror sessions never get it.
        s.keep_flex_on = true;
        s.flex_display = false;
        assert_eq!(count(&launched(&s)), 0);
    }
}
