//! PC sound played on a phone over the Companion link (SPEC-48).
//!
//! Captures Windows audio excluding AnyLeap and its child processes (`CaptureSource::SystemExceptSelf`),
//! sends 48 kHz stereo 16-bit PCM frames with a 200 ms send-backlog cap, mutes the PC's own
//! speakers through the shared `SpeakerMuteState` unless `also_play_on_pc` is on, and retries
//! transient link losses up to 55 s without re-asking on the phone.

use super::linking::SERIAL_PREFIX;
use super::server::{LinkServer, SoundRefusal, SoundStream, RETRY_SECS};
use crate::kvm::audio::{
    run_pc_sound_capture, CaptureSource, SoundCaptureEvent, LINKED_MUTE_MUTED, LINKED_MUTE_UNMUTED,
    LINKED_MUTE_UNSUPPORTED,
};
use anyleap_proto::audio::{
    send_sound, SoundQueue, AUDIO_CHANNELS, AUDIO_FRAME_MS, AUDIO_SAMPLE_RATE,
};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use tauri::async_runtime::JoinHandle;
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::AsyncReadExt;
use tokio::sync::{oneshot, Notify};
use tokio::time::{sleep, timeout_at, Instant};

pub const PC_SOUND_STATE_EVENT: &str = "pc-sound-state";
/// No retry starts or waits past 55 s after the drop (phone keeps the session for 60 s).
const GIVE_UP: Duration = Duration::from_secs(55);

const STOPPED_ON_PHONE: &str = "Stopped on the phone.";
const LOST: &str = "The connection to the phone was lost. Check that it is on the same Wi-Fi as this PC, then start again.";

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PcSoundState {
    pub device_id: String,
    /// `"idle"` | `"asking"` | `"live"` | `"lost"` | `"ended"`
    pub state: String,
    pub also_play_on_pc: bool,
    /// `"muted"` | `"unmuted"` | `"unsupported"`
    pub pc_speakers: String,
    pub why: Option<String>,
}

impl PcSoundState {
    pub fn idle(device_id: &str) -> Self {
        Self {
            device_id: device_id.to_string(),
            state: "idle".to_string(),
            also_play_on_pc: false,
            pc_speakers: LINKED_MUTE_UNMUTED.to_string(),
            why: None,
        }
    }
}

pub(crate) fn refusal_text(why: SoundRefusal, retry: bool) -> &'static str {
    match why {
        SoundRefusal::TooOld => "Update the Companion on the phone to play PC sound on it.",
        SoundRefusal::Offline => "The phone is not connected. Open AnyLeap Companion on the phone and check that it is on the same Wi-Fi as this PC.",
        SoundRefusal::Declined if retry => STOPPED_ON_PHONE,
        SoundRefusal::Declined => "It was declined on the phone. Start again and tap Allow on the phone.",
        SoundRefusal::NobodyAnswered if retry => LOST,
        SoundRefusal::NobodyAnswered => "Nobody answered on the phone in time. Start again, then tap Allow on the phone.",
        SoundRefusal::Busy => "Another computer is playing sound on this phone. Stop it there, then start again.",
        SoundRefusal::Failed => "The phone could not play sound. Open AnyLeap Companion on the phone, then start again.",
    }
}

/// Pure mutual-exclusion check against phone audio playing on this PC (SPEC-48).
pub fn check_pc_sound_vs_phone_audio(
    phone_audio_only: bool,
    mirror_with_audio: bool,
) -> Result<(), &'static str> {
    if phone_audio_only {
        return Err("Stop Audio only for this phone first before playing PC sound on it.");
    }
    if mirror_with_audio {
        return Err("Stop Mirror with sound for this phone first before playing PC sound on it.");
    }
    Ok(())
}

fn all_serials_for_phone(app: &AppHandle, device_id: &str) -> HashSet<String> {
    let mut serials = HashSet::new();
    serials.insert(format!("{SERIAL_PREFIX}{device_id}"));
    if let Some(devices) = super::known_devices(app) {
        for d in devices {
            if d.companion
                .as_ref()
                .is_some_and(|c| c.device_id == device_id)
            {
                serials.insert(d.serial);
                if let Some(usb) = d.transports.usb {
                    serials.insert(usb);
                }
                if let Some(wifi) = d.transports.wifi {
                    serials.insert(wifi);
                }
                if let Some(hw) = d.hw_serial {
                    serials.insert(hw);
                }
            }
        }
    }
    serials
}

fn check_phone_audio_conflict(app: &AppHandle, device_id: &str) -> Result<(), String> {
    let serials = all_serials_for_phone(app, device_id);
    let audio_only = app
        .try_state::<crate::phone_hub::PhoneHubState>()
        .and_then(|hub| {
            hub.audio_only
                .lock()
                .ok()
                .map(|g| g.active.keys().any(|s| serials.contains(s)))
        })
        .unwrap_or(false);
    let mirror_audio = app
        .try_state::<crate::state::AppState>()
        .and_then(|st| {
            st.sessions.lock().ok().map(|g| {
                g.values().any(|s| {
                    serials.contains(&s.serial)
                        && s.mode != "camera"
                        && !s
                            .args
                            .iter()
                            .any(|a| a == "--no-audio" || a == "--no-audio-playback")
                })
            })
        })
        .unwrap_or(false);
    check_pc_sound_vs_phone_audio(audio_only, mirror_audio).map_err(str::to_string)
}

/// True when PC sound is active (asking, live, or reconnecting) for the phone matching `serial`.
pub(crate) fn is_pc_sound_active_for_serial(app: &AppHandle, serial: &str) -> bool {
    let Some(sounds) = app.try_state::<PcSounds>() else {
        return false;
    };
    if let Some(device_id) = serial.strip_prefix(SERIAL_PREFIX) {
        return sounds.is_active(device_id);
    }
    let Some(devices) = super::known_devices(app) else {
        return false;
    };
    for d in devices {
        let matches = d.serial == serial
            || d.hw_serial.as_deref() == Some(serial)
            || d.transports.usb.as_deref() == Some(serial)
            || d.transports.wifi.as_deref() == Some(serial);
        if matches {
            if let Some(cmp) = d.companion {
                if sounds.is_active(&cmp.device_id) {
                    return true;
                }
            }
        }
    }
    false
}

/// How one stream ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Played {
    Clean,
    Lost { had_audio: bool },
    Failed(String),
}

pub(crate) type Sink = Arc<dyn Fn(&str, Option<&str>) + Send + Sync>;
pub(crate) type Lookup = Arc<dyn Fn() -> Option<Arc<LinkServer>> + Send + Sync>;

/// Pure session loop, testable with a paused clock and fake `open`/`play`.
/// Checks both `Instant` and `SystemTime` across retries so PC sleep past 55 s ends cleanly.
pub(crate) async fn session<S, O, OF, P, PF>(sink: &Sink, open: O, play: P)
where
    O: FnMut(bool) -> OF,
    OF: Future<Output = Result<S, SoundRefusal>>,
    P: FnMut(S) -> PF,
    PF: Future<Output = Played>,
{
    session_with_wall(sink, open, play, SystemTime::now).await;
}

pub(crate) async fn session_with_wall<S, O, OF, P, PF, W>(
    sink: &Sink,
    mut open: O,
    mut play: P,
    wall_now: W,
) where
    O: FnMut(bool) -> OF,
    OF: Future<Output = Result<S, SoundRefusal>>,
    P: FnMut(S) -> PF,
    PF: Future<Output = Played>,
    W: Fn() -> SystemTime,
{
    sink("asking", None);
    let mut stream = match open(false).await {
        Ok(stream) => stream,
        Err(why) => return sink("ended", Some(refusal_text(why, false))),
    };
    let mut retry: Option<(Instant, SystemTime, std::slice::Iter<'static, u64>)> = None;
    loop {
        sink("live", None);
        let started = Instant::now();
        match play(stream).await {
            Played::Clean => return sink("ended", Some(STOPPED_ON_PHONE)),
            Played::Failed(msg) => return sink("ended", Some(&msg)),
            Played::Lost { had_audio } => {
                sink("lost", None);
                if had_audio || started.elapsed() >= GIVE_UP {
                    retry = None;
                }
                let (deadline, wall_start, waits) = retry.get_or_insert_with(|| {
                    (Instant::now() + GIVE_UP, wall_now(), RETRY_SECS.iter())
                });
                let wall_elapsed = || wall_now().duration_since(*wall_start).unwrap_or_default();
                stream = loop {
                    if wall_elapsed() >= GIVE_UP {
                        return sink("ended", Some(LOST));
                    }
                    let Some(&secs) = waits.next() else {
                        return sink("ended", Some(LOST));
                    };
                    let at = Instant::now() + Duration::from_secs(secs);
                    if at >= *deadline {
                        return sink("ended", Some(LOST));
                    }
                    sleep(at - Instant::now()).await;
                    if wall_elapsed() >= GIVE_UP {
                        return sink("ended", Some(LOST));
                    }
                    match timeout_at(*deadline, open(true)).await {
                        Ok(Ok(stream)) => break stream,
                        Ok(Err(SoundRefusal::Offline)) => {}
                        Err(_) | Ok(Err(SoundRefusal::NobodyAnswered)) => {
                            return sink("ended", Some(LOST));
                        }
                        Ok(Err(why)) => return sink("ended", Some(refusal_text(why, true))),
                    }
                };
            }
        }
    }
}

struct Entry {
    stop: Option<oneshot::Sender<bool>>,
    task: Option<JoinHandle<()>>,
    mute_speakers: Arc<AtomicBool>,
    state: PcSoundState,
}

pub struct PcSounds {
    all: Mutex<HashMap<String, Entry>>,
}

impl Default for PcSounds {
    fn default() -> Self {
        Self {
            all: Mutex::default(),
        }
    }
}

impl PcSounds {
    pub fn state(&self, device_id: &str) -> PcSoundState {
        self.all
            .lock()
            .unwrap()
            .get(device_id)
            .map(|e| e.state.clone())
            .unwrap_or_else(|| PcSoundState::idle(device_id))
    }

    pub fn is_active(&self, device_id: &str) -> bool {
        self.all
            .lock()
            .unwrap()
            .get(device_id)
            .is_some_and(|e| matches!(e.state.state.as_str(), "asking" | "live" | "lost"))
    }

    fn update_state(
        &self,
        device_id: &str,
        app: Option<&AppHandle>,
        mut f: impl FnMut(&mut PcSoundState),
    ) {
        let next = {
            let mut all = self.all.lock().unwrap();
            let Some(entry) = all.get_mut(device_id) else {
                return;
            };
            f(&mut entry.state);
            entry.state.clone()
        };
        if let Some(app) = app {
            let _ = app.emit(PC_SOUND_STATE_EVENT, &next);
        }
    }

    pub fn start(
        &self,
        app: &AppHandle,
        device_id: &str,
        also_play_on_pc: bool,
    ) -> Result<(), String> {
        check_phone_audio_conflict(app, device_id)?;
        let before = {
            let mut all = self.all.lock().unwrap();
            all.remove(device_id).and_then(|mut old| {
                if let Some(stop) = old.stop.take() {
                    let _ = stop.send(false);
                }
                old.task.take()
            })
        };
        let (stop, stopped) = oneshot::channel();
        let mute_speakers = Arc::new(AtomicBool::new(!also_play_on_pc));
        let initial = PcSoundState {
            device_id: device_id.to_string(),
            state: "asking".to_string(),
            also_play_on_pc,
            pc_speakers: if also_play_on_pc {
                LINKED_MUTE_UNMUTED
            } else {
                LINKED_MUTE_MUTED
            }
            .to_string(),
            why: None,
        };
        let _ = app.emit(PC_SOUND_STATE_EVENT, &initial);
        let lookup: Lookup = {
            let app = app.clone();
            Arc::new(move || super::state(&app).ok()?.server())
        };
        let app_c = app.clone();
        let id_c = device_id.to_string();
        let mute_c = Arc::clone(&mute_speakers);
        let task = tauri::async_runtime::spawn(async move {
            run(app_c, id_c, lookup, mute_c, stopped, before).await;
        });
        self.all.lock().unwrap().insert(
            device_id.to_string(),
            Entry {
                stop: Some(stop),
                task: Some(task),
                mute_speakers,
                state: initial,
            },
        );
        Ok(())
    }

    pub fn set_also_play_on_pc(&self, app: &AppHandle, device_id: &str, also_play: bool) {
        let updated = {
            let mut all = self.all.lock().unwrap();
            let Some(entry) = all.get_mut(device_id) else {
                return;
            };
            entry.mute_speakers.store(!also_play, Ordering::Release);
            entry.state.also_play_on_pc = also_play;
            if also_play {
                entry.state.pc_speakers = LINKED_MUTE_UNMUTED.to_string();
            }
            entry.state.clone()
        };
        let _ = app.emit(PC_SOUND_STATE_EVENT, &updated);
    }

    pub fn stop(&self, app: &AppHandle, device_id: &str) {
        let mut all = self.all.lock().unwrap();
        if let Some(entry) = all.get_mut(device_id) {
            if let Some(stop) = entry.stop.take() {
                let _ = stop.send(true);
            }
            entry.state.state = "idle".to_string();
            entry.state.pc_speakers = LINKED_MUTE_UNMUTED.to_string();
            entry.state.why = None;
            let _ = app.emit(PC_SOUND_STATE_EVENT, &entry.state);
        }
    }

    pub async fn stop_all(&self) {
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

async fn run(
    app: AppHandle,
    device_id: String,
    lookup: Lookup,
    mute_speakers: Arc<AtomicBool>,
    stopped: oneshot::Receiver<bool>,
    before: Option<JoinHandle<()>>,
) {
    if let Some(before) = before {
        let _ = before.await;
    }
    let sounds = app.state::<PcSounds>();
    let held = AtomicBool::new(false);
    let sink: Sink = {
        let app = app.clone();
        let device_id = device_id.clone();
        Arc::new(move |state: &str, why: Option<&str>| {
            app.state::<PcSounds>()
                .update_state(&device_id, Some(&app), |s| {
                    s.state = state.to_string();
                    s.why = why.map(str::to_string);
                    if state != "live" {
                        s.pc_speakers = LINKED_MUTE_UNMUTED.to_string();
                    }
                });
        })
    };

    let tell_phone = {
        let open = |retry: bool| {
            let (lookup, device_id, held) = (&lookup, &device_id, &held);
            async move {
                let server = lookup().ok_or(SoundRefusal::Offline)?;
                let stream = server.open_sound(device_id, retry).await?;
                held.store(true, Ordering::Release);
                Ok(stream)
            }
        };
        let play_stream = |stream: SoundStream| {
            let app = app.clone();
            let device_id = device_id.clone();
            let mute_speakers = Arc::clone(&mute_speakers);
            let held = &held;
            async move {
                let played = stream_audio(
                    stream,
                    CaptureSource::SystemExceptSelf,
                    mute_speakers,
                    Arc::new(move |ev| {
                        if let SoundCaptureEvent::Speakers(sp) = ev {
                            app.state::<PcSounds>()
                                .update_state(&device_id, Some(&app), |s| {
                                    s.pc_speakers = sp.to_string();
                                });
                        }
                    }),
                )
                .await;
                if matches!(played, Played::Clean) {
                    held.store(false, Ordering::Release);
                }
                played
            }
        };
        let sess = session(&sink, open, play_stream);
        tokio::pin!(sess);
        tokio::select! {
            _ = &mut sess => false,
            end = stopped => end.unwrap_or(false),
        }
    };

    if tell_phone && held.load(Ordering::Acquire) {
        if let Some(server) = lookup() {
            server.end_sound(&device_id).await;
        }
    }
    // Clear stop sender if ended naturally so `is_active` reflects ended state cleanly.
    if let Some(entry) = sounds.all.lock().unwrap().get_mut(&device_id) {
        entry.stop.take();
    }
}

/// Guard ensuring capture thread stops and restores speakers even if the async future is dropped.
struct CaptureStopGuard {
    stop: Arc<AtomicBool>,
    queue: SoundQueue,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for CaptureStopGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.queue.close();
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
    }
}

async fn stream_audio(
    stream: SoundStream,
    source: CaptureSource,
    mute_speakers: Arc<AtomicBool>,
    on_speakers: Arc<dyn Fn(SoundCaptureEvent) + Send + Sync>,
) -> Played {
    let SoundStream {
        send,
        mut recv,
        permit,
    } = stream;
    let _permit = permit;
    let queue = SoundQueue::default();
    let stop_capture = Arc::new(AtomicBool::new(false));
    let failed: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let failed_notify = Arc::new(Notify::new());

    let stop_c = Arc::clone(&stop_capture);
    let queue_c = queue.clone();
    let failed_c = Arc::clone(&failed);
    let notify_c = Arc::clone(&failed_notify);
    let thread = std::thread::spawn(move || {
        run_pc_sound_capture(
            source,
            stop_c,
            mute_speakers,
            queue_c,
            Arc::new(move |ev| match ev {
                SoundCaptureEvent::Failed(msg) => {
                    *failed_c.lock().unwrap() = Some(msg);
                    notify_c.notify_waiters();
                }
                other => on_speakers(other),
            }),
        );
    });
    let _guard = CaptureStopGuard {
        stop: stop_capture,
        queue: queue.clone(),
        thread: Some(thread),
    };

    let writer = send_sound(send, queue);
    let reader = async {
        let mut buf = [0u8; 8];
        loop {
            match recv.read(&mut buf).await {
                Ok(None) => return Played::Clean,
                Ok(Some(_)) => {}
                Err(_) => return Played::Lost { had_audio: true },
            }
        }
    };
    tokio::pin!(writer, reader);
    tokio::select! {
        _ = failed_notify.notified() => {
            let msg = failed.lock().unwrap().take().unwrap_or_else(|| "PC sound capture failed.".to_string());
            Played::Failed(msg)
        }
        res = &mut writer => match res {
            Ok(()) => Played::Clean,
            Err(_) => Played::Lost { had_audio: true },
        },
        res = &mut reader => res,
    }
}

/// Validates wire parameters for `FromPc::PcSound`.
pub fn valid_sound_format(sample_rate: u32, channels: u16, frame_ms: u16) -> bool {
    sample_rate == AUDIO_SAMPLE_RATE && channels == AUDIO_CHANNELS && frame_ms == AUDIO_FRAME_MS
}

#[tauri::command]
pub fn pc_sound_start(
    app: AppHandle,
    device_id: String,
    also_play_on_pc: Option<bool>,
) -> Result<(), String> {
    app.state::<PcSounds>()
        .start(&app, &device_id, also_play_on_pc.unwrap_or(false))
}

#[tauri::command]
pub fn pc_sound_stop(app: AppHandle, device_id: String) {
    app.state::<PcSounds>().stop(&app, &device_id);
}

#[tauri::command]
pub fn pc_sound_set_also_play_on_pc(app: AppHandle, device_id: String, also_play: bool) {
    app.state::<PcSounds>()
        .set_also_play_on_pc(&app, &device_id, also_play);
}

#[tauri::command]
pub fn pc_sound_state(app: AppHandle, device_id: String) -> PcSoundState {
    app.state::<PcSounds>().state(&device_id)
}

pub fn on_app_exit(app: &AppHandle) {
    if let Some(sounds) = app.try_state::<PcSounds>() {
        tauri::async_runtime::block_on(sounds.stop_all());
    }
}
