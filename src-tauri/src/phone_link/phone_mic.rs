//! The phone's microphone on this PC over the Companion link (SPEC-51).
//!
//! The phone captures raw PCM (48 kHz, stereo, 16-bit LE) and sends it on a QUIC stream. This
//! module cuts the bytes into the 5 ms (960-byte) frames of the shared `JitterBuffer` and plays
//! them on one Windows render output the user chose (the default output when none). Logs and
//! state hold counts, states and result codes only: never PCM bytes.

use super::server::{PhoneMicRefusal, PhoneMicStream, RETRY_SECS};
use anyleap_proto::audio::{
    JitterBuffer, AUDIO_PACKET_BYTES, PHONE_MIC_PROTO, PHONE_TARGET_MIN_MS,
};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use tauri::async_runtime::JoinHandle;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::oneshot;
use tokio::time::{sleep, timeout};

pub const PHONE_MIC_STATE_EVENT: &str = "phone-mic-state";
pub const PHONE_AUDIO_LEVEL_EVENT: &str = "phone-audio-level";

/// Live playback level (`0..=100`) for the phone microphone or Audio only card.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PhoneAudioLevel {
    pub device_id: String,
    /// `"mic"` | `"sound"`
    pub kind: String,
    pub level: u8,
}

pub fn emit_phone_audio_level(app: &AppHandle, device_id: &str, kind: &str, level: u8) {
    let payload = PhoneAudioLevel {
        device_id: device_id.to_string(),
        kind: kind.to_string(),
        level: level.min(100),
    };
    let _ = app.emit(PHONE_AUDIO_LEVEL_EVENT, payload);
}

/// No retry starts or waits past 55 s after the drop (the phone keeps its session for 60 s).
const GIVE_UP: Duration = Duration::from_secs(55);
const AWAKE_NOTE: Duration = Duration::from_secs(5);

const STOPPED_ON_PHONE: &str = "Stopped on the phone.";
const LOST: &str = "The connection to the phone was lost. Check that it is on the same Wi-Fi as this PC, then start again.";
const TOO_OLD: &str = "Update the Companion on the phone to use its microphone.";
const OFFLINE: &str = "The phone is not connected. Open AnyLeap Companion on the phone and check that it is on the same Wi-Fi as this PC.";

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PhoneMicState {
    pub device_id: String,
    /// `"idle"` | `"asking"` | `"live"` | `"lost"` | `"ended"`
    pub state: String,
    pub why: Option<String>,
    /// The render output chosen: `None` is the Windows default output.
    pub output: Option<String>,
}

impl PhoneMicState {
    pub fn idle(device_id: &str) -> Self {
        Self {
            device_id: device_id.to_string(),
            state: "idle".to_string(),
            why: None,
            output: None,
        }
    }
}

fn refusal_text(why: PhoneMicRefusal, retry: bool) -> &'static str {
    match why {
        PhoneMicRefusal::TooOld => TOO_OLD,
        PhoneMicRefusal::Offline => OFFLINE,
        PhoneMicRefusal::Declined if retry => STOPPED_ON_PHONE,
        PhoneMicRefusal::Declined => {
            "The microphone was declined on the phone. Start again and allow it on the phone."
        }
        PhoneMicRefusal::NobodyAnswered if retry => LOST,
        PhoneMicRefusal::NobodyAnswered => {
            "Nobody answered on the phone in time. Start again and answer on the phone."
        }
        PhoneMicRefusal::Busy => {
            "Another computer or another sound session is using this phone's microphone. Stop it, then start again."
        }
        PhoneMicRefusal::Failed => {
            "The phone could not start its microphone. Open AnyLeap Companion on the phone, then start again."
        }
    }
}

/// Pure exclusion rule on the PC (SPEC-51): the phone refuses a microphone session while PC
/// sound plays on it; this names that at once.
pub fn check_mic_conflict(pc_sound: bool) -> Result<(), &'static str> {
    if pc_sound {
        return Err("Stop PC sound on this phone first before using its microphone here.");
    }
    Ok(())
}

/// The output to start with: the default output, or a render endpoint that exists now.
pub fn pick_output(
    available: &[String],
    wanted: Option<&str>,
) -> Result<Option<String>, &'static str> {
    match wanted.filter(|id| !id.is_empty()) {
        None => Ok(None),
        Some(id) if available.iter().any(|a| a == id) => Ok(Some(id.to_string())),
        Some(_) => Err("That audio output is not available. Pick another one."),
    }
}

/// Cuts the phone's raw PCM bytes into the 5 ms (960-byte) frames of `JitterBuffer`.
/// The partial frame is kept across reads (16 KiB is not a multiple of 960). `seq` counts
/// 5 ms frames from the stream start.
#[derive(Debug)]
pub struct MicPcmFramer {
    rem: Vec<u8>,
    seq: u32,
}

impl Default for MicPcmFramer {
    fn default() -> Self {
        Self::new()
    }
}

impl MicPcmFramer {
    pub fn new() -> Self {
        Self {
            rem: Vec::with_capacity(AUDIO_PACKET_BYTES),
            seq: 0,
        }
    }

    pub fn push(&mut self, pcm: &[u8]) -> Vec<(u32, Vec<u8>)> {
        self.rem.extend_from_slice(pcm);
        let mut out = Vec::new();
        while self.rem.len() >= AUDIO_PACKET_BYTES {
            let rest = self.rem.split_off(AUDIO_PACKET_BYTES);
            let frame = std::mem::replace(&mut self.rem, rest);
            out.push((self.seq, frame));
            self.seq = self.seq.wrapping_add(1);
        }
        out
    }

    pub fn reset(&mut self) {
        self.rem.clear();
        self.seq = 0;
    }

    pub fn seq(&self) -> u32 {
        self.seq
    }

    pub fn pending(&self) -> usize {
        self.rem.len()
    }
}

fn play_audio_into(
    jitter: Arc<Mutex<JitterBuffer>>,
    output: Option<String>,
    on_open: Arc<dyn Fn(bool) + Send + Sync>,
    on_level: Option<Arc<dyn Fn(u8) + Send + Sync>>,
) -> OutputGuard {
    let stop = Arc::new(AtomicBool::new(false));
    let stop_c = Arc::clone(&stop);
    let thread = std::thread::spawn(move || {
        crate::kvm::audio::run_mic_playback(stop_c, jitter, output, on_open, on_level);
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
    /// The phone closed the stream cleanly (Stop or its right turned off).
    Clean,
    Stopped,
    Lost {
        frames: bool,
    },
}

async fn play_stream(
    stream: PhoneMicStream,
    jitter: Arc<Mutex<JitterBuffer>>,
    stop: &AtomicBool,
) -> Played {
    let PhoneMicStream {
        send: _send,
        mut recv,
        permit,
    } = stream;
    let _permit = permit;
    let mut framer = MicPcmFramer::new();
    let mut buf = vec![0u8; 16 * 1024];
    let mut frames = false;
    loop {
        if stop.load(Ordering::Acquire) {
            return Played::Stopped;
        }
        match recv.read(&mut buf).await {
            Ok(None) | Ok(Some(0)) => return Played::Clean,
            Ok(Some(n)) => {
                let cut = framer.push(&buf[..n]);
                if !cut.is_empty() {
                    frames = true;
                    let now = Instant::now();
                    if let Ok(mut jb) = jitter.lock() {
                        for (seq, pcm) in cut {
                            jb.push(seq, pcm, now);
                        }
                    }
                }
            }
            Err(_) => return Played::Lost { frames },
        }
    }
}

struct Entry {
    gen: u64,
    stop: Option<oneshot::Sender<bool>>,
    task: Option<JoinHandle<()>>,
    state: PhoneMicState,
}

pub struct PhoneMics {
    all: Mutex<HashMap<String, Entry>>,
    next_gen: AtomicU64,
}

impl Default for PhoneMics {
    fn default() -> Self {
        Self {
            all: Mutex::default(),
            next_gen: AtomicU64::new(1),
        }
    }
}

impl PhoneMics {
    pub fn state(&self, device_id: &str) -> PhoneMicState {
        self.all
            .lock()
            .unwrap()
            .get(device_id)
            .map(|e| e.state.clone())
            .unwrap_or_else(|| PhoneMicState::idle(device_id))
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
        let _ = app.emit(PHONE_MIC_STATE_EVENT, &next);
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
            let _ = app.emit(PHONE_MIC_STATE_EVENT, &entry.state);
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

    pub fn start(
        &self,
        app: &AppHandle,
        device_id: &str,
        output: Option<String>,
    ) -> Result<(), String> {
        check_can_start(app, device_id).map_err(str::to_string)?;
        let available: Vec<String> = crate::kvm::audio::list_render_outputs()
            .into_iter()
            .map(|o| o.id)
            .collect();
        let output = pick_output(&available, output.as_deref()).map_err(str::to_string)?;
        let lookup: super::phone_sound::Lookup = {
            let app = app.clone();
            Arc::new(move || super::state(&app).ok()?.server())
        };
        let gen = self.next_gen.fetch_add(1, Ordering::AcqRel);
        let (stop, stopped) = oneshot::channel();
        let initial = PhoneMicState {
            device_id: device_id.to_string(),
            state: "asking".to_string(),
            why: None,
            output: output.clone(),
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
        let _ = app.emit(PHONE_MIC_STATE_EVENT, &initial);
        let app_c = app.clone();
        let id_c = device_id.to_string();
        let task = tauri::async_runtime::spawn(async move {
            run(app_c, id_c, gen, output, lookup, stopped, before).await;
        });
        if let Some(entry) = all.get_mut(device_id).filter(|e| e.gen == gen) {
            entry.task = Some(task);
        }
        Ok(())
    }
}

/// Whether the phone may be asked: connected, protocol 15+, `Control.mic`, and no PC sound
/// playing on it.
fn check_can_start(app: &AppHandle, device_id: &str) -> Result<(), &'static str> {
    let pc_sound = app
        .try_state::<super::sound::PcSounds>()
        .is_some_and(|p| p.is_active(device_id));
    check_mic_conflict(pc_sound)?;
    let server = super::state(app).ok().and_then(|s| s.server());
    let Some(server) = server else {
        return Err(OFFLINE);
    };
    match server.peer_proto(device_id) {
        None => Err(OFFLINE),
        Some(proto) if proto < PHONE_MIC_PROTO => Err(TOO_OLD),
        Some(_) => {
            if server.control(device_id).is_some_and(|c| c.mic) {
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
    output: Option<String>,
    lookup: super::phone_sound::Lookup,
    mut stopped: oneshot::Receiver<bool>,
    before: Option<JoinHandle<()>>,
) {
    if let Some(before) = before {
        let _ = before.await;
    }
    let mics = app.state::<PhoneMics>();
    let mut retry = false;
    // Since the first loss that no live stream has made good: deadline, wall clock and waits left.
    let mut retry_state: Option<(Instant, SystemTime, std::slice::Iter<'static, u64>)> = None;
    let slept =
        |noted: SystemTime| SystemTime::now().duration_since(noted).unwrap_or_default() >= GIVE_UP;
    loop {
        mics.update_state(
            &app,
            &device_id,
            gen,
            if retry { "lost" } else { "asking" },
            None,
        );
        let server = lookup();
        let Some(server) = server else {
            mics.update_state(&app, &device_id, gen, "ended", Some(OFFLINE));
            break;
        };
        let opening = server.open_phone_mic(&device_id, retry);
        let answer = tokio::select! {
            biased;
            r = &mut stopped => {
                let tell = r.unwrap_or(false);
                if tell { server.end_phone_mic(&device_id).await; }
                return finish(&mics, &device_id, gen);
            }
            r = timeout(GIVE_UP, opening) => r,
        };
        let stream = match answer {
            Ok(Ok(stream)) => stream,
            Ok(Err(why)) => {
                if retry && matches!(why, PhoneMicRefusal::Offline) {
                    // The phone is briefly away: wait for the next try.
                    let ok = tokio::select! {
                        biased;
                        _ = &mut stopped => return finish(&mics, &device_id, gen),
                        w = wait_next(&mut retry_state) => w,
                    };
                    if ok {
                        retry = true;
                        continue;
                    }
                    mics.update_state(&app, &device_id, gen, "ended", Some(LOST));
                    break;
                }
                mics.update_state(
                    &app,
                    &device_id,
                    gen,
                    "ended",
                    Some(refusal_text(why, retry)),
                );
                break;
            }
            Err(_) => {
                mics.update_state(&app, &device_id, gen, "ended", Some(LOST));
                break;
            }
        };
        mics.update_state(&app, &device_id, gen, "live", None);
        let live_started = Instant::now();
        let mut noted = SystemTime::now();
        let jitter = Arc::new(Mutex::new(JitterBuffer::with_min_target_ms(
            PHONE_TARGET_MIN_MS,
        )));
        let app_level = app.clone();
        let id_level = device_id.clone();
        let on_level: Arc<dyn Fn(u8) + Send + Sync> = Arc::new(move |level| {
            emit_phone_audio_level(&app_level, &id_level, "mic", level);
        });
        let _output = play_audio_into(
            Arc::clone(&jitter),
            output.clone(),
            Arc::new(|_| {}),
            Some(on_level),
        );
        let no_stop = AtomicBool::new(false);
        let playing = play_stream(stream, Arc::clone(&jitter), &no_stop);
        tokio::pin!(playing);
        let played = loop {
            tokio::select! {
                biased;
                r = &mut stopped => {
                    let tell = r.unwrap_or(false);
                    if tell { server.end_phone_mic(&device_id).await; }
                    return finish(&mics, &device_id, gen);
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
                mics.update_state(&app, &device_id, gen, "ended", Some(STOPPED_ON_PHONE));
                break;
            }
            Played::Lost { frames } => {
                mics.update_state(&app, &device_id, gen, "lost", None);
                if slept(noted) {
                    mics.update_state(&app, &device_id, gen, "ended", Some(LOST));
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
                        if tell { server.end_phone_mic(&device_id).await; }
                        return finish(&mics, &device_id, gen);
                    }
                    w = wait_next(&mut retry_state) => w,
                };
                if !waited {
                    mics.update_state(&app, &device_id, gen, "ended", Some(LOST));
                    break;
                }
                retry = true;
            }
        }
    }
    finish(&mics, &device_id, gen);
}

fn finish(mics: &PhoneMics, device_id: &str, gen: u64) {
    mics.finish_gen(device_id, gen);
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

#[tauri::command]
pub fn phone_mic_start(
    app: AppHandle,
    device_id: String,
    output: Option<String>,
) -> Result<(), String> {
    app.state::<PhoneMics>().start(&app, &device_id, output)
}

#[tauri::command]
pub fn phone_mic_stop(app: AppHandle, device_id: String) {
    app.state::<PhoneMics>().stop(&app, &device_id);
}

#[tauri::command]
pub fn phone_mic_state(app: AppHandle, device_id: String) -> PhoneMicState {
    app.state::<PhoneMics>().state(&device_id)
}

#[tauri::command]
pub fn phone_mic_outputs() -> Vec<crate::kvm::audio::RenderOutput> {
    crate::kvm::audio::list_render_outputs()
}

pub fn on_app_exit(app: &AppHandle) {
    if let Some(mics) = app.try_state::<PhoneMics>() {
        tauri::async_runtime::block_on(mics.stop_all());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_reads_of_16kib_become_960_byte_frames_with_a_kept_remainder() {
        let mut framer = MicPcmFramer::new();
        let chunk: Vec<u8> = (0..16_384).map(|i| (i % 251) as u8).collect();
        // 16384 = 17 * 960 + 64
        let first = framer.push(&chunk);
        assert_eq!(first.len(), 17);
        assert_eq!(framer.pending(), 64);
        assert_eq!(framer.seq(), 17);
        assert!(first.iter().all(|(_, f)| f.len() == AUDIO_PACKET_BYTES));
        assert_eq!(
            first.iter().map(|(s, _)| *s).collect::<Vec<_>>(),
            (0..17).collect::<Vec<_>>()
        );
        let mut got = Vec::new();
        for (_, f) in &first {
            got.extend_from_slice(f);
        }
        got.extend_from_slice(&chunk[17 * AUDIO_PACKET_BYTES..]);
        assert_eq!(got, chunk, "no byte dropped or moved");
        // The next read continues the same stream: 64 + 4096 = 4 * 960 + 320.
        let next = framer.push(&chunk[..4096]);
        assert_eq!(next.len(), 4);
        assert_eq!(next[0].0, 17);
        assert_eq!(framer.pending(), 320);
        assert_eq!(framer.seq(), 21);
        framer.reset();
        assert_eq!((framer.seq(), framer.pending()), (0, 0));
    }

    #[test]
    fn odd_reads_keep_the_frame_alignment() {
        let mut framer = MicPcmFramer::new();
        let mut count = 0;
        for _ in 0..100 {
            count += framer.push(&[7u8; 37]).len();
        }
        // 3700 bytes = 3 * 960 + 820.
        assert_eq!(count, 3);
        assert_eq!(framer.pending(), 820);
        assert_eq!(framer.push(&[7u8; 140]).len(), 1);
        assert_eq!(framer.pending(), 0);
        assert_eq!(framer.seq(), 4);
    }

    #[test]
    fn pc_sound_excludes_the_microphone_on_the_pc() {
        assert!(check_mic_conflict(false).is_ok());
        assert!(check_mic_conflict(true).is_err());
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
    fn asking_live_or_lost_microphone_sessions_are_active() {
        let mics = PhoneMics::default();
        assert!(!mics.is_active("abc"));
        for state in ["asking", "live", "lost"] {
            mics.all.lock().unwrap().insert(
                "abc".into(),
                Entry {
                    gen: 1,
                    stop: None,
                    task: None,
                    state: PhoneMicState {
                        device_id: "abc".into(),
                        state: state.into(),
                        why: None,
                        output: None,
                    },
                },
            );
            assert!(mics.is_active("abc"), "{state}");
        }
        mics.all.lock().unwrap().get_mut("abc").unwrap().state.state = "idle".into();
        assert!(!mics.is_active("abc"));
    }

    #[test]
    fn the_output_is_default_or_an_existing_render_endpoint() {
        let available = vec!["cable".to_string(), "speakers".to_string()];
        assert_eq!(pick_output(&available, None), Ok(None));
        assert_eq!(pick_output(&available, Some("")), Ok(None));
        assert_eq!(
            pick_output(&available, Some("cable")),
            Ok(Some("cable".to_string()))
        );
        assert!(pick_output(&available, Some("gone")).is_err());
    }

    #[test]
    fn refusal_texts_are_specific_and_hold_no_pcm() {
        for why in [
            PhoneMicRefusal::TooOld,
            PhoneMicRefusal::Offline,
            PhoneMicRefusal::Declined,
            PhoneMicRefusal::NobodyAnswered,
            PhoneMicRefusal::Busy,
            PhoneMicRefusal::Failed,
        ] {
            for retry in [false, true] {
                let text = refusal_text(why, retry);
                assert!(!text.is_empty());
                assert!(!text.contains("pcm") && !text.contains("960"));
            }
        }
        assert_eq!(
            refusal_text(PhoneMicRefusal::Declined, true),
            STOPPED_ON_PHONE
        );
    }

    #[test]
    fn state_and_events_hold_no_audio_content() {
        let state = PhoneMicState {
            device_id: "abc".into(),
            state: "live".into(),
            why: Some(STOPPED_ON_PHONE.into()),
            output: Some("speakers".into()),
        };
        let json = serde_json::to_string(&state).unwrap();
        assert!(!json.contains("pcm") && !json.contains("960") && !json.contains("raw"));
        assert!(json.contains(r#""deviceId":"abc""#));
        assert!(json.contains(r#""output":"speakers""#));
    }

    #[test]
    fn audio_level_payload_is_camel_case_and_holds_no_audio_content() {
        let payload = PhoneAudioLevel {
            device_id: "abc".into(),
            kind: "sound".into(),
            level: 100,
        };
        assert_eq!(PHONE_AUDIO_LEVEL_EVENT, "phone-audio-level");
        let json = serde_json::to_string(&payload).unwrap();
        assert!(json.contains(r#""deviceId":"abc""#));
        assert!(json.contains(r#""kind":"sound""#));
        assert!(json.contains(r#""level":100"#));
        assert!(!json.contains("pcm"));
    }

    #[test]
    fn mic_frame_start_goes_through_the_shared_buffer() {
        // A short feed with no loss: every pushed frame comes out in order.
        let mut jb = JitterBuffer::new();
        let mut framer = MicPcmFramer::new();
        let now = Instant::now();
        let raw = [1u8; 9_600]; // 100 ms
        let mut cut = framer.push(&raw);
        assert_eq!(cut.len(), 10);
        for (seq, pcm) in cut.drain(..) {
            jb.push(seq, pcm, now);
        }
        assert!(jb.can_start(now + Duration::from_millis(40)));
        for i in 0..10u32 {
            let popped = jb.pop(now + Duration::from_millis(40));
            assert_eq!(popped.len(), AUDIO_PACKET_BYTES);
            assert!(popped.iter().all(|b| *b == 1), "frame {i} kept");
        }
    }
}
