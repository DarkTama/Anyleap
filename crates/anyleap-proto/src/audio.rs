//! Shared audio primitives for bridged sound (SPEC-39) and PC sound on the phone (SPEC-48).
//! Time is passed into `JitterBuffer` and `PauseClock` so simulations run the exact same code.

use crate::framing::write_frame;
use crate::transfer::TransferAnswer;
use quinn::{RecvStream, SendStream, VarInt};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::{oneshot, Notify};
use tokio::time::timeout;

/// First protocol version supporting PC sound on the phone (SPEC-48).
pub const PC_SOUND_PROTO: u32 = 13;
/// First protocol version supporting the phone's microphone on the PC (SPEC-51).
pub const PHONE_MIC_PROTO: u32 = 15;
pub const SOUND_MIME: &str = "audio/pcm";

pub const AUDIO_SAMPLE_RATE: u32 = 48_000;
pub const AUDIO_CHANNELS: u16 = 2;
pub const AUDIO_FRAME_MS: u16 = 5;
/// 48,000 Hz * 5 ms = 240 stereo frames per packet.
pub const AUDIO_FRAMES_PER_PACKET: usize = 240;
/// 240 frames * 2 channels * 2 bytes (i16 LE) = 960 bytes per packet.
pub const AUDIO_PACKET_BYTES: usize = 960;
/// Maximum frames queued on the PC before dropping oldest frames (40 * 5 ms = 200 ms).
pub const SOUND_BACKLOG_MAX_FRAMES: usize = 40;

/// The server's `raw` codec id (`\0raw`), sent on the stream after the phone sound answer.
pub const RAW_CODEC_ID: u32 = 0x0072_6177;
/// Codec id announcing phone sound frames as QUIC datagrams, followed by `session_id: u32 BE`
/// on the stream (SPEC-50).
pub const DGRAM_CODEC_ID: u32 = 0x4447_524D;
/// `"DIRC"`: the 4-byte answer body telling the PC that Helper streams this phone sound
/// directly on the TLS socket registered for the token (SPEC-52).
pub const DIRECT_MEDIA_MAGIC: u32 = 0x4449_5243;
/// Phone sound datagram kind: `[0x53][session_id: u32 BE][seq: u32 BE][pcm]`.
pub const PHONE_SOUND_DATAGRAM_KIND: u8 = 0x53;
/// `kind` (1) + `session_id` (4) + `seq` (4).
pub const PHONE_SOUND_DATAGRAM_HEADER: usize = 9;
/// One 5 ms PCM frame as a datagram: `9 + 960 = 969` bytes, below QUIC's 1200-byte minimum MTU.
pub const PHONE_SOUND_DATAGRAM_BYTES: usize = PHONE_SOUND_DATAGRAM_HEADER + AUDIO_PACKET_BYTES;
/// RTT Ping datagram: `[0x50][seq: u32 BE]`.
pub const PING_DATAGRAM_KIND: u8 = 0x50;
/// RTT Pong datagram: `[0x51][seq: u32 BE]`.
pub const PONG_DATAGRAM_KIND: u8 = 0x51;
pub const PING_DATAGRAM_BYTES: usize = 5;
/// How long a Ping datagram waits for its Pong before the caller falls back to QUIC's estimate.
pub const RTT_PING_TIMEOUT: Duration = Duration::from_secs(2);
/// A PTS step larger than this is a pause: the partial frame is dropped and `seq` moves on.
const PTS_GAP_US: u64 = 100_000;
/// The longest audio packet accepted from the server (its reads are 4096 bytes).
const MAX_AUDIO_PACKET: usize = 64 * 1024;

const FRAME_MS: u32 = AUDIO_FRAME_MS as u32;
pub const TARGET_MIN_MS: u32 = 40;
/// A phone playing PC sound needs room for Wi-Fi bursts and startup pulls from
/// `AudioTrack`, so its buffer floor is higher than the PC-to-PC bridge's.
pub const PHONE_TARGET_MIN_MS: u32 = 100;
const TARGET_MAX_MS: u32 = 250;
/// Added to a delay that was seen when the target grows.
const MARGIN_MS: u32 = 10;
/// Added when the audio device itself reports an underrun.
const UNDERRUN_GROW_MS: u32 = 20;
const CALM_BEFORE_SHRINK: Duration = Duration::from_secs(60);
const SHRINK_EVERY: Duration = Duration::from_secs(10);
const SHRINK_MS: u32 = 5;
/// More than this over the target is skipped.
const SKIP_OVER_MS: u32 = 100;
/// A `seq` further than this from the one expected starts anew.
const JUMP_FRAMES: i64 = 64;
/// The fill is averaged over about 2 s of playback.
const AVERAGE_PER_FRAME: f32 = FRAME_MS as f32 / 2000.0;
/// This far off the target gives the full change of speed.
const FULL_SPEED_AT_MS: f32 = 20.0;
const MAX_SPEED_CHANGE: f32 = 0.003;

/// The rate to ask the device for, if it differs enough from the one it has.
pub fn next_rate(applied_hz: f32, speed: f32) -> Option<f32> {
    let wanted = AUDIO_SAMPLE_RATE as f32 * speed;
    ((wanted - applied_hz).abs() >= MIN_RATE_CHANGE_HZ).then_some(wanted)
}

const MIN_RATE_CHANGE_HZ: f32 = 5.0;
/// Without speed control: this far off, one frame is skipped or repeated.
const STEP_OVER_MS: f32 = 15.0;
const STEP_EVERY: Duration = Duration::from_secs(1);

/// Shorter than this is the normal wait between two packets.
const SHORTEST_PAUSE: Duration = Duration::from_millis(30);

/// Makes `seq` stand for time: the capture sends nothing while nothing plays.
#[derive(Debug, Default)]
pub struct PauseClock {
    last_sound: Option<Instant>,
    was_empty: bool,
}

impl PauseClock {
    /// Told of every poll round with the sound read in it (zero for nothing or
    /// only silence). Returns how many frames to add to `seq` before sending.
    pub fn round(&mut self, now: Instant, read: Duration) -> u32 {
        if read.is_zero() {
            self.was_empty = true;
            return 0;
        }
        let after_empty = std::mem::take(&mut self.was_empty);
        let Some(last) = self.last_sound.replace(now) else {
            return 0;
        };
        // Without the sound read now: a thread that slept is no pause.
        let pause = now.saturating_duration_since(last).saturating_sub(read);
        if !after_empty || pause < SHORTEST_PAUSE {
            return 0;
        }
        let frame = u128::from(AUDIO_FRAME_MS) * 1000;
        ((pause.as_micros() + frame / 2) / frame) as u32
    }
}

/// What happened since the last call of [`JitterBuffer::take_stats`].
#[derive(Debug, Default, Clone, Copy)]
pub struct Stats {
    pub gaps: u32,
    pub gap_ms: u32,
    pub late: u32,
    pub lost: u32,
    pub skipped: u32,
    pub target_ms: u32,
    pub fill_ms: u32,
}

/// Sequence-ordered buffer of 5 ms PCM frames. `seq` stands for time.
#[derive(Debug)]
pub struct JitterBuffer {
    /// Keyed by `seq` counted on past `u32::MAX`.
    frames: BTreeMap<i64, Vec<u8>>,
    /// The number to play next; `None` until a stream's first frame.
    next: Option<i64>,
    newest: i64,
    playing: bool,
    /// Something of this stream was played, so older numbers are late.
    played: bool,
    /// While waiting: when the first frame came in.
    waiting_since: Option<Instant>,
    /// When the buffer last ran empty.
    empty_since: Option<Instant>,
    last_frame: Option<Vec<u8>>,
    repeated: bool,
    target_ms: u32,
    /// The lowest target this buffer may shrink back to.
    min_target_ms: u32,
    average_ms: f32,
    shrink_at: Option<Instant>,
    step_mode: bool,
    stepped_at: Option<Instant>,
    stats: Stats,
}

impl Default for JitterBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl JitterBuffer {
    pub fn new() -> Self {
        Self::with_min_target_ms(TARGET_MIN_MS)
    }

    /// A buffer that starts at and never shrinks below `min_target_ms`.
    /// Values are clamped to the supported target range.
    pub fn with_min_target_ms(min_target_ms: u32) -> Self {
        let min_target_ms = min_target_ms.clamp(TARGET_MIN_MS, TARGET_MAX_MS);
        Self {
            frames: BTreeMap::new(),
            next: None,
            newest: 0,
            playing: false,
            played: false,
            waiting_since: None,
            empty_since: None,
            last_frame: None,
            repeated: false,
            target_ms: min_target_ms,
            min_target_ms,
            average_ms: 0.0,
            shrink_at: None,
            step_mode: false,
            stepped_at: None,
            stats: Stats::default(),
        }
    }

    /// For a stream start or a device change. The target stays.
    pub fn clear(&mut self) {
        self.frames.clear();
        self.next = None;
        self.playing = false;
        self.played = false;
        self.waiting_since = None;
        self.empty_since = None;
        self.last_frame = None;
        self.repeated = false;
    }

    /// For a device that cannot change its speed.
    pub fn set_step_mode(&mut self, on: bool) {
        self.step_mode = on;
    }

    pub fn push(&mut self, seq: u32, pcm: Vec<u8>, now: Instant) {
        if pcm.is_empty() {
            return;
        }
        let mut key = self.newest + i64::from(seq.wrapping_sub(self.newest as u32) as i32);
        if self.next.is_some() && (key - self.newest - 1).abs() > JUMP_FRAMES {
            self.clear();
        }
        match self.next {
            None => {
                key = i64::from(seq);
                self.next = Some(key);
                self.newest = key;
            }
            Some(next) if key < next => {
                if self.played {
                    self.stats.late += 1;
                    self.grow((next - key) as u32 * FRAME_MS + MARGIN_MS, now);
                    return;
                }
                self.next = Some(key);
            }
            Some(next) => {
                // The very next number after running empty was due: the
                // network held it. A jump was a pause or a loss.
                if let Some(since) = self.empty_since.take() {
                    if key == next {
                        let empty_ms = now.saturating_duration_since(since).as_millis() as u32;
                        self.stats.gaps += 1;
                        self.stats.gap_ms += empty_ms;
                        self.grow(empty_ms + MARGIN_MS, now);
                    }
                }
            }
        }
        self.newest = self.newest.max(key);
        self.frames.insert(key, pcm);
        if !self.playing {
            self.waiting_since.get_or_insert(now);
        }
        self.skip_overflow();
    }

    /// Whether playback is running or enough is buffered to start now.
    /// The Android loop waits for this before priming `AudioTrack`.
    pub fn can_start(&self, now: Instant) -> bool {
        if self.playing {
            return true;
        }
        let Some(&first) = self.frames.keys().next() else {
            return false;
        };
        let held = (self.newest - first + 1) as u32 * FRAME_MS;
        held >= self.target_ms || self.waited_for_start(now)
    }

    fn waited_for_start(&self, now: Instant) -> bool {
        self.waiting_since.is_some_and(|since| {
            now.saturating_duration_since(since) >= Duration::from_millis(u64::from(self.target_ms))
        })
    }

    /// An audio device underrun: grow the cushion and delay shrinking.
    pub fn note_underrun(&mut self, now: Instant) {
        self.grow(UNDERRUN_GROW_MS, now);
    }

    /// Always one frame.
    pub fn pop(&mut self, now: Instant) -> Vec<u8> {
        if self.target_ms > self.min_target_ms && self.shrink_at.is_some_and(|at| now >= at) {
            self.target_ms = (self.target_ms - SHRINK_MS).max(self.min_target_ms);
            self.shrink_at = Some(now + SHRINK_EVERY);
        }

        if !self.playing {
            let Some(&first) = self.frames.keys().next() else {
                return silence();
            };
            let held = (self.newest - first + 1) as u32 * FRAME_MS;
            if held < self.target_ms && !self.waited_for_start(now) {
                return silence();
            }
            self.playing = true;
            self.played = true;
            self.next = Some(first);
            self.average_ms = held as f32;
            self.repeated = false;
        }

        if self.step_mode {
            if let Some(frame) = self.step(now) {
                return frame;
            }
        }
        let next = self.next.unwrap_or_default();
        let fill = self.fill_ms() as f32;
        if let Some(frame) = self.frames.remove(&next) {
            self.average_ms += (fill - self.average_ms) * AVERAGE_PER_FRAME;
            self.next = Some(next + 1);
            self.last_frame = Some(frame.clone());
            self.repeated = false;
            return frame;
        }
        if self.frames.is_empty() {
            // Wait here, without counting on.
            self.playing = false;
            self.waiting_since = None;
            self.empty_since = Some(now);
        } else {
            self.stats.lost += 1;
            self.next = Some(next + 1);
        }
        self.conceal()
    }

    /// One frame skipped or repeated, at most once a second. A repeat is
    /// returned; a skip only moves on.
    fn step(&mut self, now: Instant) -> Option<Vec<u8>> {
        let off = self.average_ms - self.target_ms as f32;
        let too_soon = self
            .stepped_at
            .is_some_and(|at| now.saturating_duration_since(at) < STEP_EVERY);
        if off.abs() <= STEP_OVER_MS || too_soon {
            return None;
        }
        let next = self.next?;
        if off > 0.0 {
            self.frames.remove(&next)?;
            self.next = Some(next + 1);
            self.average_ms -= FRAME_MS as f32;
            self.stats.skipped += 1;
            self.stepped_at = Some(now);
            None
        } else {
            let again = self.last_frame.clone()?;
            self.average_ms += FRAME_MS as f32;
            self.stepped_at = Some(now);
            Some(again)
        }
    }

    /// How fast to play, `0.997..=1.003`.
    pub fn speed(&self) -> f32 {
        if !self.playing || self.step_mode {
            return 1.0;
        }
        let off = (self.average_ms - self.target_ms as f32) / FULL_SPEED_AT_MS;
        1.0 + off.clamp(-1.0, 1.0) * MAX_SPEED_CHANGE
    }

    pub fn take_stats(&mut self) -> Stats {
        let mut stats = std::mem::take(&mut self.stats);
        stats.target_ms = self.target_ms;
        stats.fill_ms = if self.playing {
            self.average_ms.round() as u32
        } else {
            self.fill_ms()
        };
        stats
    }

    /// The time from the next frame to play to the newest one held.
    fn fill_ms(&self) -> u32 {
        let first = if self.playing {
            self.next
        } else {
            self.frames.keys().next().copied()
        };
        match first {
            Some(first) if !self.frames.is_empty() => (self.newest - first + 1) as u32 * FRAME_MS,
            _ => 0,
        }
    }

    fn skip_overflow(&mut self) {
        if self.fill_ms() <= self.target_ms + SKIP_OVER_MS {
            return;
        }
        let first_kept = self.newest - i64::from(self.target_ms / FRAME_MS) + 1;
        let kept = self.frames.split_off(&first_kept);
        self.stats.skipped += self.frames.len() as u32;
        self.frames = kept;
        if self.playing {
            self.next = Some(first_kept);
            self.average_ms = self.target_ms as f32;
        }
    }

    fn grow(&mut self, by_ms: u32, now: Instant) {
        self.target_ms = self.target_ms.saturating_add(by_ms).min(TARGET_MAX_MS);
        self.shrink_at = Some(now + CALM_BEFORE_SHRINK);
    }

    /// The last frame once more, then silence.
    fn conceal(&mut self) -> Vec<u8> {
        match &self.last_frame {
            Some(last) if !self.repeated => {
                self.repeated = true;
                last.clone()
            }
            _ => silence(),
        }
    }
}

fn silence() -> Vec<u8> {
    vec![0u8; AUDIO_PACKET_BYTES]
}

/// Encodes one PC-sound frame as `[seq: u32 BE][len: u16 BE][pcm]`.
pub fn encode_sound_frame(seq: u32, pcm: &[u8]) -> Option<Vec<u8>> {
    if pcm.is_empty() || pcm.len() > AUDIO_PACKET_BYTES {
        return None;
    }
    let mut out = Vec::with_capacity(6 + pcm.len());
    out.extend_from_slice(&seq.to_be_bytes());
    out.extend_from_slice(&(pcm.len() as u16).to_be_bytes());
    out.extend_from_slice(pcm);
    Some(out)
}

/// Reads the next PC-sound frame. `Ok(None)` means the stream ended cleanly between frames.
pub async fn read_sound_frame<R: AsyncRead + Unpin>(
    r: &mut R,
) -> io::Result<Option<(u32, Vec<u8>)>> {
    let mut head = [0u8; 6];
    let mut got = 0;
    while got < head.len() {
        match r.read(&mut head[got..]).await? {
            0 if got == 0 => return Ok(None),
            0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            n => got += n,
        }
    }
    let seq = u32::from_be_bytes(head[..4].try_into().unwrap());
    let len = u16::from_be_bytes(head[4..].try_into().unwrap()) as usize;
    if len == 0 || len > AUDIO_PACKET_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "bad audio frame size",
        ));
    }
    let mut pcm = vec![0u8; len];
    r.read_exact(&mut pcm).await?;
    Ok(Some((seq, pcm)))
}

/// Encodes one 5 ms PCM frame as `[0x53][session_id: u32 BE][seq: u32 BE][pcm]`.
pub fn encode_phone_sound_datagram(session_id: u32, seq: u32, pcm: &[u8]) -> Option<Vec<u8>> {
    if pcm.len() != AUDIO_PACKET_BYTES {
        return None;
    }
    let mut out = Vec::with_capacity(PHONE_SOUND_DATAGRAM_BYTES);
    out.push(PHONE_SOUND_DATAGRAM_KIND);
    out.extend_from_slice(&session_id.to_be_bytes());
    out.extend_from_slice(&seq.to_be_bytes());
    out.extend_from_slice(pcm);
    Some(out)
}

/// Decodes a phone sound datagram into `(session_id, seq, pcm)`; `None` for any other bytes.
pub fn decode_phone_sound_datagram(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if bytes.len() != PHONE_SOUND_DATAGRAM_BYTES || bytes[0] != PHONE_SOUND_DATAGRAM_KIND {
        return None;
    }
    let session_id = u32::from_be_bytes(bytes[1..5].try_into().ok()?);
    let seq = u32::from_be_bytes(bytes[5..9].try_into().ok()?);
    Some((
        session_id,
        seq,
        bytes[PHONE_SOUND_DATAGRAM_HEADER..].to_vec(),
    ))
}

/// Encodes a 5-byte RTT Ping datagram: `[0x50][seq: u32 BE]`.
pub fn encode_ping_datagram(seq: u32) -> [u8; PING_DATAGRAM_BYTES] {
    let mut out = [0u8; PING_DATAGRAM_BYTES];
    out[0] = PING_DATAGRAM_KIND;
    out[1..].copy_from_slice(&seq.to_be_bytes());
    out
}

/// Encodes a 5-byte RTT Pong datagram: `[0x51][seq: u32 BE]`.
pub fn encode_pong_datagram(seq: u32) -> [u8; PING_DATAGRAM_BYTES] {
    let mut out = encode_ping_datagram(seq);
    out[0] = PONG_DATAGRAM_KIND;
    out
}

/// Decodes a Ping or Pong datagram as `(kind, seq)`; `None` for any other datagram.
pub fn decode_ping_datagram(bytes: &[u8]) -> Option<(u8, u32)> {
    if bytes.len() != PING_DATAGRAM_BYTES
        || (bytes[0] != PING_DATAGRAM_KIND && bytes[0] != PONG_DATAGRAM_KIND)
    {
        return None;
    }
    let seq = u32::from_be_bytes(bytes[1..].try_into().ok()?);
    Some((bytes[0], seq))
}

/// Pending Ping datagram waiters of one connection, resolved when the matching Pong arrives.
#[derive(Default)]
pub struct PingWaiter {
    next: AtomicU32,
    pending: Mutex<HashMap<u32, oneshot::Sender<()>>>,
}

impl PingWaiter {
    pub fn new() -> Self {
        Self::default()
    }

    fn next_seq(&self) -> u32 {
        loop {
            let seq = self.next.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
            if seq != 0 {
                return seq;
            }
        }
    }

    /// Completes the waiter of `seq`, if that Ping is still waiting.
    pub fn resolve_pong(&self, seq: u32) {
        if let Some(tx) = self.pending.lock().unwrap().remove(&seq) {
            let _ = tx.send(());
        }
    }

    /// Sends a Ping datagram on `conn` and waits up to `wait` for its Pong: round-trip in ms.
    /// `None` when datagrams are unavailable, the send fails or no Pong comes in time.
    pub async fn measure(&self, conn: &quinn::Connection, wait: Duration) -> Option<u32> {
        conn.max_datagram_size()?;
        let seq = self.next_seq();
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(seq, tx);
        let started = Instant::now();
        if conn
            .send_datagram(Vec::from(encode_ping_datagram(seq)).into())
            .is_err()
        {
            self.pending.lock().unwrap().remove(&seq);
            return None;
        }
        match timeout(wait, rx).await {
            Ok(Ok(())) => Some(started.elapsed().as_millis().min(u128::from(u32::MAX)) as u32),
            _ => {
                self.pending.lock().unwrap().remove(&seq);
                None
            }
        }
    }
}

/// Cuts the server's raw PCM bytes into the 5 ms (960-byte) frames of `JitterBuffer`.
/// The partial frame is kept across packets (4096 is not a multiple of 960), and dropped
/// only on a PTS gap or stream end. `seq` stands for time in 5 ms steps.
pub struct PcmFramer {
    rem: Vec<u8>,
    seq: u32,
    last_pts_us: Option<u64>,
}

impl Default for PcmFramer {
    fn default() -> Self {
        Self::new()
    }
}

impl PcmFramer {
    pub fn new() -> Self {
        Self {
            rem: Vec::with_capacity(AUDIO_PACKET_BYTES),
            seq: 0,
            last_pts_us: None,
        }
    }

    pub fn push(&mut self, pts_us: u64, pcm: &[u8]) -> Vec<(u32, Vec<u8>)> {
        if let Some(last) = self.last_pts_us {
            if pts_us > last && pts_us - last > PTS_GAP_US {
                // A pause: do not stitch the partial frame across it.
                self.rem.clear();
                self.seq = self.seq.wrapping_add(((pts_us - last) / 5000) as u32);
            }
        }
        self.last_pts_us = Some(pts_us);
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
        self.last_pts_us = None;
    }

    pub fn seq(&self) -> u32 {
        self.seq
    }

    /// Bytes of the partial frame held for the next packet.
    pub fn remainder(&self) -> &[u8] {
        &self.rem
    }
}

/// Reads the 4-byte codec id at the start of the server's audio stream.
pub async fn read_audio_start<R: AsyncRead + Unpin>(r: &mut R) -> io::Result<Option<u32>> {
    let mut head = [0u8; 4];
    let mut got = 0;
    while got < head.len() {
        match r.read(&mut head[got..]).await? {
            0 if got == 0 => return Ok(None),
            0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            n => got += n,
        }
    }
    Ok(Some(u32::from_be_bytes(head)))
}

/// One server audio packet; `None` at a clean end between packets.
pub async fn read_audio_packet<R: AsyncRead + Unpin>(
    r: &mut R,
) -> io::Result<Option<(u64, bool, Vec<u8>)>> {
    let mut head = [0u8; 12];
    let mut got = 0;
    while got < head.len() {
        match r.read(&mut head[got..]).await? {
            0 if got == 0 => return Ok(None),
            0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            n => got += n,
        }
    }
    let flags = u64::from_be_bytes(head[..8].try_into().unwrap());
    let size = u32::from_be_bytes(head[8..].try_into().unwrap()) as usize;
    if flags & (1 << 63) != 0 || size > MAX_AUDIO_PACKET {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "audio packet"));
    }
    let config = flags & (1 << 62) != 0;
    let pts_us = flags & !((1 << 62) | (1 << 61));
    let mut payload = vec![0u8; size];
    r.read_exact(&mut payload).await?;
    Ok(Some((pts_us, config, payload)))
}

/// Bounded queue keeping at most `max_frames` (default 200 ms = 40 frames) awaiting send on the PC.
/// Beyond that, the oldest whole frames are dropped so `seq` advances and delay cannot grow.
#[derive(Debug)]
pub struct SoundBacklog {
    frames: VecDeque<(u32, Vec<u8>)>,
    max_frames: usize,
    dropped: u64,
}

impl Default for SoundBacklog {
    fn default() -> Self {
        Self::new(SOUND_BACKLOG_MAX_FRAMES)
    }
}

impl SoundBacklog {
    pub fn new(max_frames: usize) -> Self {
        Self {
            frames: VecDeque::with_capacity(max_frames),
            max_frames: max_frames.max(1),
            dropped: 0,
        }
    }

    /// Enqueues `(seq, pcm)`. Returns `true` when an older frame was dropped to keep the cap.
    pub fn push(&mut self, seq: u32, pcm: Vec<u8>) -> bool {
        let mut dropped = false;
        while self.frames.len() >= self.max_frames {
            self.frames.pop_front();
            self.dropped += 1;
            dropped = true;
        }
        self.frames.push_back((seq, pcm));
        dropped
    }

    pub fn pop(&mut self) -> Option<(u32, Vec<u8>)> {
        self.frames.pop_front()
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    pub fn dropped(&self) -> u64 {
        self.dropped
    }
}

/// Shared PC-side queue between the capture thread and the async QUIC writer.
#[derive(Clone)]
pub struct SoundQueue {
    inner: Arc<SoundQueueInner>,
}

struct SoundQueueInner {
    backlog: Mutex<SoundBacklog>,
    closed: AtomicBool,
    wake: Notify,
}

impl SoundQueue {
    pub fn new(max_frames: usize) -> Self {
        Self {
            inner: Arc::new(SoundQueueInner {
                backlog: Mutex::new(SoundBacklog::new(max_frames)),
                closed: AtomicBool::new(false),
                wake: Notify::new(),
            }),
        }
    }

    /// Pushes one captured frame without blocking. Returns `true` if an old frame was dropped.
    pub fn push(&self, seq: u32, pcm: Vec<u8>) -> bool {
        if self.inner.closed.load(Ordering::Acquire) {
            return false;
        }
        let dropped = self.inner.backlog.lock().unwrap().push(seq, pcm);
        self.inner.wake.notify_one();
        dropped
    }

    pub fn close(&self) {
        self.inner.closed.store(true, Ordering::Release);
        self.inner.wake.notify_waiters();
    }

    #[cfg(test)]
    pub fn dropped(&self) -> u64 {
        self.inner.backlog.lock().unwrap().dropped()
    }

    /// Waits for the next frame, or `None` once closed and drained.
    pub async fn pop(&self) -> Option<(u32, Vec<u8>)> {
        loop {
            let notified = self.inner.wake.notified();
            if let Some(frame) = self.inner.backlog.lock().unwrap().pop() {
                return Some(frame);
            }
            if self.inner.closed.load(Ordering::Acquire) {
                return None;
            }
            notified.await;
        }
    }
}

impl Default for SoundQueue {
    fn default() -> Self {
        Self::new(SOUND_BACKLOG_MAX_FRAMES)
    }
}

/// Writes queued frames from `queue` to `send` until closed or the stream errors/stops.
/// Sets `sent_any` to `true` once at least one audio frame has been written.
pub async fn send_sound(
    mut send: SendStream,
    queue: SoundQueue,
    sent_any: &AtomicBool,
) -> io::Result<()> {
    let _ = send.set_priority(0);
    while let Some((seq, pcm)) = queue.pop().await {
        let Some(frame) = encode_sound_frame(seq, &pcm) else {
            continue;
        };
        send.write_all(&frame).await?;
        sent_any.store(true, Ordering::Release);
    }
    send.finish().map_err(io::Error::other)?;
    Ok(())
}

/// Phone-side listener notified once when a PC sound stream ends.
#[cfg_attr(feature = "ffi", uniffi::export(callback_interface))]
pub trait SoundListener: Send + Sync {
    /// `clean` is `true` when the PC ended the stream normally; `false` on link/read loss.
    fn on_ended(&self, clean: bool);
}

/// Phone-side receiver buffer exported through UniFFI for `AudioTrack` playback.
#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct PcSoundPlayer {
    buffer: Mutex<JitterBuffer>,
    paused: AtomicBool,
    stopped: AtomicBool,
    ended: AtomicBool,
    stop_notify: Notify,
    listener: Mutex<Option<Box<dyn SoundListener>>>,
}

#[cfg_attr(feature = "ffi", uniffi::export)]
impl PcSoundPlayer {
    #[cfg_attr(feature = "ffi", uniffi::constructor)]
    pub fn new(listener: Box<dyn SoundListener>) -> Arc<Self> {
        Arc::new(Self {
            buffer: Mutex::new(JitterBuffer::with_min_target_ms(PHONE_TARGET_MIN_MS)),
            paused: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
            ended: AtomicBool::new(false),
            stop_notify: Notify::new(),
            listener: Mutex::new(Some(listener)),
        })
    }

    /// True once enough frames are buffered to start or resume `AudioTrack`.
    pub fn ready(&self) -> bool {
        if self.paused.load(Ordering::Acquire) || self.stopped.load(Ordering::Acquire) {
            return false;
        }
        self.buffer.lock().unwrap().can_start(Instant::now())
    }

    /// The device reported an underrun: play with a larger cushion.
    pub fn note_underrun(&self) {
        if self.paused.load(Ordering::Acquire) || self.stopped.load(Ordering::Acquire) {
            return;
        }
        self.buffer.lock().unwrap().note_underrun(Instant::now());
    }

    /// Pops `frames` consecutive 5 ms frames (at most 64 per call) for `AudioTrack.write`.
    pub fn pop_chunk(&self, frames: u32) -> Vec<u8> {
        let count = frames.clamp(1, 64) as usize;
        if self.paused.load(Ordering::Acquire) || self.stopped.load(Ordering::Acquire) {
            return vec![0u8; count * AUDIO_PACKET_BYTES];
        }
        let now = Instant::now();
        let mut out = Vec::with_capacity(count * AUDIO_PACKET_BYTES);
        let mut jb = self.buffer.lock().unwrap();
        for _ in 0..count {
            out.extend_from_slice(&jb.pop(now));
        }
        out
    }

    pub fn speed(&self) -> f32 {
        if self.paused.load(Ordering::Acquire) || self.stopped.load(Ordering::Acquire) {
            return 1.0;
        }
        self.buffer.lock().unwrap().speed()
    }

    pub fn set_step_mode(&self, on: bool) {
        self.buffer.lock().unwrap().set_step_mode(on);
    }

    /// Pauses or resumes playback; clears buffered frames so resume refills cleanly.
    pub fn set_paused(&self, paused: bool) {
        let prev = self.paused.swap(paused, Ordering::AcqRel);
        if prev != paused {
            self.buffer.lock().unwrap().clear();
        }
    }

    /// Stops playback from the phone side so the QUIC writer closes cleanly.
    pub fn stop(&self) {
        if !self.stopped.swap(true, Ordering::AcqRel) {
            self.buffer.lock().unwrap().clear();
            self.stop_notify.notify_waiters();
        }
    }
}

impl PcSoundPlayer {
    pub fn push_at(&self, seq: u32, pcm: Vec<u8>, now: Instant) {
        if self.paused.load(Ordering::Acquire) || self.stopped.load(Ordering::Acquire) {
            return;
        }
        self.buffer.lock().unwrap().push(seq, pcm, now);
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    pub fn notify_ended(&self, clean: bool) {
        if self.ended.swap(true, Ordering::AcqRel) {
            return;
        }
        if let Some(listener) = self.listener.lock().unwrap().take() {
            listener.on_ended(clean);
        }
    }
}

/// How a PC sound stream ended on the phone.
#[derive(Debug, PartialEq, Eq)]
pub enum SoundEnd {
    /// PC closed its send stream cleanly (`PcSoundEnd`).
    Ended,
    /// Phone stopped playback (`Stop`, permission revoked, or `AUDIOFOCUS_LOSS`).
    Stopped,
    /// Link broke or frame decoding failed.
    Broken,
}

const STOP_WAIT: Duration = Duration::from_secs(2);

/// Phone side: answers `FromPc::PcSound` with `Bytes { size: None, mime: "audio/pcm" }`
/// and feeds incoming PCM frames into `player` until the PC closes, the phone stops, or the link breaks.
pub async fn serve_sound(
    mut send: SendStream,
    mut recv: RecvStream,
    player: Arc<PcSoundPlayer>,
) -> SoundEnd {
    if player.is_stopped() {
        let _ = write_frame(&mut send, &TransferAnswer::NotAllowed).await;
        let _ = send.finish();
        let _ = recv.stop(VarInt::from_u32(0));
        return SoundEnd::Stopped;
    }
    let _ = send.set_priority(0);
    let answer = TransferAnswer::Bytes {
        size: None,
        mime: SOUND_MIME.into(),
    };
    if write_frame(&mut send, &answer).await.is_err() {
        player.notify_ended(false);
        return SoundEnd::Broken;
    }
    let stopped = send.stopped();
    tokio::pin!(stopped);
    loop {
        let notify = player.stop_notify.notified();
        if player.is_stopped() {
            let _ = send.finish();
            let _ = timeout(STOP_WAIT, &mut stopped).await;
            let _ = recv.stop(VarInt::from_u32(0));
            return SoundEnd::Stopped;
        }
        tokio::select! {
            biased;
            _ = notify => {
                if player.is_stopped() {
                    let _ = send.finish();
                    let _ = timeout(STOP_WAIT, &mut stopped).await;
                    let _ = recv.stop(VarInt::from_u32(0));
                    return SoundEnd::Stopped;
                }
            }
            _ = &mut stopped => {
                player.notify_ended(false);
                return SoundEnd::Broken;
            }
            res = read_sound_frame(&mut recv) => match res {
                Ok(Some((seq, pcm))) => {
                    player.push_at(seq, pcm, Instant::now());
                }
                Ok(None) => {
                    let _ = send.finish();
                    player.notify_ended(true);
                    return SoundEnd::Ended;
                }
                Err(_) => {
                    player.notify_ended(false);
                    return SoundEnd::Broken;
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "audio_tests.rs"]
mod tests;
