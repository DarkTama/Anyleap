//! The screen of a phone over the link (SPEC-43): one session per phone for the window that
//! shows it. It asks the phone, passes the packets to the window, sends back what the
//! window's decoder has taken, and asks again after a lost stream. A phone with a phone
//! helper (SPEC-45) is asked for the screen through it, which needs no question of Android's.
//! If the phone lets this PC control it, the window's input goes back on the same stream.
//!
//! A Flex (SPEC-45 §8) is a session of the same kind, of its own window and beside a screen
//! one: the phone makes a display for it, whose size follows the window.
//!
//! On the channel: JSON `{"state", "why"}` for what happens, raw `[pts_flags][Annex-B]` for a
//! packet. `why` of `live` is `control` when the phone takes input. Logs carry states only,
//! never input.
use super::server::{LinkServer, VideoRefusal, VideoStream, RETRY_SECS};
use crate::flex_orientation::OrientationTracker;
use anyleap_proto::video::{
    read_packet, FlexWant, MirrorSettings, Receipts, ScreenInput, ScreenWant, FLEX_SIDE,
    MIRROR_PROTO,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::async_runtime::JoinHandle;
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};
use tokio::io::AsyncRead;
use tokio::sync::{oneshot, watch};
use tokio::time::{sleep, timeout, timeout_at, Instant};

/// What the window asks for: a picture that fits its place on screen, at the quality the Mirror
/// preset starts with. The main display at a larger size sends more than eight megabits carry
/// during a transition, so its pictures wait behind the link; a Flex display is sized the same
/// way and stays smooth.
pub(crate) const WANT: ScreenWant = ScreenWant {
    max_side: 1280,
    fps: 60,
    bit_rate: 8_000_000,
};

/// What a Mirror window's own settings ask for (SPEC-45): the picture and what the phone
/// does beside it. Every number is clamped to the bounds of `check_screen`, so a stored
/// setting never blocks a window.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
pub struct MirrorWire {
    #[serde(default)]
    pub max_side: u32,
    #[serde(default)]
    pub fps: u32,
    #[serde(default)]
    pub bit_rate: u32,
    #[serde(default)]
    pub stay_awake: bool,
    #[serde(default)]
    pub show_touches: bool,
    #[serde(default)]
    pub screen_off: bool,
}

/// One Mirror window asks the phone with this: its size and rate, and the phone-side flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MirrorRequest {
    pub want: ScreenWant,
    pub settings: MirrorSettings,
    /// The stored Mirror `audioBuffer` floor (ms) for the sound that comes with the picture.
    pub audio_buffer_ms: u32,
}

impl Default for MirrorRequest {
    fn default() -> Self {
        Self {
            want: WANT,
            settings: MirrorSettings::default(),
            audio_buffer_ms: anyleap_proto::audio::PHONE_TARGET_MIN_MS,
        }
    }
}

/// The request for a window's settings. A missing or 0 number takes the safe default (native
/// size at most 1920, 60 fps, 8 Mbit/s); anything out of range is clamped.
pub(crate) fn mirror_request(wire: MirrorWire) -> MirrorRequest {
    let max_side = if wire.max_side == 0 {
        1920
    } else {
        wire.max_side.clamp(640, 1920)
    };
    let fps = if wire.fps == 0 {
        60
    } else {
        wire.fps.clamp(1, 60)
    };
    let bit_rate = if wire.bit_rate == 0 {
        8_000_000
    } else {
        wire.bit_rate.clamp(500_000, 20_000_000)
    };
    MirrorRequest {
        want: ScreenWant {
            max_side,
            fps,
            bit_rate,
        },
        settings: MirrorSettings {
            stay_awake: wire.stay_awake,
            show_touches: wire.show_touches,
            screen_off: wire.screen_off,
        },
        audio_buffer_ms: anyleap_proto::audio::PHONE_TARGET_MIN_MS,
    }
}
/// No retry starts, or keeps waiting, later than this after the loss: the phone still has
/// the session then, so a retry never puts a new question on it.
const GIVE_UP: Duration = Duration::from_secs(55);
/// How long the direct TLS stream of a Mirror/Flex answer may take to arrive (SPEC-52).
const DIRECT_STREAM_WAIT: Duration = Duration::from_secs(5);

/// A window that takes nothing of what it was given for this long is taken for dead: the phone
/// keeps its screen on for it. Long, because the timers of a hidden window can be a minute late.
const PATIENCE: Duration = Duration::from_secs(90);

const STUCK: &str = "The window stopped taking pictures, so the phone no longer shows its screen.";
const STOPPED: &str =
    "The screen is no longer shared. It was stopped on the phone, or the phone was locked.";
const HELPER_STOPPED: &str =
    "The screen is no longer shared. It was stopped on the phone, or the phone helper stopped.";
const FLEX_STOPPED: &str =
    "Flex has ended. It was stopped on the phone, or the phone helper stopped.";
const LOST: &str = "The connection to the phone was lost. Check that it is on the same Wi-Fi as this PC, then ask again.";

fn flex_refusal_text(why: VideoRefusal) -> &'static str {
    match why {
        VideoRefusal::NoHelper => "The phone helper is not running. Open AnyLeap Companion on the phone, then ask again.",
        VideoRefusal::TooOld => "Update the Companion on the phone to use Flex without debugging.",
        VideoRefusal::Offline => "The phone is not connected. Open AnyLeap Companion on the phone and check that it is on the same Wi-Fi as this PC.",
        VideoRefusal::Declined | VideoRefusal::ControlRefused => "The phone did not allow it. Check that May control this phone is on for this PC and that the Companion may show notifications, then ask again.",
        VideoRefusal::NobodyTapped => "The phone did not answer. Open AnyLeap Companion on the phone, then ask again.",
        VideoRefusal::Busy => "Another computer uses Flex on this phone. Stop it there, then ask again.",
        VideoRefusal::Failed => "The phone could not start Flex. Open AnyLeap Companion on the phone, then ask again.",
    }
}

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

/// Counts, kilobytes and milliseconds of the screen stream received; never picture content.
struct ScreenDiag {
    kind: &'static str,
    window_at: std::time::Instant,
    last_pkt: Option<std::time::Instant>,
    pkts: u64,
    bytes: u64,
    key_frames: u64,
    max_gap_ms: u64,
}

impl ScreenDiag {
    fn new(kind: &'static str) -> Self {
        Self {
            kind,
            window_at: std::time::Instant::now(),
            last_pkt: None,
            pkts: 0,
            bytes: 0,
            key_frames: 0,
            max_gap_ms: 0,
        }
    }

    fn packet(&mut self, now: std::time::Instant, key: bool, bytes: u64) {
        if let Some(prev) = self.last_pkt {
            let gap_ms = now.saturating_duration_since(prev).as_millis() as u64;
            self.max_gap_ms = self.max_gap_ms.max(gap_ms);
        }
        self.last_pkt = Some(now);
        self.pkts += 1;
        self.bytes += bytes;
        if key {
            self.key_frames += 1;
        }
    }

    fn maybe_log(&mut self) {
        if !crate::kvm::debug_log::is_enabled() {
            return;
        }
        let now = std::time::Instant::now();
        if now.saturating_duration_since(self.window_at) < Duration::from_secs(1) {
            return;
        }
        self.window_at = now;
        let (kind, pkts, keys, kb, gap) = (
            self.kind,
            self.pkts,
            self.key_frames,
            self.bytes / 1024,
            self.max_gap_ms,
        );
        self.pkts = 0;
        self.bytes = 0;
        self.key_frames = 0;
        self.max_gap_ms = 0;
        crate::kvm::debug_log::note(|| {
            format!("SCREEN_RX_STATS kind={kind} pkts={pkts} keys={keys} kb={kb} max_gap_ms={gap}")
        });
    }
}

/// Passes the packets on until the stream ends. However long nothing comes: a phone with
/// its screen off sends nothing, and only the end of the stream or the link is a loss.
/// `given` hears the `pts` of each picture.
#[cfg(test)]
pub(crate) async fn play<R: AsyncRead + Unpin>(
    recv: R,
    sink: &Sink,
    given: impl Fn(u64),
) -> Played {
    play_kind(recv, sink, given, "mirror").await
}

async fn play_kind<R: AsyncRead + Unpin>(
    mut recv: R,
    sink: &Sink,
    given: impl Fn(u64),
    kind: &'static str,
) -> Played {
    let mut diag = ScreenDiag::new(kind);
    let mut pictures = false;
    loop {
        match read_packet(&mut recv).await {
            Ok(Some(packet)) => {
                if !packet.config {
                    pictures = true;
                    given(packet.pts_us);
                }
                if crate::kvm::debug_log::is_enabled() {
                    let now = std::time::Instant::now();
                    diag.packet(now, packet.key, packet.payload.len() as u64);
                    diag.maybe_log();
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
    flex: bool,
    helper: &AtomicBool,
    mut open: O,
    mut play: P,
) where
    O: FnMut(bool) -> OF,
    OF: Future<Output = Result<S, VideoRefusal>>,
    P: FnMut(S) -> PF,
    PF: Future<Output = Played>,
{
    let refused = |why| {
        if flex {
            flex_refusal_text(why)
        } else {
            refusal_text(why, helper.load(Ordering::Acquire))
        }
    };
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
            let text = if flex {
                FLEX_STOPPED
            } else if helper.load(Ordering::Acquire) {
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
    sound: bool,
    request: &MirrorRequest,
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
        match server
            .open_mirror_with(device_id, request.want, retry, sound, request.settings)
            .await
        {
            Err(VideoRefusal::NoHelper) if !retry => {
                helper.store(false, Ordering::Release);
                tell(sink, "asking", None);
            }
            Err(VideoRefusal::Declined) if allowed() => return Err(VideoRefusal::ControlRefused),
            other => return other,
        }
    }
    server.open_screen(device_id, request.want, retry).await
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

/// How far a Flex is, for what waits for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FlexShown {
    Asking,
    Live,
    Ended(String),
}

/// What one Flex has beside a screen session.
pub(crate) struct FlexState {
    /// Names it to the phone, which ignores another number.
    pub(crate) number: u32,
    /// What it is asked with. A resize changes the size, so that a later try starts with it.
    pub(crate) want: Mutex<FlexWant>,
    /// Follows a turn of the display; its times are from `born`.
    pub(crate) tracker: Mutex<OrientationTracker>,
    pub(crate) born: Instant,
    pub(crate) shown: watch::Sender<FlexShown>,
    /// What the taskbar and the load panel keep of it.
    pub(crate) seen: Mutex<super::flex_apps::Seen>,
}

impl FlexState {
    pub(crate) fn new(number: u32, want: FlexWant) -> Arc<Self> {
        Arc::new(Self {
            number,
            want: Mutex::new(want),
            tracker: Mutex::default(),
            born: Instant::now(),
            shown: watch::Sender::new(FlexShown::Asking),
            seen: Mutex::default(),
        })
    }

    pub(crate) fn resized(&self, width: u32, height: u32) {
        if FLEX_SIDE.contains(&width) && FLEX_SIDE.contains(&height) {
            let mut want = self.want.lock().unwrap();
            (want.width, want.height) = (width, height);
        }
    }

    /// What the window is told goes on: `live` and `ended` are kept.
    fn heard(&self, body: &InvokeResponseBody) {
        let InvokeResponseBody::Json(json) = body else {
            return;
        };
        let Ok(told) = serde_json::from_str::<serde_json::Value>(json) else {
            return;
        };
        let now = match told["state"].as_str() {
            Some("live") => FlexShown::Live,
            Some("ended") => {
                FlexShown::Ended(told["why"].as_str().unwrap_or(FLEX_STOPPED).to_string())
            }
            _ => FlexShown::Asking,
        };
        self.shown.send_replace(now);
    }
}

/// The window of a Flex through the phone helper, and the key of its session.
pub(crate) const FLEX_PREFIX: &str = "flexlink-";

pub(crate) fn flex_label(device_id: &str) -> String {
    format!("{FLEX_PREFIX}{device_id}")
}

/// Told when a helper Mirror or Flex window starts, stops or ends.
pub const HELPER_WINDOWS_EVENT: &str = "helper-windows-changed";

/// The phones with an open helper Mirror or Flex window, by device id.
#[derive(Serialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ActiveWindows {
    pub mirror: Vec<String>,
    pub flex: Vec<String>,
}

struct Entry {
    /// `true` tells the phone; dropping it, or `false`, only lets go of the stream.
    stop: Option<oneshot::Sender<bool>>,
    task: Option<JoinHandle<()>>,
    receipts: Slot,
    behind: Arc<Mutex<Behind>>,
    flex: Option<Arc<FlexState>>,
    /// This mirror asked the phone for its sound (SPEC-50).
    sound: bool,
    /// The window is open and its session has not stopped or ended.
    active: Arc<AtomicBool>,
}

/// Callback fired when open helper Mirror or Flex windows change.
pub type WindowsChanged = Arc<dyn Fn(ActiveWindows) + Send + Sync>;
type Entries = Arc<Mutex<HashMap<String, Entry>>>;
type ChangeSlot = Arc<Mutex<Option<WindowsChanged>>>;

/// The sessions: one screen per phone, keyed by its id, and one Flex, keyed by its window.
pub struct Screens {
    all: Entries,
    patience: Duration,
    /// Set once the app exists, to tell it when the open windows change.
    on_change: ChangeSlot,
}

impl Default for Screens {
    fn default() -> Self {
        Self::with_patience(PATIENCE)
    }
}

fn active_windows_of(all: &Mutex<HashMap<String, Entry>>) -> ActiveWindows {
    let all = all.lock().unwrap();
    let mut out = ActiveWindows::default();
    for (key, entry) in all.iter() {
        if !entry.active.load(Ordering::Acquire) {
            continue;
        }
        if let Some(device_id) = key.strip_prefix(FLEX_PREFIX) {
            out.flex.push(device_id.to_string());
        } else {
            out.mirror.push(key.clone());
        }
    }
    out.mirror.sort();
    out.flex.sort();
    out
}

fn notify_change(all: &Mutex<HashMap<String, Entry>>, on_change: &Mutex<Option<WindowsChanged>>) {
    let cb = on_change.lock().unwrap().clone();
    if let Some(cb) = cb {
        cb(active_windows_of(all));
    }
}

impl Screens {
    pub(crate) fn with_patience(patience: Duration) -> Self {
        Self {
            all: Arc::default(),
            patience,
            on_change: Arc::default(),
        }
    }

    /// Tells the app on `HELPER_WINDOWS_EVENT` when an open helper window changes.
    pub fn on_change(&self, cb: WindowsChanged) {
        *self.on_change.lock().unwrap() = Some(cb);
    }

    /// The phones with an open helper Mirror or Flex window, sorted by device id.
    pub(crate) fn active_windows(&self) -> ActiveWindows {
        active_windows_of(&self.all)
    }

    fn notify(&self) {
        notify_change(&self.all, &self.on_change);
    }

    /// Starts a session, in place of a running one for this phone. The phone keeps that one
    /// open for a moment, so the new request puts no question on it. Sound comes with it
    /// (SPEC-50) unless `sound` is false.
    #[cfg(test)]
    pub(crate) fn start(&self, device_id: &str, lookup: Lookup, sink: Sink) {
        self.start_with_sound(device_id, lookup, sink, false);
    }

    #[cfg(test)]
    pub(crate) fn start_with_sound(
        &self,
        device_id: &str,
        lookup: Lookup,
        sink: Sink,
        sound: bool,
    ) {
        self.start_mirror(device_id, lookup, sink, sound, MirrorRequest::default());
    }

    /// Starts a session with the settings of the Mirror window (SPEC-45): the picture size and
    /// rate, and the phone-side flags sent to a helper.
    pub(crate) fn start_mirror(
        &self,
        device_id: &str,
        lookup: Lookup,
        sink: Sink,
        sound: bool,
        request: MirrorRequest,
    ) {
        self.replace(
            device_id.to_string(),
            device_id,
            lookup,
            sink,
            None,
            sound,
            request,
        );
    }

    /// Whether a live mirror of this phone asked for its sound (SPEC-50).
    pub(crate) fn has_sound(&self, device_id: &str) -> bool {
        let all = self.all.lock().unwrap();
        all.get(device_id).is_some_and(|entry| {
            entry.sound && entry.receipts.lock().is_ok_and(|slot| slot.is_some())
        })
    }

    /// The same for the Flex of this phone, which runs beside its screen.
    pub(crate) fn start_flex(
        &self,
        device_id: &str,
        lookup: Lookup,
        sink: Sink,
        flex: Arc<FlexState>,
    ) {
        let heard = flex.clone();
        let sink: Sink = Arc::new(move |body| {
            heard.heard(&body);
            sink(body)
        });
        self.replace(
            flex_label(device_id),
            device_id,
            lookup,
            sink,
            Some(flex),
            false,
            MirrorRequest::default(),
        );
    }

    /// The Flex of this key, whether it runs or has ended.
    pub(crate) fn flex(&self, key: &str) -> Option<Arc<FlexState>> {
        self.all.lock().unwrap().get(key)?.flex.clone()
    }

    /// Forgets a session that has ended.
    pub(crate) fn forget(&self, key: &str) {
        self.all.lock().unwrap().remove(key);
    }

    #[allow(clippy::too_many_arguments)]
    fn replace(
        &self,
        key: String,
        device_id: &str,
        lookup: Lookup,
        sink: Sink,
        flex: Option<Arc<FlexState>>,
        sound: bool,
        request: MirrorRequest,
    ) {
        let mut all = self.all.lock().unwrap();
        let before = all.remove(&key).and_then(|mut old| {
            // One that `stop` ended has no sender left, and may still be telling the phone.
            if let Some(stop) = old.stop.take() {
                let _ = stop.send(false);
            }
            old.task.take()
        });
        let (stop, stopped) = oneshot::channel();
        let receipts = Slot::default();
        let behind = Arc::new(Mutex::new(Behind::default()));
        let active = Arc::new(AtomicBool::new(true));
        let run_active = Arc::clone(&active);
        let run_all = Arc::clone(&self.all);
        let run_on_change = Arc::clone(&self.on_change);
        let entry = Entry {
            stop: Some(stop),
            receipts: receipts.clone(),
            behind: behind.clone(),
            flex: flex.clone(),
            sound,
            active,
            task: Some(tauri::async_runtime::spawn(run(
                device_id.to_string(),
                flex,
                sound,
                lookup,
                sink,
                (receipts, behind, self.patience),
                stopped,
                before,
                request,
                run_active,
                (run_all, run_on_change),
            ))),
        };
        all.insert(key, entry);
        drop(all);
        self.notify();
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
            if let (Some(flex), ScreenInput::Resize { width, height }) = (&entry.flex, &input) {
                flex.resized(*width, *height);
            }
            if let Some((receipts, true)) = entry.receipts.lock().unwrap().as_ref() {
                receipts.input(input);
            }
        }
    }

    /// The user stopped or closed the window.
    pub(crate) fn stop(&self, device_id: &str) {
        {
            let mut all = self.all.lock().unwrap();
            let Some(entry) = all.get_mut(device_id) else {
                return;
            };
            entry.active.store(false, Ordering::Release);
            if let Some(stop) = entry.stop.take() {
                let _ = stop.send(true);
            }
            // No message follows a stop: what waits for this Flex learns of it here.
            if let Some(flex) = &entry.flex {
                flex.shown
                    .send_replace(FlexShown::Ended("Flex was stopped.".into()));
            }
        }
        self.notify();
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

#[allow(clippy::too_many_arguments)]
async fn run(
    device_id: String,
    flex: Option<Arc<FlexState>>,
    sound: bool,
    lookup: Lookup,
    sink: Sink,
    (receipts, behind, patience): (Slot, Arc<Mutex<Behind>>, Duration),
    stopped: oneshot::Receiver<bool>,
    before: Option<JoinHandle<()>>,
    request: MirrorRequest,
    active: Arc<AtomicBool>,
    (all, on_change): (Entries, ChangeSlot),
) {
    // A `ScreenEnd` still on its way must not end what is asked for now.
    if let Some(before) = before {
        let _ = before.await;
    }
    // The phone has a session for this PC that only `ScreenEnd` or its own wait ends.
    let held = AtomicBool::new(false);
    let helper = AtomicBool::new(false);
    let audio_buffer_ms = request.audio_buffer_ms;
    let kind = if flex.is_some() { "flex" } else { "mirror" };
    let tell_phone = {
        let open = |retry: bool| {
            let (lookup, device_id, held, request) = (&lookup, &device_id, &held, &request);
            let (helper, sink, flex) = (&helper, &sink, &flex);
            async move {
                let server = lookup().ok_or(VideoRefusal::Offline)?;
                let stream = match flex {
                    Some(flex) => {
                        if !retry {
                            tell(sink, "asking", Some("control"));
                        }
                        let want = *flex.want.lock().unwrap();
                        server
                            .open_flex(device_id, flex.number, want, retry)
                            .await?
                    }
                    None => {
                        open_way(&server, device_id, retry, helper, sink, sound, request).await?
                    }
                };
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
                direct,
                ..
            } = stream;
            let _permit = permit;
            // Sound comes beside the picture, never holding it up (SPEC-50).
            let sound_stop = Arc::new(AtomicBool::new(false));
            let attached = (sound && helper.load(Ordering::Acquire)).then(|| {
                super::phone_sound::spawn_mirror(
                    device_id.clone(),
                    lookup.clone(),
                    Arc::clone(&sound_stop),
                    audio_buffer_ms,
                )
            });
            let given = |pts| behind.lock().unwrap().given(pts);
            let played = if let Some(rx) = direct {
                // The media comes on the helper's TLS socket (SPEC-52); the QUIC stream stays
                // open as its lifecycle channel.
                let _quic = (send, recv);
                match timeout(DIRECT_STREAM_WAIT, rx).await {
                    Ok(Ok(tls)) => {
                        let (read, write) = tokio::io::split(tls);
                        *receipts.lock().unwrap() = Some((Receipts::with_writer(write), control));
                        if control {
                            tell(&sink, "live", Some("control"));
                        }
                        play_kind(read, &sink, given, kind).await
                    }
                    _ => Played::Lost { pictures: false },
                }
            } else {
                *receipts.lock().unwrap() = Some((Receipts::new(send), control));
                if control {
                    tell(&sink, "live", Some("control"));
                }
                play_kind(recv, &sink, given, kind).await
            };
            sound_stop.store(true, Ordering::Release);
            // The phone closes the attached sound stream when the mirror ends.
            drop(attached);
            *receipts.lock().unwrap() = None;
            *behind.lock().unwrap() = Behind::default();
            if played == Played::Clean {
                held.store(false, Ordering::Release);
            }
            played
        };
        let session = session(&sink, flex.is_some(), &helper, open, play_stream);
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
    active.store(false, Ordering::Release);
    notify_change(&all, &on_change);
    if tell_phone && held.load(Ordering::Acquire) {
        if let Some(server) = lookup() {
            match &flex {
                Some(flex) => server.end_flex(&device_id, flex.number).await,
                None => server.end_screen(&device_id).await,
            }
        }
    }
}

const WINDOW_PREFIX: &str = "screen-";

/// Opens the window that shows this phone's screen, or brings it to the front. Async, so
/// that building the window does not block the main thread.
#[tauri::command]
pub async fn screen_open(
    app: AppHandle,
    device_id: String,
    sound: Option<bool>,
) -> Result<(), String> {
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
        "index.html?screen={}&name={}&sound={}",
        crate::session_windows::encode(&device_id),
        crate::session_windows::encode(&phone.name),
        u8::from(sound.unwrap_or(true))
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
pub fn screen_start(
    app: AppHandle,
    device_id: String,
    channel: Channel<InvokeResponseBody>,
    sound: Option<bool>,
    want: Option<MirrorWire>,
) {
    let lookup: Lookup = {
        let app = app.clone();
        Arc::new(move || super::state(&app).ok()?.server())
    };
    let sink: Sink = Arc::new(move |body| {
        // Fails only when the window is gone, which ends the session by itself.
        let _ = channel.send(body);
    });
    let with_sound = sound.unwrap_or(true);
    if with_sound {
        if let Err(why) = super::sound::check_screen_start_audio(&app, &device_id) {
            tell(&sink, "ended", Some(&why));
            return;
        }
    }
    let mut request = mirror_request(want.unwrap_or_default());
    request.audio_buffer_ms = super::phone_sound::mirror_audio_buffer_ms(&app);
    app.state::<Screens>()
        .start_mirror(&device_id, lookup, sink, with_sound, request);
}

/// Which session a window means: its Flex, or the screen of the phone it names.
fn key(window: &str, device_id: String) -> String {
    if window == flex_label(&device_id) {
        window.to_string()
    } else {
        device_id
    }
}

#[tauri::command]
pub fn screen_taken(app: AppHandle, window: tauri::WebviewWindow, device_id: String, pts: u64) {
    app.state::<Screens>()
        .taken(&key(window.label(), device_id), pts);
}

/// Decoder-side numbers for the diagnostic log (milliseconds and counts only). Off unless
/// diagnostic logging is enabled.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub fn screen_diag_note(
    kind: String,
    decoded: u32,
    dropped: u32,
    max_queue: u32,
    avg_decode_ms: u32,
    max_decode_ms: u32,
    avg_draw_ms: u32,
    max_draw_ms: u32,
) {
    if !crate::kvm::debug_log::is_enabled() {
        return;
    }
    let kind = if kind == "flex" { "flex" } else { "mirror" };
    crate::kvm::debug_log::note(|| {
        format!(
            "SCREEN_DEC_STATS kind={kind} decoded={decoded} dropped={dropped} max_queue={max_queue} avg_decode_ms={avg_decode_ms} max_decode_ms={max_decode_ms} avg_draw_ms={avg_draw_ms} max_draw_ms={max_draw_ms}"
        )
    });
}

/// Not async: two of these must not pass each other.
#[tauri::command]
pub fn screen_input(
    app: AppHandle,
    window: tauri::WebviewWindow,
    device_id: String,
    input: ScreenInput,
) {
    app.state::<Screens>()
        .input(&key(window.label(), device_id), input);
}

#[tauri::command]
pub fn screen_stop(app: AppHandle, window: tauri::WebviewWindow, device_id: String) {
    app.state::<Screens>().stop(&key(window.label(), device_id));
}

/// The phones with an open helper Mirror or Flex window.
#[tauri::command]
pub fn screen_active_windows(app: AppHandle) -> ActiveWindows {
    app.state::<Screens>().active_windows()
}

/// Closes a helper Mirror or Flex window from the main window.
#[tauri::command]
pub fn screen_close_window(app: AppHandle, device_id: String, flex: bool) {
    let label = if flex {
        flex_label(&device_id)
    } else {
        format!("{WINDOW_PREFIX}{device_id}")
    };
    let key: &str = if flex { &label } else { &device_id };
    app.state::<Screens>().stop(key);
    if let Some(window) = app.get_webview_window(&label) {
        let _ = window.close();
    }
}

/// The window is gone, closed or not: its session ends.
pub(crate) fn window_destroyed(app: &AppHandle, label: &str) {
    if let Some(device_id) = label.strip_prefix(WINDOW_PREFIX) {
        app.state::<Screens>().stop(device_id);
    } else if label.starts_with(FLEX_PREFIX) {
        app.state::<Screens>().stop(label);
    }
}

/// Called once when the app exits, while the link is still up.
pub fn on_app_exit(app: &AppHandle) {
    tauri::async_runtime::block_on(app.state::<Screens>().stop_all());
}
