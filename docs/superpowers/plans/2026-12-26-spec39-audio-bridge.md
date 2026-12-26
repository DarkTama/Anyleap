# SPEC-39: Audio Bridge Without Drop-outs, Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: executing-plans. Steps use checkbox (`- [ ]`) syntax.

**Goal:** Sound from the Linked PC plays on through pauses, clock differences and short network delays.

**Architecture:** The player's buffer moves to its own file and gets time passed in, so a simulation can drive the real code. It waits on an empty buffer, adapts its target and says how fast to play. The capturing side makes `seq` stand for time.

**Tech Stack:** Rust, `windows` 0.61 (WASAPI). No new dependency.

**Spec:** `docs/specs/SPEC-39-audio-bridge-without-dropouts.md`, base `docs/specs/SPEC-25b*.md`.

## Global Constraints

- Values from the spec: target 40 ms at the start and at least, 150 ms at most; shrink 5 ms per 10 s after 60 s without trouble; skip to the target when more than 100 ms over it; speed at most 0.3 % either way; one log line per 10 s.
- The packet format does not change (5 ms, 960 bytes, `seq: u32`).
- No allocation-heavy or blocking work added to the playback loop; the buffer's lock is held only for a push or a pop.
- AnyLeap is running on this machine. Tests open no audio device and change no mute or volume. Existing ignored device tests stay ignored and are not run.
- No sound content in logs. No third-party product names, no personal data. A comment only for what the code cannot say.

## Review Focus

- The capture thread is late once and then reads several packets in a row: that is no pause, `seq` must not jump.
- The output device changes while playing: the buffer starts anew and the target does not grow for it.
- A few frames before a pause leave the buffer below its target: they are still played, not held back.
- `seq` wraps around during a pause.
- The bridge is switched off and on, or the link returns: `seq` starts at 0 again and sound comes at once.

---

### Task 1: The buffer

**Files:** Create `src-tauri/src/kvm/jitter.rs`; modify `kvm/mod.rs`, `kvm/audio.rs` (remove the old one, call the new one), the audio test in `kvm/server.rs`.

**Produces:**
```rust
pub struct JitterBuffer { .. }
impl JitterBuffer {
    pub fn new() -> Self;
    pub fn clear(&mut self);                               // stream start, device change; the target stays
    pub fn push(&mut self, seq: u32, pcm: Vec<u8>, now: Instant);
    pub fn pop(&mut self, now: Instant) -> Vec<u8>;        // always one frame
    pub fn speed(&mut self, now: Instant) -> f32;          // 0.997..=1.003
    pub fn take_stats(&mut self) -> Stats;                 // since the last call
}
pub struct Stats { pub gaps: u32, pub gap_ms: u32, pub late: u32, pub lost: u32, pub skipped: u32, pub target_ms: u32, pub fill_ms: u32 }
```

Rules:
- **Waiting:** `pop` gives silence until the buffer holds the target, or the target's time has passed since the first frame came in. Then it starts at the oldest frame.
- **Playing:** the next frame; if only that one is missing and later ones are there, it is lost: the last frame once more, then silence, and on to the next number.
- **Empty while playing:** back to Waiting, **without counting on**. The last frame may be repeated once.
- **First frame after that:** if it is the very next number, sound was due and late: one gap, and the target grows by the time the buffer was empty plus a margin of 10 ms. If the number jumped, it was a pause or a loss: the target stays.
- A frame older than the next number is late and is dropped; it is counted, and the target grows by how late it was plus the same margin. All of it capped at 150 ms; cap, margin and shrink times are named constants.
- A jump of `seq` by more than 64 frames forwards or backwards starts anew at that frame.
- `speed` follows the average fill over about 2 s: 20 ms over or under the target gives the full 0.3 %. 1.0 while Waiting.

- [ ] A simulation in the tests: a sender with its own clock error (ppm), pauses, a delay per frame, loss; a player that pops at `48 000 * speed` in steps of 10 ms; the result is the milliseconds of due sound that were not played, and the number of gaps. Artificial time only; two hours must run in seconds.
- [ ] First run the scenarios against the **old** buffer and keep the numbers for the report; the drop-outs of pauses (60, 300 ms) and clock difference (±100 ppm, two hours) must show there.
- [ ] Tests on the new one: pauses of 60, 300, 2,000 ms lose nothing; ±100 ppm over two hours: no gap after the start, fill stays within 20 ms of the target; one burst holding back 90 ms: one gap at most, a second one just like it 30 s later: none; 1 % loss: only the lost frames are missing and the target stays; swapped frames; wrap-around; the target is back at 40 ms after a calm time; the lines of Review Focus that concern the buffer.
- [ ] Commit.

### Task 2: `seq` stands for time

**Files:** `kvm/audio.rs` (`run_loopback_capture`)

**Produces:** a small pure struct with `now` passed in: it is told of every poll round: the time, and how many milliseconds of sound were read in it (0 for nothing or only silence). When sound comes after empty rounds, the pause is the time since the last sound **minus the sound read in this round**, so a thread that slept while packets piled up gives no pause. It returns how many frames to add to `seq`; below 30 ms it returns 0, because with 10 ms packets every second poll is empty.

- [ ] Failing tests: a pause of 300 ms gives 58 to 60 frames; empty polls between packets give 0; a thread that sleeps 60 ms and then reads 60 ms of sound gives 0, also right after an empty poll; no jump at the start of a stream.
- [ ] Simulation of Task 1 fed through this struct: pauses of 60 and 300 ms do not raise the target.
- [ ] Commit.

### Task 3: Playback speed, priority, counters

**Files:** `kvm/audio.rs`, `src-tauri/Cargo.toml` only if a `windows` feature is missing

- [ ] Add `AUDCLNT_STREAMFLAGS_RATEADJUST` to the playback stream and set `IAudioClockAdjustment::SetSampleRate(48000 * speed)`, at most once a second and only for a change of at least 5 Hz. Windows forbids this call on a real-time thread, so a small ordinary thread (same multithreaded COM apartment, ends with the stream) makes it from a value the playback thread leaves in an atomic; it does nothing else. If the stream cannot be opened with the flag or gives no such service, open it as today and let the buffer skip or repeat one frame, at most once a second, when the average fill is more than 15 ms off. Test that second way in the simulation with ±100 ppm. The choice between the two is one function with the opening call passed in, tested for: flag accepted; flag refused; flag accepted but no service. The Main PC's sound card has not been tried, so log once per stream which way is in use.
- [ ] `clear()` when a playback stream is opened anew.
- [ ] Both audio threads: `AvSetMmThreadCharacteristicsW("Pro Audio")`, given back at the end by a guard; a failure is logged once.
- [ ] Debug log: `AUDIO_STATS side=main ...` with the fields of `Stats` and the speed, at most every 10 s and only when gaps, late, lost or skipped is not 0 or the target changed; `AUDIO_STATS side=linked ...` with the count of `AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY`. Also count what is dropped without a word today: a failed `send_datagram` and `Lagged` in the audio task of `server.rs`, `Lagged` in the audio receive loops of `client.rs` and `commands.rs`. Without them a loss inside the PC looks like a loss on the network.
- [ ] Commit.

### Task 4: Finish

- [ ] `SPEC-25b` (buffer section points to SPEC-39), SPEC-39 status `Implemented, listening check on two PCs open`, `docs/QUEUE.md` 16a, `docs/BACKLOG.md`, one README line where the audio bridge is described if it is no longer true.
- [ ] All gates of `AGENTS.md` §2 plus `cargo test --manifest-path src-tauri/Cargo.toml --locked`.
- [ ] Commit.
