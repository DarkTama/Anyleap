//! Pure (platform-neutral) SAR protocol logic (SPEC-49): request layouts from the
//! MIT-licensed `driver/docs/behavior.md` Appendix A, bounds checks on what the driver
//! and its clients write, the QPC period clock, the ring copy, the local sync delay
//! and the pure mode/default decisions.

use std::collections::VecDeque;

use super::SarStatus;

pub const INTERFACE_CLASS: u128 = 0xC16E8D6C_C4CC_4C76_B11C_79B8414EA968; // A.1
pub const REFERENCE_STRING: &str = "{0EB287D4-6C04-4926-AE19-3C066A4C3F3A}"; // A.1

pub const IOCTL_SET_LAYOUT: u32 = 0x0022_C007; // A.2
pub const IOCTL_CREATE_ENDPOINT: u32 = 0x0022_C00B; // A.2
pub const IOCTL_WAIT_EVENTS: u32 = 0x0022_C00C; // A.2

pub const PAGE: u32 = 4096; // A.6
pub const CELL: u32 = 65_536; // A.6

/// Integer PCM, 48 kHz, 16 bit, stereo render endpoint.
pub const RATE: u32 = 48_000;
pub const SAMPLE_SIZE: u32 = 2;
pub const CHANNELS: u32 = 2;
/// Audio area: 16 whole cells.
pub const BUFFER_SIZE: u32 = 16 * CELL;
pub const ENDPOINT_PLAYBACK: u32 = 2;
/// One endpoint per control handle, so its register record is always 0.
pub const INDEX: u32 = 0;

/// Verified endpoint period: 480 frames = 10 ms (trial, SPEC-49 §3).
pub const PERIOD_FRAMES: u32 = 480;
/// Minimum periods the endpoint keeps.
pub const MIN_PERIODS: u32 = 2;
/// One 5 ms PCM chunk: 240 stereo frames x 2 channels x 2 bytes.
pub const CHUNK_BYTES: usize = 960;
/// Bytes of one 10 ms period: 480 stereo frames x 4 bytes.
pub const PERIOD_BYTES: usize =
    (PERIOD_FRAMES as usize) * (CHANNELS as usize) * (SAMPLE_SIZE as usize);

/// Local replay delay for "Also play on this PC" in Output device mode (SPEC-49 §2).
pub const SYNC_DELAY_MS: u32 = 110;
/// 5 ms frames covered by [`SYNC_DELAY_MS`].
pub const SYNC_DELAY_FRAMES: usize = 22;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct LayoutIn {
    pub buffer_size: u32,
    pub period_size_bytes: u32,
    pub sample_rate: u32,
    pub sample_size: u32,
    pub minimum_frame_count: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct LayoutOut {
    pub virtual_address: u64,
    pub actual_size: u32,
    pub register_base: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CreateIn {
    pub kind: u32,
    pub index: u32,
    pub channel_count: u32,
    pub id: [u16; 64],
    pub name: [u16; 64],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct EventRecord {
    pub handle: u64,
    pub data: u64,
}

/// The register record (A.7), read field by field.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Record {
    pub generation: u32,
    pub position: u32,
    pub reserved: u32,
    pub buffer_offset: u32,
    pub buffer_size: u32,
    pub notification_count: u32,
    pub active_channel_count: u32,
}

/// A terminated UTF-16 field of 64 units (A.5).
pub fn wide_field(text: &str) -> Result<[u16; 64], String> {
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.is_empty() || units.len() > 63 || units.contains(&0) {
        return Err(format!("\"{text}\" must be 1 to 63 UTF-16 units"));
    }
    let mut field = [0u16; 64];
    field[..units.len()].copy_from_slice(&units);
    Ok(field)
}

/// Section geometry of A.6 against what "set buffer layout" returned.
pub fn check_layout_reply(reply: &LayoutOut, buffer_size: u32) -> Result<(), String> {
    let base = buffer_size.div_ceil(PAGE) * PAGE;
    if reply.register_base != base {
        return Err(format!(
            "registerBase {} is not {base}",
            reply.register_base
        ));
    }
    if reply.actual_size != base + CELL {
        return Err(format!(
            "actualSize {} is not {}",
            reply.actual_size,
            base + CELL
        ));
    }
    // A mapped view starts on a 64 KiB boundary.
    if reply.virtual_address == 0 || !reply.virtual_address.is_multiple_of(u64::from(CELL)) {
        return Err(format!(
            "virtualAddress {:#x} is not a view address",
            reply.virtual_address
        ));
    }
    Ok(())
}

/// End of the mapping starting at `address` with `size` bytes, or `None` when
/// the range is empty or would wrap the address space.
pub fn mapping_end(address: usize, size: usize) -> Option<usize> {
    if size == 0 {
        return None;
    }
    let end = address.checked_add(size)?;
    (end > address).then_some(end)
}

/// Next mapping region start after `at`, requiring forward progress and no
/// wrap in `base_address + region_size`.
pub fn next_mapping_region(
    base_address: usize,
    region_size: usize,
    at: usize,
) -> Result<usize, &'static str> {
    let next = base_address
        .checked_add(region_size)
        .ok_or("region end overflows the address space")?;
    if next <= at {
        return Err("region does not advance past the queried address");
    }
    Ok(next)
}

/// A running stream whose record passed every check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stream {
    pub offset: u32,
    pub size: u32,
    pub position: u32,
    pub channels: u32,
    pub notification_count: u32,
    /// Bytes of one period of this stream.
    pub step: u32,
}

/// Section 6, "What the host is expected to do": `Ok(None)` when the stream is
/// not running, `Err` when a value is out of bounds (treated as silent too).
/// Clients can write the table, so every value is suspect.
pub fn check_record(
    record: &Record,
    register_base: u32,
    period_size_bytes: u32,
) -> Result<Option<Stream>, &'static str> {
    if record.generation & 1 == 0 {
        return Ok(None);
    }
    let channels = record.active_channel_count;
    if !(1..=CHANNELS).contains(&channels) {
        return Err("activeChannelCount");
    }
    let frame = SAMPLE_SIZE * channels;
    let size = record.buffer_size;
    if size == 0 || !size.is_multiple_of(frame) {
        return Err("bufferSize");
    }
    if !record.buffer_offset.is_multiple_of(CELL)
        || u64::from(record.buffer_offset) + u64::from(size) > u64::from(register_base)
    {
        return Err("bufferOffset");
    }
    if record.position >= size || !record.position.is_multiple_of(frame) {
        return Err("positionRegister");
    }
    let step = period_size_bytes.saturating_mul(channels);
    if step == 0 || step > size {
        return Err("period larger than bufferSize");
    }
    Ok(Some(Stream {
        offset: record.buffer_offset,
        size,
        position: record.position,
        channels,
        notification_count: record.notification_count,
        step,
    }))
}

/// New position after one period, and whether the client is due a signal: the
/// end of the buffer was crossed, or the middle when `notificationCount` is 2.
pub fn advance(stream: &Stream) -> (u32, bool) {
    let (pos, step, size) = (
        u64::from(stream.position),
        u64::from(stream.step),
        u64::from(stream.size),
    );
    let next = pos + step;
    let end = next >= size;
    let middle = size / 2;
    let half = stream.notification_count == 2
        && ((pos < middle && next >= middle) || next >= size + middle);
    ((next % size) as u32, end || half)
}

/// Copies `out.len()` bytes out of the ring of `size` bytes at `base`, starting
/// at `position`.
///
/// # Safety
/// `base..base + size` must be readable, `position < size` and
/// `out.len() <= size`. Another process writes the memory, hence volatile.
pub unsafe fn ring_copy(base: *const u8, size: usize, position: usize, out: &mut [u8]) {
    debug_assert!(position < size && out.len() <= size);
    let mut at = position;
    for byte in out.iter_mut() {
        *byte = base.add(at).read_volatile();
        at += 1;
        if at == size {
            at = 0;
        }
    }
}

/// Periods owed by the wall clock. All arithmetic is on the absolute number of
/// periods since the start, so rounding never accumulates.
pub struct PeriodClock {
    start: i64,
    frequency: i64,
    period_frames: u32,
    done: u64,
}

/// Most periods processed in one wake; older ones are dropped.
pub const MAX_CATCH_UP: u64 = 4;

#[derive(Debug, PartialEq, Eq)]
pub struct Due {
    pub run: u32,
    pub skipped: u64,
    /// Periods processed more than half a period after their deadline.
    pub late: u64,
    /// How long after the oldest owed deadline this wake came, in ticks.
    pub lateness: i64,
}

impl PeriodClock {
    pub fn new(start: i64, frequency: i64, period_frames: u32) -> Self {
        Self {
            start,
            frequency,
            period_frames,
            done: 0,
        }
    }

    /// Tick at which period number `n` (counted from 1) falls due.
    fn deadline_of(&self, n: u64) -> i64 {
        let ticks = (u128::from(n) * self.frequency as u128 * u128::from(self.period_frames))
            .div_ceil(u128::from(RATE));
        self.start + ticks as i64
    }

    pub fn next_deadline(&self) -> i64 {
        self.deadline_of(self.done + 1)
    }

    pub fn due(&mut self, now: i64) -> Due {
        let total = ((now - self.start).max(0) as u128 * u128::from(RATE)
            / (self.frequency as u128 * u128::from(self.period_frames))) as u64;
        let pending = total.saturating_sub(self.done);
        let lateness = if pending == 0 {
            0
        } else {
            now - self.next_deadline()
        };
        let period = self.deadline_of(1) - self.start;
        let late = if pending == 0 || lateness <= period / 2 {
            0
        } else {
            (((lateness - period / 2 - 1) / period) as u64 + 1).min(pending)
        };
        let run = pending.min(MAX_CATCH_UP);
        self.done += pending;
        Due {
            run: run as u32,
            skipped: pending - run,
            late,
            lateness,
        }
    }
}

/// Ring-buffer delay of 5 ms PCM frames for local replay of a virtual output
/// (SPEC-49 §2). `push` returns the oldest frame once `frames` are held.
pub struct SyncDelay {
    queue: VecDeque<Vec<u8>>,
    frames: usize,
}

impl SyncDelay {
    pub fn new(delay_ms: u32) -> Self {
        let frames = (delay_ms as usize).div_ceil(5);
        Self {
            queue: VecDeque::with_capacity(frames + 1),
            frames,
        }
    }

    /// Queues a frame and returns the one due to play now, once primed.
    pub fn push(&mut self, frame: &[u8]) -> Option<Vec<u8>> {
        self.queue.push_back(frame.to_vec());
        if self.queue.len() > self.frames {
            self.queue.pop_front()
        } else {
            None
        }
    }

    pub fn clear(&mut self) {
        self.queue.clear();
    }

    pub fn len(&self) -> usize {
        self.queue.len()
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }
}

/// Which capture path PC sound on the phone uses (SPEC-49).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PcSoundMode {
    Virtual,
    AllPc,
}

impl PcSoundMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Virtual => "virtual",
            Self::AllPc => "all_pc",
        }
    }
}

/// Chooses the PC sound capture mode: virtual output when the user selected it
/// (or left the choice open) and SAR is installed and accessible, else the
/// existing all-PC loopback.
pub fn resolve_pc_sound_mode(requested: Option<&str>, sar: SarStatus) -> PcSoundMode {
    let usable = sar.installed && sar.accessible;
    match requested {
        Some("all_pc") => PcSoundMode::AllPc,
        Some("virtual") if usable => PcSoundMode::Virtual,
        Some("virtual") => PcSoundMode::AllPc,
        _ if usable => PcSoundMode::Virtual,
        _ => PcSoundMode::AllPc,
    }
}

/// The Linked PC's opt-in virtual output needs the setting on and SAR usable.
pub fn resolve_audio_output_device(enabled: bool, sar: SarStatus) -> bool {
    enabled && sar.installed && sar.accessible
}

/// Default render endpoints to put back after a SAR endpoint appeared: for each
/// role (`console`, `multimedia`, `communications`) the snapshotted id when it
/// differs from the current one. Nothing when the user chose to switch the
/// default output.
pub fn defaults_to_restore(
    snapshot: &[Option<String>; 3],
    current: &[Option<String>; 3],
    switch_default: bool,
) -> Vec<(usize, String)> {
    if switch_default {
        return Vec::new();
    }
    snapshot
        .iter()
        .zip(current)
        .enumerate()
        .filter_map(|(i, (want, have))| {
            let id = want.as_deref().filter(|id| !id.is_empty())?;
            (have.as_deref() != Some(id)).then(|| (i, id.to_string()))
        })
        .collect()
}

/// A render endpoint id together with its SAR id (`PKEY_SAR_ID`): empty for a
/// physical endpoint, the host-assigned id for a SAR virtual one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderEndpoint {
    pub id: String,
    pub sar_id: String,
}

/// Picks the physical render endpoint for "Also play on this PC": the first
/// snapshotted default that is known to be non-SAR, then the first active
/// non-SAR endpoint, then `None`. SAR endpoints are never chosen, so the
/// replay cannot feed a SAR endpoint's audio back into itself.
pub fn select_local_replay_endpoint(
    snapshot: &[Option<String>; 3],
    active: &[RenderEndpoint],
) -> Option<String> {
    let is_physical = |id: &str| active.iter().any(|e| e.id == id && e.sar_id.is_empty());
    snapshot
        .iter()
        .flatten()
        .find(|id| !id.is_empty() && is_physical(id.as_str()))
        .cloned()
        .or_else(|| {
            active
                .iter()
                .find(|e| !e.id.is_empty() && e.sar_id.is_empty())
                .map(|e| e.id.clone())
        })
}

/// Whether any default render role currently points at `sar_device_id`.
pub fn defaults_switched_to(current: &[Option<String>; 3], sar_device_id: &str) -> bool {
    !sar_device_id.is_empty()
        && current
            .iter()
            .any(|id| id.as_deref() == Some(sar_device_id))
}

/// Endpoint kind; its prefix separates the phone entry from the Main PC entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndpointKind {
    Phone,
    Pc,
}

const PHONE_PREFIX: &str = "AnyLeap-Phone-";
const PC_PREFIX: &str = "AnyLeap-PC-";
const MAX_FIELD_UNITS: usize = 63;

/// Stable SAR endpoint id (`AnyLeap-Phone-<id>` / `AnyLeap-PC-<id>`): ASCII
/// letters, digits, `-` and `_` only, at most 63 UTF-16 units.
pub fn endpoint_id(kind: EndpointKind, key: &str) -> String {
    let prefix = match kind {
        EndpointKind::Phone => PHONE_PREFIX,
        EndpointKind::Pc => PC_PREFIX,
    };
    let mut out = prefix.to_string();
    for ch in key.chars() {
        if out.len() >= MAX_FIELD_UNITS {
            break;
        }
        let c = if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            ch
        } else {
            '-'
        };
        out.push(c);
    }
    if out.len() == prefix.len() {
        out.push('1');
    }
    out
}

/// User-visible endpoint name: controls become spaces, trimmed, 63 UTF-16
/// units at most, never empty.
pub fn display_name(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = cleaned.trim();
    let base = if trimmed.is_empty() {
        "AnyLeap"
    } else {
        trimmed
    };
    let mut out = String::new();
    let mut units = 0usize;
    for ch in base.chars() {
        let u = ch.len_utf16();
        if units + u > MAX_FIELD_UNITS {
            break;
        }
        units += u;
        out.push(ch);
    }
    let out = out.trim_end();
    if out.is_empty() {
        "AnyLeap".to_string()
    } else {
        out.to_string()
    }
}

/// Id and display name for one endpoint (SPEC-49 §4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EndpointNaming {
    pub id: String,
    pub name: String,
}

impl EndpointNaming {
    pub fn phone(display: &str, device_id: &str) -> Self {
        Self {
            id: endpoint_id(EndpointKind::Phone, device_id),
            name: display_name(display),
        }
    }

    pub fn pc(display: &str) -> Self {
        Self {
            id: endpoint_id(EndpointKind::Pc, display),
            name: display_name(display),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{align_of, offset_of, size_of};

    fn sar(installed: bool, accessible: bool) -> SarStatus {
        SarStatus {
            installed,
            accessible,
        }
    }

    #[test]
    fn layouts_match_appendix_a() {
        assert_eq!(size_of::<LayoutIn>(), 20);
        assert_eq!(align_of::<LayoutIn>(), 4);
        assert_eq!(offset_of!(LayoutIn, period_size_bytes), 4);
        assert_eq!(offset_of!(LayoutIn, sample_rate), 8);
        assert_eq!(offset_of!(LayoutIn, sample_size), 12);
        assert_eq!(offset_of!(LayoutIn, minimum_frame_count), 16);
        assert_eq!(size_of::<LayoutOut>(), 16);
        assert_eq!(offset_of!(LayoutOut, actual_size), 8);
        assert_eq!(offset_of!(LayoutOut, register_base), 12);
        assert_eq!(size_of::<CreateIn>(), 268);
        assert_eq!(align_of::<CreateIn>(), 4);
        assert_eq!(offset_of!(CreateIn, index), 4);
        assert_eq!(offset_of!(CreateIn, channel_count), 8);
        assert_eq!(offset_of!(CreateIn, id), 12);
        assert_eq!(offset_of!(CreateIn, name), 140);
        assert_eq!(size_of::<EventRecord>(), 16);
        assert_eq!(offset_of!(EventRecord, data), 8);
        assert_eq!(size_of::<Record>(), 28);
        assert_eq!(offset_of!(Record, position), 4);
        assert_eq!(offset_of!(Record, buffer_offset), 12);
        assert_eq!(offset_of!(Record, buffer_size), 16);
        assert_eq!(offset_of!(Record, notification_count), 20);
        assert_eq!(offset_of!(Record, active_channel_count), 24);
        // 5 ms chunks of a 10 ms period.
        assert_eq!(PERIOD_BYTES, 1920);
        assert_eq!(CHUNK_BYTES * 2, PERIOD_BYTES);
        assert_eq!(SYNC_DELAY_FRAMES * 5, SYNC_DELAY_MS as usize);
    }

    #[test]
    fn text_fields_are_terminated() {
        assert_eq!(wide_field(&"a".repeat(63)).unwrap()[63], 0);
        assert!(wide_field(&"a".repeat(64)).is_err());
        assert!(wide_field("").is_err());
        assert!(wide_field("a\0b").is_err());
    }

    #[test]
    fn layout_reply_is_checked() {
        let good = LayoutOut {
            virtual_address: 0x1_0000,
            actual_size: BUFFER_SIZE + CELL,
            register_base: BUFFER_SIZE,
        };
        assert!(check_layout_reply(&good, BUFFER_SIZE).is_ok());
        for bad in [
            LayoutOut {
                virtual_address: 0,
                ..good
            },
            LayoutOut {
                virtual_address: 0x1_0004,
                ..good
            },
            LayoutOut {
                actual_size: BUFFER_SIZE,
                ..good
            },
            LayoutOut {
                register_base: u32::MAX,
                ..good
            },
        ] {
            assert!(check_layout_reply(&bad, BUFFER_SIZE).is_err(), "{bad:?}");
        }
    }

    fn running() -> Record {
        Record {
            generation: 3,
            position: 0,
            reserved: 0,
            buffer_offset: CELL,
            buffer_size: 3840,
            notification_count: 2,
            active_channel_count: 2,
        }
    }

    #[test]
    fn record_bounds() {
        let base = BUFFER_SIZE;
        // A 10 ms period (480 frames) = 960 bytes per channel -> 1920 bytes stereo.
        assert_eq!(
            check_record(&running(), base, 960).unwrap().unwrap().step,
            1920
        );
        let stopped = Record {
            generation: 2,
            buffer_size: u32::MAX,
            ..running()
        };
        assert_eq!(check_record(&stopped, base, 960), Ok(None));
        let bad = [
            Record {
                active_channel_count: 0,
                ..running()
            },
            Record {
                active_channel_count: 3,
                ..running()
            },
            Record {
                buffer_size: 0,
                ..running()
            },
            Record {
                buffer_size: 3842,
                ..running()
            },
            Record {
                buffer_offset: 4,
                ..running()
            },
            Record {
                buffer_offset: base,
                ..running()
            },
            Record {
                buffer_offset: u32::MAX - CELL + 1,
                ..running()
            },
            Record {
                buffer_size: base,
                ..running()
            },
            Record {
                position: 3840,
                ..running()
            },
            Record {
                position: 2,
                ..running()
            },
            Record {
                buffer_size: 1916,
                ..running()
            },
        ];
        for record in bad {
            assert!(check_record(&record, base, 960).is_err(), "{record:?}");
        }
        assert!(check_record(&running(), base, 0).is_err());
        // The last whole cell is still inside the audio area.
        let edge = Record {
            buffer_offset: base - CELL,
            buffer_size: CELL,
            ..running()
        };
        assert!(check_record(&edge, base, 960).unwrap().is_some());
    }

    #[test]
    fn position_wraps_and_signals() {
        let mut s = check_record(&running(), BUFFER_SIZE, 960).unwrap().unwrap();
        // Two periods per buffer: middle, then end.
        assert_eq!(advance(&s), (1920, true));
        s.position = 1920;
        assert_eq!(advance(&s), (0, true));
        // Smaller periods signal only at the crossings.
        s.step = 480;
        let signals: Vec<bool> = (0..8)
            .map(|i| {
                s.position = i * 480;
                advance(&s).1
            })
            .collect();
        assert_eq!(
            signals,
            [false, false, false, true, false, false, false, true]
        );
        s.notification_count = 1;
        s.position = 1440;
        assert_eq!(advance(&s), (1920, false));
        // A period that ends past the end and past the middle.
        s.notification_count = 2;
        s.step = 3840;
        s.position = 1920;
        assert_eq!(advance(&s), (1920, true));
    }

    #[test]
    fn ring_copy_wraps() {
        let ring: Vec<u8> = (0..10).collect();
        let mut out = [0u8; 6];
        unsafe { ring_copy(ring.as_ptr(), ring.len(), 7, &mut out) };
        assert_eq!(out, [7, 8, 9, 0, 1, 2]);
    }

    #[test]
    fn clock_does_not_drift_over_an_hour() {
        // A QPC-like frequency that does not divide the period evenly, and
        // wakes with up to 3 ms of jitter.
        let frequency = 3_579_545;
        let mut clock = PeriodClock::new(1000, frequency, 480);
        let hour = 1000 + frequency * 3600;
        let (mut total, mut seed, mut skipped) = (0u64, 1u64, 0);
        loop {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            let now = (clock.next_deadline() + ((seed >> 33) % 10_000) as i64).min(hour);
            let due = clock.due(now);
            total += u64::from(due.run);
            skipped += due.skipped;
            if now == hour {
                break;
            }
        }
        assert_eq!(skipped, 0);
        assert_eq!(total, 3600 * u64::from(RATE) / 480);
    }

    #[test]
    fn clock_catches_up_and_gives_up() {
        // 1 tick = 1 frame, period 10 ticks.
        let mut clock = PeriodClock::new(0, i64::from(RATE), 10);
        assert_eq!(clock.due(9).run, 0);
        assert_eq!(clock.next_deadline(), 10);
        assert_eq!(
            clock.due(10),
            Due {
                run: 1,
                skipped: 0,
                late: 0,
                lateness: 0
            }
        );
        // Woken at 45: periods due at 20, 30 and 40; the first two are late.
        let due = clock.due(45);
        assert_eq!((due.run, due.skipped, due.late), (3, 0, 2));
        // A long stall: four are processed, the rest dropped.
        let due = clock.due(1040);
        assert_eq!((due.run, due.skipped), (4, 96));
        assert_eq!(clock.next_deadline(), 1050);
    }

    #[test]
    fn sync_delay_is_110_ms_and_ordered() {
        let mut delay = SyncDelay::new(SYNC_DELAY_MS);
        assert_eq!(delay.frames, 22);
        for i in 0..SYNC_DELAY_FRAMES {
            assert_eq!(delay.push(&[i as u8; 4]), None, "frame {i} came early");
        }
        assert_eq!(delay.len(), SYNC_DELAY_FRAMES);
        assert_eq!(delay.push(&[22u8; 4]), Some(vec![0u8; 4]));
        assert_eq!(delay.push(&[23u8; 4]), Some(vec![1u8; 4]));
        assert_eq!(delay.len(), SYNC_DELAY_FRAMES);
        delay.clear();
        assert!(delay.is_empty());
        assert_eq!(delay.push(&[9u8; 4]), None);
    }

    #[test]
    fn endpoint_ids_are_stable_and_bounded() {
        assert_eq!(
            endpoint_id(EndpointKind::Phone, "abc-123_XYZ"),
            "AnyLeap-Phone-abc-123_XYZ"
        );
        assert_eq!(
            endpoint_id(EndpointKind::Pc, "Desk PC/2"),
            "AnyLeap-PC-Desk-PC-2"
        );
        let long = endpoint_id(EndpointKind::Phone, &"x".repeat(100));
        assert_eq!(long.len(), 63);
        assert!(long.starts_with("AnyLeap-Phone-"));
        assert_eq!(endpoint_id(EndpointKind::Pc, ""), "AnyLeap-PC-1");
        for kind in [EndpointKind::Phone, EndpointKind::Pc] {
            let id = endpoint_id(kind, "äöü \\ /");
            assert!(wide_field(&id).is_ok(), "{id}");
        }
    }

    #[test]
    fn display_names_are_sanitised_and_bounded() {
        assert_eq!(display_name("  Pixel 9\n"), "Pixel 9");
        assert_eq!(display_name("\t"), "AnyLeap");
        assert_eq!(display_name("Desk\tPC"), "Desk PC");
        let long = display_name(&"é".repeat(80));
        assert_eq!(long.encode_utf16().count(), 63);
        assert!(wide_field(&long).is_ok());
        let emoji = display_name("a\u{1F600}b");
        assert!(wide_field(&emoji).is_ok());
        assert_eq!(
            EndpointNaming::phone("Pixel 9", "dev1").id,
            "AnyLeap-Phone-dev1"
        );
        assert_eq!(EndpointNaming::pc("Desk PC").name, "Desk PC");
    }

    #[test]
    fn pc_sound_mode_falls_back_when_sar_is_not_usable() {
        let ready = sar(true, true);
        assert_eq!(resolve_pc_sound_mode(None, ready), PcSoundMode::Virtual);
        assert_eq!(
            resolve_pc_sound_mode(Some("virtual"), ready),
            PcSoundMode::Virtual
        );
        assert_eq!(
            resolve_pc_sound_mode(Some("all_pc"), ready),
            PcSoundMode::AllPc
        );
        assert_eq!(
            resolve_pc_sound_mode(Some("other"), ready),
            PcSoundMode::Virtual
        );
        for absent in [sar(false, false), sar(true, false), sar(false, true)] {
            assert_eq!(resolve_pc_sound_mode(None, absent), PcSoundMode::AllPc);
            assert_eq!(
                resolve_pc_sound_mode(Some("virtual"), absent),
                PcSoundMode::AllPc
            );
            assert_eq!(
                resolve_pc_sound_mode(Some("all_pc"), absent),
                PcSoundMode::AllPc
            );
        }
        assert_eq!(PcSoundMode::Virtual.as_str(), "virtual");
        assert_eq!(PcSoundMode::AllPc.as_str(), "all_pc");
    }

    #[test]
    fn kvm_output_device_is_opt_in_and_needs_sar() {
        assert!(resolve_audio_output_device(true, sar(true, true)));
        assert!(!resolve_audio_output_device(false, sar(true, true)));
        assert!(!resolve_audio_output_device(true, sar(true, false)));
        assert!(!resolve_audio_output_device(true, sar(false, false)));
    }

    #[test]
    fn defaults_restore_only_after_a_sar_switch() {
        let snapshot = [
            Some("speakers".to_string()),
            Some("headphones".to_string()),
            None,
        ];
        let switched = [
            Some("sar".to_string()),
            Some("sar".to_string()),
            Some("sar".to_string()),
        ];
        assert_eq!(
            defaults_to_restore(&snapshot, &switched, false),
            vec![(0, "speakers".to_string()), (1, "headphones".to_string())]
        );
        // Switching the default output is a user choice: leave it.
        assert!(defaults_to_restore(&snapshot, &switched, true).is_empty());
        // Already back where it was: nothing to do.
        assert!(defaults_to_restore(&snapshot, &snapshot, false).is_empty());
        // Only the role Windows moved is restored.
        let partial = [
            Some("speakers".to_string()),
            Some("sar".to_string()),
            Some("sar".to_string()),
        ];
        assert_eq!(
            defaults_to_restore(&snapshot, &partial, false),
            vec![(1, "headphones".to_string())]
        );
        let none = [None, None, None];
        assert!(defaults_to_restore(&none, &switched, false).is_empty());
    }
}
