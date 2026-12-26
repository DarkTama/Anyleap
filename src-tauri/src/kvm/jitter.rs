//! The Main PC's buffer for bridged sound (SPEC-39). Time is passed in, so a
//! simulation runs this very code.

use super::audio::{AUDIO_FRAME_MS, AUDIO_PACKET_BYTES, AUDIO_SAMPLE_RATE};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

const FRAME_MS: u32 = AUDIO_FRAME_MS as u32;
const TARGET_MIN_MS: u32 = 40;
const TARGET_MAX_MS: u32 = 150;
/// Added to a delay that was seen when the target grows.
const MARGIN_MS: u32 = 10;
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
            target_ms: TARGET_MIN_MS,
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

    /// Always one frame.
    pub fn pop(&mut self, now: Instant) -> Vec<u8> {
        if self.target_ms > TARGET_MIN_MS && self.shrink_at.is_some_and(|at| now >= at) {
            self.target_ms = (self.target_ms - SHRINK_MS).max(TARGET_MIN_MS);
            self.shrink_at = Some(now + SHRINK_EVERY);
        }

        if !self.playing {
            let Some(&first) = self.frames.keys().next() else {
                return silence();
            };
            let waited = self.waiting_since.is_some_and(|since| {
                now.saturating_duration_since(since)
                    >= Duration::from_millis(u64::from(self.target_ms))
            });
            let held = (self.newest - first + 1) as u32 * FRAME_MS;
            if held < self.target_ms && !waited {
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

#[cfg(test)]
#[path = "jitter_tests.rs"]
mod tests;
