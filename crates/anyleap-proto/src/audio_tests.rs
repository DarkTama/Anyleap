use super::*;
use crate::transfer::tests::{pair, Pair};
use crate::transfer::{read_answer, TransferAnswer};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
use tokio::time::timeout;

#[test]
fn direct_media_magic_is_the_four_byte_dirc_code() {
    assert_eq!(DIRECT_MEDIA_MAGIC.to_be_bytes(), *b"DIRC");
    assert_eq!(DIRECT_MEDIA_MAGIC, 0x4449_5243);
}

const SIM_FRAME_MS: f64 = 5.0;
const TICK_MS: f64 = 10.0;
const NETWORK_MS: f64 = 2.0;

/// The sending side and the network, all in artificial time (SPEC-39).
#[derive(Clone)]
struct Scenario {
    seconds: f64,
    /// Error of the sender's clock against the player's.
    ppm: f64,
    /// `(at_ms, length_ms)` without any sound.
    pauses: Vec<(f64, f64)>,
    /// `(at_ms, length_ms)` in which the network holds frames back.
    stalls: Vec<(f64, f64)>,
    loss_percent: u32,
    swap_every: u32,
    seq_start: u32,
    /// The capturing side moves `seq` on over a pause.
    seq_counts_pauses: bool,
    /// The sound card cannot change its speed.
    step_mode: bool,
    /// Phone playback uses a higher minimum target than the SPEC-39 bridge default.
    min_target_ms: Option<u32>,
}

impl Default for Scenario {
    fn default() -> Self {
        Self {
            seconds: 60.0,
            ppm: 0.0,
            pauses: Vec::new(),
            stalls: Vec::new(),
            loss_percent: 0,
            swap_every: 0,
            seq_start: 0,
            seq_counts_pauses: true,
            step_mode: false,
            min_target_ms: None,
        }
    }
}

struct Frame {
    at_ms: f64,
    seq: u32,
    id: u32,
    /// Grows by one at every pause.
    segment: u32,
    lost: bool,
}

impl Scenario {
    fn frames(&self) -> Vec<Frame> {
        let step = SIM_FRAME_MS / (1.0 + self.ppm * 1e-6);
        let mut frames = Vec::new();
        let (mut t, mut seq, mut segment, mut pause) = (0.0, self.seq_start, 0, 0);
        // What the capturing side's clock is told, and what it answers.
        let (mut clock, start) = (PauseClock::default(), Instant::now());
        let mut tell = |ms: f64, read_ms: f64| {
            clock.round(
                start + Duration::from_secs_f64(ms / 1000.0),
                Duration::from_secs_f64(read_ms / 1000.0),
            )
        };
        let mut arrives_after = 0.0f64;
        for id in 0.. {
            t += step;
            if let Some(&(at, len)) = self.pauses.get(pause) {
                if t > at {
                    let mut idle = t;
                    t += len;
                    while idle < t - TICK_MS {
                        tell(idle, 0.0);
                        idle += TICK_MS;
                    }
                    pause += 1;
                    segment += 1;
                }
            }
            if t > self.seconds * 1000.0 {
                break;
            }
            let jump = tell(t, SIM_FRAME_MS);
            if self.seq_counts_pauses {
                seq = seq.wrapping_add(jump);
            }
            let mut at_ms = t + NETWORK_MS;
            for &(at, len) in &self.stalls {
                if t >= at && t < at + len {
                    at_ms = at + len + NETWORK_MS;
                }
            }
            arrives_after = arrives_after.max(at_ms);
            frames.push(Frame {
                at_ms: arrives_after,
                seq,
                id,
                segment,
                lost: id.wrapping_mul(2_654_435_761) >> 8 & 0x7f < self.loss_percent * 128 / 100,
            });
            seq = seq.wrapping_add(1);
        }
        if self.swap_every > 0 {
            for i in (self.swap_every as usize..frames.len()).step_by(self.swap_every as usize) {
                let (a, b) = (frames[i - 1].at_ms, frames[i].at_ms);
                frames[i - 1].at_ms = b;
                frames[i].at_ms = a;
                frames.swap(i - 1, i);
            }
        }
        frames
    }
}

#[derive(Debug, Default)]
struct Outcome {
    /// Sound that was sent and never came out.
    unplayed_ms: u64,
    /// Breaks inside a stretch of continuous sound.
    gaps: u32,
    /// Sound that lost frames account for.
    lost_on_the_way_ms: u64,
    /// Largest distance between fill and target, one look per second after 5 s.
    worst_fill_off_ms: u32,
    /// Highest target seen.
    target_max_ms: u32,
    target_end_ms: u32,
    /// Times the buffer itself saw sound run out.
    buffer_gaps: u32,
    skipped: u32,
}

fn simulate(scenario: &Scenario) -> Outcome {
    let frames = scenario.frames();
    let mut buffer = match scenario.min_target_ms {
        Some(min) => JitterBuffer::with_min_target_ms(min),
        None => JitterBuffer::new(),
    };
    buffer.set_step_mode(scenario.step_mode);
    // As the shipped loop: a new rate at most once a second.
    let mut rate_hz = 48_000.0f32;
    let start = Instant::now();
    let at = |ms: f64| start + Duration::from_secs_f64(ms / 1000.0);

    let mut out = Outcome::default();
    let mut heard = vec![false; frames.len()];
    let segment: Vec<u32> = {
        let mut by_id = vec![0; frames.len()];
        frames.iter().for_each(|f| by_id[f.id as usize] = f.segment);
        by_id
    };
    let mut last_heard: Option<usize> = None;
    let mut broken = false;
    let (mut next_frame, mut due_samples, mut popped_samples) = (0, 0.0f64, 0.0f64);
    let end_ms = scenario.seconds * 1000.0 + 1000.0;
    let mut now_ms = 0.0;
    let mut tick = 0u64;

    while now_ms < end_ms {
        tick += 1;
        now_ms = tick as f64 * TICK_MS;
        while next_frame < frames.len() && frames[next_frame].at_ms <= now_ms {
            let f = &frames[next_frame];
            if !f.lost {
                let mut pcm = vec![1u8];
                pcm.extend_from_slice(&f.id.to_le_bytes());
                buffer.push(f.seq, pcm, at(f.at_ms));
            }
            next_frame += 1;
        }
        if tick.is_multiple_of(100) {
            rate_hz = next_rate(rate_hz, buffer.speed()).unwrap_or(rate_hz);
        }
        due_samples += f64::from(rate_hz) / 100.0;
        while popped_samples < due_samples {
            popped_samples += 240.0;
            let pcm = buffer.pop(at(now_ms));
            let id = (pcm[0] == 1)
                .then(|| u32::from_le_bytes(pcm[1..5].try_into().unwrap()) as usize)
                .filter(|&id| Some(id) != last_heard);
            let Some(id) = id else {
                broken = last_heard.is_some();
                continue;
            };
            if let Some(last) = last_heard {
                if segment[id] == segment[last] && (broken || id != last + 1) {
                    out.gaps += 1;
                }
            }
            heard[id] = true;
            last_heard = Some(id);
            broken = false;
        }
        if tick.is_multiple_of(100) {
            let stats = buffer.take_stats();
            out.buffer_gaps += stats.gaps;
            out.skipped += stats.skipped;
            out.target_max_ms = out.target_max_ms.max(stats.target_ms);
            out.target_end_ms = stats.target_ms;
            if now_ms > 5000.0 && now_ms < scenario.seconds * 1000.0 && scenario.pauses.is_empty() {
                out.worst_fill_off_ms = out
                    .worst_fill_off_ms
                    .max(stats.fill_ms.abs_diff(stats.target_ms));
            }
        }
    }
    out.unplayed_ms = heard.iter().filter(|h| !**h).count() as u64 * 5;
    out.lost_on_the_way_ms = frames.iter().filter(|f| f.lost).count() as u64 * 5;
    out
}

fn run(name: &str, scenario: Scenario) -> Outcome {
    let out = simulate(&scenario);
    println!("SIM {name}: {out:?}");
    out
}

fn pauses_of(ms: f64) -> Scenario {
    Scenario {
        seconds: 30.0,
        pauses: vec![(5_000.0, ms), (12_000.0, ms), (20_000.0, ms)],
        ..Default::default()
    }
}

#[test]
fn pauses_lose_nothing() {
    let outs: Vec<_> = [60.0, 300.0, 2000.0]
        .map(|ms| (ms, run(&format!("pause {ms} ms"), pauses_of(ms))))
        .into();
    for (ms, out) in outs {
        assert_eq!((out.unplayed_ms, out.gaps), (0, 0), "pause of {ms} ms");
        assert_eq!(out.target_max_ms, 40, "pause of {ms} ms");
    }
}

#[test]
fn a_clock_difference_over_two_hours_breaks_nothing() {
    let outs: Vec<_> = [100.0, -100.0]
        .map(|ppm| {
            let scenario = Scenario {
                seconds: 7200.0,
                ppm,
                ..Default::default()
            };
            (ppm, run(&format!("clock {ppm} ppm, 2 h"), scenario))
        })
        .into();
    for (ppm, out) in outs {
        assert_eq!((out.unplayed_ms, out.gaps), (0, 0), "{ppm} ppm");
        assert!(out.worst_fill_off_ms <= 20, "{ppm} ppm: {out:?}");
    }
}

#[test]
fn without_speed_control_a_clock_difference_costs_single_frames() {
    let outs: Vec<_> = [100.0, -100.0]
        .map(|ppm| {
            let scenario = Scenario {
                seconds: 7200.0,
                ppm,
                step_mode: true,
                ..Default::default()
            };
            (
                ppm,
                run(&format!("no speed control, {ppm} ppm, 2 h"), scenario),
            )
        })
        .into();
    for (ppm, out) in outs {
        assert_eq!((out.buffer_gaps, out.target_max_ms), (0, 40), "{out:?}");
        assert!(out.worst_fill_off_ms <= 20, "{ppm} ppm: {out:?}");
        if ppm > 0.0 {
            assert!((660..=740).contains(&out.unplayed_ms), "{out:?}");
            assert_eq!(u64::from(out.skipped) * 5, out.unplayed_ms, "{out:?}");
        } else {
            assert_eq!(out.unplayed_ms, 0, "{out:?}");
            assert!((130..=150).contains(&out.gaps), "one repeat each: {out:?}");
        }
    }
}

#[test]
fn the_device_gets_a_new_rate_only_for_a_change_of_5_hz() {
    assert_eq!(next_rate(48_000.0, 1.0), None);
    assert_eq!(next_rate(48_000.0, 1.0001), None);
    assert!(next_rate(48_000.0, 1.003).is_some_and(|hz| (hz - 48_144.0).abs() < 1.0));
    assert!(next_rate(48_144.0, 1.0).is_some_and(|hz| (hz - 48_000.0).abs() < 1.0));
}

#[test]
fn a_burst_of_90_ms_costs_one_gap_and_the_next_one_none() {
    let burst = |stalls: Vec<(f64, f64)>| Scenario {
        stalls,
        ..Default::default()
    };
    let one = run("one 90 ms burst", burst(vec![(10_000.0, 90.0)]));
    let two = run(
        "two 90 ms bursts",
        burst(vec![(10_000.0, 90.0), (40_000.0, 90.0)]),
    );
    assert!(one.gaps <= 1, "{one:?}");
    assert_eq!(two.gaps, one.gaps, "{two:?}");
    assert_eq!(two.unplayed_ms, 0, "late frames are played");
    assert!(two.target_max_ms <= 150);
}

#[test]
fn the_target_is_back_at_40_ms_after_a_calm_time() {
    let out = run(
        "90 ms burst, then calm",
        Scenario {
            seconds: 400.0,
            stalls: vec![(10_000.0, 90.0)],
            ..Default::default()
        },
    );
    assert!(out.target_max_ms > 40, "{out:?}");
    assert_eq!(out.target_end_ms, 40, "{out:?}");
    assert_eq!(out.gaps, 1, "{out:?}");
}

#[test]
fn lost_frames_cost_only_themselves() {
    let out = run(
        "1 % loss",
        Scenario {
            loss_percent: 1,
            ..Default::default()
        },
    );
    assert!(out.lost_on_the_way_ms > 0);
    assert_eq!(out.unplayed_ms, out.lost_on_the_way_ms, "{out:?}");
    assert_eq!(out.target_max_ms, 40, "{out:?}");
}

#[test]
fn phone_target_absorbs_a_90_ms_burst_and_keeps_its_floor_after_a_calm_window() {
    let out = run(
        "phone target, 90 ms bursts over 6 min",
        Scenario {
            seconds: 380.0,
            stalls: vec![(10_000.0, 90.0), (40_000.0, 90.0), (300_000.0, 90.0)],
            min_target_ms: Some(PHONE_TARGET_MIN_MS),
            ..Default::default()
        },
    );
    assert_eq!(out.unplayed_ms, 0, "{out:?}");
    assert!(out.gaps <= 3, "{out:?}");
    assert!(out.target_max_ms >= PHONE_TARGET_MIN_MS, "{out:?}");
    assert!(
        out.target_end_ms >= PHONE_TARGET_MIN_MS,
        "must not shrink back to the 40 ms bridge floor: {out:?}"
    );
}

#[test]
fn phone_target_with_one_percent_loss_costs_only_lost_frames() {
    let out = run(
        "phone target, 1 % loss",
        Scenario {
            loss_percent: 1,
            min_target_ms: Some(PHONE_TARGET_MIN_MS),
            ..Default::default()
        },
    );
    assert!(out.lost_on_the_way_ms > 0);
    assert_eq!(out.unplayed_ms, out.lost_on_the_way_ms, "{out:?}");
    assert!(out.target_max_ms >= PHONE_TARGET_MIN_MS, "{out:?}");
}

#[test]
fn swapped_frames_are_put_back_in_order() {
    let out = run(
        "swapped frames",
        Scenario {
            swap_every: 50,
            ..Default::default()
        },
    );
    assert_eq!((out.unplayed_ms, out.gaps), (0, 0), "{out:?}");
}

#[test]
fn seq_may_wrap_around_in_a_pause() {
    let out = run(
        "wrap-around in a pause",
        Scenario {
            seconds: 10.0,
            seq_start: u32::MAX - 420,
            pauses: vec![(2_000.0, 300.0)],
            ..Default::default()
        },
    );
    assert_eq!((out.unplayed_ms, out.gaps), (0, 0), "{out:?}");
}

#[test]
fn an_older_linked_pc_loses_nothing_after_a_long_pause() {
    let mut scenario = pauses_of(300.0);
    scenario.seq_counts_pauses = false;
    let out = run("pause 300 ms, seq stands still", scenario);
    assert_eq!(out.unplayed_ms, 0, "{out:?}");
}

fn frame(tag: u8) -> Vec<u8> {
    vec![tag; AUDIO_PACKET_BYTES]
}

fn ms(start: Instant, ms: u64) -> Instant {
    start + Duration::from_millis(ms)
}

#[test]
fn phone_buffer_waits_for_its_start_cushion_before_ready() {
    let t = Instant::now();
    let mut jb = JitterBuffer::with_min_target_ms(PHONE_TARGET_MIN_MS);
    let need = PHONE_TARGET_MIN_MS / FRAME_MS;
    for seq in 0..(need - 1) {
        jb.push(seq, frame(seq as u8 + 1), t);
    }
    assert!(!jb.can_start(t));
    assert_eq!(jb.pop(t)[0], 0, "still filling");

    jb.push(need - 1, frame(need as u8), t);
    assert!(jb.can_start(t));
    assert_eq!(jb.pop(t)[0], 1);
}

#[test]
fn phone_start_keeps_its_cushion_after_a_40_ms_startup_pull() {
    let t0 = Instant::now();
    let mut jb = JitterBuffer::with_min_target_ms(PHONE_TARGET_MIN_MS);
    let held = PHONE_TARGET_MIN_MS / FRAME_MS;
    for seq in 0..held {
        jb.push(seq, frame(seq as u8 + 1), t0);
    }
    assert!(jb.can_start(t0));

    // AudioTrack pulls 40 ms at once at startup.
    for expected in 1..=8u8 {
        assert_eq!(jb.pop(t0)[0], expected);
    }

    // Normal 20 ms chunks then arrive and are pulled at real-time pace.
    let mut expected = 9u8;
    for step in 1..=20u32 {
        let now = t0 + Duration::from_millis(u64::from(step) * 20);
        for k in 0..4u32 {
            let seq = held + (step - 1) * 4 + k;
            jb.push(seq, frame((seq + 1) as u8), now);
        }
        for _ in 0..4 {
            assert_eq!(jb.pop(now)[0], expected);
            expected += 1;
        }
    }
}

#[test]
fn phone_target_skips_a_205_ms_backlog_to_its_cushion() {
    let t = Instant::now();
    let mut jb = JitterBuffer::with_min_target_ms(PHONE_TARGET_MIN_MS);
    for seq in 0..41u32 {
        jb.push(seq, frame(seq as u8 + 1), t);
    }
    assert_eq!(jb.pop(t)[0], 22);
    assert_eq!(jb.take_stats().skipped, 21);
}

#[test]
fn a_200_ms_buffer_floor_holds_200_ms_and_the_target_caps_at_250_ms() {
    let t = Instant::now();
    let mut jb = JitterBuffer::with_min_target_ms(200);
    assert_eq!(jb.take_stats().target_ms, 200);
    // A calm stretch never shrinks below the chosen floor.
    let mut now = t + CALM_BEFORE_SHRINK;
    for _ in 0..20 {
        jb.pop(now);
        now += SHRINK_EVERY;
    }
    assert_eq!(jb.take_stats().target_ms, 200);
    // A late frame grows it, but no further than the 250 ms ceiling.
    for seq in 0..40u32 {
        jb.push(seq, frame(seq as u8 + 1), t);
    }
    for _ in 0..4 {
        jb.pop(t);
    }
    jb.push(1, frame(99), t);
    assert_eq!(jb.take_stats().target_ms, 225);
    jb.note_underrun(t + Duration::from_secs(120));
    assert_eq!(jb.take_stats().target_ms, 245);
    jb.note_underrun(t + Duration::from_secs(120));
    assert_eq!(jb.take_stats().target_ms, 250);

    let mut capped = JitterBuffer::with_min_target_ms(500);
    assert_eq!(capped.take_stats().target_ms, 250);
}

#[test]
fn phone_target_shrinks_to_its_floor_and_device_underrun_grows_it_again() {
    let t = Instant::now();
    let mut jb = JitterBuffer::with_min_target_ms(PHONE_TARGET_MIN_MS);
    for seq in 0..24u32 {
        jb.push(seq, frame(seq as u8 + 1), t);
    }
    for _ in 0..4 {
        jb.pop(t);
    }
    jb.push(1, frame(99), t);
    assert!(jb.take_stats().target_ms > PHONE_TARGET_MIN_MS);

    let mut now = t + CALM_BEFORE_SHRINK;
    for _ in 0..20 {
        jb.pop(now);
        now += SHRINK_EVERY;
    }
    assert_eq!(jb.take_stats().target_ms, PHONE_TARGET_MIN_MS);

    jb.note_underrun(now);
    assert_eq!(
        jb.take_stats().target_ms,
        PHONE_TARGET_MIN_MS + UNDERRUN_GROW_MS
    );
    let mut shrink_at = now + CALM_BEFORE_SHRINK;
    for _ in 0..4 {
        jb.pop(shrink_at);
        shrink_at += SHRINK_EVERY;
    }
    assert_eq!(jb.take_stats().target_ms, PHONE_TARGET_MIN_MS);
}

#[test]
fn a_few_frames_below_the_target_are_still_played() {
    let t = Instant::now();
    let mut jb = JitterBuffer::new();
    for seq in 0..3 {
        jb.push(seq, frame(seq as u8 + 1), t);
    }
    assert_eq!(jb.pop(ms(t, 10))[0], 0, "still filling");
    assert_eq!(jb.pop(ms(t, 40))[0], 1, "the target's time has passed");
    assert_eq!(jb.pop(ms(t, 40))[0], 2);
    assert_eq!(jb.pop(ms(t, 40))[0], 3);
}

#[test]
fn a_lost_frame_repeats_the_last_one_once_then_silence() {
    let t = Instant::now();
    let mut jb = JitterBuffer::new();
    for seq in [0u32, 1, 4, 5, 6, 7] {
        jb.push(seq, frame(seq as u8 + 1), t);
    }
    let heard: Vec<u8> = (0..5).map(|_| jb.pop(t)[0]).collect();
    assert_eq!(heard, [1, 2, 2, 0, 5]);
}

#[test]
fn a_new_stream_at_seq_0_is_heard_at_once() {
    let t = Instant::now();
    for old in [5u32, 100_000] {
        let mut jb = JitterBuffer::new();
        for seq in old..old + 8 {
            jb.push(seq, frame(1), t);
        }
        jb.pop(t);
        jb.clear();
        for seq in 0..8 {
            jb.push(seq, frame(9), t);
        }
        assert_eq!(jb.pop(t)[0], 9, "after seq {old}");
        let stats = jb.take_stats();
        assert_eq!((stats.late, stats.target_ms), (0, 40), "after seq {old}");
    }
}

#[test]
fn a_far_jump_backwards_starts_anew_without_a_clear() {
    let t = Instant::now();
    let mut jb = JitterBuffer::new();
    for seq in 100_000..100_008 {
        jb.push(seq, frame(1), t);
    }
    jb.pop(t);
    for seq in 0..8 {
        jb.push(seq, frame(9), t);
    }
    assert_eq!(jb.pop(t)[0], 9);
    assert_eq!(jb.take_stats().late, 0);
}

#[test]
fn a_new_playback_stream_keeps_the_target() {
    let t = Instant::now();
    let mut jb = JitterBuffer::new();
    for seq in 0..8 {
        jb.push(seq, frame(1), t);
    }
    for _ in 0..9 {
        jb.pop(t);
    }
    jb.push(8, frame(1), ms(t, 30));
    let grown = jb.take_stats().target_ms;
    assert_eq!(grown, 80, "40 + 30 ms empty + 10");
    jb.clear();
    for seq in 900..916 {
        jb.push(seq, frame(2), ms(t, 500));
    }
    assert_eq!(jb.pop(ms(t, 500))[0], 2);
    let stats = jb.take_stats();
    assert_eq!((stats.target_ms, stats.gaps), (grown, 0));
}

#[test]
fn a_late_frame_is_dropped_counted_and_raises_the_target() {
    let t = Instant::now();
    let mut jb = JitterBuffer::new();
    for seq in [0u32, 1, 2, 4, 5, 6, 7, 8] {
        jb.push(seq, frame(seq as u8 + 1), t);
    }
    for _ in 0..4 {
        jb.pop(t);
    }
    jb.push(3, frame(4), t);
    assert_eq!(jb.pop(t)[0], 5);
    let stats = jb.take_stats();
    assert_eq!((stats.lost, stats.late, stats.target_ms), (1, 1, 55));
}

#[test]
fn far_more_than_the_target_is_skipped_once() {
    let t = Instant::now();
    let mut jb = JitterBuffer::new();
    for seq in 0..29 {
        jb.push(seq, frame(seq as u8 + 1), t);
    }
    assert_eq!(jb.pop(t)[0], 22);
    let stats = jb.take_stats();
    assert_eq!(stats.skipped, 21);
}

#[test]
fn backlog_caps_at_200_ms_and_drops_oldest_frames() {
    let mut backlog = SoundBacklog::default();
    for seq in 0..55u32 {
        let dropped = backlog.push(seq, frame(seq as u8));
        assert_eq!(dropped, seq >= 40);
    }
    assert_eq!(backlog.len(), SOUND_BACKLOG_MAX_FRAMES);
    assert_eq!(backlog.dropped(), 15);
    let (first_seq, first_pcm) = backlog.pop().unwrap();
    assert_eq!(first_seq, 15);
    assert_eq!(first_pcm[0], 15);
}

struct TestSoundListener {
    ended: AtomicUsize,
    clean: AtomicBool,
}

impl TestSoundListener {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            ended: AtomicUsize::new(0),
            clean: AtomicBool::new(false),
        })
    }
}

/// A stream whose request was sent and read: the other side sees no stream
/// before its first bytes.
async fn sound_streams(
    p: &Pair,
) -> (
    (quinn::SendStream, quinn::RecvStream),
    (quinn::SendStream, quinn::RecvStream),
) {
    let mut pc = p.client.open_bi().await.unwrap();
    pc.0.write_all(b"head").await.unwrap();
    let mut phone = p.server.accept_bi().await.unwrap();
    phone.1.read_exact(&mut [0u8; 4]).await.unwrap();
    (pc, phone)
}

struct ListenerHandle(Arc<TestSoundListener>);

impl SoundListener for ListenerHandle {
    fn on_ended(&self, clean: bool) {
        self.0.clean.store(clean, Ordering::Release);
        self.0.ended.fetch_add(1, Ordering::AcqRel);
    }
}

#[tokio::test]
async fn sound_stream_plays_and_slow_receiver_drops_oldest() {
    let p = pair().await;
    let listener = TestSoundListener::new();
    let player = PcSoundPlayer::new(Box::new(ListenerHandle(Arc::clone(&listener))));

    let ((pc_send, mut pc_recv), (phone_send, phone_recv)) = sound_streams(&p).await;

    let server_task = tokio::spawn(serve_sound(phone_send, phone_recv, Arc::clone(&player)));
    assert_eq!(
        read_answer(&mut pc_recv).await,
        Some(TransferAnswer::Bytes {
            size: None,
            mime: SOUND_MIME.into(),
        })
    );

    // Push 60 frames into a capped SoundQueue before draining, simulating a stalled writer.
    let queue = SoundQueue::default();
    for seq in 0..60u32 {
        queue.push(seq, frame((seq + 1) as u8));
    }
    assert_eq!(queue.dropped(), 20);
    queue.close();
    let sent_any = AtomicBool::new(false);
    send_sound(pc_send, queue, &sent_any).await.unwrap();
    assert!(sent_any.load(Ordering::Acquire));

    let end = timeout(Duration::from_secs(3), server_task)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(end, SoundEnd::Ended);
    assert_eq!(listener.ended.load(Ordering::Acquire), 1);
    assert!(listener.clean.load(Ordering::Acquire));

    // The 40 frames that arrived are 200 ms, within the phone player's 100 ms
    // target plus its burst allowance, so it keeps the first one (tag 21).
    let chunk = player.pop_chunk(1);
    assert_eq!(chunk[0], 21);
}

#[test]
fn phone_sound_datagram_round_trips_and_rejects_bad_frames() {
    assert_eq!(PHONE_SOUND_DATAGRAM_BYTES, 969);
    let pcm: Vec<u8> = (0..AUDIO_PACKET_BYTES).map(|i| (i % 251) as u8).collect();
    let bytes = encode_phone_sound_datagram(0x1234_5678, 42, &pcm).unwrap();
    assert_eq!(bytes.len(), PHONE_SOUND_DATAGRAM_BYTES);
    assert_eq!(bytes[0], PHONE_SOUND_DATAGRAM_KIND);
    assert_eq!(&bytes[1..5], &0x1234_5678u32.to_be_bytes());
    assert_eq!(&bytes[5..9], &42u32.to_be_bytes());
    let (session_id, seq, got) = decode_phone_sound_datagram(&bytes).unwrap();
    assert_eq!((session_id, seq), (0x1234_5678, 42));
    assert_eq!(got, pcm);

    // Wrong length, wrong kind and short frames are not sound datagrams.
    assert!(decode_phone_sound_datagram(&bytes[..bytes.len() - 1]).is_none());
    let mut wrong_kind = bytes.clone();
    wrong_kind[0] = PING_DATAGRAM_KIND;
    assert!(decode_phone_sound_datagram(&wrong_kind).is_none());
    assert!(decode_phone_sound_datagram(&[]).is_none());
    assert!(encode_phone_sound_datagram(1, 1, &[0u8; AUDIO_PACKET_BYTES - 1]).is_none());
    assert!(encode_phone_sound_datagram(1, 1, &[0u8; AUDIO_PACKET_BYTES + 1]).is_none());
}

#[test]
fn pcm_framer_cuts_raw_packets_into_frames_and_keeps_the_remainder() {
    let mut framer = PcmFramer::new();
    let packet: Vec<u8> = (0..4096).map(|i| (i % 251) as u8).collect();
    let mut all = Vec::new();
    for n in 0..4u64 {
        all.extend(framer.push(n * 43_000, &packet));
    }
    assert_eq!(all.len(), 17);
    assert_eq!(framer.remainder().len(), 64);
    assert_eq!(
        all.iter().map(|(s, _)| *s).collect::<Vec<_>>(),
        (0..17).collect::<Vec<_>>()
    );
    assert!(all.iter().all(|(_, f)| f.len() == AUDIO_PACKET_BYTES));
    let next = framer.push(4 * 43_000, &packet);
    assert_eq!(next.len(), 4);
    assert_eq!(next[0].0, 17);
    assert_eq!(framer.remainder().len(), 320);
}

#[test]
fn pcm_framer_drops_the_partial_frame_on_a_pts_gap() {
    let mut framer = PcmFramer::new();
    framer.push(0, &[1u8; 4096]);
    let seq_before = framer.seq();
    let after = framer.push(1_000_000, &[2u8; 4096]);
    assert_eq!(after.len(), 4);
    assert_eq!(framer.remainder().len(), 256);
    assert!(after[0].0 > seq_before);
    assert!(after.iter().all(|(_, f)| f.iter().all(|b| *b == 2)));
}

#[tokio::test]
async fn ping_pong_datagrams_measure_fresh_rtt() {
    let p = pair().await;
    let pings = Arc::new(PingWaiter::new());
    // Nothing answers yet: the measurement gives up after its timeout.
    assert_eq!(
        pings.measure(&p.client, Duration::from_millis(100)).await,
        None
    );
    let server = p.server.clone();
    let echo = tokio::spawn(async move {
        while let Ok(bytes) = server.read_datagram().await {
            if let Some((PING_DATAGRAM_KIND, seq)) = decode_ping_datagram(&bytes) {
                let _ = server.send_datagram(Vec::from(encode_pong_datagram(seq)).into());
            }
        }
    });
    let client = p.client.clone();
    let pings_r = Arc::clone(&pings);
    let reader = tokio::spawn(async move {
        while let Ok(bytes) = client.read_datagram().await {
            if let Some((PONG_DATAGRAM_KIND, seq)) = decode_ping_datagram(&bytes) {
                pings_r.resolve_pong(seq);
            }
        }
    });
    let measured = timeout(
        Duration::from_secs(3),
        pings.measure(&p.client, RTT_PING_TIMEOUT),
    )
    .await
    .expect("pong in time");
    assert!(measured.is_some(), "a fresh RTT in ms");

    assert_eq!(
        decode_ping_datagram(&encode_ping_datagram(9)),
        Some((PING_DATAGRAM_KIND, 9))
    );
    assert_eq!(
        decode_ping_datagram(&encode_pong_datagram(9)),
        Some((PONG_DATAGRAM_KIND, 9))
    );
    assert_eq!(decode_ping_datagram(&[0x50, 0, 0]), None);
    assert_eq!(decode_ping_datagram(&[0x52, 0, 0, 0, 1]), None);
    echo.abort();
    reader.abort();
}

#[tokio::test]
async fn phone_stop_closes_stream_cleanly_while_silent() {
    let p = pair().await;
    let listener = TestSoundListener::new();
    let player = PcSoundPlayer::new(Box::new(ListenerHandle(Arc::clone(&listener))));

    let ((_pc_send, mut pc_recv), (phone_send, phone_recv)) = sound_streams(&p).await;

    let server_task = tokio::spawn(serve_sound(phone_send, phone_recv, Arc::clone(&player)));
    assert!(matches!(
        read_answer(&mut pc_recv).await,
        Some(TransferAnswer::Bytes { .. })
    ));

    player.stop();
    let end = timeout(Duration::from_secs(3), server_task)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(end, SoundEnd::Stopped);
    // PC observes clean EOF on its RecvStream rather than a connection reset error.
    let mut buf = [0u8; 8];
    assert_eq!(pc_recv.read(&mut buf).await.unwrap(), None);
}
