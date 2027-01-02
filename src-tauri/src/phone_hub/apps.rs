use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State};

use crate::commands::{
    adb_cmd, launch_app_window, query_virtual_display, spawn_app_window, validate_package_name,
    CoreSettings, SessionInfo,
};
use crate::phone_hub::{resolve_device_identity, validate_serial, PhoneHubState};
use crate::phone_link::linking::SERIAL_PREFIX;
use crate::state::AppState;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PhoneApp {
    pub package: String,
    pub label: String,
    pub system: bool,
}

pub fn validate_app_package(package: &str) -> Result<(), String> {
    if package.is_empty()
        || !package
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
    {
        return Err("Invalid Android package name".to_string());
    }
    validate_package_name(package)
}

/// The apps pinned on the Apps tab, per phone. An older version kept the app list of each
/// phone in the same file; it is no longer read.
#[derive(Default, Serialize, Deserialize)]
pub struct PinnedApps {
    #[serde(default)]
    pinned: HashMap<String, Vec<String>>,
    #[serde(skip)]
    path: Option<PathBuf>,
}

impl PinnedApps {
    pub fn load_from_path(path: PathBuf) -> Self {
        let mut pins: Self = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        pins.path = Some(path);
        pins
    }

    fn persist(&self) {
        if let Some(ref path) = self.path {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Ok(json) = serde_json::to_string(self) {
                let _ = std::fs::write(path, json);
            }
        }
    }

    pub fn get_pinned(&self, identity: &str) -> Vec<String> {
        self.pinned.get(identity).cloned().unwrap_or_default()
    }

    /// Move the pins of `from` behind those already under `to`.
    pub fn rekey(&mut self, from: &str, to: &str) {
        let Some(moved) = self.pinned.remove(from) else {
            return;
        };
        let list = self.pinned.entry(to.to_string()).or_default();
        for package in moved {
            if !list.contains(&package) {
                list.push(package);
            }
        }
        self.persist();
    }

    pub fn set_pinned(&mut self, identity: &str, package: &str, pinned: bool) -> Vec<String> {
        let list = self.pinned.entry(identity.to_string()).or_default();
        list.retain(|p| p != package);
        if pinned {
            list.push(package.to_string());
        }
        let out = list.clone();
        if out.is_empty() {
            self.pinned.remove(identity);
        }
        self.persist();
        out
    }
}

pub(crate) fn with_pins<R>(
    app: &AppHandle,
    state: &PhoneHubState,
    f: impl FnOnce(&mut PinnedApps) -> R,
) -> Result<R, String> {
    let mut guard = state.pins.lock().map_err(crate::state::poison_error)?;
    if guard.is_none() {
        let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
        let path = dir.join("phone_hub_apps.json");
        *guard = Some(PinnedApps::load_from_path(path));
    }
    Ok(f(guard.as_mut().expect("pins initialized")))
}

/// The launcher apps the phone's Companion pushed; names and icons need no adb.
#[tauri::command]
pub fn phone_list_apps(app: AppHandle, serial: String) -> Result<Vec<PhoneApp>, String> {
    validate_serial(&serial)?;
    crate::phone_link::media::companion_apps(&app, &serial)
        .ok_or_else(|| "Waiting for the phone".to_string())
}

#[tauri::command]
pub async fn phone_get_pinned_apps(
    app: AppHandle,
    state: State<'_, PhoneHubState>,
    serial: String,
) -> Result<Vec<String>, String> {
    validate_serial(&serial)?;
    let identity = resolve_device_identity(&app, &state, &serial).await;
    with_pins(&app, &state, |c| c.get_pinned(&identity))
}

#[tauri::command]
pub async fn phone_set_app_pinned(
    app: AppHandle,
    state: State<'_, PhoneHubState>,
    serial: String,
    package: String,
    pinned: bool,
) -> Result<Vec<String>, String> {
    validate_serial(&serial)?;
    validate_app_package(&package)?;
    let identity = resolve_device_identity(&app, &state, &serial).await;
    with_pins(&app, &state, |c| c.set_pinned(&identity, &package, pinned))
}

#[tauri::command]
pub async fn phone_open_app(
    app: AppHandle,
    serial: String,
    package: String,
    settings: CoreSettings,
    preset: Option<String>,
) -> Result<OpenAppResult, String> {
    validate_serial(&serial)?;
    validate_app_package(&package)?;
    // A phone that `adb` does not reach: its Flex through the phone helper (SPEC-45).
    if let Some(device_id) = serial.strip_prefix(SERIAL_PREFIX) {
        if crate::phone_link::flex::can_flex(&app, device_id) {
            crate::phone_link::flex::open_app(&app, device_id, &package).await?;
            return Ok(OpenAppResult {
                outcome: OpenAppOutcome::Flex,
                session: None,
            });
        }
    }
    launch_app_window(app, serial, package, settings, preset).await
}

/// Where an "Open app" request ended up.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum OpenAppOutcome {
    /// Launched on the virtual display of the running Flex session.
    Flex,
    /// Launched on the main display, shown in the running Phone Mirror window.
    Mirror,
    /// No display session: a new per-app scrcpy window was spawned.
    NewWindow,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct OpenAppResult {
    pub outcome: OpenAppOutcome,
    /// Only set for `NewWindow`.
    pub session: Option<SessionInfo>,
}

/// Minimal view of a running scrcpy session used to decide how to open an app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionView {
    pub id: String,
    pub mode: String,
    pub args: Vec<String>,
    pub display_id: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenAppPlan {
    /// Flex session; `display_id` None = not captured yet, query `dumpsys display`.
    Flex {
        session_id: String,
        display_id: Option<u32>,
    },
    Mirror,
    NewWindow,
}

fn is_flex_args(args: &[String]) -> bool {
    args.iter()
        .any(|a| a == "--flex-display" || a == "--new-display" || a.starts_with("--new-display="))
}

/// Pure decision: Flex session wins, then a main-display mirror, else a new
/// window (none, audio-only, or camera sessions are not display sessions; the
/// new window is built from the Devices preset by the caller).
pub fn plan_open_app(sessions: &[SessionView]) -> OpenAppPlan {
    let displays: Vec<&SessionView> = sessions
        .iter()
        .filter(|s| s.mode == "display" && !s.args.iter().any(|a| a == "--no-video"))
        .collect();
    if let Some(flex) = displays
        .iter()
        .find(|s| s.display_id.is_some() || is_flex_args(&s.args))
    {
        return OpenAppPlan::Flex {
            session_id: flex.id.clone(),
            display_id: flex.display_id,
        };
    }
    if !displays.is_empty() {
        return OpenAppPlan::Mirror;
    }
    OpenAppPlan::NewWindow
}

/// Extract `pkg/activity` from `cmd package resolve-activity --brief` output
/// (last non-empty line; earlier lines are `priority=...` noise).
pub fn parse_resolve_activity(output: &str) -> Option<String> {
    let line = output.lines().map(str::trim).rfind(|l| !l.is_empty())?;
    let (pkg, act) = line.split_once('/')?;
    let ok = |t: &str| {
        !t.is_empty()
            && t.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '$'))
    };
    (ok(pkg) && pkg.contains('.') && ok(act)).then(|| line.to_string())
}

/// `am start` prints errors but may still exit 0.
pub(crate) fn am_start_failed(output: &str) -> bool {
    output.contains("Error:")
        || output.contains("Exception")
        || output.contains("Permission Denial")
        || output.contains("does not exist")
}

/// For a command that starts or focuses something: adb's own failures count too.
pub(crate) fn am_command_failed(exit_ok: bool, output: &str) -> bool {
    !exit_ok
        || am_start_failed(output)
        || output
            .lines()
            .any(|line| line.starts_with("error:") || line.starts_with("Unknown command"))
}

async fn adb_shell_text(app: &AppHandle, serial: &str, args: &[&str]) -> Result<String, String> {
    Ok(adb_shell_status(app, serial, args).await?.1)
}

/// Like [`adb_shell_text`], with whether adb exited with 0.
async fn adb_shell_status(
    app: &AppHandle,
    serial: &str,
    args: &[&str],
) -> Result<(bool, String), String> {
    let output = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        adb_cmd(app)
            .await?
            .args(["-s", serial, "shell"])
            .args(args)
            .output()
            .await
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|_| "The phone did not answer in time".to_string())??;
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok((output.status.success(), text))
}

async fn resolve_launcher_activity(app: &AppHandle, serial: &str, package: &str) -> Option<String> {
    let text = adb_shell_text(
        app,
        serial,
        &[
            "cmd",
            "package",
            "resolve-activity",
            "--brief",
            "-c",
            "android.intent.category.LAUNCHER",
            package,
        ],
    )
    .await
    .ok()?;
    parse_resolve_activity(&text)
}

/// True when `cmd package resolve-activity` (not `--brief`) declares a portrait
/// orientation. The line is left out when nothing is declared.
pub fn declares_portrait(output: &str) -> bool {
    output
        .split_once("screenOrientation=")
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .is_some_and(|value| matches!(value, "1" | "7" | "9" | "12"))
}

/// The `am start` words for an app on a given display.
pub fn display_start_args<'a>(component: &'a str, display: &'a str, fill: bool) -> Vec<&'a str> {
    let mut args = vec!["am", "start", "--display", display];
    if fill {
        // Multi-window: in a new task a portrait-only app fills the display.
        args.extend(["--windowingMode", "6"]);
    }
    args.extend(["-n", component]);
    args
}

async fn launcher_is_portrait(app: &AppHandle, serial: &str, package: &str) -> bool {
    adb_shell_text(
        app,
        serial,
        &[
            "cmd",
            "package",
            "resolve-activity",
            "-c",
            "android.intent.category.LAUNCHER",
            package,
        ],
    )
    .await
    .is_ok_and(|text| declares_portrait(&text))
}

async fn start_on_device(
    app: &AppHandle,
    serial: &str,
    package: &str,
    display_id: Option<u32>,
) -> Result<(), String> {
    let component = resolve_launcher_activity(app, serial, package).await;
    let (exit_ok, text) = match (&component, display_id) {
        (Some(c), Some(d)) => {
            let d = d.to_string();
            let fill = launcher_is_portrait(app, serial, package).await;
            let (exit_ok, text) =
                adb_shell_status(app, serial, &display_start_args(c, &d, fill)).await?;
            // A refused windowing mode falls back to the plain start, once.
            if fill && am_command_failed(exit_ok, &text) {
                adb_shell_status(app, serial, &display_start_args(c, &d, false)).await?
            } else {
                (exit_ok, text)
            }
        }
        (Some(c), None) => adb_shell_status(app, serial, &["am", "start", "-n", c]).await?,
        // monkey cannot target a display, so it is only a main-display fallback.
        (None, None) => {
            let text = adb_shell_text(
                app,
                serial,
                &[
                    "monkey",
                    "-p",
                    package,
                    "-c",
                    "android.intent.category.LAUNCHER",
                    "1",
                ],
            )
            .await?;
            // monkey keeps the text-only check.
            (true, text)
        }
        (None, Some(_)) => {
            return Err(format!("No launcher activity found for {package}"));
        }
    };
    if am_command_failed(exit_ok, &text) || text.contains("No activities found") {
        let msg = text.trim();
        return Err(if msg.is_empty() {
            "Failed to open app on device".into()
        } else {
            msg.lines().take(3).collect::<Vec<_>>().join(" ")
        });
    }
    Ok(())
}

/// The phone's sessions and whether one of them restarts in place.
fn open_app_snapshot(app: &AppHandle, serial: &str) -> Result<(Vec<SessionView>, bool), String> {
    let state = app.state::<AppState>();
    // Both under the sessions lock, the order an in-place restart takes them in.
    let map = state.sessions.lock().map_err(crate::state::poison_error)?;
    let restarting = state
        .restarting_serials
        .lock()
        .map_err(crate::state::poison_error)?
        .contains_key(serial);
    let sessions = map
        .values()
        .filter(|s| s.serial == serial)
        .map(|s| SessionView {
            id: s.id.clone(),
            mode: s.mode.clone(),
            args: s.args.clone(),
            display_id: s.display_id,
        })
        .collect();
    Ok((sessions, restarting))
}

fn flex_home_runtime(
    app: &AppHandle,
    session_id: &str,
) -> Option<std::sync::Arc<crate::flex_home::FlexHomeRuntime>> {
    let state = app.try_state::<AppState>()?;
    let map = state.sessions.lock().ok()?;
    map.get(session_id)?.flex_home.clone()
}

/// How long opening an app waits for an in-place Flex restart to finish before
/// refusing instead of opening a window of its own.
pub const FLEX_RESTART_WAIT: std::time::Duration = std::time::Duration::from_secs(8);
pub const FLEX_RESTART_POLL: std::time::Duration = std::time::Duration::from_millis(100);

/// Picks where to open an app, waiting while a Flex session on the same phone
/// restarts in place so it never spawns a separate window during the gap, and
/// while a Flex session has not announced its display yet. `snapshot` returns
/// the phone's sessions and whether one restarts, read together.
pub(crate) async fn resolve_open_app_plan<S>(
    mut snapshot: S,
    limit: std::time::Duration,
    poll: std::time::Duration,
) -> Result<OpenAppPlan, String>
where
    S: FnMut() -> Result<(Vec<SessionView>, bool), String>,
{
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        let (sessions, restarting) = snapshot()?;
        let plan = plan_open_app(&sessions);
        let waits = match &plan {
            OpenAppPlan::Flex { display_id, .. } => display_id.is_none(),
            _ => restarting,
        };
        if !waits {
            return Ok(plan);
        }
        if tokio::time::Instant::now() >= deadline {
            let virtual_sessions = sessions
                .iter()
                .filter(|s| s.mode == "display" && is_flex_args(&s.args))
                .count();
            return match plan {
                // One virtual display only: the caller may look it up.
                OpenAppPlan::Flex { .. } if virtual_sessions <= 1 => Ok(plan),
                OpenAppPlan::Flex { .. } => {
                    Err("Flex display is not ready yet; try again".to_string())
                }
                _ => Err("Flex is restarting; try again in a moment".to_string()),
            };
        }
        tokio::time::sleep(poll).await;
    }
}

/// Launches `package` directly on a known Flex session and display.
pub(crate) async fn open_app_on_flex_session(
    app: &AppHandle,
    session_id: &str,
    serial: &str,
    display_id: u32,
    package: &str,
) -> Result<(), String> {
    let runtime = flex_home_runtime(app, session_id);
    crate::flex_home::with_home_started(
        runtime.as_ref(),
        display_id,
        crate::flex_home::APP_OPEN_WAIT,
        || async { start_on_device(app, serial, package, Some(display_id)).await },
    )
    .await?;
    if let Some(rt) = runtime.as_ref() {
        crate::flex_home::app_opened(app, session_id, rt);
    }
    crate::flex_adb::invalidate_activity_dump(serial);
    Ok(())
}

pub(crate) async fn open_app(
    app: &AppHandle,
    serial: String,
    package: String,
    settings: CoreSettings,
    preset: Option<String>,
) -> Result<OpenAppResult, String> {
    let plan = resolve_open_app_plan(
        || open_app_snapshot(app, &serial),
        FLEX_RESTART_WAIT,
        FLEX_RESTART_POLL,
    )
    .await?;
    match plan {
        OpenAppPlan::Flex {
            session_id,
            display_id,
        } => {
            // Display id comes from scrcpy's "New display" log line stored on the
            // session; `dumpsys display` is only a fallback if it was not seen yet.
            let id = match display_id {
                Some(id) => id,
                None => {
                    let adb =
                        crate::commands::adb_path().ok_or_else(|| "adb not found".to_string())?;
                    let serial_c = serial.clone();
                    let found = tokio::time::timeout(
                        std::time::Duration::from_secs(2),
                        tokio::task::spawn_blocking(move || query_virtual_display(&adb, &serial_c)),
                    )
                    .await
                    .map_err(|_| "Flex display is not ready yet; try again".to_string())?
                    .map_err(|e| e.to_string())?;
                    found
                        .map(|(id, _)| id)
                        .ok_or_else(|| "Flex display is not ready yet; try again".to_string())?
                }
            };
            open_app_on_flex_session(app, &session_id, &serial, id, &package).await?;
            Ok(OpenAppResult {
                outcome: OpenAppOutcome::Flex,
                session: None,
            })
        }
        OpenAppPlan::Mirror => {
            start_on_device(app, &serial, &package, None).await?;
            Ok(OpenAppResult {
                outcome: OpenAppOutcome::Mirror,
                session: None,
            })
        }
        OpenAppPlan::NewWindow => {
            let info = spawn_app_window(app, serial, &package, settings, preset).await?;
            Ok(OpenAppResult {
                outcome: OpenAppOutcome::NewWindow,
                session: Some(info),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_validation_rejects_semicolon_and_space() {
        assert!(validate_app_package("com.example.chat").is_ok());
        assert!(validate_app_package("org.example.app_2").is_ok());
        assert!(validate_app_package("com.example.chat;id").is_err());
        assert!(validate_app_package("com.example.chat rm").is_err());
        assert!(validate_app_package("").is_err());
        assert!(validate_app_package("single").is_err());
    }

    fn view(mode: &str, args: &[&str], display_id: Option<u32>) -> SessionView {
        SessionView {
            id: "s1".into(),
            mode: mode.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            display_id,
        }
    }

    #[test]
    fn plan_open_app_branches() {
        assert_eq!(plan_open_app(&[]), OpenAppPlan::NewWindow);

        let mirror = view("display", &["--serial", "X", "--max-size=1280"], None);
        assert_eq!(
            plan_open_app(std::slice::from_ref(&mirror)),
            OpenAppPlan::Mirror
        );

        let flex = view(
            "display",
            &["--new-display=1920x1080/240", "--flex-display"],
            Some(18),
        );
        assert_eq!(
            plan_open_app(std::slice::from_ref(&flex)),
            OpenAppPlan::Flex {
                session_id: "s1".into(),
                display_id: Some(18)
            }
        );
        // Display id not captured yet: still Flex (caller falls back to dumpsys).
        let flex_pending = view("display", &["--new-display"], None);
        assert_eq!(
            plan_open_app(&[flex_pending]),
            OpenAppPlan::Flex {
                session_id: "s1".into(),
                display_id: None
            }
        );
        // Flex wins over a mirror regardless of order.
        assert_eq!(
            plan_open_app(&[mirror, flex]),
            OpenAppPlan::Flex {
                session_id: "s1".into(),
                display_id: Some(18)
            }
        );
    }

    #[test]
    fn plan_open_app_ignores_camera_and_video_less_sessions() {
        let camera = view("camera", &["--video-source=camera"], None);
        assert_eq!(plan_open_app(&[camera]), OpenAppPlan::NewWindow);
        let audio = view("display", &["--no-video", "--no-window"], None);
        assert_eq!(plan_open_app(&[audio]), OpenAppPlan::NewWindow);
    }

    #[test]
    fn resolve_activity_parser() {
        let tele = "priority=0 preferredOrder=0 match=0x108000 specificIndex=-1 isDefault=false\r\norg.telegram.messenger/.DefaultIcon\r\n";
        assert_eq!(
            parse_resolve_activity(tele).as_deref(),
            Some("org.telegram.messenger/.DefaultIcon")
        );
        let settings = "priority=0 preferredOrder=0 match=0x108000 specificIndex=-1 isDefault=true\ncom.android.settings/.Settings\n";
        assert_eq!(
            parse_resolve_activity(settings).as_deref(),
            Some("com.android.settings/.Settings")
        );
        assert_eq!(
            parse_resolve_activity("x\ncom.android.chrome/com.google.android.apps.chrome.Main")
                .as_deref(),
            Some("com.android.chrome/com.google.android.apps.chrome.Main")
        );
        assert_eq!(parse_resolve_activity("No activity found\n"), None);
        assert_eq!(parse_resolve_activity(""), None);
        assert_eq!(parse_resolve_activity("priority=0 isDefault=false\n"), None);
    }

    #[test]
    fn am_start_error_detection() {
        assert!(am_start_failed(
            "Error: Activity class {x/y} does not exist."
        ));
        assert!(am_start_failed(
            "java.lang.SecurityException: Permission Denial"
        ));
        assert!(!am_start_failed(
            "Starting: Intent { cmp=a.b/.C }\nWarning: Activity not started, intent has been delivered to currently running top-most instance."
        ));
    }

    #[test]
    fn a_failed_adb_command_is_not_a_started_app() {
        assert!(am_command_failed(true, "\nerror: device offline\n"));
        assert!(am_command_failed(true, "\nerror: closed\n"));
        assert!(am_command_failed(true, "Unknown command: task\n"));
        assert!(am_command_failed(false, "\n"));
        assert!(am_command_failed(
            true,
            "Error: Activity class {x/y} does not exist."
        ));
        assert!(!am_command_failed(
            true,
            "Starting: Intent { cmp=a.b/.C }\nWarning: Activity not started, its current task has been brought to the front"
        ));
    }

    #[test]
    fn pins_persist_per_identity_and_an_older_file_keeps_them() {
        let dir = std::env::temp_dir().join(format!("anyleap_pins_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("phone_hub_apps.json");

        // As written by a version that also cached app names.
        std::fs::write(
            &path,
            r#"{"devices":{"HW1":[{"package":"com.example.chat","label":"Chat","system":false}]},"pinned":{"HW1":["com.example.chat"]}}"#,
        )
        .unwrap();
        let mut pins = PinnedApps::load_from_path(path.clone());
        assert_eq!(pins.get_pinned("HW1"), ["com.example.chat"]);
        assert!(pins.get_pinned("HW2").is_empty());
        assert_eq!(pins.set_pinned("HW1", "com.example.chat", true).len(), 1);
        pins.set_pinned("HW2", "com.example.mail", true);

        let mut pins = PinnedApps::load_from_path(path.clone());
        assert_eq!(pins.get_pinned("HW2"), ["com.example.mail"]);
        assert!(pins.set_pinned("HW1", "com.example.chat", false).is_empty());

        // The oldest file had names only.
        std::fs::write(&path, r#"{"HW1":[]}"#).unwrap();
        assert!(PinnedApps::load_from_path(path)
            .get_pinned("HW1")
            .is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pins_follow_the_phone_to_its_hardware_serial() {
        let dir = std::env::temp_dir().join(format!("anyleap_pins_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("phone_hub_apps.json");
        let mut pins = PinnedApps::load_from_path(path.clone());
        // Nothing to move: no empty entry, no file.
        pins.rekey("companion-a", "HW1");
        assert!(pins.pinned.is_empty() && !path.exists());

        pins.set_pinned("HW1", "com.example.mail", true);
        pins.set_pinned("HW1", "com.example.chat", true);
        pins.set_pinned("companion-a", "com.example.maps", true);
        pins.set_pinned("companion-a", "com.example.mail", true);
        pins.rekey("companion-a", "HW1");

        let pins = PinnedApps::load_from_path(path);
        assert_eq!(
            pins.get_pinned("HW1"),
            ["com.example.mail", "com.example.chat", "com.example.maps"]
        );
        assert!(pins.get_pinned("companion-a").is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_a_declared_portrait_orientation_fills() {
        let dump = |o: &str| {
            format!("priority=0\nActivityInfo:\n  name=a.b.Main\n  {o}\n  resizeMode=2\n")
        };
        for value in [1, 7, 9, 12] {
            let line = format!("screenOrientation={value} configChanges=0x0 softInputMode=0x0");
            assert!(declares_portrait(&dump(&line)), "{value}");
        }
        for value in [-1, 0, 6, 11, 10, 14] {
            let line = format!("screenOrientation={value} configChanges=0x4a0 softInputMode=0x10");
            assert!(!declares_portrait(&dump(&line)), "{value}");
        }
        assert!(!declares_portrait(&dump("launchMode=0")));
        assert!(!declares_portrait(""));
    }

    #[test]
    fn a_filling_start_adds_multi_window_only_when_asked() {
        assert_eq!(
            display_start_args("a.b/.Main", "7", false),
            ["am", "start", "--display", "7", "-n", "a.b/.Main"]
        );
        assert_eq!(
            display_start_args("a.b/.Main", "7", true),
            [
                "am",
                "start",
                "--display",
                "7",
                "--windowingMode",
                "6",
                "-n",
                "a.b/.Main"
            ]
        );
    }

    /// Answers one snapshot after the other; the last one stays.
    async fn planned(steps: &[(Vec<SessionView>, bool)]) -> Result<OpenAppPlan, String> {
        let mut at = 0;
        resolve_open_app_plan(
            || {
                let step = steps[at.min(steps.len() - 1)].clone();
                at += 1;
                Ok(step)
            },
            std::time::Duration::from_secs(1),
            std::time::Duration::from_millis(50),
        )
        .await
    }

    #[tokio::test(start_paused = true)]
    async fn opening_an_app_waits_for_an_in_place_flex_restart() {
        let flex = |display_id| {
            view(
                "display",
                &["--new-display=1920x1080/240", "--flex-display"],
                display_id,
            )
        };
        let camera = view("camera", &["--video-source=camera"], None);
        let found = |id| {
            Ok(OpenAppPlan::Flex {
                session_id: "s1".into(),
                display_id: id,
            })
        };

        // The restart started: the old session is gone and the same read says so.
        // Then the new one comes, and only later its display.
        assert_eq!(
            planned(&[
                (vec![camera], true),
                (vec![flex(None)], false),
                (vec![flex(None)], false),
                (vec![flex(Some(19))], false),
            ])
            .await,
            found(Some(19))
        );
        // A restart that never ends refuses rather than opening another window.
        assert!(planned(&[(vec![], true)]).await.is_err());
        // One that ended with no Flex session left opens a window.
        assert_eq!(
            planned(&[(vec![], false)]).await,
            Ok(OpenAppPlan::NewWindow)
        );
        // A display never announced: one session may be looked up, of two none.
        assert_eq!(planned(&[(vec![flex(None)], false)]).await, found(None));
        let mut second = flex(None);
        second.id = "s2".into();
        assert!(planned(&[(vec![flex(None), second], false)]).await.is_err());
    }
}
