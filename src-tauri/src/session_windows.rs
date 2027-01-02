//! The windows of running sessions: the mirror window of an embedded one, else the
//! floating controls (SPEC-38 Part C). One task opens and closes them.
use crate::commands::mirror_label_for_serial;
use crate::state::AppState;
use std::cmp::Reverse;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Listener, Manager, Url, WebviewUrl, WebviewWindowBuilder};
use tokio::sync::Notify;

const CONTROLS: &str = "controls";

/// The launch preset a session was started with.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Preset {
    #[default]
    Mirror,
    Flex,
}

impl Preset {
    /// What the start asked for; a caller that says nothing gets it from the Flex setting.
    /// A retired preset name (for example from an old window) falls back to Mirror or Flex.
    pub(crate) fn of(asked: Option<&str>, flex: bool) -> Self {
        match asked {
            Some("mirror") => Self::Mirror,
            Some("flex") => Self::Flex,
            _ if flex => Self::Flex,
            _ => Self::Mirror,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Mirror => "mirror",
            Self::Flex => "flex",
        }
    }

    pub(crate) fn conflict_label(self) -> &'static str {
        match self {
            Self::Mirror => "Mirror",
            Self::Flex => "Flex",
        }
    }
}

/// What a session keeps about its window; a restart in place carries it over.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct WindowSpec {
    pub preset: Preset,
    pub embedded: bool,
    /// An app in its own window that was to be embedded: there is nothing to embed it in,
    /// so it gets no window of ours.
    pub windowless: bool,
}

impl WindowSpec {
    /// Of an app opened in a window of its own.
    pub(crate) fn of_app_window(preset: Preset, embed: bool) -> Self {
        Self {
            preset,
            embedded: false,
            windowless: embed,
        }
    }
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
    /// The open controls now belong to another session: their page is loaded anew.
    Retarget(Window),
}

/// Does destroying the window `label` end this session? Only one shown in it: an app in a
/// window of its own, or a session behind the controls, goes on.
pub(crate) fn ends_with_window(
    label: &str,
    serial: &str,
    spec: WindowSpec,
    restarting: bool,
) -> bool {
    spec.embedded && mirror_label_for_serial(serial) == label && !restarting
}

/// The process a mirror window takes in, of its phone's sessions given as
/// (mode, spec, pid): a mirroring one before a camera, never an app's own window.
pub(crate) fn embed_pid<'a>(
    of_phone: impl Iterator<Item = (&'a str, WindowSpec, u32)>,
) -> Option<u32> {
    of_phone
        .filter(|(_, spec, _)| spec.embedded)
        .min_by_key(|(mode, _, _)| *mode != "display")
        .map(|(_, _, pid)| pid)
}

/// The session meant where none is named, of its phone's given as (key, mode, spec, start).
pub(crate) fn default_session<'a, K>(
    of_phone: impl Iterator<Item = (K, &'a str, WindowSpec, i64)>,
) -> Option<K> {
    of_phone
        .min_by_key(|(_, mode, spec, started_at)| {
            (*mode != "display", spec.windowless, Reverse(*started_at))
        })
        .map(|(key, ..)| key)
}

/// What to do so that the windows match the sessions. The last started one decides; a
/// serial that restarts in place counts as still there. `shown` is the address the open
/// controls were given.
///
/// A mirror window is closed only when its serial has no session shown in it: destroying it
/// ends those.
fn plan(
    running: &[Running],
    restarting: &[String],
    open: &[String],
    shown: Option<&str>,
) -> Vec<Action> {
    let kept = kept_labels(running, restarting);
    let mut actions: Vec<Action> = open
        .iter()
        .filter(|label| label.starts_with("mirror-") && !kept.contains(label))
        .map(|label| Action::Close(label.clone()))
        .collect();
    let is_open = |label: &str| open.iter().any(|l| l == label);
    let last = running
        .iter()
        .filter(|r| !r.spec.windowless)
        .max_by_key(|r| r.started_at);
    let controls = last.is_some_and(|r| !r.spec.embedded);
    if !controls && is_open(CONTROLS) && restarting.is_empty() {
        actions.push(Action::Close(CONTROLS.into()));
    }
    if let Some(last) = last {
        let window = window_for(last);
        if !is_open(&window.label) {
            actions.push(Action::Open(window));
        } else if window.label == CONTROLS
            && restarting.is_empty()
            && shown.is_some_and(|url| url != window.url)
        {
            actions.push(Action::Retarget(window));
        }
    }
    actions
}

/// The mirror windows that belong to a phone with a session.
fn kept_labels(running: &[Running], restarting: &[String]) -> Vec<String> {
    running
        .iter()
        .filter(|r| r.spec.embedded)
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

/// What to load in the open controls, whose page is at `current`: a full address. `None`:
/// a window just opened is not on its page yet.
fn retarget_address(current: Option<&Url>, target: &str) -> Option<String> {
    let page = current.filter(|url| url.scheme() != "about")?;
    page.join(target).ok().map(String::from)
}

/// Loads `target` in the open controls. `false`: it was not loaded.
fn retarget(app: &AppHandle, label: &str, target: &str) -> bool {
    let Some(open) = app.get_webview_window(label) else {
        return false;
    };
    let Some(address) = retarget_address(open.url().ok().as_ref(), target) else {
        return false;
    };
    let script = format!("window.location.replace({address:?})");
    match open.eval(&script) {
        Ok(()) => true,
        Err(e) => {
            eprintln!("[session-windows] the controls stay as they are: {e}");
            false
        }
    }
}

/// The controls' page is waited for this often, this far apart.
const TRIES: u32 = 25;
const TRY_AFTER: Duration = Duration::from_millis(200);

enum Controls<'a> {
    Untouched,
    /// Opened anew, or sent to their session.
    Fresh,
    NotLoaded(&'a str),
}

/// Controls that could not be sent on yet: to what, how often the timer has tried, and
/// whether it is to run again.
#[derive(Default)]
struct Retry {
    target: String,
    timed: u32,
    outstanding: bool,
}

impl Retry {
    /// What one look at the windows did to the controls. Nothing to try leaves no timer.
    fn after(&mut self, controls: Controls<'_>, by_timer: bool) {
        self.outstanding = false;
        match controls {
            Controls::Untouched => {}
            // Opened or loaded: the count starts anew.
            Controls::Fresh => *self = Self::default(),
            Controls::NotLoaded(target) => self.not_loaded(target, by_timer),
        }
    }

    /// An event's try uses up none of the timer's.
    fn not_loaded(&mut self, target: &str, by_timer: bool) {
        if self.target != target {
            self.target = target.to_string();
            self.timed = 0;
        } else if by_timer {
            self.timed += 1;
        }
        self.outstanding = self.timed < TRIES;
    }
}

/// Waits for a change, or also for the next try while one is outstanding: the only timer
/// there is. `true`: it was the timer.
async fn woken(wake: &Notify, outstanding: bool) -> bool {
    tokio::select! {
        _ = wake.notified() => false,
        _ = tokio::time::sleep(TRY_AFTER), if outstanding => true,
    }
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
        let mut shown = None;
        let mut retry = Retry::default();
        loop {
            let by_timer = woken(&wake, retry.outstanding).await;
            reconcile(&app, &mut shown, &mut retry, by_timer).await;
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

async fn reconcile(app: &AppHandle, shown: &mut Option<String>, retry: &mut Retry, by_timer: bool) {
    let Some((running, restarting)) = snapshot(app) else {
        return;
    };
    let open: Vec<String> = app.webview_windows().into_keys().collect();
    let mut failed = None;
    let mut fresh = false;
    for action in plan(&running, &restarting, &open, shown.as_deref()) {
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
            Action::Open(window) => {
                open_window(app, &window).await;
                if window.label == CONTROLS {
                    *shown = Some(window.url);
                    fresh = true;
                }
            }
            // Loaded in place: the window stays where the user put it.
            // Not remembered as shown unless loaded, so it is tried again.
            Action::Retarget(window) => {
                if retarget(app, &window.label, &window.url) {
                    *shown = Some(window.url);
                    fresh = true;
                } else {
                    failed = Some(window.url);
                }
            }
        }
    }
    let controls = match &failed {
        Some(url) => Controls::NotLoaded(url),
        None if fresh => Controls::Fresh,
        None => Controls::Untouched,
    };
    retry.after(controls, by_timer);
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
        running.iter().any(|r| {
            window.label == CONTROLS
                || (r.spec.embedded && mirror_label_for_serial(&r.serial) == window.label)
        })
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
            spec: WindowSpec {
                preset,
                embedded,
                windowless: false,
            },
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
        let actions = plan(&[mirror("192.168.1.24:36431", true)], &[], &[], None);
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
        let actions = plan(&[mirror("SER1", false)], &[], &[], None);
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
        let actions = plan(&[flex], &[], &[], None);
        assert!(opened(&actions).url.ends_with("&flex=1&preset=flex"));
    }

    #[test]
    fn a_camera_session_has_the_camera_title() {
        let camera = session("SER1", "camera", 1, Preset::Mirror, true);
        let actions = plan(&[camera], &[], &[], None);
        let window = opened(&actions);
        assert_eq!(window.title, "AnyLeap Camera Studio \u{2014} SER1");
        assert!(window.url.contains("&mode=camera&"));
    }

    #[test]
    fn the_native_camera_has_no_window_and_leaves_none() {
        // It is not among the sessions of the app, so for the windows nothing runs.
        assert_eq!(
            plan(&[], &[], &open(&["controls"]), None),
            [close("controls")]
        );
        assert_eq!(plan(&[], &[], &[], None), []);
    }

    #[test]
    fn an_existing_window_is_kept() {
        let labels = open(&["mirror-SER1"]);
        assert_eq!(plan(&[mirror("SER1", true)], &[], &labels, None), []);
        let labels = open(&["controls"]);
        assert_eq!(plan(&[mirror("SER2", false)], &[], &labels, None), []);
    }

    #[test]
    fn of_two_sessions_the_last_started_one_decides() {
        let first = session("A", "display", 1, Preset::Mirror, false);
        let second = session("B", "display", 2, Preset::Mirror, true);
        // In any order: the map they come from has none.
        let actions = plan(
            &[second.clone(), first.clone()],
            &[],
            &open(&["controls"]),
            None,
        );
        assert_eq!(actions[0], close("controls"));
        assert_eq!(opened(&actions[1..]).label, "mirror-B");

        // B ends: its window goes and A gets the controls back.
        let actions = plan(&[first], &[], &open(&["mirror-B"]), None);
        assert_eq!(actions[0], close("mirror-B"));
        assert_eq!(opened(&actions[1..]).label, "controls");
    }

    #[test]
    fn a_window_of_a_running_session_is_never_closed() {
        // Destroying a mirror window ends the sessions of its phone.
        let first = session("A", "display", 1, Preset::Mirror, true);
        let second = session("B", "display", 2, Preset::Mirror, false);
        let actions = plan(&[first, second], &[], &open(&["mirror-A"]), None);
        assert_eq!(opened(&actions).label, "controls");
    }

    #[test]
    fn a_restart_in_place_keeps_the_window() {
        let restarting = open(&["SER1"]);
        assert_eq!(plan(&[], &restarting, &open(&["mirror-SER1"]), None), []);
        assert_eq!(plan(&[], &restarting, &open(&["controls"]), None), []);
        // When it has failed, nothing is restarting any more and the window goes.
        assert_eq!(
            plan(&[], &[], &open(&["mirror-SER1"]), None),
            [close("mirror-SER1")]
        );
    }

    #[test]
    fn the_exit_of_an_old_session_leaves_the_new_window() {
        let new = session("SER1", "display", 2, Preset::Mirror, true);
        assert_eq!(plan(&[new], &[], &open(&["mirror-SER1", "main"]), None), []);
    }

    #[test]
    fn a_start_without_a_preset_takes_it_from_the_flex_setting() {
        assert_eq!(Preset::of(None, true), Preset::Flex);
        assert_eq!(Preset::of(None, false), Preset::Mirror);
        assert_eq!(Preset::of(Some("hifi"), false), Preset::Mirror);
        assert_eq!(Preset::of(Some("hifi"), true), Preset::Flex);
        assert_eq!(Preset::of(Some("x&flex=1"), false), Preset::Mirror);
    }

    #[test]
    fn an_app_in_its_own_window_is_not_embedded_and_opens_nothing() {
        let spec = WindowSpec::of_app_window(Preset::Mirror, true);
        assert!(!spec.embedded);
        let app = Running {
            spec,
            ..mirror("SER1", true)
        };
        assert_eq!(plan(&[app], &[], &[], None), []);
    }

    #[test]
    fn with_embedding_off_an_app_window_keeps_the_controls() {
        let app = Running {
            spec: WindowSpec::of_app_window(Preset::Mirror, false),
            ..mirror("SER1", false)
        };
        assert_eq!(opened(&plan(&[app], &[], &[], None)).label, "controls");
    }

    fn app_window(serial: &str, embed: bool) -> Running {
        Running {
            spec: WindowSpec::of_app_window(Preset::Mirror, embed),
            ..mirror(serial, embed)
        }
    }

    #[test]
    fn a_stopped_mirror_leaves_no_window_beside_an_app_in_its_own_window() {
        let labels = open(&["mirror-SER1"]);
        let actions = plan(&[app_window("SER1", true)], &[], &labels, None);
        assert_eq!(actions, [close("mirror-SER1")]);
        let actions = plan(&[app_window("SER1", false)], &[], &labels, None);
        assert_eq!(actions[0], close("mirror-SER1"));
        assert_eq!(opened(&actions[1..]).label, "controls");
    }

    #[test]
    fn closing_a_mirror_window_ends_only_what_it_shows() {
        let ends =
            |r: Running, restarting| ends_with_window("mirror-SER1", &r.serial, r.spec, restarting);
        assert!(ends(mirror("SER1", true), false));
        assert!(!ends(mirror("SER1", true), true));
        assert!(!ends(mirror("SER2", true), false));
        assert!(!ends(app_window("SER1", true), false));
        assert!(!ends(app_window("SER1", false), false));
    }

    #[test]
    fn a_mirror_window_never_takes_in_an_apps_own_window() {
        let app = (
            "display",
            WindowSpec::of_app_window(Preset::Mirror, true),
            1,
        );
        let embedded = mirror("SER1", true).spec;
        let camera = ("camera", embedded, 2);
        let display = ("display", embedded, 3);
        assert_eq!(embed_pid([app].into_iter()), None);
        assert_eq!(embed_pid([app, camera, display].into_iter()), Some(3));
        assert_eq!(embed_pid([app, camera].into_iter()), Some(2));
    }

    #[test]
    fn the_controls_are_sent_on_only_from_a_loaded_page_and_to_a_full_address() {
        let at = |url: &str| Url::parse(url).unwrap();
        let to = "index.html?control=1&serial=B";
        assert_eq!(retarget_address(None, to), None);
        // A window just opened: a relative address has nothing to start from there.
        assert_eq!(retarget_address(Some(&at("about:blank")), to), None);
        let page = at("http://tauri.localhost/index.html?control=1&serial=A");
        assert_eq!(
            retarget_address(Some(&page), to).as_deref(),
            Some("http://tauri.localhost/index.html?control=1&serial=B")
        );
    }

    #[test]
    fn controls_that_were_not_loaded_are_tried_again_a_limited_number_of_times() {
        let mut retry = Retry::default();
        let failed = |retry: &mut Retry, to, by_timer| {
            retry.after(Controls::NotLoaded(to), by_timer);
            retry.outstanding
        };
        assert!(failed(&mut retry, "a", false));
        // Events in between try too, and use up none of the timer's tries.
        for _ in 0..3 * TRIES {
            assert!(failed(&mut retry, "a", false));
        }
        for _ in 1..TRIES {
            assert!(failed(&mut retry, "a", true));
        }
        assert!(!failed(&mut retry, "a", true), "not for ever");
        assert!(!failed(&mut retry, "a", false));
        // Another session's address is tried anew.
        assert!(failed(&mut retry, "b", false));
        // A look that had nothing to try leaves no timer running.
        retry.after(Controls::Untouched, true);
        assert!(!retry.outstanding);
        // Controls opened again are tried as new ones, also for an address that gave up.
        for _ in 0..=TRIES {
            failed(&mut retry, "a", true);
        }
        retry.after(Controls::Fresh, false);
        assert!(!retry.outstanding);
        assert!(failed(&mut retry, "a", false));
        assert!(failed(&mut retry, "a", true));
    }

    #[tokio::test(start_paused = true)]
    async fn the_timer_runs_only_while_a_try_is_outstanding() {
        let wake = Notify::new();
        assert!(woken(&wake, true).await, "the timer");
        let idle = tokio::time::timeout(100 * TRY_AFTER, woken(&wake, false)).await;
        assert!(idle.is_err(), "nothing outstanding, nothing wakes it");
        wake.notify_one();
        assert!(!woken(&wake, true).await, "an event comes first");
    }

    #[test]
    fn without_a_named_session_an_apps_own_window_is_the_last_choice() {
        let app = WindowSpec::of_app_window(Preset::Mirror, true);
        let own = mirror("SER1", true).spec;
        let pick =
            |list: &[(u8, &'static str, WindowSpec, i64)]| default_session(list.iter().copied());
        // The app's window first in the map and started last.
        let beside = [(1, "display", app, 9), (2, "display", own, 1)];
        assert_eq!(pick(&beside), Some(2));
        assert_eq!(pick(&beside[..1]), Some(1), "alone it is meant");
        let camera = [(3, "camera", own, 9), (2, "display", own, 1)];
        assert_eq!(pick(&camera), Some(2));
        // Two mirrorings: the last started.
        let two = [(4, "display", own, 1), (5, "display", own, 2)];
        assert_eq!(pick(&two), Some(5));
        assert_eq!(pick(&[]), None);
    }

    #[test]
    fn the_open_controls_follow_their_session() {
        let labels = open(&["controls"]);
        let shown = window_for(&mirror("A", false)).url;
        for next in [
            mirror("B", false),
            session("A", "display", 2, Preset::Flex, false),
        ] {
            let want = window_for(&next);
            assert_eq!(
                plan(&[next], &[], &labels, Some(&shown)),
                [Action::Retarget(want)]
            );
        }
        let same = mirror("A", false);
        assert_eq!(plan(&[same], &[], &labels, Some(&shown)), []);
        // While a phone restarts in place, its bar is not handed to another one.
        let other = mirror("B", false);
        let restarting = open(&["A"]);
        assert_eq!(plan(&[other], &restarting, &labels, Some(&shown)), []);
    }
}
