//! The windows of running sessions: the mirror window of an embedded one, else the
//! floating controls (SPEC-38 Part C). One task opens and closes them.
use crate::commands::mirror_label_for_serial;
use crate::state::AppState;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Listener, Manager, WebviewUrl, WebviewWindowBuilder};
use tokio::sync::Notify;

const CONTROLS: &str = "controls";

/// The launch preset a session was started with.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Preset {
    #[default]
    Mirror,
    Flex,
    Hifi,
}

impl Preset {
    /// What the start asked for; a caller that says nothing gets it from the Flex setting.
    pub(crate) fn of(asked: Option<&str>, flex: bool) -> Self {
        match asked {
            Some("mirror") => Self::Mirror,
            Some("flex") => Self::Flex,
            Some("hifi") => Self::Hifi,
            _ if flex => Self::Flex,
            _ => Self::Mirror,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Mirror => "mirror",
            Self::Flex => "flex",
            Self::Hifi => "hifi",
        }
    }
}

/// What a session keeps about its window; a restart in place carries it over.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct WindowSpec {
    pub preset: Preset,
    pub embedded: bool,
}

/// A running session that has a window.
#[derive(Debug, Clone)]
struct Running {
    serial: String,
    mode: String,
    started_at: i64,
    spec: WindowSpec,
}

#[derive(Debug, Clone, PartialEq)]
struct Window {
    label: String,
    url: String,
    title: String,
}

#[derive(Debug, PartialEq)]
enum Action {
    Close(String),
    Open(Window),
}

/// What to do so that the windows match the sessions. The last started one decides; a
/// serial that restarts in place counts as still there.
///
/// A mirror window is closed only when its serial has no session: destroying it ends the
/// sessions of its phone.
fn plan(running: &[Running], restarting: &[String], open: &[String]) -> Vec<Action> {
    let kept = kept_labels(running, restarting);
    let mut actions: Vec<Action> = open
        .iter()
        .filter(|label| label.starts_with("mirror-") && !kept.contains(label))
        .map(|label| Action::Close(label.clone()))
        .collect();
    let is_open = |label: &str| open.iter().any(|l| l == label);
    let last = running.iter().max_by_key(|r| r.started_at);
    let controls = last.is_some_and(|r| !r.spec.embedded);
    if !controls && is_open(CONTROLS) && restarting.is_empty() {
        actions.push(Action::Close(CONTROLS.into()));
    }
    if let Some(last) = last {
        let window = window_for(last);
        if !is_open(&window.label) {
            actions.push(Action::Open(window));
        }
    }
    actions
}

/// The mirror windows that belong to a phone with a session.
fn kept_labels(running: &[Running], restarting: &[String]) -> Vec<String> {
    running
        .iter()
        .map(|r| &r.serial)
        .chain(restarting)
        .map(|serial| mirror_label_for_serial(serial))
        .collect()
}

/// The window a session wants, with the address its page reads.
fn window_for(r: &Running) -> Window {
    let serial = encode(&r.serial);
    let flex = u8::from(r.spec.preset == Preset::Flex);
    let preset = r.spec.preset.as_str();
    if !r.spec.embedded {
        return Window {
            label: CONTROLS.into(),
            url: format!("index.html?control=1&serial={serial}&flex={flex}&preset={preset}"),
            title: "AnyLeap Controls".into(),
        };
    }
    let name = if r.mode == "camera" {
        "Camera Studio"
    } else {
        "Workstation"
    };
    Window {
        label: mirror_label_for_serial(&r.serial),
        url: format!(
            "index.html?mirror=1&serial={serial}&mode={}&flex={flex}&preset={preset}",
            encode(&r.mode)
        ),
        title: format!("AnyLeap {name} \u{2014} {}", r.serial),
    }
}

/// `encodeURIComponent` of the script.
pub(crate) fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' => (b as char).to_string(),
            b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Wakes the owner task.
struct Handle(Arc<Notify>);

/// The sessions or their restarts changed. Safe to call from any thread.
pub(crate) fn changed(app: &AppHandle) {
    if let Some(handle) = app.try_state::<Handle>() {
        handle.0.notify_one();
    }
}

pub fn start(app: &AppHandle) {
    let wake = Arc::new(Notify::new());
    app.manage(Handle(wake.clone()));
    for event in ["session-started", "session-replaced", "session-exited"] {
        let wake = wake.clone();
        app.listen_any(event, move |_| wake.notify_one());
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            wake.notified().await;
            reconcile(&app).await;
        }
    });
}

/// The sessions that have a window, and the serials that restart in place.
fn snapshot(app: &AppHandle) -> Option<(Vec<Running>, Vec<String>)> {
    let state = app.state::<AppState>();
    // Both under the sessions lock, the order an in-place restart takes them in.
    let sessions = state.sessions.lock().ok()?;
    let restarting = state.restarting_serials.lock().ok()?;
    let running = sessions
        .values()
        .map(|s| Running {
            serial: s.serial.clone(),
            mode: s.mode.clone(),
            started_at: s.started_at,
            spec: s.window,
        })
        .collect();
    Some((running, restarting.keys().cloned().collect()))
}

async fn reconcile(app: &AppHandle) {
    let Some((running, restarting)) = snapshot(app) else {
        return;
    };
    let open: Vec<String> = app.webview_windows().into_keys().collect();
    for action in plan(&running, &restarting, &open) {
        match action {
            // The closes before this one took time; this phone may have a session by now.
            Action::Close(label) => {
                let back = snapshot(app).is_some_and(|(running, restarting)| {
                    kept_labels(&running, &restarting).contains(&label)
                });
                if !back {
                    close(app, &label).await;
                }
            }
            Action::Open(window) => open_window(app, &window).await,
        }
    }
}

/// Destroy, not close: the mirror window's close handler stops its session. Waits until the
/// label is free, so the next look at the windows is right.
async fn close(app: &AppHandle, label: &str) {
    let Some(window) = app.get_webview_window(label) else {
        return;
    };
    if let Err(e) = window.destroy() {
        eprintln!("[session-windows] a window could not be closed: {e}");
        return;
    }
    for _ in 0..50 {
        if app.get_webview_window(label).is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Is this window still wanted? Its session may have ended between two tries.
fn still_wanted(app: &AppHandle, window: &Window) -> bool {
    snapshot(app).is_some_and(|(running, _)| {
        running
            .iter()
            .any(|r| window.label == CONTROLS || mirror_label_for_serial(&r.serial) == window.label)
    })
}

/// Only from the owner task: building on a hook thread or in a synchronous command
/// deadlocks on Windows.
async fn open_window(app: &AppHandle, window: &Window) {
    for attempt in 0..=3 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        if app.get_webview_window(&window.label).is_some() || !still_wanted(app, window) {
            return;
        }
        let url = WebviewUrl::App(window.url.clone().into());
        let builder = WebviewWindowBuilder::new(app, &window.label, url)
            .title(&window.title)
            .decorations(false);
        let builder = if window.label == CONTROLS {
            builder
                .inner_size(88.0, 560.0)
                .position(24.0, 80.0)
                .resizable(false)
                .always_on_top(true)
                .skip_taskbar(true)
                .transparent(true)
                .shadow(false)
        } else {
            builder.inner_size(480.0, 860.0).resizable(true)
        };
        match builder.build() {
            Ok(_) => return,
            // The label has the serial in it, which may be an address: it is not logged.
            Err(e) => eprintln!("[session-windows] a window could not be opened: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(
        serial: &str,
        mode: &str,
        started_at: i64,
        preset: Preset,
        embedded: bool,
    ) -> Running {
        Running {
            serial: serial.into(),
            mode: mode.into(),
            started_at,
            spec: WindowSpec { preset, embedded },
        }
    }

    fn mirror(serial: &str, embedded: bool) -> Running {
        session(serial, "display", 1, Preset::Mirror, embedded)
    }

    fn open(labels: &[&str]) -> Vec<String> {
        labels.iter().map(|l| l.to_string()).collect()
    }

    fn opened(actions: &[Action]) -> &Window {
        match actions {
            [Action::Open(window)] => window,
            other => panic!("expected one window to open, got {other:?}"),
        }
    }

    fn close(label: &str) -> Action {
        Action::Close(label.into())
    }

    #[test]
    fn an_embedded_session_gets_its_mirror_window() {
        let actions = plan(&[mirror("192.168.1.24:36431", true)], &[], &[]);
        assert_eq!(
            *opened(&actions),
            Window {
                label: "mirror-192_168_1_24_36431".into(),
                url: "index.html?mirror=1&serial=192.168.1.24%3A36431&mode=display&flex=0&preset=mirror"
                    .into(),
                title: "AnyLeap Workstation \u{2014} 192.168.1.24:36431".into(),
            }
        );
    }

    #[test]
    fn a_session_that_is_not_embedded_gets_the_controls() {
        let actions = plan(&[mirror("SER1", false)], &[], &[]);
        assert_eq!(
            *opened(&actions),
            Window {
                label: "controls".into(),
                url: "index.html?control=1&serial=SER1&flex=0&preset=mirror".into(),
                title: "AnyLeap Controls".into(),
            }
        );
    }

    #[test]
    fn a_flex_session_says_so_to_its_window() {
        let flex = session("SER1", "display", 1, Preset::Flex, true);
        let actions = plan(&[flex], &[], &[]);
        assert!(opened(&actions).url.ends_with("&flex=1&preset=flex"));
    }

    #[test]
    fn a_camera_session_has_the_camera_title() {
        let camera = session("SER1", "camera", 1, Preset::Mirror, true);
        let actions = plan(&[camera], &[], &[]);
        let window = opened(&actions);
        assert_eq!(window.title, "AnyLeap Camera Studio \u{2014} SER1");
        assert!(window.url.contains("&mode=camera&"));
    }

    #[test]
    fn the_native_camera_has_no_window_and_leaves_none() {
        // It is not among the sessions of the app, so for the windows nothing runs.
        assert_eq!(plan(&[], &[], &open(&["controls"])), [close("controls")]);
        assert_eq!(plan(&[], &[], &[]), []);
    }

    #[test]
    fn an_existing_window_is_kept() {
        let labels = open(&["mirror-SER1"]);
        assert_eq!(plan(&[mirror("SER1", true)], &[], &labels), []);
        let labels = open(&["controls"]);
        assert_eq!(plan(&[mirror("SER2", false)], &[], &labels), []);
    }

    #[test]
    fn of_two_sessions_the_last_started_one_decides() {
        let first = session("A", "display", 1, Preset::Mirror, false);
        let second = session("B", "display", 2, Preset::Mirror, true);
        // In any order: the map they come from has none.
        let actions = plan(&[second.clone(), first.clone()], &[], &open(&["controls"]));
        assert_eq!(actions[0], close("controls"));
        assert_eq!(opened(&actions[1..]).label, "mirror-B");

        // B ends: its window goes and A gets the controls back.
        let actions = plan(&[first], &[], &open(&["mirror-B"]));
        assert_eq!(actions[0], close("mirror-B"));
        assert_eq!(opened(&actions[1..]).label, "controls");
    }

    #[test]
    fn a_window_of_a_running_session_is_never_closed() {
        // Destroying a mirror window ends the sessions of its phone.
        let first = session("A", "display", 1, Preset::Mirror, true);
        let second = session("B", "display", 2, Preset::Mirror, false);
        let actions = plan(&[first, second], &[], &open(&["mirror-A"]));
        assert_eq!(opened(&actions).label, "controls");
    }

    #[test]
    fn a_restart_in_place_keeps_the_window() {
        let restarting = open(&["SER1"]);
        assert_eq!(plan(&[], &restarting, &open(&["mirror-SER1"])), []);
        assert_eq!(plan(&[], &restarting, &open(&["controls"])), []);
        // When it has failed, nothing is restarting any more and the window goes.
        assert_eq!(
            plan(&[], &[], &open(&["mirror-SER1"])),
            [close("mirror-SER1")]
        );
    }

    #[test]
    fn the_exit_of_an_old_session_leaves_the_new_window() {
        let new = session("SER1", "display", 2, Preset::Mirror, true);
        assert_eq!(plan(&[new], &[], &open(&["mirror-SER1", "main"])), []);
    }

    #[test]
    fn a_start_without_a_preset_takes_it_from_the_flex_setting() {
        assert_eq!(Preset::of(None, true), Preset::Flex);
        assert_eq!(Preset::of(None, false), Preset::Mirror);
        assert_eq!(Preset::of(Some("hifi"), false), Preset::Hifi);
        assert_eq!(Preset::of(Some("x&flex=1"), false), Preset::Mirror);
    }
}
