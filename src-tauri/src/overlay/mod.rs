//! The small overlay windows: the transfer bar, the cursor badge and the administrator
//! notice (SPEC-38 Part C). One task owns their state; listeners and commands only post to it.
mod bar;
mod hud;

use crate::kvm::{commands::cursor_facts, debug_log, prefs::PrefsState};
use crate::state::AppState;
use bar::{Bar, NoticeRequest, Progress, SecureState};
use hud::{Area, Hud};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{
    AppHandle, Emitter, Listener, Manager, State, WebviewUrl, WebviewWindowBuilder, WindowEvent,
};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

const BAR_LABEL: &str = "kvm-transfer-bar";
const HUD_LABEL: &str = "kvm-hud";

/// What to do with a window.
#[derive(Debug, Clone, PartialEq)]
enum Win<K> {
    Open(K),
    Close,
}

#[derive(Debug, Default)]
enum Slot<K> {
    #[default]
    Empty,
    Open(K),
    /// Asked to go; the next one waits until it is destroyed.
    Closing,
}

#[derive(Debug, Clone)]
enum Which {
    Bar,
    Hud,
}

#[derive(Debug, Clone)]
enum Input {
    Progress(Progress),
    Notice(NoticeRequest),
    Secure(SecureState),
    SessionExited(String),
    DismissNotice(String),
    DismissTransfer(String),
    Facts(hud::Facts),
    CursorEnter,
    CursorReturn,
    Blocked(String),
    Destroyed(Which),
    OpenFailed(Which),
    Tick,
}

#[derive(Debug, PartialEq)]
enum Action {
    Bar(Win<()>),
    /// The bar changed: tell its window.
    Send,
    Hud(Win<hud::Kind>),
}

#[derive(Default)]
struct Overlay {
    bar: Bar,
    bar_window: Slot<()>,
    hud: Hud,
    hud_window: Slot<hud::Kind>,
}

impl<K: Clone + PartialEq> Slot<K> {
    /// Make the window match `want`. A window of another kind goes first.
    fn sync(&mut self, want: Option<K>) -> Option<Win<K>> {
        match (&*self, want) {
            (Slot::Empty, Some(want)) => {
                *self = Slot::Open(want.clone());
                Some(Win::Open(want))
            }
            (Slot::Open(open), want) if want.as_ref() != Some(open) => {
                *self = Slot::Closing;
                Some(Win::Close)
            }
            _ => None,
        }
    }

    /// Closed by someone else: it stays closed until the next change.
    fn destroyed(&mut self, want: Option<K>) -> Option<Win<K>> {
        match std::mem::replace(self, Slot::Empty) {
            Slot::Closing => self.sync(want),
            _ => None,
        }
    }
}

impl Overlay {
    /// Take one input and say what to do. A window is looked at only when what it should
    /// show changed, so a failed open is not tried again and again.
    fn step(&mut self, input: Input, now: u64) -> Vec<Action> {
        let bar = self.bar.clone();
        let wanted = self.hud.wanted();
        let mut gone = None;
        self.bar.expire(now);
        self.hud.expire(now);
        match input {
            Input::Progress(p) => self.bar.progress(p, now),
            Input::Notice(request) => self.bar.set_notice(request, now),
            Input::Secure(state) => self.bar.secure_state(&state),
            Input::SessionExited(serial) => self.bar.session_exited(&serial),
            Input::DismissNotice(id) => self.bar.dismiss_notice(&id),
            Input::DismissTransfer(id) => self.bar.dismiss_transfer(&id),
            Input::Facts(facts) => self.hud.update(facts, now),
            Input::CursorEnter => self.hud.cursor_enter(now),
            Input::CursorReturn => self.hud.cursor_return(now),
            Input::Blocked(name) => self.hud.blocked(&name, now),
            Input::OpenFailed(Which::Bar) => self.bar_window = Slot::Empty,
            Input::OpenFailed(Which::Hud) => self.hud_window = Slot::Empty,
            Input::Destroyed(which) => gone = Some(which),
            Input::Tick => {}
        }
        // A condition that cleared after the notice's time takes the notice at once.
        self.bar.expire(now);

        let mut actions = Vec::new();
        let content = (!self.bar.is_empty()).then_some(());
        if self.bar != bar {
            actions.push(Action::Send);
            actions.extend(self.bar_window.sync(content).map(Action::Bar));
        }
        if self.hud.wanted() != wanted {
            actions.extend(self.hud_window.sync(self.hud.wanted()).map(Action::Hud));
        }
        match gone {
            Some(Which::Bar) => actions.extend(self.bar_window.destroyed(content).map(Action::Bar)),
            Some(Which::Hud) => {
                let want = self.hud.wanted();
                actions.extend(self.hud_window.destroyed(want).map(Action::Hud));
            }
            None => {}
        }
        actions
    }

    fn next_deadline(&self) -> Option<u64> {
        let (bar, hud) = (self.bar.next_deadline(), self.hud.next_deadline());
        bar.into_iter().chain(hud).min()
    }
}

/// What a listener or a command posts to the owner task.
enum Msg {
    Input(Input),
    /// The link or its settings changed.
    Resync,
    Cursor {
        entered: bool,
    },
    LeapBlocked,
}

pub struct Handle {
    tx: UnboundedSender<Msg>,
    /// The bar as last sent, for a window that has just loaded.
    bar: Mutex<Bar>,
}

#[tauri::command]
pub fn overlay_bar_state(handle: State<'_, Handle>) -> Bar {
    handle.bar.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

#[tauri::command]
pub fn overlay_bar_dismiss_notice(id: String, handle: State<'_, Handle>) {
    let _ = handle.tx.send(Msg::Input(Input::DismissNotice(id)));
}

#[tauri::command]
pub fn overlay_bar_dismiss_transfer(id: String, handle: State<'_, Handle>) {
    let _ = handle.tx.send(Msg::Input(Input::DismissTransfer(id)));
}

/// A listener may run on the sender's thread, a hook thread among them: it only posts.
fn post(
    app: &AppHandle,
    tx: &UnboundedSender<Msg>,
    event: &str,
    message: impl Fn(&str) -> Option<Msg> + Send + 'static,
) {
    let tx = tx.clone();
    app.listen_any(event, move |e| {
        if let Some(message) = message(e.payload()) {
            let _ = tx.send(message);
        }
    });
}

fn parse<T: serde::de::DeserializeOwned>(payload: &str) -> Option<T> {
    serde_json::from_str(payload).ok()
}

#[derive(serde::Deserialize)]
struct Exited {
    serial: String,
}

pub fn start(app: &AppHandle) {
    let (tx, rx) = unbounded_channel();
    app.manage(Handle {
        tx: tx.clone(),
        bar: Mutex::default(),
    });
    post(app, &tx, "kvm-transfer-progress", |p| {
        parse(p).map(|p| Msg::Input(Input::Progress(p)))
    });
    post(app, &tx, "kvm-continuity-notice", |p| {
        parse(p).map(|n| Msg::Input(Input::Notice(n)))
    });
    post(app, &tx, "secure-state", |p| {
        parse(p).map(|s| Msg::Input(Input::Secure(s)))
    });
    post(app, &tx, "session-exited", |p| {
        parse::<Exited>(p).map(|e| Msg::Input(Input::SessionExited(e.serial)))
    });
    post(app, &tx, "kvm-cursor-enter", |_| {
        Some(Msg::Cursor { entered: true })
    });
    post(app, &tx, "kvm-cursor-return", |_| {
        Some(Msg::Cursor { entered: false })
    });
    post(app, &tx, "kvm-leap-blocked", |_| Some(Msg::LeapBlocked));
    for event in ["kvm-state", "kvm-peer-connected", "kvm-peer-disconnected"] {
        post(app, &tx, event, |_| Some(Msg::Resync));
    }
    tauri::async_runtime::spawn(run(app.clone(), tx, rx));
}

/// The facts for the badge as they are now, and the name of the other PC.
fn read_facts(app: &AppHandle) -> (hud::Facts, Option<String>) {
    let cursor = {
        let state = app.state::<AppState>();
        let kvm = state.kvm.lock().unwrap_or_else(|e| e.into_inner());
        cursor_facts(&kvm)
    };
    let settings = app
        .state::<PrefsState>()
        .with(app, |s| s.prefs().map(|p| p.settings.clone()))
        .ok()
        .flatten()
        .unwrap_or_default();
    let facts = hud::Facts {
        on: settings.indicator_hud,
        corner: settings.indicator_hud_corner,
        linked: cursor.linked,
        controller: cursor.controller,
        trapped: cursor.trapped,
        receiver_entered: cursor.receiver_entered,
    };
    (facts, cursor.peer_name)
}

/// The one owner of the overlay state.
async fn run(app: AppHandle, tx: UnboundedSender<Msg>, mut rx: UnboundedReceiver<Msg>) {
    let started = Instant::now();
    let now = || started.elapsed().as_millis() as u64;
    let mut overlay = Overlay::default();
    loop {
        let message = match overlay.next_deadline() {
            Some(at) => {
                let wait = Duration::from_millis(at.saturating_sub(now()));
                match tokio::time::timeout(wait, rx.recv()).await {
                    Ok(message) => message,
                    Err(_) => Some(Msg::Input(Input::Tick)),
                }
            }
            None => rx.recv().await,
        };
        let Some(message) = message else {
            return;
        };
        let mut inputs = std::collections::VecDeque::new();
        match message {
            Msg::Input(input) => inputs.push_back(input),
            Msg::Resync => inputs.push_back(Input::Facts(read_facts(&app).0)),
            Msg::Cursor { entered } => {
                inputs.push_back(Input::Facts(read_facts(&app).0));
                inputs.push_back(if entered {
                    Input::CursorEnter
                } else {
                    Input::CursorReturn
                });
            }
            Msg::LeapBlocked => {
                let name = read_facts(&app).1;
                inputs.push_back(Input::Blocked(name.unwrap_or_else(|| "Linked PC".into())));
            }
        }
        while let Some(input) = inputs.pop_front() {
            for action in overlay.step(input, now()) {
                let follow_up = match action {
                    Action::Send => {
                        let handle = app.state::<Handle>();
                        *handle.bar.lock().unwrap_or_else(|e| e.into_inner()) = overlay.bar.clone();
                        let _ = app.emit("overlay-bar", &overlay.bar);
                        None
                    }
                    Action::Bar(Win::Open(())) => open_bar(&app, &tx),
                    Action::Bar(Win::Close) => close(&app, BAR_LABEL, Which::Bar),
                    Action::Hud(Win::Open(kind)) => {
                        open_hud(&app, &tx, &kind, &overlay.hud.facts().corner)
                    }
                    Action::Hud(Win::Close) => close(&app, HUD_LABEL, Which::Hud),
                };
                inputs.extend(follow_up);
            }
        }
    }
}

/// The work area of the primary monitor.
fn work_area(app: &AppHandle) -> Area {
    match app.primary_monitor() {
        Ok(Some(m)) => {
            let area = m.work_area();
            hud::logical(
                (area.position.x, area.position.y),
                (area.size.width, area.size.height),
                m.scale_factor(),
            )
        }
        _ => hud::logical((0, 0), (1920, 1080), 1.0),
    }
}

/// Open a small window that stays on top and takes no focus. Only from the owner task:
/// building on a hook thread or in a synchronous command deadlocks on Windows.
fn open(
    app: &AppHandle,
    tx: &UnboundedSender<Msg>,
    (label, which): (&'static str, Which),
    title: &str,
    url: String,
    (size, position): ((f64, f64), (f64, f64)),
) -> Option<tauri::WebviewWindow> {
    let built = WebviewWindowBuilder::new(app, label, WebviewUrl::App(url.into()))
        .title(title)
        .inner_size(size.0, size.1)
        .position(position.0, position.1)
        .resizable(false)
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .transparent(true)
        .shadow(false)
        .focused(false)
        .build();
    let window = match built {
        Ok(window) => window,
        Err(e) => {
            eprintln!("[overlay] {label} could not be opened: {e}");
            return None;
        }
    };
    let (app, tx) = (app.clone(), tx.clone());
    window.on_window_event(move |event| {
        if !matches!(event, WindowEvent::Destroyed) {
            return;
        }
        let (app, tx, which) = (app.clone(), tx.clone(), which.clone());
        tauri::async_runtime::spawn(async move {
            // The next one can be built only once the label is free.
            for _ in 0..50 {
                if app.get_webview_window(label).is_none() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            let _ = tx.send(Msg::Input(Input::Destroyed(which)));
        });
    });
    Some(window)
}

fn open_bar(app: &AppHandle, tx: &UnboundedSender<Msg>) -> Option<Input> {
    let position = hud::bar_position(work_area(app), hud::BAR_SIZE);
    let window = open(
        app,
        tx,
        (BAR_LABEL, Which::Bar),
        "AnyLeap Continuity Transfers",
        "index.html?kvm_transfer_bar=1".into(),
        (hud::BAR_SIZE, position),
    );
    window.is_none().then_some(Input::OpenFailed(Which::Bar))
}

fn open_hud(
    app: &AppHandle,
    tx: &UnboundedSender<Msg>,
    kind: &hud::Kind,
    corner: &str,
) -> Option<Input> {
    let (url, size) = match kind {
        hud::Kind::Badge { .. } => ("index.html?kvm_hud=1".to_string(), hud::BADGE_SIZE),
        hud::Kind::Notice(words) => (hud::notice_url(words), hud::NOTICE_SIZE),
    };
    let position = hud::hud_position(work_area(app), corner, size);
    let window = open(
        app,
        tx,
        (HUD_LABEL, Which::Hud),
        "AnyLeap KVM HUD",
        url,
        (size, position),
    );
    let Some(window) = window else {
        return Some(Input::OpenFailed(Which::Hud));
    };
    let _ = window.set_ignore_cursor_events(true);
    debug_log::note(|| "HUD_CREATE".to_string());
    None
}

fn close(app: &AppHandle, label: &str, which: Which) -> Option<Input> {
    let Some(window) = app.get_webview_window(label) else {
        return Some(Input::Destroyed(which));
    };
    if let Err(e) = window.destroy() {
        // No event will come: the next open finds out whether the label is free.
        eprintln!("[overlay] {label} could not be closed: {e}");
        return Some(Input::Destroyed(which));
    }
    if label == HUD_LABEL {
        debug_log::note(|| "HUD_CLOSE".to_string());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, state: bar::Status) -> Input {
        Input::Progress(Progress {
            id: id.into(),
            kind: "clip".into(),
            state: Some(state),
            ..Default::default()
        })
    }

    fn running(id: &str) -> Input {
        row(id, bar::Status::Active)
    }

    const OPEN: Action = Action::Bar(Win::Open(()));
    const CLOSE: Action = Action::Bar(Win::Close);

    #[test]
    fn content_opens_the_bar_once_and_every_change_is_sent() {
        let mut o = Overlay::default();
        assert_eq!(o.step(running("a"), 0), [Action::Send, OPEN]);
        assert_eq!(o.step(running("b"), 10), [Action::Send]);
        assert_eq!(o.step(running("b"), 20), []);
    }

    #[test]
    fn the_bar_closes_when_the_content_is_gone_before_the_window_has_rendered() {
        let mut o = Overlay::default();
        o.step(row("a", bar::Status::Done), 0);
        assert_eq!(o.step(Input::Tick, 1500), [Action::Send, CLOSE]);
        assert_eq!(o.step(Input::Destroyed(Which::Bar), 1501), []);

        let notice = NoticeRequest {
            text: "Done".into(),
            ..Default::default()
        };
        o.step(Input::Notice(notice), 2000);
        assert_eq!(
            o.step(Input::DismissNotice("notice-2000".into()), 2001),
            [Action::Send, CLOSE]
        );
    }

    #[test]
    fn a_transfer_that_starts_while_the_bar_closes_is_shown() {
        let mut o = Overlay::default();
        o.step(running("a"), 0);
        o.step(Input::DismissTransfer("a".into()), 1);
        assert_eq!(o.step(running("b"), 2), [Action::Send]);
        assert_eq!(o.step(Input::Destroyed(Which::Bar), 3), [OPEN]);
    }

    #[test]
    fn a_failed_open_is_tried_with_the_next_change_only() {
        let mut o = Overlay::default();
        o.step(running("a"), 0);
        assert_eq!(o.step(Input::OpenFailed(Which::Bar), 1), []);
        assert_eq!(o.step(Input::Tick, 2), []);
        assert_eq!(o.step(running("b"), 3), [Action::Send, OPEN]);
    }

    #[test]
    fn a_bar_destroyed_by_someone_else_comes_back_with_the_next_change() {
        let mut o = Overlay::default();
        o.step(running("a"), 0);
        assert_eq!(o.step(Input::Destroyed(Which::Bar), 1), []);
        assert_eq!(o.step(running("b"), 2), [Action::Send, OPEN]);
    }

    #[test]
    fn the_notice_replaces_the_badge_after_the_badge_is_gone() {
        let mut o = Overlay::default();
        let facts = hud::Facts {
            on: true,
            corner: "top-right".into(),
            linked: true,
            controller: true,
            ..Default::default()
        };
        let shown = o.step(Input::Facts(facts), 0);
        assert!(matches!(
            shown[..],
            [Action::Hud(Win::Open(hud::Kind::Badge { .. }))]
        ));
        assert_eq!(
            o.step(Input::Blocked("Laptop".into()), 100),
            [Action::Hud(Win::Close)]
        );
        let next = o.step(Input::Destroyed(Which::Hud), 101);
        assert!(matches!(
            next[..],
            [Action::Hud(Win::Open(hud::Kind::Notice(_)))]
        ));
        assert_eq!(o.step(Input::Tick, 4100), [Action::Hud(Win::Close)]);
        assert_eq!(o.step(Input::Destroyed(Which::Hud), 4101), []);
    }

    #[test]
    fn a_session_end_and_a_secure_state_reach_the_notice() {
        let mut o = Overlay::default();
        let request: NoticeRequest =
            serde_json::from_str(r#"{"text":"t","condition":{"serial":"DEV1","kind":"secure"}}"#)
                .unwrap();
        o.step(Input::Notice(request.clone()), 0);
        assert_eq!(o.step(Input::Tick, 9000), []);
        assert_eq!(
            o.step(Input::SessionExited("DEV1".into()), 9001),
            [Action::Send, CLOSE]
        );

        o.step(Input::Destroyed(Which::Bar), 9002);
        o.step(Input::Notice(request), 10_000);
        let cleared = SecureState {
            serial: "DEV1".into(),
            secure_focused: false,
            keyguard_showing: false,
            focused_display_id: None,
        };
        o.step(Input::Secure(cleared), 10_001);
        assert_eq!(o.step(Input::Tick, 14_000), [Action::Send, CLOSE]);
    }
}
