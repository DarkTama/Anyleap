//! The screen of a phone over the link (SPEC-43): one session per phone for the window that
//! shows it. It asks the phone, passes the packets to the window, sends back what the
//! window's decoder has taken, and asks again after a lost stream. A phone with a phone
//! helper (SPEC-45) is asked for the screen through it, which needs no question of Android's.
//! If the phone lets this PC control it, the window's input goes back on the same stream.
//!
//! On the channel: JSON `{"state", "why"}` for what happens, raw `[pts_flags][Annex-B]` for a
//! packet. `why` of `live` is `control` when the phone takes input. Logs carry states only,
//! never input.
use super::server::{LinkServer, VideoRefusal, VideoStream, RETRY_SECS};
use anyleap_proto::video::{read_packet, Receipts, ScreenInput, ScreenWant, MIRROR_PROTO};
use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::async_runtime::JoinHandle;
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};
use tokio::io::AsyncRead;
use tokio::sync::oneshot;
use tokio::time::{sleep, timeout_at, Instant};

pub(crate) const WANT: ScreenWant = ScreenWant {
    max_side: 1600,
    fps: 60,
    bit_rate: 8_000_000,
};
/// No retry starts, or keeps waiting, later than this after the loss: the phone still has
/// the session then, so a retry never puts a new question on it.
const GIVE_UP: Duration = Duration::from_secs(55);

/// A window that takes nothing of what it was given for this long is taken for dead: the phone
/// keeps its screen on for it. Long, because the timers of a hidden window can be a minute late.
const PATIENCE: Duration = Duration::from_secs(90);

const STUCK: &str = "The window stopped taking pictures, so the phone no longer shows its screen.";
const STOPPED: &str =
    "The screen is no longer shared. It was stopped on the phone, or the phone was locked.";
const HELPER_STOPPED: &str =
    "The screen is no longer shared. It was stopped on the phone, or the phone helper stopped.";
const LOST: &str = "The connection to the phone was lost. Check that it is on the same Wi-Fi as this PC, then ask again.";

/// `helper`: the phone was asked through its helper, where Android asks nothing.
fn refusal_text(why: VideoRefusal, helper: bool) -> &'static str {
    match why {
        VideoRefusal::Declined if helper => "It was declined on the phone. To see the screen, ask again and tap Show screen on the phone.",
        VideoRefusal::NobodyTapped if helper => "Nobody answered on the phone in time. Ask again, then tap the notification on the phone.",
        VideoRefusal::NoHelper => "The phone helper is not running. Open AnyLeap Companion on the phone, then ask again.",
        VideoRefusal::TooOld => "Update the Companion on the phone to see its screen.",
        VideoRefusal::Offline => "The phone is not connected. Open AnyLeap Companion on the phone and check that it is on the same Wi-Fi as this PC.",
        VideoRefusal::Declined => "It was declined on the phone. To see the screen, ask again, tap Show screen on the phone and agree to Android's question.",
        VideoRefusal::NobodyTapped => "Nobody answered on the phone in time. Ask again, then tap the notification on the phone and agree to Android's question.",
        VideoRefusal::Busy => "Another computer is seeing this phone's screen. Stop it there, then ask again.",
        VideoRefusal::ControlRefused => "The phone did not allow it. It may have been stopped there, or its notifications are off. Check on the phone, then ask again.",
        VideoRefusal::Failed => "The phone could not show its screen. Open AnyLeap Companion on the phone, then ask again.",
    }
}

/// Where the window's channel goes.
pub(crate) type Sink = Arc<dyn Fn(InvokeResponseBody) + Send + Sync>;
/// The link's server, looked up anew for each try: pairing restarts it.
pub(crate) type Lookup = Arc<dyn Fn() -> Option<Arc<LinkServer>> + Send + Sync>;

fn tell(sink: &Sink, state: &str, why: Option<&str>) {
    let json = serde_json::json!({ "state": state, "why": why }).to_string();
    sink(InvokeResponseBody::Json(json));
}

/// How one stream ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Played {
    Clean,
    Lost { pictures: bool },
}

/// Passes the packets on until the stream ends. However long nothing comes: a phone with
/// its screen off sends nothing, and only the end of the stream or the link is a loss.
/// `given` hears the `pts` of each picture.
pub(crate) async fn play<R: AsyncRead + Unpin>(
    mut recv: R,
    sink: &Sink,
    given: impl Fn(u64),
) -> Played {
    let mut pictures = false;
    loop {
        match read_packet(&mut recv).await {
            Ok(Some(packet)) => {
                if !packet.config {
                    pictures = true;
                    given(packet.pts_us);
                }
                let mut out = packet.pts_flags().to_be_bytes().to_vec();
                out.extend(packet.payload);
                sink(InvokeResponseBody::Raw(out));
            }
            Ok(None) => return Played::Clean,
            Err(_) => return Played::Lost { pictures },
        }
    }
}

/// The states of one window's session, from the question to its final end. `open` asks the
/// phone, told whether the PC asks again by itself; `play` runs the stream it gave. `helper`
/// is set by `open` when the phone is asked through its helper.
pub(crate) async fn session<S, O, OF, P, PF>(
    sink: &Sink,
    helper: &AtomicBool,
    mut open: O,
    mut play: P,
) where
    O: FnMut(bool) -> OF,
    OF: Future<Output = Result<S, VideoRefusal>>,
    P: FnMut(S) -> PF,
    PF: Future<Output = Played>,
{
    let refused = |why| refusal_text(why, helper.load(Ordering::Acquire));
    tell(sink, "asking", None);
    let mut stream = match open(false).await {
        Ok(stream) => stream,
        Err(why) => return tell(sink, "ended", Some(refused(why))),
    };
    // Since the first loss that no stream has made good: the deadline and the waits left.
    let mut retry = None;
    loop {
        tell(sink, "live", None);
        let started = Instant::now();
        let Played::Lost { pictures } = play(stream).await else {
            let text = if helper.load(Ordering::Acquire) {
                HELPER_STOPPED
            } else {
                STOPPED
            };
            return tell(sink, "ended", Some(text));
        };
        tell(sink, "lost", None);
        if pictures || started.elapsed() >= GIVE_UP {
            retry = None;
        }
        let (deadline, waits) =
            retry.get_or_insert_with(|| (Instant::now() + GIVE_UP, RETRY_SECS.iter()));
        stream = loop {
            let Some(&secs) = waits.next() else {
                return tell(sink, "ended", Some(LOST));
            };
            let at = Instant::now() + Duration::from_secs(secs);
            if at >= *deadline {
                return tell(sink, "ended", Some(LOST));
            }
            sleep(at - Instant::now()).await;
            match timeout_at(*deadline, open(true)).await {
                Ok(Ok(stream)) => break stream,
                // A helper that is away for a moment is waited for like the link.
                Ok(Err(VideoRefusal::Offline | VideoRefusal::NoHelper)) => {}
                // Given up here or by `open`: the link is what failed.
                Err(_) | Ok(Err(VideoRefusal::NobodyTapped)) => {
                    return tell(sink, "ended", Some(LOST))
                }
                Ok(Err(why)) => return tell(sink, "ended", Some(refused(why))),
            }
        };
    }
}

/// Asks for the screen: through the helper for a phone that knows that way, and Android's
/// way at once for one that has no helper for it. A retry takes the way of the request it
/// repeats. The window is told which question waits on the phone.
async fn open_way(
    server: &LinkServer,
    device_id: &str,
    retry: bool,
    helper: &AtomicBool,
    sink: &Sink,
) -> Result<VideoStream, VideoRefusal> {
    // With the permission the phone asks nothing.
    let allowed = || {
        server
            .control(device_id)
            .is_some_and(|c| c.allowed && c.helper)
    };
    if !retry && server.speaks(device_id, MIRROR_PROTO).is_ok() {
        helper.store(true, Ordering::Release);
        let how = if allowed() { "control" } else { "helper" };
        tell(sink, "asking", Some(how));
    }
    if helper.load(Ordering::Acquire) {
        match server.open_mirror(device_id, WANT, retry).await {
            Err(VideoRefusal::NoHelper) if !retry => {
                helper.store(false, Ordering::Release);
                tell(sink, "asking", None);
            }
            Err(VideoRefusal::Declined) if allowed() => return Err(VideoRefusal::ControlRefused),
            other => return other,
        }
    }
    server.open_screen(device_id, WANT, retry).await
}

/// The PC's half of the running stream, for the window's `screen_taken` and `screen_input`,
/// and whether the phone takes input on it.
type Slot = Arc<Mutex<Option<(Receipts, bool)>>>;

/// Whether the window takes the pictures it is given.
#[derive(Default)]
struct Behind {
    given: u64,
    /// Since when something waits, or since the last sign of life.
    since: Option<Instant>,
}

impl Behind {
    fn given(&mut self, pts_us: u64) {
        self.given = pts_us;
        self.since.get_or_insert_with(Instant::now);
    }

    fn taken(&mut self, pts_us: u64) {
        self.since = (pts_us < self.given).then(Instant::now);
    }
}

struct Entry {
    /// `true` tells the phone; dropping it, or `false`, only lets go of the stream.
    stop: Option<oneshot::Sender<bool>>,
    task: Option<JoinHandle<()>>,
    receipts: Slot,
    behind: Arc<Mutex<Behind>>,
}

/// The sessions, one per phone.
pub struct Screens {
    all: Mutex<HashMap<String, Entry>>,
    patience: Duration,
}

impl Default for Screens {
    fn default() -> Self {
        Self::with_patience(PATIENCE)
    }
}

impl Screens {
    pub(crate) fn with_patience(patience: Duration) -> Self {
        Self {
            all: Mutex::default(),
            patience,
        }
    }

    /// Starts a session, in place of a running one for this phone. The phone keeps that one
    /// open for a moment, so the new request puts no question on it.
    pub(crate) fn start(&self, device_id: &str, lookup: Lookup, sink: Sink) {
        let mut all = self.all.lock().unwrap();
        let before = all.remove(device_id).and_then(|mut old| {
            // One that `stop` ended has no sender left, and may still be telling the phone.
            if let Some(stop) = old.stop.take() {
                let _ = stop.send(false);
            }
            old.task.take()
        });
        let (stop, stopped) = oneshot::channel();
        let receipts = Slot::default();
        let behind = Arc::new(Mutex::new(Behind::default()));
        let entry = Entry {
            stop: Some(stop),
            receipts: receipts.clone(),
            behind: behind.clone(),
            task: Some(tauri::async_runtime::spawn(run(
                device_id.to_string(),
                lookup,
                sink,
                (receipts, behind, self.patience),
                stopped,
                before,
            ))),
        };
        all.insert(device_id.to_string(), entry);
    }

    /// The `pts` of the newest picture the window's decoder has taken. Never waits.
    pub(crate) fn taken(&self, device_id: &str, pts_us: u64) {
        let all = self.all.lock().unwrap();
        if let Some(entry) = all.get(device_id) {
            entry.behind.lock().unwrap().taken(pts_us);
            if let Some((receipts, _)) = entry.receipts.lock().unwrap().as_ref() {
                receipts.note(pts_us);
            }
        }
    }

    /// One input of the window, for a stream the phone takes input on. Never waits.
    pub(crate) fn input(&self, device_id: &str, input: ScreenInput) {
        let all = self.all.lock().unwrap();
        if let Some(entry) = all.get(device_id) {
            if let Some((receipts, true)) = entry.receipts.lock().unwrap().as_ref() {
                receipts.input(input);
            }
        }
    }

    /// The user stopped or closed the window.
    pub(crate) fn stop(&self, device_id: &str) {
        let mut all = self.all.lock().unwrap();
        if let Some(stop) = all.get_mut(device_id).and_then(|e| e.stop.take()) {
            let _ = stop.send(true);
        }
    }

    /// Ends all and waits until the phones have been told.
    pub(crate) async fn stop_all(&self) {
        let tasks: Vec<_> = {
            let mut all = self.all.lock().unwrap();
            all.values_mut()
                .filter_map(|entry| {
                    if let Some(stop) = entry.stop.take() {
                        let _ = stop.send(true);
                    }
                    entry.task.take()
                })
                .collect()
        };
        for task in tasks {
            let _ = task.await;
        }
    }
}

/// Ends when the window has taken nothing for `patience` although something waits.
async fn hung(behind: &Mutex<Behind>, patience: Duration) {
    loop {
        sleep(patience / 10).await;
        let since = behind.lock().unwrap().since;
        if since.is_some_and(|s| s.elapsed() >= patience) {
            return;
        }
    }
}

async fn run(
    device_id: String,
    lookup: Lookup,
    sink: Sink,
    (receipts, behind, patience): (Slot, Arc<Mutex<Behind>>, Duration),
    stopped: oneshot::Receiver<bool>,
    before: Option<JoinHandle<()>>,
) {
    // A `ScreenEnd` still on its way must not end what is asked for now.
    if let Some(before) = before {
        let _ = before.await;
    }
    // The phone has a session for this PC that only `ScreenEnd` or its own wait ends.
    let held = AtomicBool::new(false);
    let helper = AtomicBool::new(false);
    let tell_phone = {
        let open = |retry: bool| {
            let (lookup, device_id, held) = (&lookup, &device_id, &held);
            let (helper, sink) = (&helper, &sink);
            async move {
                let server = lookup().ok_or(VideoRefusal::Offline)?;
                let stream = open_way(&server, device_id, retry, helper, sink).await?;
                held.store(true, Ordering::Release);
                Ok(stream)
            }
        };
        let play_stream = |stream: VideoStream| async {
            // Whole: a field that is copied would only be borrowed.
            let stream = stream;
            let VideoStream {
                send,
                recv,
                permit,
                control,
                ..
            } = stream;
            let _permit = permit;
            *receipts.lock().unwrap() = Some((Receipts::new(send), control));
            if control {
                tell(&sink, "live", Some("control"));
            }
            let given = |pts| behind.lock().unwrap().given(pts);
            let played = play(recv, &sink, given).await;
            *receipts.lock().unwrap() = None;
            *behind.lock().unwrap() = Behind::default();
            if played == Played::Clean {
                held.store(false, Ordering::Release);
            }
            played
        };
        let session = session(&sink, &helper, open, play_stream);
        tokio::pin!(session);
        tokio::select! {
            _ = &mut session => false,
            end = stopped => end.unwrap_or(false),
            _ = hung(&behind, patience) => {
                tell(&sink, "ended", Some(STUCK));
                true
            }
        }
        // The stream is dropped here, which the phone sees at once.
    };
    receipts.lock().unwrap().take();
    if tell_phone && held.load(Ordering::Acquire) {
        if let Some(server) = lookup() {
            server.end_screen(&device_id).await;
        }
    }
}

const WINDOW_PREFIX: &str = "screen-";

/// Opens the window that shows this phone's screen, or brings it to the front. Async, so
/// that building the window does not block the main thread.
#[tauri::command]
pub async fn screen_open(app: AppHandle, device_id: String) -> Result<(), String> {
    let link = super::state(&app)?;
    let phone = link
        .phones()
        .into_iter()
        .find(|p| p.phone.device_id == device_id)
        .ok_or("This phone is not paired")?
        .phone;
    let label = format!("{WINDOW_PREFIX}{device_id}");
    if let Some(window) = app.get_webview_window(&label) {
        let _ = window.unminimize();
        let _ = window.show();
        return window.set_focus().map_err(|e| e.to_string());
    }
    let url = format!(
        "index.html?screen={}&name={}",
        crate::session_windows::encode(&device_id),
        crate::session_windows::encode(&phone.name)
    );
    WebviewWindowBuilder::new(&app, &label, WebviewUrl::App(url.into()))
        .title(format!("AnyLeap Screen \u{2014} {}", phone.name))
        .inner_size(420.0, 860.0)
        .resizable(true)
        .build()
        .map(|_| ())
        .map_err(|e| format!("The window could not be opened: {e}"))
}

#[tauri::command]
pub fn screen_start(app: AppHandle, device_id: String, channel: Channel<InvokeResponseBody>) {
    let lookup: Lookup = {
        let app = app.clone();
        Arc::new(move || super::state(&app).ok()?.server())
    };
    let sink: Sink = Arc::new(move |body| {
        // Fails only when the window is gone, which ends the session by itself.
        let _ = channel.send(body);
    });
    app.state::<Screens>().start(&device_id, lookup, sink);
}

#[tauri::command]
pub fn screen_taken(app: AppHandle, device_id: String, pts: u64) {
    app.state::<Screens>().taken(&device_id, pts);
}

/// Not async: two of these must not pass each other.
#[tauri::command]
pub fn screen_input(app: AppHandle, device_id: String, input: ScreenInput) {
    app.state::<Screens>().input(&device_id, input);
}

#[tauri::command]
pub fn screen_stop(app: AppHandle, device_id: String) {
    app.state::<Screens>().stop(&device_id);
}

/// The window is gone, closed or not: its session ends.
pub(crate) fn window_destroyed(app: &AppHandle, label: &str) {
    if let Some(device_id) = label.strip_prefix(WINDOW_PREFIX) {
        app.state::<Screens>().stop(device_id);
    }
}

/// Called once when the app exits, while the link is still up.
pub fn on_app_exit(app: &AppHandle) {
    tauri::async_runtime::block_on(app.state::<Screens>().stop_all());
}
