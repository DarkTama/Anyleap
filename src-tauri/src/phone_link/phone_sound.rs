//! The phone's sound played on this PC over the Companion link (SPEC-50).
//!
//! The phone's helper starts its mirror server with `audio=true, audio_codec=raw`; the server's
//! audio bytes (`[codec id u32 BE]` then `[pts_flags u64 BE][size u32 BE][PCM]` packets, 48 kHz
//! stereo 16-bit LE) reach this PC unchanged. With QUIC datagrams negotiated, the phone frames
//! each 5 ms packet as `[0x53][session_id][seq][PCM]` and keeps the stream only as the
//! lifecycle channel; otherwise the raw stream is read as before. `PcmFramer` cuts the raw
//! bytes into the 5 ms frames of the shared `JitterBuffer`, and the output thread plays them on
//! the default render device.
//! Logs hold states, counts and result codes only: never sound content.

use super::linking::SERIAL_PREFIX;
use super::server::{
    LinkServer, PhoneSoundRefusal, PhoneSoundStream, SoundDatagramHub, RETRY_SECS,
};
pub use anyleap_proto::audio::{read_audio_packet, read_audio_start, PcmFramer, RAW_CODEC_ID};
use anyleap_proto::audio::{
    JitterBuffer, DGRAM_CODEC_ID, DIRECT_MEDIA_MAGIC, PHONE_TARGET_MIN_MS, TARGET_MIN_MS,
};
use anyleap_proto::video::MIRROR_PROTO;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use tauri::async_runtime::JoinHandle;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_store::StoreExt;
use tokio::io::AsyncRead;
use tokio::sync::oneshot;
use tokio::time::{sleep, timeout, Instant};

pub const PHONE_SOUND_STATE_EVENT: &str = "phone-sound-state";
/// No retry starts or waits past 55 s after the drop (the phone keeps its session for 60 s).
const GIVE_UP: Duration = Duration::from_secs(55);
const AWAKE_NOTE: Duration = Duration::from_secs(5);
/// How long the direct TLS stream of a Phone Sound answer may take to arrive (SPEC-52).
const DIRECT_STREAM_WAIT: Duration = Duration::from_secs(5);

const STOPPED_ON_PHONE: &str = "Stopped on the phone.";
const NO_SOUND: &str = "No sound on this phone. The picture still comes.";
const LOST: &str = "The connection to the phone was lost. Check that it is on the same Wi-Fi as this PC, then start again.";
const TOO_OLD: &str = "Update the Companion on the phone to play its sound here.";
const NO_HELPER: &str =
    "The phone helper is not running. Open AnyLeap Companion on the phone, then start again.";
const OFFLINE: &str = "The phone is not connected. Open AnyLeap Companion on the phone and check that it is on the same Wi-Fi as this PC.";

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PhoneSoundState {
    pub device_id: String,
    /// `"idle"` | `"asking"` | `"live"` | `"lost"` | `"ended"`
    pub state: String,
    pub why: Option<String>,
}

impl PhoneSoundState {
    pub fn idle(device_id: &str) -> Self {
        Self {
            device_id: device_id.to_string(),
            state: "idle".to_string(),
            why: None,
        }
    }
}

fn refusal_text(why: PhoneSoundRefusal, retry: bool) -> &'static str {
    match why {
        PhoneSoundRefusal::TooOld => TOO_OLD,
        PhoneSoundRefusal::Offline => OFFLINE,
        PhoneSoundRefusal::Declined if retry => STOPPED_ON_PHONE,
        PhoneSoundRefusal::Declined => {
            "It was declined on the phone. Start again and allow it on the phone."
        }
        PhoneSoundRefusal::NobodyAnswered if retry => LOST,
        PhoneSoundRefusal::NobodyAnswered => {
            "Nobody answered on the phone in time. Start again and answer on the phone."
        }
        PhoneSoundRefusal::Busy => {
            "Another computer or another sound session is using this phone's sound. Stop it, then start again."
        }
        PhoneSoundRefusal::NoHelper => NO_HELPER,
        PhoneSoundRefusal::Failed => {
            "The phone could not send its sound. Open AnyLeap Companion on the phone, then start again."
        }
    }
}

/// The `JitterBuffer` floor (ms) for Phone Sound from the stored Mirror `audioBuffer`
/// setting: `"auto"` or anything unknown is the phone floor (100 ms); numbers are clamped to
/// the shared 40..=200 ms range.
pub fn phone_sound_buffer_ms(setting: Option<&serde_json::Value>) -> u32 {
    let ms = match setting {
        Some(serde_json::Value::Number(n)) => n
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or(PHONE_TARGET_MIN_MS),
        _ => PHONE_TARGET_MIN_MS,
    };
    ms.clamp(TARGET_MIN_MS, 200)
}

/// Reads the Mirror `audioBuffer` setting from `settings.json`; the phone floor if absent.
pub(crate) fn mirror_audio_buffer_ms(app: &AppHandle) -> u32 {
    let setting = app.store("settings.json").ok().and_then(|store| {
        let defaults = store.get("modeDefaults")?;
        let mirror = defaults.get("mirror")?;
        mirror.get("audioBuffer").cloned()
    });
    phone_sound_buffer_ms(setting.as_ref())
}

/// Pure mutual-exclusion rule on the PC (SPEC-50).
pub fn check_phone_sound_conflict(
    pc_sound: bool,
    adb_audio: bool,
    helper_mirror_sound: bool,
    helper_audio: bool,
) -> Result<(), &'static str> {
    if pc_sound {
        return Err("Stop PC sound on this phone first before playing its sound here.");
    }
    if adb_audio {
        return Err("Stop the sound of this phone over debugging first.");
    }
    if helper_mirror_sound {
        return Err("Stop Mirror with sound for this phone first.");
    }
    if helper_audio {
        return Err("Audio only is already playing on another PC or window for this phone.");
    }
    Ok(())
}

/// What the server's stream header said.
#[derive(Debug, PartialEq, Eq)]
pub enum AudioStart {
    Raw,
    /// Frames follow as QUIC datagrams for the session id after the codec id.
    Datagram,
    /// The phone helper streams the audio directly on the registered TLS socket (SPEC-52).
    Direct,
    /// Codec id 0 or 1: the phone cannot capture audio (Android 10 or lower, or refused).
    Disabled,
    /// A codec this PC did not ask for.
    Unsupported,
}

pub fn audio_start(codec_id: u32) -> AudioStart {
    match codec_id {
        RAW_CODEC_ID => AudioStart::Raw,
        DGRAM_CODEC_ID => AudioStart::Datagram,
        DIRECT_MEDIA_MAGIC => AudioStart::Direct,
        0 | 1 => AudioStart::Disabled,
        _ => AudioStart::Unsupported,
    }
}

fn play_audio_into(
    jitter: Arc<Mutex<JitterBuffer>>,
    on_open: Arc<dyn Fn(bool) + Send + Sync>,
    on_level: Option<Arc<dyn Fn(u8) + Send + Sync>>,
) -> OutputGuard {
    let stop = Arc::new(AtomicBool::new(false));
    let stop_c = Arc::clone(&stop);
    let thread = std::thread::spawn(move || {
        crate::kvm::audio::run_phone_sound_playback(stop_c, jitter, on_open, on_level);
    });
    OutputGuard {
        stop,
        thread: Some(thread),
    }
}

struct OutputGuard {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for OutputGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Played {
    Clean,
    NoSound,
    Stopped,
    Lost { frames: bool },
}

/// Reads the server audio stream into `jitter` until it ends, `stop` is set, or the link
/// breaks. Used for Audio only and for sound attached to a mirror.
async fn play_stream(
    stream: PhoneSoundStream,
    jitter: Arc<Mutex<JitterBuffer>>,
    stop: &AtomicBool,
) -> Played {
    let result = play_stream_inner(stream, jitter, stop).await;
    crate::kvm::debug_log::note(|| format!("PHONE_SOUND_END result={result:?}"));
    result
}

/// Counts, gaps and milliseconds only: never PCM content.
struct SoundDiag {
    mode: &'static str,
    window_at: std::time::Instant,
    rx_frames: u64,
    max_gap_ms: u64,
    last_rx: Option<std::time::Instant>,
}

impl SoundDiag {
    fn new(mode: &'static str) -> Self {
        Self {
            mode,
            window_at: std::time::Instant::now(),
            rx_frames: 0,
            max_gap_ms: 0,
            last_rx: None,
        }
    }

    fn frames(&mut self, now: std::time::Instant, count: u64) {
        if count == 0 {
            return;
        }
        if let Some(prev) = self.last_rx {
            let gap_ms = now.saturating_duration_since(prev).as_millis() as u64;
            self.max_gap_ms = self.max_gap_ms.max(gap_ms);
        }
        self.last_rx = Some(now);
        self.rx_frames += count;
    }

    fn maybe_log(&mut self, jitter: &Arc<Mutex<JitterBuffer>>) {
        if !crate::kvm::debug_log::is_enabled() {
            return;
        }
        let now = std::time::Instant::now();
        if now.saturating_duration_since(self.window_at) < Duration::from_secs(1) {
            return;
        }
        let stats = jitter
            .lock()
            .map(|mut jb| jb.take_stats())
            .unwrap_or_default();
        let (rx, gap) = (self.rx_frames, self.max_gap_ms);
        self.rx_frames = 0;
        self.max_gap_ms = 0;
        self.window_at = now;
        let mode = self.mode;
        crate::kvm::debug_log::note(|| {
            format!(
                "PHONE_SOUND_STATS mode={mode} rx_frames={rx} max_rx_gap_ms={gap} target_ms={} gaps={} gap_ms={} lost={} late={} skipped={}",
                stats.target_ms, stats.gaps, stats.gap_ms, stats.lost, stats.late, stats.skipped
            )
        });
    }
}

async fn play_stream_inner(
    stream: PhoneSoundStream,
    jitter: Arc<Mutex<JitterBuffer>>,
    stop: &AtomicBool,
) -> Played {
    let PhoneSoundStream {
        send: _send,
        mut recv,
        permit,
        dgrams,
        direct,
    } = stream;
    let _permit = permit;
    let start = match read_audio_start(&mut recv).await {
        Ok(Some(id)) => audio_start(id),
        Ok(None) => return Played::Clean,
        Err(_) => return Played::Lost { frames: false },
    };
    match start {
        AudioStart::Raw => {
            crate::kvm::debug_log::note(|| "PHONE_SOUND_START mode=raw".to_string());
            play_raw(recv, jitter, stop, "raw").await
        }
        AudioStart::Datagram => {
            crate::kvm::debug_log::note(|| "PHONE_SOUND_START mode=datagram".to_string());
            play_datagrams(recv, dgrams, jitter, stop).await
        }
        AudioStart::Direct => {
            let Some(rx) = direct else {
                return Played::Lost { frames: false };
            };
            let Ok(Ok(mut tls)) = timeout(DIRECT_STREAM_WAIT, rx).await else {
                return Played::Lost { frames: false };
            };
            crate::kvm::debug_log::note(|| "PHONE_SOUND_START mode=direct".to_string());
            let start = match read_audio_start(&mut tls).await {
                Ok(Some(id)) => audio_start(id),
                Ok(None) => return Played::Clean,
                Err(_) => return Played::Lost { frames: false },
            };
            match start {
                AudioStart::Raw => play_raw(tls, jitter, stop, "direct").await,
                AudioStart::Disabled | AudioStart::Unsupported => Played::NoSound,
                AudioStart::Datagram | AudioStart::Direct => Played::Lost { frames: false },
            }
        }
        AudioStart::Disabled | AudioStart::Unsupported => Played::NoSound,
    }
}

/// The raw server audio stream (`[pts_flags][size][PCM]`) into the shared `PcmFramer` and
/// `JitterBuffer`, whether it arrives over the Companion/QUIC stream or directly over TLS.
async fn play_raw<R: AsyncRead + Unpin>(
    mut recv: R,
    jitter: Arc<Mutex<JitterBuffer>>,
    stop: &AtomicBool,
    mode: &'static str,
) -> Played {
    let mut diag = SoundDiag::new(mode);
    let mut framer = PcmFramer::new();
    let mut frames = false;
    loop {
        if stop.load(Ordering::Acquire) {
            return Played::Stopped;
        }
        match read_audio_packet(&mut recv).await {
            Ok(Some((pts, config, payload))) => {
                if config {
                    diag.maybe_log(&jitter);
                    continue;
                }
                let cut = framer.push(pts, &payload);
                if !cut.is_empty() {
                    frames = true;
                    let now = std::time::Instant::now();
                    let count = cut.len() as u64;
                    if let Ok(mut jb) = jitter.lock() {
                        for (seq, pcm) in cut {
                            jb.push(seq, pcm, now);
                        }
                    }
                    diag.frames(now, count);
                }
                diag.maybe_log(&jitter);
            }
            Ok(None) => return Played::Clean,
            Err(_) => return Played::Lost { frames },
        }
    }
}

/// Plays frames arriving as QUIC datagrams for one session id, until the phone finishes the
/// stream cleanly, `stop` is set or the link breaks.
async fn play_datagrams(
    mut recv: quinn::RecvStream,
    dgrams: SoundDatagramHub,
    jitter: Arc<Mutex<JitterBuffer>>,
    stop: &AtomicBool,
) -> Played {
    let mut sid = [0u8; 4];
    if recv.read_exact(&mut sid).await.is_err() {
        return Played::Lost { frames: false };
    }
    let session_id = u32::from_be_bytes(sid);
    let (_guard, mut rx) = dgrams.subscribe(session_id);
    let mut diag = SoundDiag::new("datagram");
    let mut frames = false;
    let mut eof = [0u8; 1];
    loop {
        if stop.load(Ordering::Acquire) {
            return Played::Stopped;
        }
        tokio::select! {
            biased;
            received = rx.recv() => match received {
                Some((seq, pcm)) => {
                    frames = true;
                    let now = std::time::Instant::now();
                    if let Ok(mut jb) = jitter.lock() {
                        jb.push(seq, pcm, now);
                    }
                    diag.frames(now, 1);
                    diag.maybe_log(&jitter);
                }
                None => return Played::Lost { frames },
            },
            end = recv.read(&mut eof) => match end {
                Ok(None) | Ok(Some(0)) => return Played::Clean,
                Ok(Some(_)) => {}
                Err(_) => return Played::Lost { frames },
            },
            _ = sleep(Duration::from_millis(20)) => {
                diag.maybe_log(&jitter);
            }
        }
    }
}

struct Entry {
    gen: u64,
    stop: Option<oneshot::Sender<bool>>,
    task: Option<JoinHandle<()>>,
    state: PhoneSoundState,
}

pub struct PhoneSounds {
    all: Mutex<HashMap<String, Entry>>,
    next_gen: AtomicU64,
}

impl Default for PhoneSounds {
    fn default() -> Self {
        Self {
            all: Mutex::default(),
            next_gen: AtomicU64::new(1),
        }
    }
}

impl PhoneSounds {
    pub fn state(&self, device_id: &str) -> PhoneSoundState {
        self.all
            .lock()
            .unwrap()
            .get(device_id)
            .map(|e| e.state.clone())
            .unwrap_or_else(|| PhoneSoundState::idle(device_id))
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
        app: &AppHandle,
        device_id: &str,
        gen: u64,
        state: &str,
        why: Option<&str>,
    ) {
        let next = {
            let mut all = self.all.lock().unwrap();
            let Some(entry) = all.get_mut(device_id) else {
                return;
            };
            if entry.gen != gen {
                return;
            }
            entry.state.state = state.to_string();
            entry.state.why = why.map(str::to_string);
            entry.state.clone()
        };
        let _ = app.emit(PHONE_SOUND_STATE_EVENT, &next);
    }

    fn finish_gen(&self, device_id: &str, gen: u64) {
        if let Some(entry) = self
            .all
            .lock()
            .unwrap()
            .get_mut(device_id)
            .filter(|e| e.gen == gen)
        {
            entry.stop.take();
        }
    }

    pub fn stop(&self, app: &AppHandle, device_id: &str) {
        let mut all = self.all.lock().unwrap();
        if let Some(entry) = all.get_mut(device_id) {
            if let Some(stop) = entry.stop.take() {
                let _ = stop.send(true);
            }
            entry.gen = self.next_gen.fetch_add(1, Ordering::AcqRel);
            entry.state.state = "idle".to_string();
            entry.state.why = None;
            let _ = app.emit(PHONE_SOUND_STATE_EVENT, &entry.state);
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
                    entry.gen = self.next_gen.fetch_add(1, Ordering::AcqRel);
                    entry.task.take()
                })
                .collect()
        };
        for task in tasks {
            let _ = task.await;
        }
    }

    pub fn start(&self, app: &AppHandle, device_id: &str) -> Result<(), String> {
        check_can_start(app, device_id).map_err(str::to_string)?;
        let lookup: Lookup = {
            let app = app.clone();
            Arc::new(move || super::state(&app).ok()?.server())
        };
        let gen = self.next_gen.fetch_add(1, Ordering::AcqRel);
        let (stop, stopped) = oneshot::channel();
        let initial = PhoneSoundState {
            device_id: device_id.to_string(),
            state: "asking".to_string(),
            why: None,
        };
        let mut all = self.all.lock().unwrap();
        let before = all.remove(device_id).and_then(|mut old| {
            if let Some(stop) = old.stop.take() {
                let _ = stop.send(false);
            }
            old.task.take()
        });
        all.insert(
            device_id.to_string(),
            Entry {
                gen,
                stop: Some(stop),
                task: None,
                state: initial.clone(),
            },
        );
        let _ = app.emit(PHONE_SOUND_STATE_EVENT, &initial);
        let app_c = app.clone();
        let id_c = device_id.to_string();
        let task = tauri::async_runtime::spawn(async move {
            run(app_c, id_c, gen, lookup, stopped, before).await;
        });
        if let Some(entry) = all.get_mut(device_id).filter(|e| e.gen == gen) {
            entry.task = Some(task);
        }
        Ok(())
    }
}

pub(crate) type Lookup = Arc<dyn Fn() -> Option<Arc<LinkServer>> + Send + Sync>;

/// Whether another source of this phone's sound is running on this PC.
fn check_can_start(app: &AppHandle, device_id: &str) -> Result<(), &'static str> {
    let pc_sound = app
        .try_state::<super::sound::PcSounds>()
        .is_some_and(|p| p.is_active(device_id));
    let adb_audio = super::sound::adb_audio_active(app, device_id);
    let helper_mirror = app
        .try_state::<super::screen::Screens>()
        .is_some_and(|s| s.has_sound(device_id));
    let helper_audio = app
        .try_state::<PhoneSounds>()
        .is_some_and(|s| s.is_active(device_id));
    check_phone_sound_conflict(pc_sound, adb_audio, helper_mirror, helper_audio)?;
    // Capability and connection are checked here so the card names them at once.
    let server = super::state(app).ok().and_then(|s| s.server());
    let Some(server) = server else {
        return Err(OFFLINE);
    };
    match server.peer_proto(device_id) {
        None => Err(OFFLINE),
        Some(proto) if proto < MIRROR_PROTO => Err(TOO_OLD),
        Some(_) => {
            if server.control(device_id).is_some_and(|c| c.sound) {
                Ok(())
            } else {
                Err(TOO_OLD)
            }
        }
    }
}

async fn run(
    app: AppHandle,
    device_id: String,
    gen: u64,
    lookup: Lookup,
    mut stopped: oneshot::Receiver<bool>,
    before: Option<JoinHandle<()>>,
) {
    if let Some(before) = before {
        let _ = before.await;
    }
    let sounds = app.state::<PhoneSounds>();
    let mut retry = false;
    // Since the first loss that no live stream has made good: deadline, wall clock and waits left.
    let mut retry_state: Option<(Instant, SystemTime, std::slice::Iter<'static, u64>)> = None;
    let slept =
        |noted: SystemTime| SystemTime::now().duration_since(noted).unwrap_or_default() >= GIVE_UP;
    loop {
        sounds.update_state(
            &app,
            &device_id,
            gen,
            if retry { "lost" } else { "asking" },
            None,
        );
        let server = lookup();
        let Some(server) = server else {
            sounds.update_state(&app, &device_id, gen, "ended", Some(OFFLINE));
            break;
        };
        let opening = server.open_phone_sound(&device_id, false, retry);
        let answer = tokio::select! {
            biased;
            r = &mut stopped => {
                let tell = r.unwrap_or(false);
                if tell { server.end_phone_sound(&device_id).await; }
                return finish(&sounds, &device_id, gen);
            }
            r = timeout(GIVE_UP, opening) => r,
        };
        let stream = match answer {
            Ok(Ok(stream)) => stream,
            Ok(Err(why)) => {
                if retry && matches!(why, PhoneSoundRefusal::Offline) {
                    // The phone is briefly away: wait for the next try.
                    let ok = tokio::select! {
                        biased;
                        _ = &mut stopped => return finish(&sounds, &device_id, gen),
                        w = wait_next(&mut retry_state) => w,
                    };
                    if ok {
                        retry = true;
                        continue;
                    }
                    sounds.update_state(&app, &device_id, gen, "ended", Some(LOST));
                    break;
                }
                sounds.update_state(
                    &app,
                    &device_id,
                    gen,
                    "ended",
                    Some(refusal_text(why, retry)),
                );
                break;
            }
            Err(_) => {
                sounds.update_state(&app, &device_id, gen, "ended", Some(LOST));
                break;
            }
        };
        sounds.update_state(&app, &device_id, gen, "live", None);
        let live_started = Instant::now();
        let mut noted = SystemTime::now();
        let min_ms = mirror_audio_buffer_ms(&app);
        let jitter = Arc::new(Mutex::new(JitterBuffer::with_min_target_ms(min_ms)));
        let app_level = app.clone();
        let id_level = device_id.clone();
        let on_level: Arc<dyn Fn(u8) + Send + Sync> = Arc::new(move |level| {
            super::phone_mic::emit_phone_audio_level(&app_level, &id_level, "sound", level);
        });
        let _output = play_audio_into(Arc::clone(&jitter), Arc::new(|_| {}), Some(on_level));
        let no_stop = AtomicBool::new(false);
        let playing = play_stream(stream, Arc::clone(&jitter), &no_stop);
        tokio::pin!(playing);
        let played = loop {
            tokio::select! {
                biased;
                r = &mut stopped => {
                    let tell = r.unwrap_or(false);
                    if tell { server.end_phone_sound(&device_id).await; }
                    return finish(&sounds, &device_id, gen);
                }
                played = &mut playing => break played,
                _ = sleep(AWAKE_NOTE) => {
                    if slept(noted) {
                        break Played::Lost { frames: true };
                    }
                    noted = SystemTime::now();
                }
            }
        };
        drop(_output);
        match played {
            Played::Clean | Played::Stopped => {
                sounds.update_state(&app, &device_id, gen, "ended", Some(STOPPED_ON_PHONE));
                break;
            }
            Played::NoSound => {
                sounds.update_state(&app, &device_id, gen, "ended", Some(NO_SOUND));
                break;
            }
            Played::Lost { frames } => {
                sounds.update_state(&app, &device_id, gen, "lost", None);
                if slept(noted) {
                    sounds.update_state(&app, &device_id, gen, "ended", Some(LOST));
                    break;
                }
                if reset_retry_after_live(frames, live_started.elapsed()) {
                    // It played (or was live past the deadline): the retry round starts over.
                    retry_state = None;
                }
                let waited = tokio::select! {
                    biased;
                    r = &mut stopped => {
                        let tell = r.unwrap_or(false);
                        if tell { server.end_phone_sound(&device_id).await; }
                        return finish(&sounds, &device_id, gen);
                    }
                    w = wait_next(&mut retry_state) => w,
                };
                if !waited {
                    sounds.update_state(&app, &device_id, gen, "ended", Some(LOST));
                    break;
                }
                retry = true;
            }
        }
    }
    finish(&sounds, &device_id, gen);
}

fn finish(sounds: &PhoneSounds, device_id: &str, gen: u64) {
    sounds.finish_gen(device_id, gen);
}

/// Whether a loss after live playback resets the retry deadline (as `sound.rs` does).
fn reset_retry_after_live(frames: bool, live_for: Duration) -> bool {
    frames || live_for >= GIVE_UP
}

async fn wait_next(
    retry: &mut Option<(Instant, SystemTime, std::slice::Iter<'static, u64>)>,
) -> bool {
    let (deadline, wall_start, waits) = retry.get_or_insert_with(|| {
        (
            Instant::now() + GIVE_UP,
            SystemTime::now(),
            RETRY_SECS.iter(),
        )
    });
    if SystemTime::now()
        .duration_since(*wall_start)
        .unwrap_or_default()
        >= GIVE_UP
    {
        return false;
    }
    let Some(&secs) = waits.next() else {
        return false;
    };
    let at = Instant::now() + Duration::from_secs(secs);
    if at >= *deadline {
        return false;
    }
    sleep(at - Instant::now()).await;
    SystemTime::now()
        .duration_since(*wall_start)
        .unwrap_or_default()
        < GIVE_UP
}

/// Runs the sound attached to a helper mirror (Mirror or Show screen). Stops when `stop` is
/// set (the video ended) or the phone closes the audio stream. Its own output thread.
pub(crate) fn spawn_mirror(
    device_id: String,
    lookup: Lookup,
    stop: Arc<AtomicBool>,
    min_ms: u32,
) -> JoinHandle<()> {
    tauri::async_runtime::spawn(async move {
        let mut waits = RETRY_SECS.iter();
        let mut retry = false;
        loop {
            if stop.load(Ordering::Acquire) {
                return;
            }
            let Some(server) = lookup() else {
                return;
            };
            match server.open_phone_sound(&device_id, true, retry).await {
                Ok(stream) => {
                    if stop.load(Ordering::Acquire) {
                        server.end_phone_sound(&device_id).await;
                        return;
                    }
                    let jitter = Arc::new(Mutex::new(JitterBuffer::with_min_target_ms(min_ms)));
                    let _output = play_audio_into(Arc::clone(&jitter), Arc::new(|_| {}), None);
                    let _ = play_stream(stream, jitter, &stop).await;
                    if stop.load(Ordering::Acquire) {
                        return;
                    }
                    // A stream that broke while the mirror goes on is asked for again.
                    retry = true;
                }
                Err(PhoneSoundRefusal::Offline) => retry = true,
                // Refused, stopped on the phone or no helper: do not ask again by itself.
                Err(_) => return,
            }
            let Some(&secs) = waits.next() else {
                return;
            };
            let mut left = secs.saturating_mul(10);
            while left > 0 && !stop.load(Ordering::Acquire) {
                sleep(Duration::from_millis(100)).await;
                left -= 1;
            }
        }
    })
}

/// Whether this phone (by any adb serial) has a phone-sound session asking or playing.
pub(crate) fn active_for_serial(app: &AppHandle, serial: &str) -> bool {
    let Some(sounds) = app.try_state::<PhoneSounds>() else {
        return false;
    };
    if let Some(device_id) = serial.strip_prefix("companion-") {
        return sounds.is_active(device_id);
    }
    if serial.starts_with(SERIAL_PREFIX) {
        return sounds.is_active(serial.trim_start_matches(SERIAL_PREFIX));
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
                if app
                    .try_state::<super::screen::Screens>()
                    .is_some_and(|s| s.has_sound(&cmp.device_id))
                {
                    return true;
                }
            }
        }
    }
    false
}

/// Refuses Audio only over adb while this phone's sound already goes to the PC over the helper.
pub(crate) fn check_not_active_for_serial(
    app: &AppHandle,
    serial: &str,
) -> Result<(), &'static str> {
    if active_for_serial(app, serial) || adb_audio_active_for_serial(app, serial) {
        return Err(
            "Stop the phone's sound on this PC first before starting Audio only over debugging.",
        );
    }
    Ok(())
}

/// `adb_audio_active` by device id: an adb mirror or audio-only session of this phone.
pub(crate) fn adb_audio_active_for_serial(app: &AppHandle, serial: &str) -> bool {
    let audio_only = app
        .try_state::<crate::phone_hub::PhoneHubState>()
        .and_then(|hub| {
            hub.audio_only
                .lock()
                .ok()
                .map(|g| g.active.contains_key(serial))
        })
        .unwrap_or(false);
    let mirror = app
        .try_state::<crate::state::AppState>()
        .and_then(|st| {
            st.sessions.lock().ok().map(|g| {
                g.values().any(|s| {
                    s.serial == serial
                        && s.mode != "camera"
                        && !s
                            .args
                            .iter()
                            .any(|a| a == "--no-audio" || a == "--no-audio-playback")
                })
            })
        })
        .unwrap_or(false);
    audio_only || mirror
}

#[tauri::command]
pub fn phone_sound_start(app: AppHandle, device_id: String) -> Result<(), String> {
    app.state::<PhoneSounds>().start(&app, &device_id)
}

#[tauri::command]
pub fn phone_sound_stop(app: AppHandle, device_id: String) {
    app.state::<PhoneSounds>().stop(&app, &device_id);
}

#[tauri::command]
pub fn phone_sound_state(app: AppHandle, device_id: String) -> PhoneSoundState {
    app.state::<PhoneSounds>().state(&device_id)
}

pub fn on_app_exit(app: &AppHandle) {
    if let Some(sounds) = app.try_state::<PhoneSounds>() {
        tauri::async_runtime::block_on(sounds.stop_all());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyleap_proto::audio::AUDIO_PACKET_BYTES;

    #[test]
    fn raw_packets_of_4096_bytes_become_960_byte_frames_with_a_kept_remainder() {
        let mut framer = PcmFramer::new();
        let packet: Vec<u8> = (0..4096).map(|i| (i % 251) as u8).collect();
        let mut all_frames = Vec::new();
        for n in 0..4 {
            let cut = framer.push(n * 43_000, &packet);
            all_frames.extend(cut);
        }
        // 4 * 4096 = 16384 = 17 * 960 + 64
        assert_eq!(all_frames.len(), 17);
        assert_eq!(framer.remainder().len(), 64);
        assert!(all_frames
            .iter()
            .all(|(_, f)| f.len() == AUDIO_PACKET_BYTES));
        assert_eq!(
            all_frames.iter().map(|(s, _)| *s).collect::<Vec<_>>(),
            (0..17).collect::<Vec<_>>()
        );
        let mut got = Vec::new();
        for (_, f) in &all_frames {
            got.extend_from_slice(f);
        }
        got.extend_from_slice(framer.remainder());
        let mut expected = Vec::new();
        for _ in 0..4 {
            expected.extend_from_slice(&packet);
        }
        assert_eq!(got, expected, "no byte dropped or moved");
        // The next packet continues the same stream: 64 + 4096 = 4160 = 4 * 960 + 320.
        let next = framer.push(4 * 43_000, &packet);
        assert_eq!(next.len(), 4);
        assert_eq!(next[0].0, 17);
        assert_eq!(framer.remainder().len(), 320);
    }

    #[test]
    fn a_pts_gap_drops_the_partial_frame_and_advances_seq() {
        let mut framer = PcmFramer::new();
        framer.push(0, &[1u8; 4096]);
        let seq_before = framer.seq();
        let after_gap = framer.push(1_000_000, &[2u8; 4096]);
        // Partial frame dropped, no stitching across the gap.
        assert_eq!(after_gap.len(), 4);
        assert_eq!(framer.remainder().len(), 256);
        assert!(after_gap[0].0 > seq_before, "seq moved on by the gap");
        assert!(after_gap.iter().all(|(_, f)| f.iter().all(|b| *b == 2)));
    }

    #[test]
    fn audio_buffer_setting_maps_to_the_phone_sound_floor() {
        let v = |j: &str| serde_json::from_str::<serde_json::Value>(j).unwrap();
        assert_eq!(phone_sound_buffer_ms(None), PHONE_TARGET_MIN_MS);
        assert_eq!(
            phone_sound_buffer_ms(Some(&v("\"auto\""))),
            PHONE_TARGET_MIN_MS
        );
        assert_eq!(
            phone_sound_buffer_ms(Some(&v("\"bogus\""))),
            PHONE_TARGET_MIN_MS
        );
        assert_eq!(phone_sound_buffer_ms(Some(&v("50"))), 50);
        assert_eq!(phone_sound_buffer_ms(Some(&v("100"))), 100);
        assert_eq!(phone_sound_buffer_ms(Some(&v("200"))), 200);
        assert_eq!(phone_sound_buffer_ms(Some(&v("10"))), TARGET_MIN_MS);
        assert_eq!(phone_sound_buffer_ms(Some(&v("900"))), 200);
        assert_eq!(
            phone_sound_buffer_ms(Some(&serde_json::Value::Null)),
            PHONE_TARGET_MIN_MS
        );
    }

    #[test]
    fn stream_start_codec_ids_are_named() {
        assert_eq!(audio_start(RAW_CODEC_ID), AudioStart::Raw);
        assert_eq!(audio_start(DGRAM_CODEC_ID), AudioStart::Datagram);
        assert_eq!(audio_start(DIRECT_MEDIA_MAGIC), AudioStart::Direct);
        assert_eq!(audio_start(0), AudioStart::Disabled);
        assert_eq!(audio_start(1), AudioStart::Disabled);
        assert_eq!(audio_start(0x6f70_7573), AudioStart::Unsupported);
    }

    #[test]
    fn exclusion_both_orders_for_every_source() {
        assert!(check_phone_sound_conflict(false, false, false, false).is_ok());
        for (pc, adb, mirror, audio) in [
            (true, false, false, false),
            (false, true, false, false),
            (false, false, true, false),
            (false, false, false, true),
        ] {
            let err = check_phone_sound_conflict(pc, adb, mirror, audio).unwrap_err();
            assert!(!err.is_empty());
        }
        // Starting Audio only a second time is refused too.
        assert!(check_phone_sound_conflict(false, false, false, true).is_err());
    }

    #[test]
    fn a_loss_after_live_playback_resets_the_retry_deadline() {
        assert!(reset_retry_after_live(true, Duration::from_secs(1)));
        assert!(reset_retry_after_live(false, GIVE_UP));
        assert!(!reset_retry_after_live(false, Duration::from_secs(10)));
    }

    #[tokio::test]
    async fn wait_next_restarts_its_retry_round_when_cleared() {
        tokio::time::pause();
        let mut state = None;
        assert!(wait_next(&mut state).await);
        // A live stream clears the state: the next loss waits the first delay again.
        state = None;
        assert!(wait_next(&mut state).await);
    }

    #[test]
    fn logs_and_debug_state_hold_no_sound_content() {
        let state = PhoneSoundState {
            device_id: "abc".into(),
            state: "ending".into(),
            why: Some(NO_SOUND.into()),
        };
        let json = serde_json::to_string(&state).unwrap();
        assert!(!json.contains("pcm") && !json.contains("960") && !json.contains("raw"));
    }
}
