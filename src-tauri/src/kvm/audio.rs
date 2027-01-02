use super::debug_log;
use super::jitter::{next_rate, JitterBuffer, Stats};
use super::media_keys;
use super::protocol::{encode_audio_datagram, AudioDatagram, KvmPacket, Outbound};
pub use anyleap_proto::audio::{
    PauseClock, AUDIO_CHANNELS, AUDIO_FRAMES_PER_PACKET, AUDIO_FRAME_MS, AUDIO_PACKET_BYTES,
    AUDIO_SAMPLE_RATE,
};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use tokio::sync::{broadcast, mpsc};

/// Digital silence threshold for runtime silence guard (16-bit PCM normalized).
pub const CAPTURE_SILENCE_THRESHOLD: f32 = 0.0005;
/// Continuous mismatch window (~1 s) before muting falls back to endpoint loopback.
pub const SILENCE_GUARD_TRIGGER_MS: u64 = 1000;

pub const LINKED_MUTE_UNMUTED: &str = "unmuted";
pub const LINKED_MUTE_MUTED: &str = "muted";
pub const LINKED_MUTE_UNSUPPORTED: &str = "unsupported";

/// Selects what PC audio capture records (SPEC-48).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureSource {
    /// Default output mix excluding AnyLeap and its child processes.
    SystemExceptSelf,
    /// A specific Windows render endpoint ID (for future use).
    Device(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MuteHolder {
    KvmBridge,
    PcSound(String),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AudioStatePayload {
    pub streaming: bool,
    pub level: f32,
    pub linked_mute: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MuteMarker {
    pub endpoint_id: String,
    pub prior_muted: bool,
    pub we_applied_mute: bool,
    /// Endpoints that could not be restored when unplugged, persisted for next reconnect/restart.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_restore: Vec<String>,
    /// Active owners in memory only; omitted from `audio_mute_marker.json` for 1.4.0 compatibility.
    #[serde(skip)]
    pub holders: Vec<MuteHolder>,
}

/// Pure decision for applying Linked PC speaker mute at bridge capture start.
/// Returns `(should_set_mute_true, we_applied_mute, reported_state)`.
pub fn decide_apply_mute(
    prior_muted: bool,
    mute_local: bool,
    process_loopback_ok: bool,
    session_unsupported: bool,
) -> (bool, bool, &'static str) {
    if !mute_local {
        return (false, false, LINKED_MUTE_UNMUTED);
    }
    if session_unsupported || !process_loopback_ok {
        return (false, false, LINKED_MUTE_UNSUPPORTED);
    }
    if prior_muted {
        return (false, false, LINKED_MUTE_MUTED);
    }
    (true, true, LINKED_MUTE_MUTED)
}

/// Pure decision for restoring Linked PC speaker mute on stop, disconnect, exit,
/// or crash-marker recovery on next startup. Restores ONLY when AnyLeap applied
/// the mute (`we_applied_mute && !prior_muted`).
pub fn decide_restore_mute(
    marker: Option<&MuteMarker>,
    current_endpoint_muted: Option<bool>,
) -> bool {
    let Some(m) = marker else {
        return false;
    };
    if !m.we_applied_mute || m.prior_muted {
        return false;
    }
    current_endpoint_muted != Some(false)
}

/// Tracks continuous mismatch where other Linked PC audio sessions are active
/// while process-loopback PCM remains digitally silent (e.g. hardware/exclusive path
/// bypassing virtual process loopback).
#[derive(Debug, Clone)]
pub struct SilenceGuardTracker {
    silent_since_ms: Option<u64>,
    threshold_ms: u64,
}

impl Default for SilenceGuardTracker {
    fn default() -> Self {
        Self::new(SILENCE_GUARD_TRIGGER_MS)
    }
}

impl SilenceGuardTracker {
    pub fn new(threshold_ms: u64) -> Self {
        Self {
            silent_since_ms: None,
            threshold_ms,
        }
    }

    pub fn reset(&mut self) {
        self.silent_since_ms = None;
    }

    /// Returns `true` once other-session peak > threshold while captured PCM peak stays
    /// below digital silence continuously for at least `threshold_ms`.
    pub fn step(&mut self, now_ms: u64, other_sessions_peak: f32, captured_pcm_peak: f32) -> bool {
        let other_active = other_sessions_peak > media_keys::AUDIO_ACTIVITY_THRESHOLD;
        let capture_silent = captured_pcm_peak < CAPTURE_SILENCE_THRESHOLD;
        if other_active && capture_silent {
            let start = *self.silent_since_ms.get_or_insert(now_ms);
            now_ms.saturating_sub(start) >= self.threshold_ms
        } else {
            self.silent_since_ms = None;
            false
        }
    }
}

pub fn audio_mute_marker_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("AnyLeap").join("audio_mute_marker.json")
}

pub fn write_mute_marker_to(path: &Path, marker: &MuteMarker) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_vec(marker).map_err(|e| e.to_string())?;
    std::fs::write(path, json).map_err(|e| e.to_string())
}

pub fn read_mute_marker_from(path: &Path) -> Option<MuteMarker> {
    let raw = std::fs::read(path).ok()?;
    serde_json::from_slice(&raw).ok()
}

pub fn remove_mute_marker_at(path: &Path) {
    let _ = std::fs::remove_file(path);
}

/// Abstract audio endpoint operations so shared speaker-mute logic is testable without COM.
pub trait MuteEndpointOps {
    fn default_endpoint(&mut self) -> Option<(String, bool)>;
    fn is_muted(&mut self, endpoint_id: &str) -> Option<bool>;
    fn set_muted(&mut self, endpoint_id: &str, muted: bool) -> bool;
}

/// One shared speaker-mute owner across KVM bridge (`SPEC-39`) and PC sound (`SPEC-48`).
/// First holder records `prior_muted` and applies mute; last holder restores it.
#[derive(Debug, Default)]
pub struct SpeakerMuteState {
    active: Option<MuteMarker>,
    user_unmuted: bool,
    unsupported: bool,
    pending_restore: Vec<String>,
}

fn push_unique_endpoint(list: &mut Vec<String>, endpoint_id: String) {
    if !endpoint_id.is_empty() && !list.contains(&endpoint_id) {
        list.push(endpoint_id);
    }
}

impl SpeakerMuteState {
    fn flush_pending_restore(&mut self, ops: &mut impl MuteEndpointOps) -> bool {
        let mut restored = false;
        self.pending_restore
            .retain(|ep_id| match ops.is_muted(ep_id) {
                Some(false) => false,
                Some(true) if ops.set_muted(ep_id, false) => {
                    restored = true;
                    false
                }
                _ => true,
            });
        restored
    }

    fn persist_marker(&self, marker_path: &Path) {
        if let Some(m) = self.active.as_ref() {
            if (m.we_applied_mute && !self.user_unmuted && !self.unsupported)
                || !self.pending_restore.is_empty()
            {
                let mut to_write = m.clone();
                if self.user_unmuted || self.unsupported {
                    to_write.we_applied_mute = false;
                }
                to_write.pending_restore = self.pending_restore.clone();
                let _ = write_mute_marker_to(marker_path, &to_write);
            } else {
                remove_mute_marker_at(marker_path);
            }
        } else if !self.pending_restore.is_empty() {
            let pending_only = MuteMarker {
                endpoint_id: String::new(),
                prior_muted: false,
                we_applied_mute: false,
                pending_restore: self.pending_restore.clone(),
                holders: Vec::new(),
            };
            let _ = write_mute_marker_to(marker_path, &pending_only);
        } else {
            remove_mute_marker_at(marker_path);
        }
    }

    pub fn acquire(
        &mut self,
        holder: MuteHolder,
        ops: &mut impl MuteEndpointOps,
        marker_path: &Path,
    ) -> &'static str {
        if let Some(m) = self.active.as_mut() {
            if !m.holders.contains(&holder) {
                m.holders.push(holder);
            }
            return self.sync_device(ops, marker_path);
        }

        // Restore any previously unplugged endpoint before sampling default_endpoint().
        self.flush_pending_restore(ops);

        let Some((endpoint_id, prior_muted)) = ops.default_endpoint() else {
            self.user_unmuted = false;
            self.unsupported = true;
            self.active = Some(MuteMarker {
                endpoint_id: String::new(),
                prior_muted: false,
                we_applied_mute: false,
                pending_restore: self.pending_restore.clone(),
                holders: vec![holder],
            });
            self.persist_marker(marker_path);
            return LINKED_MUTE_UNSUPPORTED;
        };
        self.user_unmuted = false;
        self.unsupported = false;
        let (should_mute, we_applied, state) = decide_apply_mute(prior_muted, true, true, false);
        let mut marker = MuteMarker {
            endpoint_id: endpoint_id.clone(),
            prior_muted,
            we_applied_mute: we_applied,
            pending_restore: self.pending_restore.clone(),
            holders: vec![holder],
        };
        if should_mute
            && (write_mute_marker_to(marker_path, &marker).is_err()
                || !ops.set_muted(&endpoint_id, true))
        {
            marker.we_applied_mute = false;
            self.unsupported = true;
            self.active = Some(marker);
            self.persist_marker(marker_path);
            return LINKED_MUTE_UNSUPPORTED;
        }
        self.active = Some(marker);
        self.persist_marker(marker_path);
        state
    }

    fn finish_release(&mut self, ops: &mut impl MuteEndpointOps, marker_path: &Path) -> bool {
        let mut restored = self.flush_pending_restore(ops);
        let Some(m) = self.active.as_mut() else {
            self.persist_marker(marker_path);
            return restored;
        };
        if !m.holders.is_empty() {
            m.pending_restore = self.pending_restore.clone();
            self.persist_marker(marker_path);
            return restored;
        }
        let m = self.active.take().unwrap();
        let unmuted_manually = std::mem::take(&mut self.user_unmuted);
        let was_unsupported = std::mem::take(&mut self.unsupported);
        if !unmuted_manually && !was_unsupported && !m.endpoint_id.is_empty() {
            let cur = ops.is_muted(&m.endpoint_id);
            if decide_restore_mute(Some(&m), cur) {
                if ops.set_muted(&m.endpoint_id, false) {
                    restored = true;
                } else {
                    push_unique_endpoint(&mut self.pending_restore, m.endpoint_id);
                }
            }
        }
        self.persist_marker(marker_path);
        restored
    }

    /// Releases `holder`. Restores the endpoint only when the last holder leaves.
    pub fn release(
        &mut self,
        holder: MuteHolder,
        ops: &mut impl MuteEndpointOps,
        marker_path: &Path,
    ) -> bool {
        if let Some(m) = self.active.as_mut() {
            m.holders.retain(|h| *h != holder);
        }
        self.finish_release(ops, marker_path)
    }

    /// Releases every active `MuteHolder::PcSound(_)` session on app exit.
    pub fn release_all_pc_sounds(
        &mut self,
        ops: &mut impl MuteEndpointOps,
        marker_path: &Path,
    ) -> bool {
        if let Some(m) = self.active.as_mut() {
            m.holders.retain(|h| !matches!(h, MuteHolder::PcSound(_)));
        }
        self.finish_release(ops, marker_path)
    }

    /// Handles manual user unmute (leaving speakers on until next start) and default output
    /// switching (restoring old endpoint, muting new endpoint).
    pub fn sync_device(
        &mut self,
        ops: &mut impl MuteEndpointOps,
        marker_path: &Path,
    ) -> &'static str {
        let flushed = self.flush_pending_restore(ops);
        if self.active.is_none() {
            if flushed {
                self.persist_marker(marker_path);
            }
            return LINKED_MUTE_UNMUTED;
        }
        if self.user_unmuted {
            if flushed {
                self.persist_marker(marker_path);
            }
            return LINKED_MUTE_UNMUTED;
        }
        let Some(m) = self.active.as_ref() else {
            return LINKED_MUTE_UNMUTED;
        };
        if self.unsupported {
            // Try again only on another output than the one that could not be muted.
            if ops
                .default_endpoint()
                .is_none_or(|(id, _)| id == m.endpoint_id)
            {
                if flushed {
                    self.persist_marker(marker_path);
                }
                return LINKED_MUTE_UNSUPPORTED;
            }
            self.unsupported = false;
        }
        let old_id = m.endpoint_id.clone();
        let old_we_applied = m.we_applied_mute;
        let old_holders = m.holders.clone();
        let old_marker = m.clone();

        let cur_on_held = if old_id.is_empty() {
            None
        } else {
            ops.is_muted(&old_id)
        };
        if old_we_applied && cur_on_held == Some(false) {
            // User unmuted by hand while playing: leave speakers on until the next start.
            self.user_unmuted = true;
            if let Some(m) = self.active.as_mut() {
                m.we_applied_mute = false;
            }
            self.persist_marker(marker_path);
            return LINKED_MUTE_UNMUTED;
        }

        let Some((new_id, new_prior)) = ops.default_endpoint() else {
            if flushed {
                self.persist_marker(marker_path);
            }
            return if old_id.is_empty() {
                LINKED_MUTE_UNSUPPORTED
            } else {
                LINKED_MUTE_MUTED
            };
        };
        if new_id == old_id {
            if flushed {
                self.persist_marker(marker_path);
            }
            return LINKED_MUTE_MUTED;
        }

        // Default output changed (e.g. headphones plugged in): restore old, mute new.
        if !old_id.is_empty()
            && decide_restore_mute(Some(&old_marker), cur_on_held)
            && !ops.set_muted(&old_id, false)
        {
            push_unique_endpoint(&mut self.pending_restore, old_id);
        }
        let (should_mute, we_applied, state) = decide_apply_mute(new_prior, true, true, false);
        let mut next = MuteMarker {
            endpoint_id: new_id.clone(),
            prior_muted: new_prior,
            we_applied_mute: we_applied,
            pending_restore: self.pending_restore.clone(),
            holders: old_holders,
        };
        if should_mute
            && (write_mute_marker_to(marker_path, &next).is_err() || !ops.set_muted(&new_id, true))
        {
            next.we_applied_mute = false;
            self.unsupported = true;
            self.active = Some(next);
            self.persist_marker(marker_path);
            return LINKED_MUTE_UNSUPPORTED;
        }
        self.active = Some(next);
        self.persist_marker(marker_path);
        state
    }

    #[cfg(test)]
    pub fn holders(&self) -> Vec<MuteHolder> {
        self.active
            .as_ref()
            .map(|m| m.holders.clone())
            .unwrap_or_default()
    }
}

pub fn restore_crash_marker_with(ops: &mut impl MuteEndpointOps, marker_path: &Path) -> bool {
    let Some(m) = read_mute_marker_from(marker_path) else {
        return false;
    };
    let mut restored = false;
    for ep_id in &m.pending_restore {
        if ops.is_muted(ep_id) != Some(false) && ops.set_muted(ep_id, false) {
            restored = true;
        }
    }
    if !m.endpoint_id.is_empty() {
        let cur = ops.is_muted(&m.endpoint_id);
        if decide_restore_mute(Some(&m), cur) && ops.set_muted(&m.endpoint_id, false) {
            restored = true;
        }
    }
    remove_mute_marker_at(marker_path);
    restored
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MixFormatDesc {
    pub sample_rate: u32,
    pub channels: u16,
    pub bits_per_sample: u16,
    pub is_float: bool,
}

/// Converts device mix-format PCM buffers into 48 kHz 16-bit stereo LE PCM,
/// preserving interpolation phase across WASAPI packets.
#[derive(Debug, Clone)]
pub struct ResamplerState {
    pos: f64,
    prev_l: f32,
    prev_r: f32,
    has_prev: bool,
}

impl Default for ResamplerState {
    fn default() -> Self {
        Self::new()
    }
}

impl ResamplerState {
    pub fn new() -> Self {
        Self {
            pos: 0.0,
            prev_l: 0.0,
            prev_r: 0.0,
            has_prev: false,
        }
    }

    pub fn reset(&mut self) {
        self.pos = 0.0;
        self.prev_l = 0.0;
        self.prev_r = 0.0;
        self.has_prev = false;
    }

    pub fn convert_to_48k_stereo_i16(
        &mut self,
        input: &[u8],
        num_frames: usize,
        fmt: MixFormatDesc,
        out_pcm: &mut Vec<u8>,
    ) {
        if num_frames == 0 || fmt.channels == 0 || fmt.sample_rate == 0 {
            return;
        }
        let bytes_per_sample = (fmt.bits_per_sample / 8) as usize;
        let block_align = bytes_per_sample * fmt.channels as usize;
        if block_align == 0 || input.len() < num_frames * block_align {
            return;
        }

        if fmt.sample_rate == AUDIO_SAMPLE_RATE {
            out_pcm.reserve(num_frames * 4);
            for i in 0..num_frames {
                let (l, r) = read_stereo_sample(&input[i * block_align..], fmt, bytes_per_sample);
                write_i16_stereo(out_pcm, l, r);
            }
            return;
        }

        // Resample to 48 kHz using linear interpolation across packet boundaries.
        let step = fmt.sample_rate as f64 / AUDIO_SAMPLE_RATE as f64;
        if !self.has_prev {
            let (l0, r0) = read_stereo_sample(input, fmt, bytes_per_sample);
            self.prev_l = l0;
            self.prev_r = r0;
            self.has_prev = true;
            self.pos = 0.0;
        }

        let limit = (num_frames as f64) - 1.0;
        while self.pos < limit {
            let (l0, r0, l1, r1, t) = if self.pos < 0.0 {
                let (nl, nr) = read_stereo_sample(input, fmt, bytes_per_sample);
                (self.prev_l, self.prev_r, nl, nr, (self.pos + 1.0) as f32)
            } else {
                let i0 = self.pos.floor() as usize;
                let i1 = (i0 + 1).min(num_frames - 1);
                let (al, ar) =
                    read_stereo_sample(&input[i0 * block_align..], fmt, bytes_per_sample);
                let (bl, br) =
                    read_stereo_sample(&input[i1 * block_align..], fmt, bytes_per_sample);
                (al, ar, bl, br, (self.pos - i0 as f64) as f32)
            };
            let l = l0 + (l1 - l0) * t;
            let r = r0 + (r1 - r0) * t;
            write_i16_stereo(out_pcm, l, r);
            self.pos += step;
        }

        let last_off = (num_frames - 1) * block_align;
        let (ll, lr) = read_stereo_sample(&input[last_off..], fmt, bytes_per_sample);
        self.prev_l = ll;
        self.prev_r = lr;
        self.pos -= num_frames as f64;
    }
}

#[inline]
fn read_sample_f32(bytes: &[u8], fmt: MixFormatDesc) -> f32 {
    match (fmt.is_float, fmt.bits_per_sample) {
        (true, 32) => f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]).clamp(-1.0, 1.0),
        (false, 16) => i16::from_le_bytes([bytes[0], bytes[1]]) as f32 / 32768.0,
        (false, 24) => {
            let raw = ((bytes[0] as i32) | ((bytes[1] as i32) << 8) | ((bytes[2] as i32) << 16))
                << 8
                >> 8;
            raw as f32 / 8_388_608.0
        }
        (false, 32) => {
            i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as f32 / 2_147_483_648.0
        }
        _ => 0.0,
    }
}

#[inline]
fn read_stereo_sample(frame: &[u8], fmt: MixFormatDesc, bytes_per_sample: usize) -> (f32, f32) {
    let l = read_sample_f32(&frame[..bytes_per_sample], fmt);
    let r = if fmt.channels >= 2 {
        read_sample_f32(&frame[bytes_per_sample..2 * bytes_per_sample], fmt)
    } else {
        l
    };
    (l, r)
}

#[inline]
fn write_i16_stereo(out: &mut Vec<u8>, l: f32, r: f32) {
    let li = (l.clamp(-1.0, 1.0) * 32767.0).round() as i16;
    let ri = (r.clamp(-1.0, 1.0) * 32767.0).round() as i16;
    out.extend_from_slice(&li.to_le_bytes());
    out.extend_from_slice(&ri.to_le_bytes());
}

/// Scales 16-bit little-endian PCM in place by `volume_pct` (clamped to 0..=100).
pub fn apply_volume_pcm16(pcm: &mut [u8], volume_pct: u8) {
    let vol = volume_pct.min(100);
    if vol == 100 {
        return;
    }
    if vol == 0 {
        pcm.fill(0);
        return;
    }
    let v = vol as i32;
    for chunk in pcm.as_chunks_mut::<2>().0 {
        let sample = i16::from_le_bytes([chunk[0], chunk[1]]) as i32;
        let scaled = ((sample * v) / 100).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        let bytes = scaled.to_le_bytes();
        chunk[0] = bytes[0];
        chunk[1] = bytes[1];
    }
}

/// Peak absolute sample amplitude in `0.0..=1.0` for 16-bit little-endian PCM.
pub fn compute_pcm16_peak(pcm: &[u8]) -> f32 {
    let mut max_abs = 0i32;
    for chunk in pcm.as_chunks::<2>().0 {
        let s = i16::from_le_bytes([chunk[0], chunk[1]]) as i32;
        let abs = s.abs();
        if abs > max_abs {
            max_abs = abs;
        }
    }
    (max_abs as f32 / 32768.0).clamp(0.0, 1.0)
}

/// Perceptual level of 16-bit signed little-endian PCM in `0..=100`: silence is `0`,
/// near full-scale (`>= -1 dBFS`) is `100`. Bends RMS and peak over a 60 dB range so
/// quiet speech is visible without hard steps at the top.
pub fn pcm16_level_percent(pcm: &[u8]) -> u8 {
    let samples = pcm.as_chunks::<2>().0;
    if samples.is_empty() {
        return 0;
    }
    let mut max_abs = 0i32;
    let mut sum_sq = 0.0f64;
    for chunk in samples {
        let sample = i16::from_le_bytes([chunk[0], chunk[1]]) as i32;
        let abs = sample.abs();
        if abs > max_abs {
            max_abs = abs;
        }
        let s = sample as f64;
        sum_sq += s * s;
    }
    let peak = max_abs as f64 / 32768.0;
    if peak >= 0.891_251 {
        return 100;
    }
    let rms = (sum_sq / samples.len() as f64).sqrt() / 32768.0;
    let amp = rms * 0.7 + peak * 0.3;
    if amp <= 0.000_001 {
        return 0;
    }
    let db = 20.0 * amp.log10();
    if db <= -60.0 {
        return 0;
    }
    (((db + 60.0) / 59.0) * 100.0).round().clamp(0.0, 100.0) as u8
}

/// Opens the playback stream, with speed control where the device has it.
/// `open` makes and initializes a new client; `true` asks for rate adjustment.
pub fn open_with_rate<C, S>(
    mut open: impl FnMut(bool) -> Option<C>,
    service: impl FnOnce(&C) -> Option<S>,
) -> Option<(C, Option<S>)> {
    if let Some(client) = open(true) {
        if let Some(service) = service(&client) {
            return Some((client, Some(service)));
        }
    }
    open(false).map(|client| (client, None))
}

/// The debug log line of the Main PC, if anything happened.
pub fn main_stats_line(
    stats: &Stats,
    last_target_ms: u32,
    recv_lagged: u32,
    speed: Option<f32>,
) -> Option<String> {
    let Stats {
        gaps,
        gap_ms,
        late,
        lost,
        skipped,
        target_ms,
        fill_ms,
    } = *stats;
    if gaps + late + lost + skipped + recv_lagged == 0 && target_ms == last_target_ms {
        return None;
    }
    let speed = speed.map_or_else(|| "step".to_string(), |speed| format!("{speed:.4}"));
    Some(format!(
        "AUDIO_STATS side=main gaps={gaps} gap_ms={gap_ms} late={late} lost={lost} \
         skipped={skipped} lagged={recv_lagged} target_ms={target_ms} fill_ms={fill_ms} \
         speed={speed}"
    ))
}

const STATS_EVERY: Duration = Duration::from_secs(10);

/// Dropped inside a PC since the last stats line: without these, such a loss
/// looks like one on the network.
pub static SEND_FAILED: AtomicU32 = AtomicU32::new(0);
pub static SEND_LAGGED: AtomicU32 = AtomicU32::new(0);
pub static RECV_LAGGED: AtomicU32 = AtomicU32::new(0);

pub fn count_lagged(counter: &AtomicU32, dropped: u64) {
    counter.fetch_add(
        u32::try_from(dropped).unwrap_or(u32::MAX),
        Ordering::Relaxed,
    );
}

type AudioStateEmitter = Arc<dyn Fn(AudioStatePayload) + Send + Sync>;

struct AudioController {
    audio_bridge: AtomicBool,
    audio_volume: AtomicU8,
    mute_linked_while_bridging: AtomicBool,
    /// SPEC-49: Linked PC creates the Main PC's Windows output device.
    audio_output_device: AtomicBool,
    streaming: Arc<AtomicBool>,
    level_bits: Arc<AtomicU32>,
    sent_audio_start: AtomicBool,
    linked_mute_state: Mutex<String>,
    session_mute_unsupported: Arc<AtomicBool>,
    speaker_mute: Mutex<SpeakerMuteState>,

    client_packet_tx: Mutex<Option<mpsc::Sender<KvmPacket>>>,
    linked_outgoing_tx: Mutex<Option<broadcast::Sender<Outbound>>>,
    emitter: Mutex<Option<AudioStateEmitter>>,
    jitter_buffer: Arc<Mutex<JitterBuffer>>,

    playback_stop: Mutex<Option<Arc<AtomicBool>>>,
    capture_stop: Mutex<Option<Arc<AtomicBool>>>,
    capture_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    capture_gen: Arc<AtomicU64>,
    local_monitor_stop: Mutex<Option<Arc<AtomicBool>>>,
    linked_monitor_stop: Mutex<Option<Arc<AtomicBool>>>,
    linked_peer_count: Arc<AtomicUsize>,
}

impl AudioController {
    fn new() -> Self {
        Self {
            audio_bridge: AtomicBool::new(false),
            audio_volume: AtomicU8::new(100),
            mute_linked_while_bridging: AtomicBool::new(true),
            audio_output_device: AtomicBool::new(false),
            streaming: Arc::new(AtomicBool::new(false)),
            level_bits: Arc::new(AtomicU32::new(0.0f32.to_bits())),
            sent_audio_start: AtomicBool::new(false),
            linked_mute_state: Mutex::new(LINKED_MUTE_UNMUTED.to_string()),
            session_mute_unsupported: Arc::new(AtomicBool::new(false)),
            speaker_mute: Mutex::new(SpeakerMuteState::default()),
            client_packet_tx: Mutex::new(None),
            linked_outgoing_tx: Mutex::new(None),
            emitter: Mutex::new(None),
            jitter_buffer: Arc::new(Mutex::new(JitterBuffer::new())),
            playback_stop: Mutex::new(None),
            capture_stop: Mutex::new(None),
            capture_thread: Mutex::new(None),
            capture_gen: Arc::new(AtomicU64::new(0)),
            local_monitor_stop: Mutex::new(None),
            linked_monitor_stop: Mutex::new(None),
            linked_peer_count: Arc::new(AtomicUsize::new(0)),
        }
    }
}

static CONTROLLER: OnceLock<AudioController> = OnceLock::new();

fn controller() -> &'static AudioController {
    CONTROLLER.get_or_init(AudioController::new)
}

fn current_linked_mute() -> String {
    controller()
        .linked_mute_state
        .lock()
        .map(|g| g.clone())
        .unwrap_or_else(|_| LINKED_MUTE_UNMUTED.to_string())
}

fn set_linked_mute_state(state: &str) {
    if let Ok(mut g) = controller().linked_mute_state.lock() {
        *g = state.to_string();
    }
}

fn send_linked_mute_state(state: &str) {
    set_linked_mute_state(state);
    if let Ok(g) = controller().linked_outgoing_tx.lock() {
        if let Some(ref tx) = *g {
            let _ = tx.send(Outbound::Packet(KvmPacket::AudioMuteState {
                state: state.to_string(),
            }));
        }
    }
}

pub fn emit_audio_state(streaming: bool, level: f32) {
    let payload = AudioStatePayload {
        streaming,
        level,
        linked_mute: current_linked_mute(),
    };
    let cb = controller().emitter.lock().ok().and_then(|g| g.clone());
    if let Some(emit) = cb {
        emit(payload);
    }
}

fn set_app_handle(app: &AppHandle) {
    let app_clone = app.clone();
    let cb: Arc<dyn Fn(AudioStatePayload) + Send + Sync> = Arc::new(move |payload| {
        let _ = app_clone.emit("kvm-audio-state", payload);
    });
    if let Ok(mut g) = controller().emitter.lock() {
        *g = Some(cb);
    }
}

pub fn get_audio_state() -> AudioStatePayload {
    let c = controller();
    let streaming = c.streaming.load(Ordering::Acquire);
    let level = if streaming {
        f32::from_bits(c.level_bits.load(Ordering::Acquire))
    } else {
        0.0
    };
    AudioStatePayload {
        streaming,
        level,
        linked_mute: current_linked_mute(),
    }
}

/// SPEC-49: opt-in Linked PC setting "Show Main PC as a Windows output device".
pub fn set_output_device(enabled: bool) {
    controller()
        .audio_output_device
        .store(enabled, Ordering::Release);
}

pub fn set_audio_settings(
    audio_bridge: bool,
    audio_volume: u8,
    media_keys_follow_audio: bool,
    mute_linked_while_bridging: bool,
    app_handle: &AppHandle,
) {
    let c = controller();
    set_app_handle(app_handle);

    let clamped_vol = audio_volume.min(100);
    c.audio_bridge.store(audio_bridge, Ordering::Release);
    c.audio_volume.store(clamped_vol, Ordering::Release);
    let prev_mute = c
        .mute_linked_while_bridging
        .swap(mute_linked_while_bridging, Ordering::AcqRel);
    media_keys::set_follow_audio(media_keys_follow_audio);

    let tx = c.client_packet_tx.lock().ok().and_then(|g| g.clone());
    if let Some(pkt_tx) = tx {
        if audio_bridge {
            ensure_main_playback_started();
            let was_started = c.sent_audio_start.swap(true, Ordering::AcqRel);
            if !was_started || prev_mute != mute_linked_while_bridging {
                // The capture over there starts again at `seq` 0.
                if let Ok(mut jb) = c.jitter_buffer.lock() {
                    jb.clear();
                }
                let _ = pkt_tx.try_send(KvmPacket::AudioStart {
                    sample_rate: AUDIO_SAMPLE_RATE,
                    channels: AUDIO_CHANNELS,
                    frame_ms: AUDIO_FRAME_MS,
                    mute_local: mute_linked_while_bridging,
                });
            }
        } else {
            stop_main_playback();
            if c.sent_audio_start.swap(false, Ordering::AcqRel) {
                let _ = pkt_tx.try_send(KvmPacket::AudioStop);
            }
            set_linked_mute_state(LINKED_MUTE_UNMUTED);
            emit_audio_state(false, 0.0);
        }
    } else if !audio_bridge {
        stop_main_playback();
        c.sent_audio_start.store(false, Ordering::Release);
        set_linked_mute_state(LINKED_MUTE_UNMUTED);
        emit_audio_state(false, 0.0);
    }
}

pub fn on_main_connected(packet_tx: mpsc::Sender<KvmPacket>, app_handle: &AppHandle) {
    let c = controller();
    set_app_handle(app_handle);
    if let Ok(mut g) = c.client_packet_tx.lock() {
        *g = Some(packet_tx.clone());
    }
    c.sent_audio_start.store(false, Ordering::Release);
    set_linked_mute_state(LINKED_MUTE_UNMUTED);
    start_local_activity_monitor();

    if c.audio_bridge.load(Ordering::Acquire) {
        ensure_main_playback_started();
        if !c.sent_audio_start.swap(true, Ordering::AcqRel) {
            let _ = packet_tx.try_send(KvmPacket::AudioStart {
                sample_rate: AUDIO_SAMPLE_RATE,
                channels: AUDIO_CHANNELS,
                frame_ms: AUDIO_FRAME_MS,
                mute_local: c.mute_linked_while_bridging.load(Ordering::Acquire),
            });
        }
    }
}

pub fn on_main_disconnected() {
    let c = controller();
    if let Ok(mut g) = c.client_packet_tx.lock() {
        *g = None;
    }
    c.sent_audio_start.store(false, Ordering::Release);
    stop_main_playback();
    stop_local_activity_monitor();
    media_keys::reset_linked_audio_activity();
    set_linked_mute_state(LINKED_MUTE_UNMUTED);
    emit_audio_state(false, 0.0);
}

pub fn on_main_audio_mute_state(state: &str) {
    let normalized = match state {
        LINKED_MUTE_MUTED => LINKED_MUTE_MUTED,
        LINKED_MUTE_UNSUPPORTED => LINKED_MUTE_UNSUPPORTED,
        _ => LINKED_MUTE_UNMUTED,
    };
    set_linked_mute_state(normalized);
    let c = controller();
    let streaming = c.streaming.load(Ordering::Acquire);
    let level = if streaming {
        f32::from_bits(c.level_bits.load(Ordering::Acquire))
    } else {
        0.0
    };
    emit_audio_state(streaming, level);
}

pub fn on_main_audio_datagram(dg: AudioDatagram) {
    let c = controller();
    if !c.audio_bridge.load(Ordering::Acquire) {
        return;
    }
    if let Ok(mut jb) = c.jitter_buffer.lock() {
        jb.push(dg.seq, dg.pcm, Instant::now());
    }
}

pub fn on_linked_server_started(outgoing_tx: broadcast::Sender<Outbound>, app_handle: &AppHandle) {
    set_app_handle(app_handle);
    let c = controller();
    c.linked_peer_count.store(0, Ordering::Release);
    c.session_mute_unsupported.store(false, Ordering::Release);
    if let Ok(mut g) = c.linked_outgoing_tx.lock() {
        *g = Some(outgoing_tx.clone());
    }
    start_linked_activity_monitor(outgoing_tx);
}

pub fn on_linked_peer_connected() {
    controller()
        .linked_peer_count
        .fetch_add(1, Ordering::AcqRel);
}

pub fn on_linked_peer_disconnected(remaining_peers: usize) {
    let c = controller();
    c.linked_peer_count
        .store(remaining_peers, Ordering::Release);
    if remaining_peers == 0 {
        on_linked_audio_stop();
        c.session_mute_unsupported.store(false, Ordering::Release);
    }
}

pub fn on_linked_server_stopped() {
    let c = controller();
    c.linked_peer_count.store(0, Ordering::Release);
    stop_linked_capture("server_stop");
    c.session_mute_unsupported.store(false, Ordering::Release);
    if let Ok(mut g) = c.linked_outgoing_tx.lock() {
        *g = None;
    }
    stop_linked_activity_monitor();
    set_linked_mute_state(LINKED_MUTE_UNMUTED);
    emit_audio_state(false, 0.0);
}

pub fn on_linked_audio_start(
    sample_rate: u32,
    channels: u16,
    frame_ms: u16,
    mute_local: bool,
    audio_out_tx: broadcast::Sender<bytes::Bytes>,
    outgoing_tx: broadcast::Sender<Outbound>,
    app_handle: &AppHandle,
) {
    set_app_handle(app_handle);
    let _ = (sample_rate, channels, frame_ms);
    stop_linked_capture("restart");

    let c = controller();
    if let Ok(mut g) = c.linked_outgoing_tx.lock() {
        *g = Some(outgoing_tx);
    }
    let stop = Arc::new(AtomicBool::new(false));
    if let Ok(mut g) = c.capture_stop.lock() {
        *g = Some(Arc::clone(&stop));
    }
    let gen = c.capture_gen.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
    c.streaming.store(true, Ordering::Release);
    emit_audio_state(true, 0.0);

    #[cfg(windows)]
    {
        let use_sar = crate::sar::resolve_audio_output_device(
            c.audio_output_device.load(Ordering::Acquire),
            crate::sar::probe(),
        );
        let main_name = if use_sar {
            crate::kvm::commands::linked_main_name(app_handle)
                .unwrap_or_else(|| "Main PC".to_string())
        } else {
            String::new()
        };
        let streaming = Arc::clone(&c.streaming);
        let level_bits = Arc::clone(&c.level_bits);
        let session_unsupported = Arc::clone(&c.session_mute_unsupported);
        let capture_gen = Arc::clone(&c.capture_gen);
        let mut slot = c.capture_thread.lock().ok();
        let handle = std::thread::spawn(move || {
            if use_sar {
                wasapi::run_linked_sar_capture(
                    main_name,
                    stop,
                    mute_local,
                    session_unsupported,
                    audio_out_tx,
                    streaming,
                    level_bits,
                    capture_gen,
                    gen,
                );
            } else {
                wasapi::run_loopback_capture(
                    stop,
                    mute_local,
                    session_unsupported,
                    audio_out_tx,
                    streaming,
                    level_bits,
                    capture_gen,
                    gen,
                );
            }
        });
        if let Some(g) = slot.as_mut() {
            **g = Some(handle);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (stop, mute_local, audio_out_tx);
    }
}

pub fn on_linked_audio_stop() {
    stop_linked_capture("audio_stop");
    if controller()
        .session_mute_unsupported
        .load(Ordering::Acquire)
    {
        send_linked_mute_state(LINKED_MUTE_UNSUPPORTED);
    } else {
        send_linked_mute_state(LINKED_MUTE_UNMUTED);
    }
    emit_audio_state(false, 0.0);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SoundCaptureEvent {
    Speakers(&'static str),
    Failed(String),
}

/// Closes `SoundQueue` on every exit path of `run_pc_sound_capture` so readers never hang.
struct QueueCloseGuard(anyleap_proto::audio::SoundQueue);

impl Drop for QueueCloseGuard {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// Captures PC audio from `source` into `queue` until `stop` is set (SPEC-48).
/// Never falls back to endpoint loopback when `source` is `SystemExceptSelf`.
pub fn run_pc_sound_capture(
    session_id: String,
    source: CaptureSource,
    stop: Arc<AtomicBool>,
    mute_speakers: Arc<AtomicBool>,
    queue: anyleap_proto::audio::SoundQueue,
    on_event: Arc<dyn Fn(SoundCaptureEvent) + Send + Sync>,
) {
    let _queue_guard = QueueCloseGuard(queue.clone());
    #[cfg(windows)]
    wasapi::run_pc_sound_capture_win(session_id, source, stop, mute_speakers, queue, on_event);
    #[cfg(not(windows))]
    {
        let _ = (session_id, source, stop, mute_speakers);
        on_event(SoundCaptureEvent::Failed(
            "PC sound capture is only supported on Windows.".to_string(),
        ));
    }
}

/// Runs a SAR virtual render endpoint for PC sound on the phone (SPEC-49):
/// each 5 ms chunk goes straight into `SoundQueue`; the PC's physical speakers
/// are never muted. `mute_speakers` is `false` while "Also play on this PC" is
/// on, which replays the frames locally after 110 ms.
pub fn run_pc_sound_virtual_capture(
    endpoint_name: String,
    endpoint_id: String,
    stop: Arc<AtomicBool>,
    mute_speakers: Arc<AtomicBool>,
    queue: anyleap_proto::audio::SoundQueue,
    on_event: Arc<dyn Fn(SoundCaptureEvent) + Send + Sync>,
) {
    let _queue_guard = QueueCloseGuard(queue.clone());
    #[cfg(windows)]
    {
        on_event(SoundCaptureEvent::Speakers(LINKED_MUTE_UNMUTED));
        let queue_c = queue.clone();
        let on_frame: crate::sar::FrameCallback = Arc::new({
            let seq = AtomicU32::new(0u32);
            move |pcm: &[u8]| {
                let n = seq.fetch_add(1, Ordering::AcqRel);
                queue_c.push(n, pcm.to_vec());
            }
        });
        let replay_local: crate::sar::ReplayFlag = Arc::new({
            let mute = Arc::clone(&mute_speakers);
            move || !mute.load(Ordering::Acquire)
        });
        let request = crate::sar::EndpointRequest {
            id: endpoint_id,
            name: endpoint_name,
            on_frame,
            replay_local: Some(replay_local),
            keep_default: false,
        };
        if let Err(msg) = crate::sar::run_endpoint(request, Arc::clone(&stop)) {
            if !stop.load(Ordering::Acquire) {
                on_event(SoundCaptureEvent::Failed(msg));
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (endpoint_name, endpoint_id, stop, mute_speakers);
        on_event(SoundCaptureEvent::Failed(
            "PC sound capture is only supported on Windows.".to_string(),
        ));
    }
}

pub fn on_app_exit() {
    stop_linked_capture("app_exit");
    #[cfg(windows)]
    wasapi::release_all_pc_sound_mutes("app_exit");
    stop_main_playback();
}

pub fn restore_mute_from_crash_marker() {
    #[cfg(windows)]
    wasapi::restore_mute_from_crash_marker_win();
}

/// Plays the 5 ms frames of `jitter` on the Windows default render output and follows a
/// change of the default output (SPEC-50). `on_open` is told when playback opens and ends.
/// Blocks until `stop`.
pub fn run_phone_sound_playback(
    stop: Arc<AtomicBool>,
    jitter: Arc<Mutex<JitterBuffer>>,
    on_open: Arc<dyn Fn(bool) + Send + Sync>,
    on_level: Option<Arc<dyn Fn(u8) + Send + Sync>>,
) {
    #[cfg(windows)]
    wasapi::run_jitter_playback(stop, jitter, on_open, on_level);
    #[cfg(not(windows))]
    {
        let _ = (stop, jitter);
        if let Some(on_level) = on_level {
            on_level(0);
        }
        on_open(false);
    }
}

/// One Windows render output offered for the phone microphone (SPEC-51).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderOutput {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

/// The active Windows render outputs, default first (SPEC-51).
pub fn list_render_outputs() -> Vec<RenderOutput> {
    #[cfg(windows)]
    {
        wasapi::list_render_outputs_win()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Plays the 5 ms frames of `jitter` on one Windows render output (SPEC-51): `None` follows
/// the default output as `run_phone_sound_playback` does; `Some(id)` uses that endpoint and
/// waits for it while it is away. Blocks until `stop`.
pub fn run_mic_playback(
    stop: Arc<AtomicBool>,
    jitter: Arc<Mutex<JitterBuffer>>,
    target: Option<String>,
    on_open: Arc<dyn Fn(bool) + Send + Sync>,
    on_level: Option<Arc<dyn Fn(u8) + Send + Sync>>,
) {
    #[cfg(windows)]
    wasapi::run_jitter_playback_on(stop, jitter, target, on_open, on_level);
    #[cfg(not(windows))]
    {
        let _ = (stop, jitter, target);
        if let Some(on_level) = on_level {
            on_level(0);
        }
        on_open(false);
    }
}

fn ensure_main_playback_started() {
    let c = controller();
    if let Ok(g) = c.playback_stop.lock() {
        if g.as_ref().is_some_and(|s| !s.load(Ordering::Relaxed)) {
            return;
        }
    }
    if let Ok(mut jb) = c.jitter_buffer.lock() {
        jb.clear();
    }
    let stop = Arc::new(AtomicBool::new(false));
    if let Ok(mut g) = c.playback_stop.lock() {
        *g = Some(Arc::clone(&stop));
    }
    c.streaming.store(true, Ordering::Release);
    media_keys::set_audio_streaming(true);
    emit_audio_state(true, 0.0);

    #[cfg(windows)]
    {
        let jb = Arc::clone(&c.jitter_buffer);
        let streaming = Arc::clone(&c.streaming);
        let level_bits = Arc::clone(&c.level_bits);
        std::thread::spawn(move || {
            wasapi::run_render_playback(stop, jb, streaming, level_bits);
        });
    }
    #[cfg(not(windows))]
    {
        let _ = stop;
    }
}

fn stop_main_playback() {
    let c = controller();
    if let Ok(mut g) = c.playback_stop.lock() {
        if let Some(stop) = g.take() {
            stop.store(true, Ordering::Release);
        }
    }
    if let Ok(mut jb) = c.jitter_buffer.lock() {
        jb.clear();
    }
    media_keys::set_audio_streaming(false);
    c.streaming.store(false, Ordering::Release);
    c.level_bits.store(0.0f32.to_bits(), Ordering::Release);
}

fn stop_linked_capture(reason: &str) {
    let c = controller();
    c.capture_gen.fetch_add(1, Ordering::AcqRel);
    if let Ok(mut g) = c.capture_stop.lock() {
        if let Some(stop) = g.take() {
            stop.store(true, Ordering::Release);
        }
    }
    // Join outside every lock the capture thread could touch: the thread may
    // emit audio state or mute state while exiting.
    let thread = c.capture_thread.lock().ok().and_then(|mut g| g.take());
    if let Some(handle) = thread {
        let _ = handle.join();
    }
    #[cfg(windows)]
    wasapi::release_holder_mute(MuteHolder::KvmBridge, reason);
    #[cfg(not(windows))]
    let _ = reason;
    c.streaming.store(false, Ordering::Release);
    c.level_bits.store(0.0f32.to_bits(), Ordering::Release);
}

fn start_local_activity_monitor() {
    stop_local_activity_monitor();
    let c = controller();
    let stop = Arc::new(AtomicBool::new(false));
    if let Ok(mut g) = c.local_monitor_stop.lock() {
        *g = Some(Arc::clone(&stop));
    }
    #[cfg(windows)]
    std::thread::spawn(move || {
        wasapi::run_local_activity_monitor(stop);
    });
    #[cfg(not(windows))]
    let _ = stop;
}

fn stop_local_activity_monitor() {
    if let Ok(mut g) = controller().local_monitor_stop.lock() {
        if let Some(stop) = g.take() {
            stop.store(true, Ordering::Release);
        }
    }
}

fn start_linked_activity_monitor(outgoing_tx: broadcast::Sender<Outbound>) {
    stop_linked_activity_monitor();
    let c = controller();
    let stop = Arc::new(AtomicBool::new(false));
    if let Ok(mut g) = c.linked_monitor_stop.lock() {
        *g = Some(Arc::clone(&stop));
    }
    #[cfg(windows)]
    {
        let peer_count = Arc::clone(&c.linked_peer_count);
        std::thread::spawn(move || {
            wasapi::run_linked_activity_monitor(stop, peer_count, outgoing_tx);
        });
    }
    #[cfg(not(windows))]
    let _ = (stop, outgoing_tx);
}

fn stop_linked_activity_monitor() {
    if let Ok(mut g) = controller().linked_monitor_stop.lock() {
        if let Some(stop) = g.take() {
            stop.store(true, Ordering::Release);
        }
    }
}

#[cfg(windows)]
mod wasapi {
    use super::*;
    use std::mem::ManuallyDrop;
    use windows::core::{implement, Interface, Ref, HRESULT, PCWSTR, PWSTR};
    use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
    use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
    use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioMeterInformation};
    use windows::Win32::Media::Audio::*;
    use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;
    use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
    use windows::Win32::System::Com::StructuredStorage::{
        PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
    };
    use windows::Win32::System::Com::*;
    use windows::Win32::System::Threading::{
        AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, CreateEventW,
        GetCurrentProcessId, SetEvent, WaitForSingleObject,
    };
    use windows::Win32::System::Variant::VT_BLOB;

    const AUDCLNT_BUFFERFLAGS_SILENT_FLAG: u32 = 0x2;
    const DEVICE_POLL_INTERVAL: Duration = Duration::from_millis(500);
    const STATE_EMIT_INTERVAL: Duration = Duration::from_millis(100);
    const LEVEL_EMIT_INTERVAL: Duration = Duration::from_millis(80);

    struct ComGuard(bool);
    impl ComGuard {
        unsafe fn init() -> Self {
            let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
            Self(hr.is_ok())
        }
    }
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    /// The calling thread's place with the multimedia scheduler.
    struct MmcssGuard(HANDLE);
    impl MmcssGuard {
        unsafe fn pro_audio() -> Option<Self> {
            static LOGGED: AtomicBool = AtomicBool::new(false);
            let mut task_index = 0u32;
            match AvSetMmThreadCharacteristicsW(windows::core::w!("Pro Audio"), &mut task_index) {
                Ok(handle) => Some(Self(handle)),
                Err(e) => {
                    if !LOGGED.swap(true, Ordering::Relaxed) {
                        debug_log::note(|| format!("AUDIO_THREAD_PRIORITY err={e}"));
                    }
                    None
                }
            }
        }
    }
    impl Drop for MmcssGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = AvRevertMmThreadCharacteristics(self.0);
            }
        }
    }

    struct ClockAdjust(IAudioClockAdjustment);
    // SAFETY: both threads are in the multithreaded apartment.
    unsafe impl Send for ClockAdjust {}
    impl ClockAdjust {
        unsafe fn set_rate(&self, hz: f32) -> windows::core::Result<()> {
            self.0.SetSampleRate(hz)
        }
    }

    /// Windows refuses `SetSampleRate` on a real-time thread, so this ordinary
    /// one makes the call with what the playback thread leaves in `speed`.
    struct RateThread {
        speed: Arc<AtomicU32>,
        refused: Arc<AtomicBool>,
        stop: Arc<AtomicBool>,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl RateThread {
        fn start(adjust: ClockAdjust) -> Self {
            let speed = Arc::new(AtomicU32::new(1.0f32.to_bits()));
            let refused = Arc::new(AtomicBool::new(false));
            let stop = Arc::new(AtomicBool::new(false));
            let (wanted, failed, end) = (speed.clone(), refused.clone(), stop.clone());
            let handle = std::thread::spawn(move || unsafe {
                let _com = ComGuard::init();
                let mut applied = AUDIO_SAMPLE_RATE as f32;
                let mut set_at = Instant::now();
                while !end.load(Ordering::Acquire) {
                    std::thread::park_timeout(Duration::from_secs(1));
                    if end.load(Ordering::Acquire) || set_at.elapsed() < Duration::from_secs(1) {
                        continue;
                    }
                    let speed = f32::from_bits(wanted.load(Ordering::Relaxed));
                    let Some(hz) = next_rate(applied, speed) else {
                        continue;
                    };
                    set_at = Instant::now();
                    match adjust.set_rate(hz) {
                        Ok(()) => applied = hz,
                        Err(e) => {
                            debug_log::note(|| format!("AUDIO_PLAYBACK_RATE err={e}"));
                            failed.store(true, Ordering::Release);
                            break;
                        }
                    }
                }
            });
            Self {
                speed,
                refused,
                stop,
                handle: Some(handle),
            }
        }
    }

    impl Drop for RateThread {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            if let Some(handle) = self.handle.take() {
                handle.thread().unpark();
                let _ = handle.join();
            }
        }
    }

    struct HandleGuard(HANDLE);
    unsafe impl Send for HandleGuard {}
    unsafe impl Sync for HandleGuard {}
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    struct CoTaskMemGuard<T>(*mut T);
    impl<T> Drop for CoTaskMemGuard<T> {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    CoTaskMemFree(Some(self.0 as *const _));
                }
            }
        }
    }

    unsafe fn pwstr_to_string_and_free(pwstr: PWSTR) -> String {
        if pwstr.0.is_null() {
            return String::new();
        }
        let mut len = 0usize;
        while *pwstr.0.add(len) != 0 {
            len += 1;
        }
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(pwstr.0, len));
        CoTaskMemFree(Some(pwstr.0 as *const _));
        s
    }

    unsafe fn default_render_device(
        enumerator: &IMMDeviceEnumerator,
    ) -> windows::core::Result<(IMMDevice, String)> {
        let dev = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let id = dev
            .GetId()
            .map(|p| pwstr_to_string_and_free(p))
            .unwrap_or_default();
        Ok((dev, id))
    }

    unsafe fn default_render_id(enumerator: &IMMDeviceEnumerator) -> Option<String> {
        let dev = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        let id = dev.GetId().ok().map(|p| pwstr_to_string_and_free(p))?;
        Some(id)
    }

    unsafe fn parse_mix_format(wfx: *const WAVEFORMATEX) -> MixFormatDesc {
        if wfx.is_null() {
            return MixFormatDesc {
                sample_rate: AUDIO_SAMPLE_RATE,
                channels: AUDIO_CHANNELS,
                bits_per_sample: 32,
                is_float: true,
            };
        }
        let base = &*wfx;
        let ext_extra = std::mem::size_of::<WAVEFORMATEXTENSIBLE>()
            .saturating_sub(std::mem::size_of::<WAVEFORMATEX>());
        let is_float = if base.wFormatTag as u32 == WAVE_FORMAT_EXTENSIBLE
            && (base.cbSize as usize) >= ext_extra
        {
            let ext = &*(wfx as *const WAVEFORMATEXTENSIBLE);
            let sub = ext.SubFormat;
            sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
        } else {
            base.wFormatTag == 3 // WAVE_FORMAT_IEEE_FLOAT
        };
        MixFormatDesc {
            sample_rate: base.nSamplesPerSec,
            channels: base.nChannels,
            bits_per_sample: base.wBitsPerSample,
            is_float,
        }
    }

    #[implement(IActivateAudioInterfaceCompletionHandler)]
    struct ProcessLoopbackHandler {
        event: Arc<HandleGuard>,
        _params: Arc<AUDIOCLIENT_ACTIVATION_PARAMS>,
    }

    impl IActivateAudioInterfaceCompletionHandler_Impl for ProcessLoopbackHandler_Impl {
        fn ActivateCompleted(
            &self,
            _activateoperation: Ref<'_, IActivateAudioInterfaceAsyncOperation>,
        ) -> windows::core::Result<()> {
            unsafe {
                let _ = SetEvent(self.event.0);
            }
            Ok(())
        }
    }

    unsafe fn activate_process_loopback_client(
        target_pid: u32,
    ) -> windows::core::Result<IAudioClient> {
        let params = Arc::new(AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                    TargetProcessId: target_pid,
                    ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
                },
            },
        });
        let params_ptr = Arc::as_ptr(&params) as *mut AUDIOCLIENT_ACTIVATION_PARAMS as *mut u8;
        // PROPVARIANT::drop invokes PropVariantClear, which calls CoTaskMemFree on VT_BLOB.
        // Wrap in ManuallyDrop because the activation blob is Rust-owned (not CoTaskMemAlloc'd).
        let prop = ManuallyDrop::new(PROPVARIANT {
            Anonymous: PROPVARIANT_0 {
                Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                    vt: VT_BLOB,
                    wReserved1: 0,
                    wReserved2: 0,
                    wReserved3: 0,
                    Anonymous: PROPVARIANT_0_0_0 {
                        blob: BLOB {
                            cbSize: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
                            pBlobData: params_ptr,
                        },
                    },
                }),
            },
        });

        let ev = Arc::new(HandleGuard(CreateEventW(None, true, false, None)?));
        let handler: IActivateAudioInterfaceCompletionHandler = ProcessLoopbackHandler {
            event: Arc::clone(&ev),
            _params: Arc::clone(&params),
        }
        .into();
        let operation = ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&*prop),
            &handler,
        )?;
        let wait = WaitForSingleObject(ev.0, 3000);
        if wait != WAIT_OBJECT_0 {
            return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
                -1,
            )));
        }
        let mut activate_hr = HRESULT(0);
        let mut activated = None;
        operation.GetActivateResult(&mut activate_hr, &mut activated)?;
        activate_hr.ok()?;
        let punk = activated
            .ok_or_else(|| windows::core::Error::from_hresult(windows::core::HRESULT(-1)))?;
        punk.cast::<IAudioClient>()
    }

    struct WinMuteOps<'a>(&'a IMMDeviceEnumerator);

    impl MuteEndpointOps for WinMuteOps<'_> {
        fn default_endpoint(&mut self) -> Option<(String, bool)> {
            unsafe {
                let (device, id) = default_render_device(self.0).ok()?;
                let ep_vol: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None).ok()?;
                let muted = ep_vol.GetMute().map(|b| b.as_bool()).unwrap_or(false);
                Some((id, muted))
            }
        }

        fn is_muted(&mut self, endpoint_id: &str) -> Option<bool> {
            unsafe {
                let wide_id: Vec<u16> = endpoint_id.encode_utf16().chain(Some(0)).collect();
                let dev = self.0.GetDevice(PCWSTR(wide_id.as_ptr())).ok()?;
                let ep_vol: IAudioEndpointVolume = dev.Activate(CLSCTX_ALL, None).ok()?;
                ep_vol.GetMute().ok().map(|b| b.as_bool())
            }
        }

        fn set_muted(&mut self, endpoint_id: &str, muted: bool) -> bool {
            unsafe {
                let wide_id: Vec<u16> = endpoint_id.encode_utf16().chain(Some(0)).collect();
                let Ok(device) = self.0.GetDevice(PCWSTR(wide_id.as_ptr())) else {
                    return false;
                };
                let Ok(ep_vol) = device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) else {
                    return false;
                };
                ep_vol.SetMute(muted, std::ptr::null()).is_ok()
            }
        }
    }

    unsafe fn apply_endpoint_mute(
        enumerator: &IMMDeviceEnumerator,
        holder: MuteHolder,
    ) -> &'static str {
        let mut ops = WinMuteOps(enumerator);
        let state = controller()
            .speaker_mute
            .lock()
            .map(|mut sm| sm.acquire(holder.clone(), &mut ops, &audio_mute_marker_path()))
            .unwrap_or(LINKED_MUTE_UNSUPPORTED);
        debug_log::note(|| format!("AUDIO_MUTE_APPLY holder={holder:?} state={state}"));
        state
    }

    unsafe fn sync_endpoint_mute(enumerator: &IMMDeviceEnumerator) -> &'static str {
        let mut ops = WinMuteOps(enumerator);
        controller()
            .speaker_mute
            .lock()
            .map(|mut sm| sm.sync_device(&mut ops, &audio_mute_marker_path()))
            .unwrap_or(LINKED_MUTE_UNMUTED)
    }

    pub fn release_all_pc_sound_mutes(reason: &str) {
        unsafe {
            let _com = ComGuard::init();
            if let Ok(enumerator) =
                CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
            {
                let mut ops = WinMuteOps(&enumerator);
                let restored = controller()
                    .speaker_mute
                    .lock()
                    .map(|mut sm| sm.release_all_pc_sounds(&mut ops, &audio_mute_marker_path()))
                    .unwrap_or(false);
                if restored {
                    debug_log::note(|| {
                        format!("AUDIO_MUTE_RESTORE holder=PcSound(*) source={reason}")
                    });
                }
            } else if let Ok(mut sm) = controller().speaker_mute.lock() {
                if let Some(m) = sm.active.as_mut() {
                    m.holders.retain(|h| !matches!(h, MuteHolder::PcSound(_)));
                    if m.holders.is_empty() {
                        sm.active = None;
                        sm.user_unmuted = false;
                        sm.unsupported = false;
                    }
                }
            }
        }
    }

    pub fn release_holder_mute(holder: MuteHolder, reason: &str) {
        unsafe {
            let _com = ComGuard::init();
            if let Ok(enumerator) =
                CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
            {
                let mut ops = WinMuteOps(&enumerator);
                let restored = controller()
                    .speaker_mute
                    .lock()
                    .map(|mut sm| sm.release(holder.clone(), &mut ops, &audio_mute_marker_path()))
                    .unwrap_or(false);
                if restored {
                    debug_log::note(|| {
                        format!("AUDIO_MUTE_RESTORE holder={holder:?} source={reason}")
                    });
                }
            } else if let Ok(mut sm) = controller().speaker_mute.lock() {
                if let Some(m) = sm.active.as_mut() {
                    m.holders.retain(|h| *h != holder);
                    if m.holders.is_empty() {
                        sm.active = None;
                        sm.user_unmuted = false;
                        sm.unsupported = false;
                    }
                }
            }
        }
    }

    pub fn restore_mute_from_crash_marker_win() {
        let marker_path = audio_mute_marker_path();
        if !marker_path.exists() {
            return;
        }
        unsafe {
            let _com = ComGuard::init();
            if let Ok(enumerator) =
                CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
            {
                let mut ops = WinMuteOps(&enumerator);
                if restore_crash_marker_with(&mut ops, &marker_path) {
                    debug_log::note(|| "AUDIO_MUTE_RESTORE source=crash_marker".to_string());
                }
            }
        }
    }

    struct MuteGuard {
        holder: MuteHolder,
        held: bool,
    }

    impl MuteGuard {
        fn new(session_id: String) -> Self {
            Self {
                holder: MuteHolder::PcSound(session_id),
                held: false,
            }
        }

        fn ensure(&mut self, enumerator: &IMMDeviceEnumerator, want: bool) -> Option<&'static str> {
            if want && !self.held {
                let state = unsafe { apply_endpoint_mute(enumerator, self.holder.clone()) };
                self.held = true;
                Some(state)
            } else if !want && self.held {
                self.held = false;
                release_holder_mute(self.holder.clone(), "also_play_on_pc");
                Some(LINKED_MUTE_UNMUTED)
            } else {
                None
            }
        }
    }

    impl Drop for MuteGuard {
        fn drop(&mut self) {
            if self.held {
                self.held = false;
                release_holder_mute(self.holder.clone(), "pc_sound_exit");
            }
        }
    }

    unsafe fn init_process_loopback_client(
        our_pid: u32,
    ) -> Result<(IAudioClient, MixFormatDesc), String> {
        let client = activate_process_loopback_client(our_pid).map_err(|e| {
            format!("PC sound capture is unavailable on this version of Windows ({e}).")
        })?;
        let flags = AUDCLNT_STREAMFLAGS_LOOPBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        let wfx_float = WAVEFORMATEX {
            wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
            nChannels: AUDIO_CHANNELS,
            nSamplesPerSec: AUDIO_SAMPLE_RATE,
            nAvgBytesPerSec: AUDIO_SAMPLE_RATE * (AUDIO_CHANNELS as u32) * 4,
            nBlockAlign: AUDIO_CHANNELS * 4,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        if client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                flags,
                200_000,
                0,
                &wfx_float,
                None,
            )
            .is_ok()
        {
            return Ok((
                client,
                MixFormatDesc {
                    sample_rate: AUDIO_SAMPLE_RATE,
                    channels: AUDIO_CHANNELS,
                    bits_per_sample: 32,
                    is_float: true,
                },
            ));
        }
        let wfx_i16 = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: AUDIO_CHANNELS,
            nSamplesPerSec: AUDIO_SAMPLE_RATE,
            nAvgBytesPerSec: AUDIO_SAMPLE_RATE * (AUDIO_CHANNELS as u32) * 2,
            nBlockAlign: AUDIO_CHANNELS * 2,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        client
            .Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 200_000, 0, &wfx_i16, None)
            .map_err(|e| format!("Could not start PC sound capture ({e})."))?;
        Ok((
            client,
            MixFormatDesc {
                sample_rate: AUDIO_SAMPLE_RATE,
                channels: AUDIO_CHANNELS,
                bits_per_sample: 16,
                is_float: false,
            },
        ))
    }

    unsafe fn init_device_loopback_client(
        enumerator: &IMMDeviceEnumerator,
        endpoint_id: &str,
    ) -> Result<(IAudioClient, MixFormatDesc), String> {
        let wide_id: Vec<u16> = endpoint_id.encode_utf16().chain(Some(0)).collect();
        let device = enumerator
            .GetDevice(PCWSTR(wide_id.as_ptr()))
            .map_err(|e| format!("Could not open audio device ({e})."))?;
        let client: IAudioClient = device
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| format!("Could not activate audio device ({e})."))?;
        let mix_ptr = client
            .GetMixFormat()
            .map_err(|e| format!("Could not read audio device format ({e})."))?;
        let _mix_guard = CoTaskMemGuard(mix_ptr);
        let desc = parse_mix_format(mix_ptr);
        client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK,
                200_000,
                0,
                mix_ptr,
                None,
            )
            .map_err(|e| format!("Could not start device loopback ({e})."))?;
        Ok((client, desc))
    }

    pub fn run_pc_sound_capture_win(
        session_id: String,
        source: CaptureSource,
        stop: Arc<AtomicBool>,
        mute_speakers: Arc<AtomicBool>,
        queue: anyleap_proto::audio::SoundQueue,
        on_event: Arc<dyn Fn(SoundCaptureEvent) + Send + Sync>,
    ) {
        unsafe {
            let _com = ComGuard::init();
            let _priority = MmcssGuard::pro_audio();
            let Ok(enumerator): windows::core::Result<IMMDeviceEnumerator> =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            else {
                on_event(SoundCaptureEvent::Failed(
                    "Could not open Windows audio.".to_string(),
                ));
                return;
            };

            let our_pid = GetCurrentProcessId();
            let mut mute_guard = MuteGuard::new(session_id);
            let mut seq: u32 = 0;
            let mut pause_clock = PauseClock::default();
            let mut round_pcm: Vec<u8> = Vec::with_capacity(AUDIO_PACKET_BYTES * 8);
            let mut resampler = ResamplerState::new();
            let mut pcm_accum: Vec<u8> = Vec::with_capacity(AUDIO_PACKET_BYTES * 4);
            let mut trailing_silent_frames = 0u8;
            let mut last_mute_state = LINKED_MUTE_UNMUTED;

            while !stop.load(Ordering::Acquire) {
                let opened = match &source {
                    CaptureSource::SystemExceptSelf => init_process_loopback_client(our_pid),
                    CaptureSource::Device(id) => init_device_loopback_client(&enumerator, id),
                };
                let (audio_client, mix_desc) = match opened {
                    Ok(v) => v,
                    Err(msg) => {
                        on_event(SoundCaptureEvent::Failed(msg));
                        break;
                    }
                };
                let Ok(capture_client): windows::core::Result<IAudioCaptureClient> =
                    audio_client.GetService()
                else {
                    on_event(SoundCaptureEvent::Failed(
                        "Could not open PC sound capture stream.".to_string(),
                    ));
                    break;
                };
                if audio_client.Start().is_err() {
                    on_event(SoundCaptureEvent::Failed(
                        "Could not start PC sound capture.".to_string(),
                    ));
                    break;
                }

                if let Some(state) =
                    mute_guard.ensure(&enumerator, mute_speakers.load(Ordering::Acquire))
                {
                    last_mute_state = state;
                    on_event(SoundCaptureEvent::Speakers(state));
                }

                resampler.reset();
                pcm_accum.clear();
                let mut last_device_check = Instant::now();

                while !stop.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(5));

                    if let Some(state) =
                        mute_guard.ensure(&enumerator, mute_speakers.load(Ordering::Acquire))
                    {
                        last_mute_state = state;
                        on_event(SoundCaptureEvent::Speakers(state));
                    } else if mute_guard.held && last_device_check.elapsed() >= DEVICE_POLL_INTERVAL
                    {
                        last_device_check = Instant::now();
                        let state = sync_endpoint_mute(&enumerator);
                        if state != last_mute_state {
                            last_mute_state = state;
                            on_event(SoundCaptureEvent::Speakers(state));
                        }
                    }

                    let mut invalidated = false;
                    let mut read_frames = 0u64;
                    loop {
                        let pkt_size = match capture_client.GetNextPacketSize() {
                            Ok(n) => n,
                            Err(e) => {
                                if e.code() == AUDCLNT_E_DEVICE_INVALIDATED {
                                    invalidated = true;
                                }
                                break;
                            }
                        };
                        if pkt_size == 0 {
                            break;
                        }
                        let mut data_ptr = std::ptr::null_mut();
                        let mut num_frames = 0u32;
                        let mut flags = 0u32;
                        if let Err(e) = capture_client.GetBuffer(
                            &mut data_ptr,
                            &mut num_frames,
                            &mut flags,
                            None,
                            None,
                        ) {
                            if e.code() == AUDCLNT_E_DEVICE_INVALIDATED {
                                invalidated = true;
                            }
                            break;
                        }
                        if num_frames > 0 {
                            let is_silent = (flags & AUDCLNT_BUFFERFLAGS_SILENT_FLAG) != 0
                                || data_ptr.is_null();
                            if is_silent {
                                if trailing_silent_frames < 2 && !pcm_accum.is_empty() {
                                    let pad =
                                        AUDIO_PACKET_BYTES - (pcm_accum.len() % AUDIO_PACKET_BYTES);
                                    if pad < AUDIO_PACKET_BYTES {
                                        pcm_accum.resize(pcm_accum.len() + pad, 0);
                                    }
                                    trailing_silent_frames += 1;
                                } else {
                                    pcm_accum.clear();
                                    resampler.reset();
                                }
                            } else {
                                trailing_silent_frames = 0;
                                read_frames += u64::from(num_frames);
                                let bytes_per_sample = (mix_desc.bits_per_sample / 8) as usize;
                                let block_align =
                                    bytes_per_sample.saturating_mul(mix_desc.channels as usize);
                                if let Some(byte_len) = (num_frames as usize)
                                    .checked_mul(block_align)
                                    .filter(|&n| n > 0 && !data_ptr.is_null())
                                {
                                    let slice = std::slice::from_raw_parts(data_ptr, byte_len);
                                    resampler.convert_to_48k_stereo_i16(
                                        slice,
                                        num_frames as usize,
                                        mix_desc,
                                        &mut pcm_accum,
                                    );
                                }
                            }
                            while pcm_accum.len() >= AUDIO_PACKET_BYTES {
                                let frame: Vec<u8> =
                                    pcm_accum.drain(..AUDIO_PACKET_BYTES).collect();
                                round_pcm.extend_from_slice(&frame);
                            }
                        }
                        if let Err(e) = capture_client.ReleaseBuffer(num_frames) {
                            if e.code() == AUDCLNT_E_DEVICE_INVALIDATED {
                                invalidated = true;
                            }
                            break;
                        }
                    }

                    let read = Duration::from_micros(
                        read_frames * 1_000_000 / u64::from(mix_desc.sample_rate.max(1)),
                    );
                    seq = seq.wrapping_add(pause_clock.round(Instant::now(), read));
                    for frame in round_pcm.as_chunks::<AUDIO_PACKET_BYTES>().0 {
                        queue.push(seq, frame.to_vec());
                        seq = seq.wrapping_add(1);
                    }
                    round_pcm.clear();

                    if invalidated {
                        break;
                    }
                }
                let _ = audio_client.Stop();
            }
            drop(mute_guard);
            queue.close();
        }
    }

    #[allow(clippy::too_many_arguments)] // Capture worker takes explicit shared atomics and channels.
    pub fn run_loopback_capture(
        stop: Arc<AtomicBool>,
        mute_local: bool,
        session_unsupported: Arc<AtomicBool>,
        audio_out_tx: broadcast::Sender<bytes::Bytes>,
        streaming: Arc<AtomicBool>,
        level_bits: Arc<AtomicU32>,
        capture_gen: Arc<AtomicU64>,
        my_gen: u64,
    ) {
        unsafe {
            let _com = ComGuard::init();
            let _priority = MmcssGuard::pro_audio();
            let Ok(enumerator): windows::core::Result<IMMDeviceEnumerator> =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            else {
                streaming.store(false, Ordering::Release);
                emit_audio_state(false, 0.0);
                return;
            };

            let our_pid = GetCurrentProcessId();
            let mut seq: u32 = 0;
            let mut pause_clock = PauseClock::default();
            // The frames of one poll round, sent once the round is read.
            let mut round_pcm: Vec<u8> = Vec::with_capacity(AUDIO_PACKET_BYTES * 8);
            let mut resampler = ResamplerState::new();
            let mut pcm_accum: Vec<u8> = Vec::with_capacity(AUDIO_PACKET_BYTES * 4);
            let epoch = Instant::now();
            let mut capture_gaps = 0u32;
            let mut last_stats = Instant::now();

            while !stop.load(Ordering::Acquire) {
                let want_process_loopback =
                    mute_local && !session_unsupported.load(Ordering::Acquire);
                let mut using_process_loopback = false;
                let mut device_id = String::new();
                let mut mix_desc = MixFormatDesc {
                    sample_rate: AUDIO_SAMPLE_RATE,
                    channels: AUDIO_CHANNELS,
                    bits_per_sample: 32,
                    is_float: true,
                };
                let mut event_driven = false;
                let mut event_guard: Option<HandleGuard> = None;

                let audio_client: Option<IAudioClient> = if want_process_loopback {
                    debug_log::note(|| {
                        format!("AUDIO_CAPTURE_ATTEMPT mode=process_loopback pid={our_pid}")
                    });
                    match activate_process_loopback_client(our_pid) {
                        Ok(client) => {
                            let wfx_float = WAVEFORMATEX {
                                wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
                                nChannels: AUDIO_CHANNELS,
                                nSamplesPerSec: AUDIO_SAMPLE_RATE,
                                nAvgBytesPerSec: AUDIO_SAMPLE_RATE * (AUDIO_CHANNELS as u32) * 4,
                                nBlockAlign: AUDIO_CHANNELS * 4,
                                wBitsPerSample: 32,
                                cbSize: 0,
                            };
                            let flags = AUDCLNT_STREAMFLAGS_LOOPBACK
                                | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                                | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
                            if client
                                .Initialize(
                                    AUDCLNT_SHAREMODE_SHARED,
                                    flags,
                                    200_000,
                                    0,
                                    &wfx_float,
                                    None,
                                )
                                .is_ok()
                            {
                                using_process_loopback = true;
                                Some(client)
                            } else {
                                let wfx_i16 = WAVEFORMATEX {
                                    wFormatTag: WAVE_FORMAT_PCM as u16,
                                    nChannels: AUDIO_CHANNELS,
                                    nSamplesPerSec: AUDIO_SAMPLE_RATE,
                                    nAvgBytesPerSec: AUDIO_SAMPLE_RATE
                                        * (AUDIO_CHANNELS as u32)
                                        * 2,
                                    nBlockAlign: AUDIO_CHANNELS * 2,
                                    wBitsPerSample: 16,
                                    cbSize: 0,
                                };
                                if client
                                    .Initialize(
                                        AUDCLNT_SHAREMODE_SHARED,
                                        flags,
                                        200_000,
                                        0,
                                        &wfx_i16,
                                        None,
                                    )
                                    .is_ok()
                                {
                                    using_process_loopback = true;
                                    mix_desc.bits_per_sample = 16;
                                    mix_desc.is_float = false;
                                    Some(client)
                                } else {
                                    None
                                }
                            }
                        }
                        Err(e) => {
                            debug_log::note(|| {
                                format!("AUDIO_CAPTURE_MODE mode=endpoint_loopback_fallback reason=activate_err err={e}")
                            });
                            None
                        }
                    }
                } else {
                    None
                };

                let audio_client = match audio_client {
                    Some(c) => c,
                    None => {
                        if want_process_loopback {
                            session_unsupported.store(true, Ordering::Release);
                            send_linked_mute_state(LINKED_MUTE_UNSUPPORTED);
                        } else if mute_local && session_unsupported.load(Ordering::Acquire) {
                            send_linked_mute_state(LINKED_MUTE_UNSUPPORTED);
                        } else {
                            send_linked_mute_state(LINKED_MUTE_UNMUTED);
                        }
                        debug_log::note(|| {
                            format!(
                                "AUDIO_CAPTURE_MODE mode=endpoint_loopback mute_local={mute_local}"
                            )
                        });
                        emit_audio_state(true, 0.0);

                        let Ok((device, id)) = default_render_device(&enumerator) else {
                            std::thread::sleep(Duration::from_millis(250));
                            continue;
                        };
                        device_id = id;
                        let Ok(client): windows::core::Result<IAudioClient> =
                            device.Activate(CLSCTX_ALL, None)
                        else {
                            std::thread::sleep(Duration::from_millis(250));
                            continue;
                        };
                        let Ok(mix_ptr) = client.GetMixFormat() else {
                            std::thread::sleep(Duration::from_millis(250));
                            continue;
                        };
                        let _mix_guard = CoTaskMemGuard(mix_ptr);
                        mix_desc = parse_mix_format(mix_ptr);
                        let init_event = client.Initialize(
                            AUDCLNT_SHAREMODE_SHARED,
                            AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                            200_000,
                            0,
                            mix_ptr,
                            None,
                        );
                        if init_event.is_ok() {
                            if let Ok(ev) = CreateEventW(None, false, false, None) {
                                if client.SetEventHandle(ev).is_ok() {
                                    event_driven = true;
                                    event_guard = Some(HandleGuard(ev));
                                } else {
                                    let _ = CloseHandle(ev);
                                }
                            }
                        } else {
                            let init_poll = client.Initialize(
                                AUDCLNT_SHAREMODE_SHARED,
                                AUDCLNT_STREAMFLAGS_LOOPBACK,
                                200_000,
                                0,
                                mix_ptr,
                                None,
                            );
                            if init_poll.is_err() {
                                std::thread::sleep(Duration::from_millis(250));
                                continue;
                            }
                        }
                        client
                    }
                };

                let Ok(capture_client): windows::core::Result<IAudioCaptureClient> =
                    audio_client.GetService()
                else {
                    if using_process_loopback {
                        session_unsupported.store(true, Ordering::Release);
                    }
                    std::thread::sleep(Duration::from_millis(250));
                    continue;
                };
                if audio_client.Start().is_err() {
                    if using_process_loopback {
                        session_unsupported.store(true, Ordering::Release);
                    }
                    std::thread::sleep(Duration::from_millis(250));
                    continue;
                }

                if using_process_loopback {
                    debug_log::note(|| {
                        format!("AUDIO_CAPTURE_MODE mode=process_loopback pid={our_pid}")
                    });
                    let mute_state = apply_endpoint_mute(&enumerator, MuteHolder::KvmBridge);
                    send_linked_mute_state(mute_state);
                    if mute_state == LINKED_MUTE_UNSUPPORTED {
                        session_unsupported.store(true, Ordering::Release);
                    }
                    emit_audio_state(true, 0.0);
                }

                resampler.reset();
                pcm_accum.clear();
                let mut last_device_check = Instant::now();
                let mut last_state_emit = Instant::now();
                let mut last_silence_check = Instant::now();
                let mut silence_guard = SilenceGuardTracker::default();
                let mut silence_guard_pcm_peak = 0.0f32;
                let mut trailing_silent_frames = 0u8;
                let mut peak_window = 0.0f32;

                while !stop.load(Ordering::Acquire) {
                    if event_driven {
                        if let Some(ref ev) = event_guard {
                            let _ = WaitForSingleObject(ev.0, 10);
                        }
                    } else {
                        std::thread::sleep(Duration::from_millis(5));
                    }

                    if !using_process_loopback
                        && last_device_check.elapsed() >= DEVICE_POLL_INTERVAL
                    {
                        last_device_check = Instant::now();
                        if let Some(cur_id) = default_render_id(&enumerator) {
                            if cur_id != device_id {
                                break;
                            }
                        }
                    }

                    let mut invalidated = false;
                    let mut read_frames = 0u64;
                    loop {
                        let pkt_size = match capture_client.GetNextPacketSize() {
                            Ok(n) => n,
                            Err(e) => {
                                if e.code() == AUDCLNT_E_DEVICE_INVALIDATED {
                                    invalidated = true;
                                }
                                break;
                            }
                        };
                        if pkt_size == 0 {
                            break;
                        }

                        let mut data_ptr = std::ptr::null_mut();
                        let mut num_frames = 0u32;
                        let mut flags = 0u32;
                        if let Err(e) = capture_client.GetBuffer(
                            &mut data_ptr,
                            &mut num_frames,
                            &mut flags,
                            None,
                            None,
                        ) {
                            if e.code() == AUDCLNT_E_DEVICE_INVALIDATED {
                                invalidated = true;
                            }
                            break;
                        }

                        if flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0 {
                            capture_gaps += 1;
                        }
                        if num_frames > 0 {
                            let is_silent = (flags & AUDCLNT_BUFFERFLAGS_SILENT_FLAG) != 0
                                || data_ptr.is_null();
                            if is_silent {
                                if trailing_silent_frames < 2 && !pcm_accum.is_empty() {
                                    let pad =
                                        AUDIO_PACKET_BYTES - (pcm_accum.len() % AUDIO_PACKET_BYTES);
                                    if pad < AUDIO_PACKET_BYTES {
                                        pcm_accum.resize(pcm_accum.len() + pad, 0);
                                    }
                                    trailing_silent_frames += 1;
                                } else {
                                    pcm_accum.clear();
                                    resampler.reset();
                                }
                            } else {
                                trailing_silent_frames = 0;
                                read_frames += u64::from(num_frames);
                                let bytes_per_sample = (mix_desc.bits_per_sample / 8) as usize;
                                let block_align =
                                    bytes_per_sample.saturating_mul(mix_desc.channels as usize);
                                if let Some(byte_len) = (num_frames as usize)
                                    .checked_mul(block_align)
                                    .filter(|&n| n > 0 && !data_ptr.is_null())
                                {
                                    let slice = std::slice::from_raw_parts(data_ptr, byte_len);
                                    resampler.convert_to_48k_stereo_i16(
                                        slice,
                                        num_frames as usize,
                                        mix_desc,
                                        &mut pcm_accum,
                                    );
                                }
                            }

                            while pcm_accum.len() >= AUDIO_PACKET_BYTES {
                                let frame: Vec<u8> =
                                    pcm_accum.drain(..AUDIO_PACKET_BYTES).collect();
                                let pk = compute_pcm16_peak(&frame);
                                if pk > peak_window {
                                    peak_window = pk;
                                }
                                if pk > silence_guard_pcm_peak {
                                    silence_guard_pcm_peak = pk;
                                }
                                round_pcm.extend_from_slice(&frame);
                            }
                        }

                        if let Err(e) = capture_client.ReleaseBuffer(num_frames) {
                            if e.code() == AUDCLNT_E_DEVICE_INVALIDATED {
                                invalidated = true;
                            }
                            break;
                        }
                    }

                    let read = Duration::from_micros(
                        read_frames * 1_000_000 / u64::from(mix_desc.sample_rate.max(1)),
                    );
                    seq = seq.wrapping_add(pause_clock.round(Instant::now(), read));
                    for frame in round_pcm.as_chunks::<AUDIO_PACKET_BYTES>().0 {
                        if let Some(dg) = encode_audio_datagram(seq, frame) {
                            let _ = audio_out_tx.send(bytes::Bytes::from(dg));
                            seq = seq.wrapping_add(1);
                        }
                    }
                    round_pcm.clear();

                    if last_stats.elapsed() >= STATS_EVERY {
                        last_stats = Instant::now();
                        let gaps = std::mem::take(&mut capture_gaps);
                        let send_failed = SEND_FAILED.swap(0, Ordering::Relaxed);
                        let lagged = SEND_LAGGED.swap(0, Ordering::Relaxed);
                        if gaps > 0 || send_failed > 0 || lagged > 0 {
                            debug_log::note_unflushed(|| {
                                format!(
                                    "AUDIO_STATS side=linked capture_gaps={gaps} \
                                     send_failed={send_failed} lagged={lagged}"
                                )
                            });
                        }
                    }

                    if using_process_loopback
                        && last_silence_check.elapsed() >= Duration::from_millis(200)
                    {
                        last_silence_check = Instant::now();
                        let other_peak = query_render_peak(&enumerator, true, our_pid);
                        let now_ms = epoch.elapsed().as_millis() as u64;
                        let triggered =
                            silence_guard.step(now_ms, other_peak, silence_guard_pcm_peak);
                        silence_guard_pcm_peak = 0.0;
                        if triggered {
                            debug_log::note(|| {
                                "AUDIO_MUTE_FALLBACK reason=runtime_silence_guard_triggered"
                                    .to_string()
                            });
                            release_holder_mute(MuteHolder::KvmBridge, "silence_guard");
                            session_unsupported.store(true, Ordering::Release);
                            send_linked_mute_state(LINKED_MUTE_UNSUPPORTED);
                            emit_audio_state(true, peak_window);
                            break;
                        }
                    }

                    if last_state_emit.elapsed() >= STATE_EMIT_INTERVAL {
                        last_state_emit = Instant::now();
                        level_bits.store(peak_window.to_bits(), Ordering::Release);
                        emit_audio_state(true, peak_window);
                        peak_window = 0.0;
                    }

                    if invalidated {
                        break;
                    }
                }

                let _ = audio_client.Stop();
            }

            if capture_gen.load(Ordering::Acquire) == my_gen {
                release_holder_mute(MuteHolder::KvmBridge, "capture_loop_exit");
                streaming.store(false, Ordering::Release);
                level_bits.store(0.0f32.to_bits(), Ordering::Release);
                emit_audio_state(false, 0.0);
            }
        }
    }

    /// SPEC-49 Path B: the Linked PC creates a SAR endpoint named after the
    /// Main PC and sends its 5 ms frames over the existing KVM audio datagram
    /// sender. The Linked PC's physical speakers are never muted.
    #[allow(clippy::too_many_arguments)]
    pub fn run_linked_sar_capture(
        main_name: String,
        stop: Arc<AtomicBool>,
        _mute_local: bool,
        _session_unsupported: Arc<AtomicBool>,
        audio_out_tx: broadcast::Sender<bytes::Bytes>,
        streaming: Arc<AtomicBool>,
        level_bits: Arc<AtomicU32>,
        capture_gen: Arc<AtomicU64>,
        my_gen: u64,
    ) {
        // Path B SAR never mutes the Linked PC's speakers: clear any stale
        // muted indicator on the Main PC after a capture mode switch.
        send_linked_mute_state(LINKED_MUTE_UNMUTED);
        let endpoint = crate::sar::EndpointNaming::pc(&main_name);
        let seq = AtomicU32::new(0u32);
        let peak_bits = Arc::new(AtomicU32::new(0u32));
        let last_emit = Arc::new(Mutex::new(Instant::now()));
        let peak_c = Arc::clone(&peak_bits);
        let last_c = Arc::clone(&last_emit);
        let level_c = Arc::clone(&level_bits);
        let on_frame: crate::sar::FrameCallback = Arc::new(move |pcm: &[u8]| {
            let n = seq.load(Ordering::Relaxed);
            if let Some(dg) = encode_audio_datagram(n, pcm) {
                if audio_out_tx.send(bytes::Bytes::from(dg)).is_ok() {
                    seq.store(n.wrapping_add(1), Ordering::Relaxed);
                }
            }
            let pk = compute_pcm16_peak(pcm);
            if pk > f32::from_bits(peak_c.load(Ordering::Relaxed)) {
                peak_c.store(pk.to_bits(), Ordering::Relaxed);
            }
            let due = last_c
                .lock()
                .map(|mut at| {
                    if at.elapsed() >= Duration::from_millis(100) {
                        *at = Instant::now();
                        true
                    } else {
                        false
                    }
                })
                .unwrap_or(false);
            if due {
                let shown = f32::from_bits(peak_c.swap(0, Ordering::Relaxed));
                level_c.store(shown.to_bits(), Ordering::Release);
                emit_audio_state(true, shown);
            }
        });
        let request = crate::sar::EndpointRequest {
            id: endpoint.id,
            name: endpoint.name,
            on_frame,
            replay_local: None,
            keep_default: false,
        };
        if let Err(e) = crate::sar::run_endpoint(request, Arc::clone(&stop)) {
            if !stop.load(Ordering::Acquire) {
                debug_log::note(|| format!("AUDIO_CAPTURE_MODE mode=sar_failed err={e}"));
            }
        }
        if capture_gen.load(Ordering::Acquire) == my_gen {
            streaming.store(false, Ordering::Release);
            level_bits.store(0.0f32.to_bits(), Ordering::Release);
            emit_audio_state(false, 0.0);
        }
    }

    pub fn run_render_playback(
        stop: Arc<AtomicBool>,
        jitter_buf: Arc<Mutex<JitterBuffer>>,
        streaming: Arc<AtomicBool>,
        level_bits: Arc<AtomicU32>,
    ) {
        unsafe {
            let _com = ComGuard::init();
            let _priority = MmcssGuard::pro_audio();
            let Ok(enumerator): windows::core::Result<IMMDeviceEnumerator> =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            else {
                streaming.store(false, Ordering::Release);
                emit_audio_state(false, 0.0);
                return;
            };

            let mut last_stats = Instant::now();
            let mut logged_target = jitter_buf
                .lock()
                .map(|mut jb| jb.take_stats().target_ms)
                .unwrap_or_default();

            let target_fmt = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_PCM as u16,
                nChannels: AUDIO_CHANNELS,
                nSamplesPerSec: AUDIO_SAMPLE_RATE,
                nAvgBytesPerSec: AUDIO_SAMPLE_RATE * (AUDIO_CHANNELS as u32) * 2,
                nBlockAlign: AUDIO_CHANNELS * 2,
                wBitsPerSample: 16,
                cbSize: 0,
            };

            while !stop.load(Ordering::Acquire) {
                let Ok((device, device_id)) = default_render_device(&enumerator) else {
                    std::thread::sleep(Duration::from_millis(250));
                    continue;
                };
                let opened = open_with_rate(
                    |rate_adjust| {
                        let client: IAudioClient = device.Activate(CLSCTX_ALL, None).ok()?;
                        let mut flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
                        if rate_adjust {
                            flags |= AUDCLNT_STREAMFLAGS_RATEADJUST;
                        }
                        client
                            .Initialize(
                                AUDCLNT_SHAREMODE_SHARED,
                                flags,
                                200_000, // 20 ms shared-mode buffer
                                0,
                                &target_fmt,
                                None,
                            )
                            .ok()?;
                        Some(client)
                    },
                    |client| client.GetService::<IAudioClockAdjustment>().ok(),
                );
                let Some((audio_client, adjust)) = opened else {
                    std::thread::sleep(Duration::from_millis(250));
                    continue;
                };

                let Ok(ev) = CreateEventW(None, false, false, None) else {
                    std::thread::sleep(Duration::from_millis(250));
                    continue;
                };
                let ev_guard = HandleGuard(ev);
                if audio_client.SetEventHandle(ev_guard.0).is_err() {
                    std::thread::sleep(Duration::from_millis(250));
                    continue;
                }

                let Ok(buffer_frames) = audio_client.GetBufferSize() else {
                    std::thread::sleep(Duration::from_millis(250));
                    continue;
                };
                let Ok(render_client): windows::core::Result<IAudioRenderClient> =
                    audio_client.GetService()
                else {
                    std::thread::sleep(Duration::from_millis(250));
                    continue;
                };

                // Declared after the client, so it ends before the client does.
                let rate = adjust.map(|adjust| RateThread::start(ClockAdjust(adjust)));
                debug_log::note(|| {
                    let way = if rate.is_some() { "rate" } else { "step" };
                    format!("AUDIO_PLAYBACK_SPEED way={way}")
                });
                if let Ok(mut jb) = jitter_buf.lock() {
                    jb.clear();
                    jb.set_step_mode(rate.is_none());
                }

                if audio_client.Start().is_err() {
                    std::thread::sleep(Duration::from_millis(250));
                    continue;
                }

                let mut pending_pcm: VecDeque<u8> = VecDeque::with_capacity(AUDIO_PACKET_BYTES * 4);
                let mut last_device_check = Instant::now();
                let mut last_state_emit = Instant::now();
                let mut peak_window = 0.0f32;

                while !stop.load(Ordering::Acquire) {
                    let wait = WaitForSingleObject(ev_guard.0, 20);
                    if stop.load(Ordering::Acquire) {
                        break;
                    }

                    if last_device_check.elapsed() >= DEVICE_POLL_INTERVAL {
                        last_device_check = Instant::now();
                        if let Some(cur_id) = default_render_id(&enumerator) {
                            if cur_id != device_id {
                                break;
                            }
                        }
                    }

                    if wait != WAIT_OBJECT_0 {
                        if last_state_emit.elapsed() >= STATE_EMIT_INTERVAL {
                            last_state_emit = Instant::now();
                            level_bits.store(peak_window.to_bits(), Ordering::Release);
                            emit_audio_state(true, peak_window);
                            peak_window = 0.0;
                        }
                        continue;
                    }

                    let padding = match audio_client.GetCurrentPadding() {
                        Ok(p) => p,
                        Err(e) => {
                            if e.code() == AUDCLNT_E_DEVICE_INVALIDATED {
                                break;
                            }
                            continue;
                        }
                    };
                    let available = buffer_frames.saturating_sub(padding);
                    if available == 0 {
                        continue;
                    }

                    let needed_bytes = available as usize * 4;
                    let vol = controller().audio_volume.load(Ordering::Acquire);
                    while pending_pcm.len() < needed_bytes {
                        let mut frame = if let Ok(mut jb) = jitter_buf.lock() {
                            jb.pop(Instant::now())
                        } else {
                            vec![0u8; AUDIO_PACKET_BYTES]
                        };
                        apply_volume_pcm16(&mut frame, vol);
                        let pk = compute_pcm16_peak(&frame);
                        if pk > peak_window {
                            peak_window = pk;
                        }
                        pending_pcm.extend(frame);
                    }

                    let refused = rate
                        .as_ref()
                        .is_some_and(|r| r.refused.load(Ordering::Acquire));
                    let stats_due = last_stats.elapsed() >= STATS_EVERY;
                    let mut speed = 1.0;
                    let mut stats = None;
                    if let Ok(mut jb) = jitter_buf.lock() {
                        if refused {
                            jb.set_step_mode(true);
                        }
                        speed = jb.speed();
                        if stats_due {
                            stats = Some(jb.take_stats());
                        }
                    }
                    if let Some(rate) = &rate {
                        rate.speed.store(speed.to_bits(), Ordering::Relaxed);
                    }
                    if let Some(stats) = stats {
                        last_stats = Instant::now();
                        let lagged = RECV_LAGGED.swap(0, Ordering::Relaxed);
                        let shown = (rate.is_some() && !refused).then_some(speed);
                        if let Some(line) = main_stats_line(&stats, logged_target, lagged, shown) {
                            logged_target = stats.target_ms;
                            debug_log::note_unflushed(|| line);
                        }
                    }

                    match render_client.GetBuffer(available) {
                        Ok(dst_ptr) if !dst_ptr.is_null() => {
                            let dst = std::slice::from_raw_parts_mut(dst_ptr, needed_bytes);
                            for b in dst.iter_mut() {
                                *b = pending_pcm.pop_front().unwrap_or(0);
                            }
                            if let Err(e) = render_client.ReleaseBuffer(available, 0) {
                                if e.code() == AUDCLNT_E_DEVICE_INVALIDATED {
                                    break;
                                }
                            }
                        }
                        Err(e) if e.code() == AUDCLNT_E_DEVICE_INVALIDATED => break,
                        _ => {}
                    }

                    if last_state_emit.elapsed() >= STATE_EMIT_INTERVAL {
                        last_state_emit = Instant::now();
                        level_bits.store(peak_window.to_bits(), Ordering::Release);
                        emit_audio_state(true, peak_window);
                        peak_window = 0.0;
                    }
                }

                let _ = audio_client.Stop();
            }

            streaming.store(false, Ordering::Release);
            level_bits.store(0.0f32.to_bits(), Ordering::Release);
            emit_audio_state(false, 0.0);
        }
    }

    /// A render endpoint by its Windows id (SPEC-51).
    unsafe fn render_device_by_id(enumerator: &IMMDeviceEnumerator, id: &str) -> Option<IMMDevice> {
        let wide: Vec<u16> = id.encode_utf16().chain(Some(0)).collect();
        enumerator.GetDevice(PCWSTR(wide.as_ptr())).ok()
    }

    /// The active render outputs with their friendly names, default first (SPEC-51).
    pub fn list_render_outputs_win() -> Vec<super::RenderOutput> {
        unsafe {
            let _com = ComGuard::init();
            let Ok(enumerator): windows::core::Result<IMMDeviceEnumerator> =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            else {
                return Vec::new();
            };
            let default_id = default_render_id(&enumerator);
            let Ok(collection) = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else {
                return Vec::new();
            };
            let count = collection.GetCount().unwrap_or(0);
            let mut out = Vec::new();
            for i in 0..count {
                let Ok(dev) = collection.Item(i) else {
                    continue;
                };
                let Some(id) = dev.GetId().ok().map(|p| pwstr_to_string_and_free(p)) else {
                    continue;
                };
                let name = dev
                    .OpenPropertyStore(STGM_READ)
                    .ok()
                    .and_then(|store| store.GetValue(&PKEY_Device_FriendlyName).ok())
                    .map(|v| v.to_string())
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| "Audio output".to_string());
                out.push(super::RenderOutput {
                    is_default: default_id.as_deref() == Some(id.as_str()),
                    id,
                    name,
                });
            }
            out.sort_by_key(|o| !o.is_default);
            out
        }
    }

    /// Plays a separate `JitterBuffer` on the default render output, following a change of
    /// default device (SPEC-50). No speaker mute, no shared volume: the system volume applies.
    pub fn run_jitter_playback(
        stop: Arc<AtomicBool>,
        jitter_buf: Arc<Mutex<JitterBuffer>>,
        on_open: Arc<dyn Fn(bool) + Send + Sync>,
        on_level: Option<Arc<dyn Fn(u8) + Send + Sync>>,
    ) {
        run_jitter_playback_on(stop, jitter_buf, None, on_open, on_level);
    }

    /// As `run_jitter_playback`, on the default output when `target` is `None`, else on the
    /// named render endpoint (SPEC-51).
    pub fn run_jitter_playback_on(
        stop: Arc<AtomicBool>,
        jitter_buf: Arc<Mutex<JitterBuffer>>,
        target: Option<String>,
        on_open: Arc<dyn Fn(bool) + Send + Sync>,
        on_level: Option<Arc<dyn Fn(u8) + Send + Sync>>,
    ) {
        unsafe {
            let _com = ComGuard::init();
            let _priority = MmcssGuard::pro_audio();
            let Ok(enumerator): windows::core::Result<IMMDeviceEnumerator> =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            else {
                if let Some(on_level) = &on_level {
                    on_level(0);
                }
                on_open(false);
                return;
            };
            let target_fmt = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_PCM as u16,
                nChannels: AUDIO_CHANNELS,
                nSamplesPerSec: AUDIO_SAMPLE_RATE,
                nAvgBytesPerSec: AUDIO_SAMPLE_RATE * (AUDIO_CHANNELS as u32) * 2,
                nBlockAlign: AUDIO_CHANNELS * 2,
                wBitsPerSample: 16,
                cbSize: 0,
            };
            let mut told_open = false;
            while !stop.load(Ordering::Acquire) {
                let picked = match &target {
                    None => default_render_device(&enumerator).ok(),
                    Some(wanted) => render_device_by_id(&enumerator, wanted)
                        .map(|device| (device, wanted.clone())),
                };
                let Some((device, device_id)) = picked else {
                    std::thread::sleep(Duration::from_millis(250));
                    continue;
                };
                let opened = open_with_rate(
                    |rate_adjust| {
                        let client: IAudioClient = device.Activate(CLSCTX_ALL, None).ok()?;
                        let mut flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
                        if rate_adjust {
                            flags |= AUDCLNT_STREAMFLAGS_RATEADJUST;
                        }
                        client
                            .Initialize(
                                AUDCLNT_SHAREMODE_SHARED,
                                flags,
                                200_000,
                                0,
                                &target_fmt,
                                None,
                            )
                            .ok()?;
                        Some(client)
                    },
                    |client| client.GetService::<IAudioClockAdjustment>().ok(),
                );
                let Some((audio_client, adjust)) = opened else {
                    std::thread::sleep(Duration::from_millis(250));
                    continue;
                };
                let Ok(ev) = CreateEventW(None, false, false, None) else {
                    std::thread::sleep(Duration::from_millis(250));
                    continue;
                };
                let ev_guard = HandleGuard(ev);
                if audio_client.SetEventHandle(ev_guard.0).is_err() {
                    std::thread::sleep(Duration::from_millis(250));
                    continue;
                }
                let Ok(buffer_frames) = audio_client.GetBufferSize() else {
                    std::thread::sleep(Duration::from_millis(250));
                    continue;
                };
                let Ok(render_client): windows::core::Result<IAudioRenderClient> =
                    audio_client.GetService()
                else {
                    std::thread::sleep(Duration::from_millis(250));
                    continue;
                };
                let rate = adjust.map(|adjust| RateThread::start(ClockAdjust(adjust)));
                if let Ok(mut jb) = jitter_buf.lock() {
                    jb.clear();
                    jb.set_step_mode(rate.is_none());
                }
                if audio_client.Start().is_err() {
                    std::thread::sleep(Duration::from_millis(250));
                    continue;
                }
                if !told_open {
                    told_open = true;
                    on_open(true);
                }
                let mut pending_pcm: VecDeque<u8> = VecDeque::with_capacity(AUDIO_PACKET_BYTES * 4);
                let mut last_device_check = Instant::now();
                let mut level_peak: u8 = 0;
                let mut last_level_emit = Instant::now();
                while !stop.load(Ordering::Acquire) {
                    let wait = WaitForSingleObject(ev_guard.0, 20);
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    if let Some(on_level) = &on_level {
                        if last_level_emit.elapsed() >= LEVEL_EMIT_INTERVAL {
                            last_level_emit = Instant::now();
                            on_level(level_peak);
                            level_peak = 0;
                        }
                    }
                    if last_device_check.elapsed() >= DEVICE_POLL_INTERVAL {
                        last_device_check = Instant::now();
                        if target.is_none() {
                            if let Some(cur_id) = default_render_id(&enumerator) {
                                if cur_id != device_id {
                                    break;
                                }
                            }
                        } else if render_device_by_id(&enumerator, &device_id).is_none() {
                            // The chosen output was unplugged: wait for it or stop.
                            break;
                        }
                    }
                    if wait != WAIT_OBJECT_0 {
                        continue;
                    }
                    let padding = match audio_client.GetCurrentPadding() {
                        Ok(p) => p,
                        Err(e) => {
                            if e.code() == AUDCLNT_E_DEVICE_INVALIDATED {
                                break;
                            }
                            continue;
                        }
                    };
                    let available = buffer_frames.saturating_sub(padding);
                    if available == 0 {
                        continue;
                    }
                    let needed_bytes = available as usize * 4;
                    while pending_pcm.len() < needed_bytes {
                        let frame = if let Ok(mut jb) = jitter_buf.lock() {
                            jb.pop(Instant::now())
                        } else {
                            vec![0u8; AUDIO_PACKET_BYTES]
                        };
                        let level = pcm16_level_percent(&frame);
                        if level > level_peak {
                            level_peak = level;
                        }
                        pending_pcm.extend(frame);
                    }
                    if rate
                        .as_ref()
                        .is_some_and(|r| r.refused.load(Ordering::Acquire))
                    {
                        if let Ok(mut jb) = jitter_buf.lock() {
                            jb.set_step_mode(true);
                        }
                    }
                    if let (Some(rate), Ok(jb)) = (&rate, jitter_buf.lock()) {
                        rate.speed.store(jb.speed().to_bits(), Ordering::Relaxed);
                    }
                    match render_client.GetBuffer(available) {
                        Ok(dst_ptr) if !dst_ptr.is_null() => {
                            let dst = std::slice::from_raw_parts_mut(dst_ptr, needed_bytes);
                            for b in dst.iter_mut() {
                                *b = pending_pcm.pop_front().unwrap_or(0);
                            }
                            if let Err(e) = render_client.ReleaseBuffer(available, 0) {
                                if e.code() == AUDCLNT_E_DEVICE_INVALIDATED {
                                    break;
                                }
                            }
                        }
                        Err(e) if e.code() == AUDCLNT_E_DEVICE_INVALIDATED => break,
                        _ => {}
                    }
                }
                let _ = audio_client.Stop();
            }
            if let Some(on_level) = &on_level {
                on_level(0);
            }
            if told_open {
                on_open(false);
            }
        }
    }

    /// Queries peak output level on the default render device, excluding our own PID
    /// when `exclude_own_pid` is true (so bridged playback on Main PC isn't counted
    /// as local Main PC audio).
    unsafe fn query_render_peak(
        enumerator: &IMMDeviceEnumerator,
        exclude_own_pid: bool,
        our_pid: u32,
    ) -> f32 {
        let Ok(dev) = enumerator.GetDefaultAudioEndpoint(eRender, eConsole) else {
            return 0.0;
        };
        if exclude_own_pid {
            if let Ok(mgr) = dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) {
                if let Ok(sessions) = mgr.GetSessionEnumerator() {
                    if let Ok(count) = sessions.GetCount() {
                        let mut max_peak = 0.0f32;
                        for i in 0..count {
                            if let Ok(ctrl) = sessions.GetSession(i) {
                                let pid_ok = ctrl
                                    .cast::<IAudioSessionControl2>()
                                    .and_then(|c2| c2.GetProcessId())
                                    .map(|pid| pid != our_pid)
                                    .unwrap_or(true);
                                if pid_ok {
                                    if let Ok(meter) = ctrl.cast::<IAudioMeterInformation>() {
                                        if let Ok(p) = meter.GetPeakValue() {
                                            if p > max_peak {
                                                max_peak = p;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        return max_peak;
                    }
                }
            }
        }
        dev.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None)
            .and_then(|m| m.GetPeakValue())
            .unwrap_or(0.0)
    }

    pub fn run_local_activity_monitor(stop: Arc<AtomicBool>) {
        unsafe {
            let _com = ComGuard::init();
            let Ok(enumerator): windows::core::Result<IMMDeviceEnumerator> =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            else {
                return;
            };
            let our_pid = GetCurrentProcessId();
            while !stop.load(Ordering::Acquire) {
                let exclude_self = controller().audio_bridge.load(Ordering::Acquire);
                let peak = query_render_peak(&enumerator, exclude_self, our_pid);
                media_keys::record_local_audio_peak(peak);
                std::thread::sleep(Duration::from_millis(150));
            }
        }
    }

    pub fn run_linked_activity_monitor(
        stop: Arc<AtomicBool>,
        peer_count: Arc<AtomicUsize>,
        outgoing_tx: broadcast::Sender<Outbound>,
    ) {
        unsafe {
            let _com = ComGuard::init();
            let Ok(enumerator): windows::core::Result<IMMDeviceEnumerator> =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            else {
                return;
            };
            let mut was_active = false;
            let mut last_sent_active = Instant::now() - Duration::from_secs(10);

            while !stop.load(Ordering::Acquire) {
                if peer_count.load(Ordering::Acquire) > 0 {
                    let peak = query_render_peak(&enumerator, false, 0);
                    let active = peak > media_keys::AUDIO_ACTIVITY_THRESHOLD;
                    if active {
                        if !was_active || last_sent_active.elapsed() >= Duration::from_secs(2) {
                            let _ = outgoing_tx
                                .send(Outbound::Packet(KvmPacket::AudioActivity { active: true }));
                            last_sent_active = Instant::now();
                        }
                        was_active = true;
                    } else if was_active {
                        was_active = false;
                        let _ = outgoing_tx
                            .send(Outbound::Packet(KvmPacket::AudioActivity { active: false }));
                    }
                } else {
                    was_active = false;
                }
                std::thread::sleep(Duration::from_millis(150));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `(at_ms, read_ms)` rounds and returns the frames added in all.
    fn added(rounds: impl IntoIterator<Item = (u64, u64)>) -> u32 {
        let (mut clock, start) = (PauseClock::default(), Instant::now());
        rounds
            .into_iter()
            .map(|(at, read)| {
                clock.round(
                    start + Duration::from_millis(at),
                    Duration::from_millis(read),
                )
            })
            .sum()
    }

    #[test]
    fn a_pause_of_300_ms_moves_seq_on() {
        let sound = (0..=10).map(|i| (i * 10, 10));
        let nothing = (11..=40).map(|i| (i * 10, 0));
        let frames = added(sound.chain(nothing).chain([(410, 10), (420, 10)]));
        assert!((58..=60).contains(&frames), "{frames}");
    }

    #[test]
    fn empty_polls_between_packets_are_no_pause() {
        assert_eq!(
            added((0..200).map(|i| (i * 5, if i % 2 == 0 { 10 } else { 0 }))),
            0
        );
    }

    #[test]
    fn a_thread_that_slept_is_no_pause() {
        assert_eq!(added([(0, 10), (60, 60)]), 0);
        assert_eq!(added([(0, 10), (5, 0), (65, 60)]), 0);
    }

    #[test]
    fn a_stream_starts_without_a_jump() {
        assert_eq!(added([(0, 0), (500, 0), (1000, 10), (1010, 10)]), 0);
    }

    /// The calls made, and which client and service came out.
    fn opened(flag_ok: bool, service_ok: bool) -> (Vec<bool>, Option<(bool, bool)>) {
        let mut calls = Vec::new();
        let result = open_with_rate(
            |rate| {
                calls.push(rate);
                (!rate || flag_ok).then_some(rate)
            },
            |_| service_ok.then_some(()),
        );
        (
            calls,
            result.map(|(client, service)| (client, service.is_some())),
        )
    }

    #[test]
    fn speed_control_is_used_only_when_flag_and_service_are_there() {
        assert_eq!(opened(true, true), (vec![true], Some((true, true))));
        assert_eq!(
            opened(false, true),
            (vec![true, false], Some((false, false)))
        );
        assert_eq!(
            opened(true, false),
            (vec![true, false], Some((false, false)))
        );
    }

    #[test]
    fn the_stats_line_is_written_only_when_something_happened() {
        let calm = Stats {
            target_ms: 40,
            fill_ms: 38,
            ..Stats::default()
        };
        assert_eq!(main_stats_line(&calm, 40, 0, Some(1.0)), None);
        let line = main_stats_line(&calm, 45, 0, None).expect("the target changed");
        assert!(line.starts_with("AUDIO_STATS side=main gaps=0 "), "{line}");
        assert!(line.contains("speed=step"), "{line}");
        let lost = Stats { lost: 2, ..calm };
        let line = main_stats_line(&lost, 40, 0, Some(1.001)).expect("loss");
        assert!(
            line.contains("lost=2") && line.contains("speed=1.0010"),
            "{line}"
        );
        assert!(main_stats_line(&calm, 40, 3, Some(1.0)).is_some());
    }

    #[test]
    fn apply_volume_scales_and_mutes_pcm16() {
        let orig = 10_000i16.to_le_bytes();
        let mut buf = vec![orig[0], orig[1], orig[0], orig[1]];

        let mut half = buf.clone();
        apply_volume_pcm16(&mut half, 50);
        assert_eq!(i16::from_le_bytes([half[0], half[1]]), 5_000);

        let mut full = buf.clone();
        apply_volume_pcm16(&mut full, 100);
        assert_eq!(full, buf);

        apply_volume_pcm16(&mut buf, 0);
        assert!(buf.iter().all(|&b| b == 0));
    }

    fn pcm16_from(samples: impl IntoIterator<Item = i16>) -> Vec<u8> {
        let mut out = Vec::new();
        for sample in samples {
            out.extend_from_slice(&sample.to_le_bytes());
        }
        out
    }

    #[test]
    fn pcm16_level_is_zero_for_silence_and_empty_or_odd_input() {
        assert_eq!(pcm16_level_percent(&[]), 0);
        assert_eq!(pcm16_level_percent(&[0x7f]), 0);
        assert_eq!(pcm16_level_percent(&[0u8; 960]), 0);
    }

    #[test]
    fn pcm16_level_is_mid_range_for_a_half_scale_tone() {
        let tone: Vec<i16> = (0..480)
            .map(|i| {
                let x = (i as f32 / 480.0) * 4.0 * std::f32::consts::PI;
                (x.sin() * 16_384.0) as i16
            })
            .collect();
        let level = pcm16_level_percent(&pcm16_from(tone.clone()));
        assert!((60..=95).contains(&level), "level={level}");
        let quiet: Vec<i16> = tone.iter().map(|s| s / 16).collect();
        let quiet_level = pcm16_level_percent(&pcm16_from(quiet));
        assert!(
            quiet_level > 0 && quiet_level < level,
            "quiet={quiet_level}"
        );
    }

    #[test]
    fn pcm16_level_clips_at_near_full_scale() {
        let full = pcm16_from([32_767i16, -32_768, 32_767, -32_768]);
        assert_eq!(pcm16_level_percent(&full), 100);
        let near = pcm16_from([30_000i16, -30_000]);
        assert_eq!(pcm16_level_percent(&near), 100);
        // Odd byte count ignores the trailing partial sample.
        let mut odd = full.clone();
        odd.push(0x55);
        assert_eq!(pcm16_level_percent(&odd), 100);
    }

    #[test]
    fn resampler_converts_float_44100_to_48000_stereo_i16() {
        let mut rs = ResamplerState::new();
        // 441 mono float frames (10 ms at 44.1 kHz) -> ~480 stereo i16 frames (10 ms at 48 kHz)
        let mut input = Vec::with_capacity(441 * 4);
        for i in 0..441 {
            let v = (i as f32 / 441.0).sin() * 0.5;
            input.extend_from_slice(&v.to_le_bytes());
        }
        let mut out = Vec::new();
        rs.convert_to_48k_stereo_i16(
            &input,
            441,
            MixFormatDesc {
                sample_rate: 44_100,
                channels: 1,
                bits_per_sample: 32,
                is_float: true,
            },
            &mut out,
        );
        // Should be close to 480 frames * 4 bytes = 1920 bytes
        assert!(out.len() >= 1880 && out.len() <= 1924, "len={}", out.len());
        assert_eq!(out.len() % 4, 0);
    }

    #[test]
    fn mute_apply_and_restore_decisions_respect_prior_user_mute_and_crash_marker() {
        // Normal mute_local=true when endpoint was unmuted
        assert_eq!(
            decide_apply_mute(false, true, true, false),
            (true, true, LINKED_MUTE_MUTED)
        );
        // Endpoint already muted by user -> do NOT mark we_applied_mute
        assert_eq!(
            decide_apply_mute(true, true, true, false),
            (false, false, LINKED_MUTE_MUTED)
        );
        // mute_local=false -> do not mute, stay unmuted
        assert_eq!(
            decide_apply_mute(false, false, true, false),
            (false, false, LINKED_MUTE_UNMUTED)
        );
        // Process loopback unavailable or session unsupported -> unsupported, do not mute
        assert_eq!(
            decide_apply_mute(false, true, false, false),
            (false, false, LINKED_MUTE_UNSUPPORTED)
        );
        assert_eq!(
            decide_apply_mute(false, true, true, true),
            (false, false, LINKED_MUTE_UNSUPPORTED)
        );

        let we_muted = MuteMarker {
            endpoint_id: "ep-1".into(),
            prior_muted: false,
            we_applied_mute: true,
            pending_restore: Vec::new(),
            holders: Vec::new(),
        };
        assert!(decide_restore_mute(Some(&we_muted), Some(true)));
        assert!(!decide_restore_mute(Some(&we_muted), Some(false)));

        let user_muted = MuteMarker {
            endpoint_id: "ep-1".into(),
            prior_muted: true,
            we_applied_mute: false,
            pending_restore: Vec::new(),
            holders: Vec::new(),
        };
        assert!(!decide_restore_mute(Some(&user_muted), Some(true)));
        assert!(!decide_restore_mute(None, Some(true)));

        // Crash marker roundtrip on temp path
        let dir = std::env::temp_dir().join(format!("anyleap-mute-marker-{}", std::process::id()));
        let marker_path = dir.join("audio_mute_marker.json");
        let _ = std::fs::remove_dir_all(&dir);
        write_mute_marker_to(&marker_path, &we_muted).unwrap();
        let loaded = read_mute_marker_from(&marker_path).unwrap();
        assert_eq!(loaded, we_muted);
        assert!(decide_restore_mute(Some(&loaded), Some(true)));
        remove_mute_marker_at(&marker_path);
        assert!(read_mute_marker_from(&marker_path).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn silence_guard_triggers_only_after_continuous_1s_mismatch() {
        let mut tracker = SilenceGuardTracker::new(1000);
        // Both active -> no trigger
        assert!(!tracker.step(0, 0.1, 0.05));
        // Other active, capture silent at t=100ms -> starts timer
        assert!(!tracker.step(100, 0.2, 0.0));
        // Still silent at t=900ms (800ms elapsed) -> not yet
        assert!(!tracker.step(900, 0.2, 0.0001));
        // Capture sees real audio at t=950ms -> resets timer
        assert!(!tracker.step(950, 0.2, 0.02));
        // Goes silent again at t=1000ms -> restarts from 1000ms
        assert!(!tracker.step(1000, 0.2, 0.0));
        assert!(!tracker.step(1999, 0.2, 0.0));
        // Reaches 1000ms continuous mismatch at t=2000ms -> triggers!
        assert!(tracker.step(2000, 0.2, 0.0));
    }

    #[cfg(windows)]
    fn encode_ps_utf16le_base64(script: &str) -> String {
        const TBL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut bytes = Vec::with_capacity(script.len() * 2);
        for u in script.encode_utf16() {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
        for chunk in bytes.chunks(3) {
            let b0 = chunk[0] as usize;
            let b1 = *chunk.get(1).unwrap_or(&0) as usize;
            let b2 = *chunk.get(2).unwrap_or(&0) as usize;
            let n = (b0 << 16) | (b1 << 8) | b2;
            out.push(TBL[(n >> 18) & 63] as char);
            out.push(TBL[(n >> 12) & 63] as char);
            out.push(if chunk.len() > 1 {
                TBL[(n >> 6) & 63] as char
            } else {
                '='
            });
            out.push(if chunk.len() > 2 {
                TBL[n & 63] as char
            } else {
                '='
            });
        }
        out
    }

    #[cfg(windows)]
    fn query_default_endpoint_muted() -> Option<(String, bool)> {
        use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
        use windows::Win32::Media::Audio::{
            eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator,
        };
        use windows::Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
            COINIT_MULTITHREADED,
        };
        unsafe {
            let com_ok = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
            let res = (|| -> Option<(String, bool)> {
                let enumerator: IMMDeviceEnumerator =
                    CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
                let dev = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
                let id_pwstr = dev.GetId().ok()?;
                let mut len = 0usize;
                while *id_pwstr.0.add(len) != 0 {
                    len += 1;
                }
                let id = String::from_utf16_lossy(std::slice::from_raw_parts(id_pwstr.0, len));
                CoTaskMemFree(Some(id_pwstr.0 as *const _));
                let ep_vol: IAudioEndpointVolume = dev.Activate(CLSCTX_ALL, None).ok()?;
                let muted = ep_vol.GetMute().ok()?.as_bool();
                Some((id, muted))
            })();
            if com_ok {
                CoUninitialize();
            }
            res
        }
    }

    #[cfg(windows)]
    #[ignore]
    #[test]
    fn repro_process_loopback_capture_with_mute_local() {
        use std::io::Write;
        // Generate a 1-second 440 Hz stereo 16-bit 48 kHz PCM WAV in temp dir.
        let wav_path = std::env::temp_dir().join("anyleap-repro-tone.wav");
        {
            let sample_rate = 48_000u32;
            let channels = 2u16;
            let bits = 16u16;
            let num_samples = sample_rate as usize; // 1 second
            let data_bytes = (num_samples * channels as usize * (bits as usize / 8)) as u32;
            let mut f = std::fs::File::create(&wav_path).unwrap();
            f.write_all(b"RIFF").unwrap();
            f.write_all(&(36 + data_bytes).to_le_bytes()).unwrap();
            f.write_all(b"WAVEfmt ").unwrap();
            f.write_all(&16u32.to_le_bytes()).unwrap();
            f.write_all(&1u16.to_le_bytes()).unwrap(); // PCM
            f.write_all(&channels.to_le_bytes()).unwrap();
            f.write_all(&sample_rate.to_le_bytes()).unwrap();
            f.write_all(&(sample_rate * channels as u32 * 2).to_le_bytes())
                .unwrap();
            f.write_all(&(channels * 2).to_le_bytes()).unwrap();
            f.write_all(&bits.to_le_bytes()).unwrap();
            f.write_all(b"data").unwrap();
            f.write_all(&data_bytes.to_le_bytes()).unwrap();
            for i in 0..num_samples {
                let s = ((i as f64 * 440.0 * 2.0 * std::f64::consts::PI / sample_rate as f64).sin()
                    * 12000.0) as i16;
                f.write_all(&s.to_le_bytes()).unwrap();
                f.write_all(&s.to_le_bytes()).unwrap();
            }
        }

        // Launch playback via explorer's Shell.Application so it runs in the interactive
        // desktop session outside our process tree (not excluded by process loopback).
        let wav_escaped = wav_path.to_string_lossy().replace('\'', "''");
        let player_script = format!(
            "$p = New-Object Media.SoundPlayer '{wav_escaped}'; $p.PlayLooping(); Start-Sleep 12"
        );
        let encoded = encode_ps_utf16le_base64(&player_script);
        let launch_cmd = format!(
            "(New-Object -ComObject Shell.Application).ShellExecute('powershell.exe', '-NoProfile -WindowStyle Hidden -EncodedCommand {encoded}', '', 'open', 0)"
        );
        let spawn_out =
            crate::proc_util::no_window(std::process::Command::new("powershell").args([
                "-NoProfile",
                "-Command",
                &launch_cmd,
            ]))
            .output();
        eprintln!(
            "repro: ShellExecute spawn status={:?}",
            spawn_out.as_ref().map(|o| o.status)
        );
        std::thread::sleep(Duration::from_millis(500));

        let stop = Arc::new(AtomicBool::new(false));
        let session_unsupported = Arc::new(AtomicBool::new(false));
        let (audio_out_tx, mut audio_out_rx) = broadcast::channel::<bytes::Bytes>(256);
        let streaming = Arc::new(AtomicBool::new(true));
        let level_bits = Arc::new(AtomicU32::new(0));
        let capture_gen = Arc::new(AtomicU64::new(1));

        let stop_c = Arc::clone(&stop);
        let unsupported_c = Arc::clone(&session_unsupported);
        let streaming_c = Arc::clone(&streaming);
        let level_c = Arc::clone(&level_bits);
        let gen_c = Arc::clone(&capture_gen);

        let handle = std::thread::spawn(move || {
            wasapi::run_loopback_capture(
                stop_c,
                true,
                unsupported_c,
                audio_out_tx,
                streaming_c,
                level_c,
                gen_c,
                1,
            );
        });

        let start = Instant::now();
        let mut total_packets = 0usize;
        let mut non_silent_packets = 0usize;
        let mut observed_muted = false;
        while start.elapsed() < Duration::from_secs(10) {
            if !observed_muted && start.elapsed() >= Duration::from_secs(1) {
                observed_muted = query_default_endpoint_muted().is_some_and(|(_, m)| m);
            }
            match audio_out_rx.try_recv() {
                Ok(dg) => {
                    total_packets += 1;
                    if dg.len() > 7 {
                        let pk = compute_pcm16_peak(&dg[7..]);
                        if pk > CAPTURE_SILENCE_THRESHOLD {
                            non_silent_packets += 1;
                        }
                    }
                }
                Err(broadcast::error::TryRecvError::Empty) => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(broadcast::error::TryRecvError::Lagged(n)) => {
                    total_packets += n as usize;
                }
                Err(broadcast::error::TryRecvError::Closed) => break,
            }
        }

        stop.store(true, Ordering::Release);
        let _ = handle.join();
        wasapi::release_holder_mute(MuteHolder::KvmBridge, "repro_test_end");
        let _ = std::fs::remove_file(&wav_path);

        let muted_after = query_default_endpoint_muted().map(|(_, m)| m);
        let unsupported = session_unsupported.load(Ordering::Acquire);
        eprintln!(
            "repro: finished 10s total_packets={total_packets} non_silent_packets={non_silent_packets} observed_muted={observed_muted} muted_after={muted_after:?} unsupported={unsupported}"
        );
        assert!(total_packets > 0, "expected captured audio packets");
        assert!(
            non_silent_packets > 0 || unsupported,
            "expected either non-silent PCM while muted or clean fallback to unsupported"
        );
        assert_eq!(
            muted_after,
            Some(false),
            "endpoint mute must be restored after stop"
        );
    }

    #[cfg(windows)]
    #[ignore]
    #[test]
    fn verify_crash_marker_restores_endpoint_mute_on_startup() {
        use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
        use windows::Win32::Media::Audio::{
            eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator,
        };
        use windows::Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
        };

        let (ep_id, prior_muted) = query_default_endpoint_muted().expect("default render endpoint");
        assert!(
            !prior_muted,
            "precondition: default render endpoint must start unmuted"
        );

        unsafe {
            let com_ok = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
            let dev = enumerator
                .GetDefaultAudioEndpoint(eRender, eConsole)
                .unwrap();
            let ep_vol: IAudioEndpointVolume = dev.Activate(CLSCTX_ALL, None).unwrap();
            ep_vol.SetMute(true, std::ptr::null()).unwrap();
            if com_ok {
                CoUninitialize();
            }
        }

        let marker = MuteMarker {
            endpoint_id: ep_id,
            prior_muted: false,
            we_applied_mute: true,
            pending_restore: Vec::new(),
            holders: vec![MuteHolder::KvmBridge],
        };
        let marker_path = audio_mute_marker_path();
        write_mute_marker_to(&marker_path, &marker).unwrap();

        restore_mute_from_crash_marker();

        let after = query_default_endpoint_muted().map(|(_, m)| m);
        assert_eq!(
            after,
            Some(false),
            "startup crash-marker recovery must unmute endpoint"
        );
        assert!(
            !marker_path.exists(),
            "crash marker file must be removed after recovery"
        );
    }

    struct FakeEndpoints {
        default_id: Option<String>,
        muted: std::collections::HashMap<String, bool>,
        fail_set_mute_for: std::collections::HashSet<String>,
    }

    impl FakeEndpoints {
        fn new(default_id: &str, prior_muted: bool) -> Self {
            let mut muted = std::collections::HashMap::new();
            muted.insert(default_id.to_string(), prior_muted);
            Self {
                default_id: Some(default_id.to_string()),
                muted,
                fail_set_mute_for: std::collections::HashSet::new(),
            }
        }
    }

    impl MuteEndpointOps for FakeEndpoints {
        fn default_endpoint(&mut self) -> Option<(String, bool)> {
            let id = self.default_id.as_ref()?.clone();
            let m = *self.muted.get(&id)?;
            Some((id, m))
        }

        fn is_muted(&mut self, endpoint_id: &str) -> Option<bool> {
            self.muted.get(endpoint_id).copied()
        }

        fn set_muted(&mut self, endpoint_id: &str, muted: bool) -> bool {
            if self.fail_set_mute_for.contains(endpoint_id) || !self.muted.contains_key(endpoint_id)
            {
                return false;
            }
            self.muted.insert(endpoint_id.to_string(), muted);
            true
        }
    }

    #[test]
    fn shared_speaker_mute_covers_both_start_and_stop_orders_and_crashes() {
        let dir = std::env::temp_dir().join(format!("anyleap-shared-mute-{}", std::process::id()));
        let marker_path = dir.join("audio_mute_marker.json");
        let _ = std::fs::remove_dir_all(&dir);

        let phone_a = || MuteHolder::PcSound("phone-a".to_string());
        let phone_b = || MuteHolder::PcSound("phone-b".to_string());

        // Both start orders and both stop orders across KVM bridge + PC sound:
        for (first, second) in [
            (MuteHolder::KvmBridge, phone_a()),
            (phone_a(), MuteHolder::KvmBridge),
        ] {
            for (stop_first, stop_second) in [
                (first.clone(), second.clone()),
                (second.clone(), first.clone()),
            ] {
                let mut ops = FakeEndpoints::new("ep-a", false);
                let mut state = SpeakerMuteState::default();
                assert_eq!(
                    state.acquire(first.clone(), &mut ops, &marker_path),
                    LINKED_MUTE_MUTED
                );
                assert_eq!(ops.is_muted("ep-a"), Some(true));
                // Second holder sees speakers already muted by first holder and must NOT store prior=true.
                assert_eq!(
                    state.acquire(second.clone(), &mut ops, &marker_path),
                    LINKED_MUTE_MUTED
                );
                assert_eq!(state.holders().len(), 2);

                // First stop keeps speakers muted for the remaining holder.
                assert!(!state.release(stop_first, &mut ops, &marker_path));
                assert_eq!(ops.is_muted("ep-a"), Some(true));
                assert!(marker_path.exists());

                // Last stop restores prior unmuted state and removes marker.
                assert!(state.release(stop_second, &mut ops, &marker_path));
                assert_eq!(ops.is_muted("ep-a"), Some(false));
                assert!(!marker_path.exists());
            }
        }

        // Two phones playing at once: stopping one leaves speakers muted for the other.
        {
            let mut ops = FakeEndpoints::new("ep-a", false);
            let mut state = SpeakerMuteState::default();
            assert_eq!(
                state.acquire(phone_a(), &mut ops, &marker_path),
                LINKED_MUTE_MUTED
            );
            assert_eq!(
                state.acquire(phone_b(), &mut ops, &marker_path),
                LINKED_MUTE_MUTED
            );
            assert_eq!(state.holders().len(), 2);
            // Marker JSON omits in-memory `holders` and remains 1.4.0-compatible.
            let raw = std::fs::read_to_string(&marker_path).unwrap();
            assert!(!raw.contains("holders"));

            assert!(!state.release(phone_a(), &mut ops, &marker_path));
            assert_eq!(ops.is_muted("ep-a"), Some(true));
            assert!(state.release(phone_b(), &mut ops, &marker_path));
            assert_eq!(ops.is_muted("ep-a"), Some(false));
        }

        // Crash with 1 holder and 2 holders:
        for holders in [
            vec![phone_a()],
            vec![MuteHolder::KvmBridge, phone_a(), phone_b()],
        ] {
            let mut ops = FakeEndpoints::new("ep-a", false);
            let mut state = SpeakerMuteState::default();
            for h in holders {
                state.acquire(h, &mut ops, &marker_path);
            }
            assert_eq!(ops.is_muted("ep-a"), Some(true));
            assert!(restore_crash_marker_with(&mut ops, &marker_path));
            assert_eq!(ops.is_muted("ep-a"), Some(false));
            assert!(!marker_path.exists());
        }

        // Legacy 1.4.0 marker without `holders` or `pendingRestore` still restores speakers.
        let mut ops = FakeEndpoints::new("ep-legacy", true);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            &marker_path,
            r#"{"endpointId":"ep-legacy","priorMuted":false,"weAppliedMute":true}"#,
        )
        .unwrap();
        assert!(restore_crash_marker_with(&mut ops, &marker_path));
        assert_eq!(ops.is_muted("ep-legacy"), Some(false));
        assert!(!marker_path.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shared_speaker_mute_follows_default_output_and_respects_manual_unmute() {
        let dir = std::env::temp_dir().join(format!("anyleap-mute-switch-{}", std::process::id()));
        let marker_path = dir.join("audio_mute_marker.json");
        let _ = std::fs::remove_dir_all(&dir);
        let phone = || MuteHolder::PcSound("phone-1".to_string());

        // Default output switches (headphones plugged in): old device restored, new device muted.
        let mut ops = FakeEndpoints::new("speakers", false);
        ops.muted.insert("headphones".to_string(), false);
        let mut state = SpeakerMuteState::default();
        assert_eq!(
            state.acquire(phone(), &mut ops, &marker_path),
            LINKED_MUTE_MUTED
        );
        assert_eq!(ops.is_muted("speakers"), Some(true));

        ops.default_id = Some("headphones".to_string());
        assert_eq!(state.sync_device(&mut ops, &marker_path), LINKED_MUTE_MUTED);
        assert_eq!(ops.is_muted("speakers"), Some(false));
        assert_eq!(ops.is_muted("headphones"), Some(true));

        // User unmutes headphones by hand: leave them unmuted until next start.
        ops.set_muted("headphones", false);
        assert_eq!(
            state.sync_device(&mut ops, &marker_path),
            LINKED_MUTE_UNMUTED
        );
        assert_eq!(ops.is_muted("headphones"), Some(false));
        assert!(!marker_path.exists());

        // Switching again or ending keeps them unmuted until next start.
        assert!(!state.release(phone(), &mut ops, &marker_path));
        assert_eq!(ops.is_muted("headphones"), Some(false));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn acquire_when_holder_already_present_syncs_new_default_endpoint() {
        let dir = std::env::temp_dir().join(format!("anyleap-reacquire-{}", std::process::id()));
        let marker_path = dir.join("audio_mute_marker.json");
        let _ = std::fs::remove_dir_all(&dir);

        let mut ops = FakeEndpoints::new("speakers", false);
        ops.muted.insert("headphones".to_string(), false);
        let mut state = SpeakerMuteState::default();
        assert_eq!(
            state.acquire(MuteHolder::KvmBridge, &mut ops, &marker_path),
            LINKED_MUTE_MUTED
        );
        assert_eq!(ops.is_muted("speakers"), Some(true));

        // Bridge capture restarts while default output switched without prior release.
        ops.default_id = Some("headphones".to_string());
        assert_eq!(
            state.acquire(MuteHolder::KvmBridge, &mut ops, &marker_path),
            LINKED_MUTE_MUTED
        );
        assert_eq!(ops.is_muted("speakers"), Some(false));
        assert_eq!(ops.is_muted("headphones"), Some(true));

        assert!(state.release(MuteHolder::KvmBridge, &mut ops, &marker_path));
        assert_eq!(ops.is_muted("headphones"), Some(false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unplugged_device_queues_pending_restore_and_restores_before_next_acquire() {
        let dir = std::env::temp_dir().join(format!("anyleap-pending-{}", std::process::id()));
        let marker_path = dir.join("audio_mute_marker.json");
        let _ = std::fs::remove_dir_all(&dir);

        let phone = || MuteHolder::PcSound("phone-1".to_string());
        let mut ops = FakeEndpoints::new("usb-headset", false);
        ops.muted.insert("speakers".to_string(), false);
        let mut state = SpeakerMuteState::default();

        assert_eq!(
            state.acquire(phone(), &mut ops, &marker_path),
            LINKED_MUTE_MUTED
        );
        assert_eq!(ops.is_muted("usb-headset"), Some(true));

        // Pull out usb-headset; Windows falls back to speakers.
        ops.muted.remove("usb-headset");
        ops.default_id = Some("speakers".to_string());
        assert_eq!(state.sync_device(&mut ops, &marker_path), LINKED_MUTE_MUTED);
        assert_eq!(ops.is_muted("speakers"), Some(true));

        // Persisted marker records pending_restore for usb-headset.
        let disk = read_mute_marker_from(&marker_path).unwrap();
        assert_eq!(disk.pending_restore, vec!["usb-headset".to_string()]);

        // Plug usb-headset back in (Windows brings it back muted) as default again while playing.
        ops.muted.insert("usb-headset".to_string(), true);
        ops.default_id = Some("usb-headset".to_string());
        assert_eq!(state.sync_device(&mut ops, &marker_path), LINKED_MUTE_MUTED);
        // Speakers were unmuted, pending_restore was flushed before default_endpoint(),
        // so usb-headset gets prior_muted=false -> release unmutes usb-headset cleanly.
        assert_eq!(ops.is_muted("speakers"), Some(false));
        assert!(read_mute_marker_from(&marker_path)
            .unwrap()
            .pending_restore
            .is_empty());
        assert!(state.release(phone(), &mut ops, &marker_path));
        assert_eq!(ops.is_muted("usb-headset"), Some(false));

        // Also test release while still unplugged: pending_restore stays in marker for crash recovery or next acquire.
        assert_eq!(
            state.acquire(phone(), &mut ops, &marker_path),
            LINKED_MUTE_MUTED
        );
        ops.muted.remove("usb-headset");
        ops.default_id = None;
        assert!(!state.release(phone(), &mut ops, &marker_path));
        assert_eq!(
            read_mute_marker_from(&marker_path).unwrap().pending_restore,
            vec!["usb-headset".to_string()]
        );

        // Re-plug usb-headset (still muted) and start again -> flush unmutes it BEFORE default_endpoint().
        ops.muted.insert("usb-headset".to_string(), true);
        ops.default_id = Some("usb-headset".to_string());
        assert_eq!(
            state.acquire(phone(), &mut ops, &marker_path),
            LINKED_MUTE_MUTED
        );
        assert!(state.release(phone(), &mut ops, &marker_path));
        assert_eq!(ops.is_muted("usb-headset"), Some(false));
        assert!(!marker_path.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sync_device_keeps_unsupported_state_while_holders_remain() {
        let dir = std::env::temp_dir().join(format!("anyleap-unsup-{}", std::process::id()));
        let marker_path = dir.join("audio_mute_marker.json");
        let _ = std::fs::remove_dir_all(&dir);

        let phone = || MuteHolder::PcSound("phone-1".to_string());
        let mut ops = FakeEndpoints::new("speakers", false);
        ops.muted.insert("broken-usb".to_string(), false);
        ops.fail_set_mute_for.insert("broken-usb".to_string());

        let mut state = SpeakerMuteState::default();
        assert_eq!(
            state.acquire(phone(), &mut ops, &marker_path),
            LINKED_MUTE_MUTED
        );

        ops.default_id = Some("broken-usb".to_string());
        assert_eq!(
            state.sync_device(&mut ops, &marker_path),
            LINKED_MUTE_UNSUPPORTED
        );
        // Subsequent polls while holder remains must stay LINKED_MUTE_UNSUPPORTED, not flip to unmuted.
        assert_eq!(
            state.sync_device(&mut ops, &marker_path),
            LINKED_MUTE_UNSUPPORTED
        );
        assert!(!marker_path.exists());

        // Another output that can be muted is muted, without a new start.
        ops.default_id = Some("speakers".to_string());
        assert_eq!(state.sync_device(&mut ops, &marker_path), LINKED_MUTE_MUTED);
        assert_eq!(ops.is_muted("speakers"), Some(true));
        assert!(state.release(phone(), &mut ops, &marker_path));

        // The same after a start with no output at all.
        ops.default_id = None;
        assert_eq!(
            state.acquire(phone(), &mut ops, &marker_path),
            LINKED_MUTE_UNSUPPORTED
        );
        ops.default_id = Some("speakers".to_string());
        assert_eq!(state.sync_device(&mut ops, &marker_path), LINKED_MUTE_MUTED);
        assert!(state.release(phone(), &mut ops, &marker_path));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn queue_close_guard_closes_queue_on_early_exit() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let queue = anyleap_proto::audio::SoundQueue::default();
            {
                let _guard = QueueCloseGuard(queue.clone());
            }
            assert!(queue.pop().await.is_none());
        });
    }
}
