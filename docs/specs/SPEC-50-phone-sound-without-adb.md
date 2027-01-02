# SPEC-50: The phone's sound on the PC without `adb`

Status: Draft for approval (2026-12-29). Not built yet. Wave 1 of v2 (QUEUE item 19a). Builds on SPEC-45 (helper), SPEC-48 (PC sound on the phone), SPEC-43 (Show screen) and SPEC-44 (Devices page). `PHONE_PROTO_VERSION` stays 14 (unreleased); new messages ride in it.

## 1. Problem and goal

A phone only the Companion reaches plays no sound on the PC. Its sound should reach the PC in three places: **Mirror** through the helper (with or without the control right; the view-only window is the same stream), **Show screen** through the helper (its phone question says sound is sent too), and **Audio only** (also offered on the Devices page, the phone list and the command palette by one pure rule). Not in this spec: recording, the phone's microphone, Flex sound, a new Windows output device (SPEC-49), and building Show screen sound through Android's own screen permission (§6).

## 2. What is known

- The bundled mirror server 5.0.1 (Apache-2.0) already has audio. `audio=true` opens a second socket (`scrcpy_<scid>`: video, then audio, then control; audio first when `video=false`), sends `[codec id: u32 BE]`, then `[pts_flags: u64 BE][size: u32 BE][payload]` per packet (bit 62 config, bit 61 key); codec id 0/1 means disabled/error, and it writes 0 on Android 10 and lower while video continues.
- `audio_codec=raw`, default source `output` (`REMOTE_SUBMIX`) is PCM 16-bit LE, 48 kHz, stereo, packets up to 1024 frames (4096 B, 21.33 ms); it silences the phone speakers, as Mirror over `adb` does (no `--audio-dup`).
- Audio capture needs Android 11+: works on 12+; on 11 the phone must be unlocked when the session starts; on 10 and lower the stream is disabled and the picture continues. The `shell` user holds the capture rights (SPEC-45 §3.1).
- Mirror sound settings today: `noAudio` ("Play phone audio on this PC") and `audioBuffer` (`auto`/50/100/200; Auto = 150 ms on Wi-Fi). No stored "phone stays audible" setting exists.
- `JitterBuffer` (`crates/anyleap-proto/src/audio.rs`) is the one buffer: 5 ms frames (960 B) by `seq`, adaptive 40–250 ms (phone sound floor 100 ms). `kvm/audio.rs` already opens the Windows default render endpoint, follows a changed default, and adjusts the clock rate.

## 3. Design

```text
phone: mirror server 5.0.1 (raw PCM 48 kHz stereo) ─ audio socket ─ helper
  ─ Companion (LinkService) ─ QUIC paired link, server audio bytes unchanged ─ PC
  ─ raw-PCM reader → 5 ms frames (seq) → JitterBuffer → default render output
```

### 3.1 Wire and formats (protocol 14, gated on both sides)

- Sound is the server's audio stream unchanged: `raw` PCM, **48 kHz, stereo, 16-bit LE** (1.536 Mbit/s). Compression (Opus) is not used: the PC has no Opus decoder and adding one is a new native dependency; raw needs none.
- `FromPc::Mirror` gains `sound: bool` (optional, omitted when false, so an older phone reads the same head). `FromPc::Screen` is unchanged (§6 is not built).
- New `FromPc::PhoneSound { mirror: bool, retry: bool }` answers `Bytes { size: None, mime: "audio/pcm" }` then the server audio stream on the phone's half. `mirror: true` attaches to this PC's running helper mirror (Mirror or Show screen) and takes its permission and notice; `mirror: false` is Audio only. `FromPc::PhoneSoundEnd {}` answers `Saved`.
- `PhoneMsg::Control` gains `sound: bool` (optional, omitted when false): the Companion has the helper build **and** the server audio path.
- Older peers, both ways: an older PC sends no `sound`/`PhoneSound`; absence means false. A new PC sends nothing new to a phone whose `Control` lacks `sound`; an older Companion is never sent the new fields.

### 3.2 Delay, sync, loss

- The PC turns server packets into the shared `JitterBuffer`'s 5 ms frames: payload bytes are cut every 960 B; `seq` counts 5 ms frames from stream start (a PTS gap advances `seq`). `seq` stands for time as in SPEC-39.
- Aimed delay: the Mirror `audioBuffer` floor (Auto = 100 ms for phone sound; or a fixed 50 / 100 / 200 ms), up to the shared 250 ms ceiling under loss/jitter, shrinking after 60 s calm by the buffer's own rules and ±0.3 % speed. Phone microphone uses the same 100 ms floor. Picture is never delayed: the video path adds 17–33 ms at 60 fps, so skew is normally ≤ ~160 ms and recovers without touching video. Sound that starts after the picture joins from its first frame; a stream that never comes leaves picture and input alone.
- Sound is a separate QUIC stream with its own tasks: no back-pressure to video or input, video `Pace`/receipts unchanged. A lost or late packet costs at most one concealed 5 ms frame (a click), never a pause or restart. Any sound end (clean, refused, dead phone) ends only sound; Mirror keeps picture and control; the buffer is cleared on end.

### 3.3 Ways and permissions (checked on the phone at every request and stream)

| Way | Who may | Phone question | Notice with **Stop** |
|---|---|---|---|
| Mirror via helper | **May control this phone** for this PC (as today) | None (as today) | Mirror notice names the PC, text mentions sound |
| Show screen via helper | No control right | Existing screen question; text now says screen **and sound** | "Screen and sound sent to NAME" |
| Audio only | New per-PC right **May send this phone's sound to this PC** under Allowed (off by default) | Once per start while the right is off: "Send the sound of this phone to NAME?" Allow/Decline (65 s), like SPEC-48 | Own public ongoing "Sound sent to NAME" |

- Turning the sound right off ends that PC's Audio only at once and refuses retries; turning **May control this phone** off ends that PC's mirror and sound as today; Show screen's sound ends with Stop or session end.
- **Stop** ends sound (Mirror: ends the session as today) and puts the PC in the refused set: retries (`retry = true`) answer `NotAllowed` until the PC's user asks manually (`retry = false`).
- The server runs with `audio=<requested and allowed>`; otherwise `audio=false` as today. Audio only starts it with `video=false, audio=true, control=false`.

### 3.4 Mutual exclusion (both orders, tested)

- **PC sound vs phone sound:** starting any phone sound while **PC sound on this phone** (SPEC-48) is asking/live/lost is refused naming it; starting PC sound while any phone sound is asking/live is refused. Extends `check_pc_sound_vs_phone_audio` to the helper sessions.
- **Two sources of one phone's sound:** only one of `adb` audio-only, `adb` mirror with sound, helper mirror/Show screen with sound, helper Audio only may run per phone; the second is refused naming the first.
- **Phone:** outgoing sound and PC sound played on this phone (SPEC-48) exclude each other both ways (`Busy`); only one outgoing sound session per phone, a second PC gets `Busy`.

### 3.5 Phone side (all behind `BuildConfig.HELPER`; without it nothing is offered or sent)

- Helper's fixed command list gains fixed words (no free text, no shell line): one to open the running mirror's audio socket, one for an audio-only server with fixed parameters. The mirror session owns the audio socket; closing the session cleans it up; the Companion forwards it only to the owning PC's attached `PhoneSound` request.
- Audio only holds partial wake and Wi-Fi locks like SPEC-48's PC sound; no screen wake or bright lock; works while locked.
- Logs: counts, states and result codes only; never payload or PCM.

### 3.6 PC side

- **Output in one place:** extract the default-endpoint playback loop of `kvm/audio.rs` into one render-output helper (default device, polls for a changed default as today, rate adjust with step fallback, pro-audio priority), shared by SPEC-39 playback and phone sound; SPEC-49 can later plug a device into the same chooser. Phone sound has its own `JitterBuffer` and does not touch linked-PC speaker mute.
- **Commands/state:** `phone_sound_start(device_id)`, `phone_sound_stop(device_id)`, `phone_sound_state(device_id)` (`idle|asking|live|lost|ended`) and `PhoneSoundEnd`. Mirror/Show screen attach after their stream is live and detach at its end without ending video. Retries `[2, 5, 10, 20] s` up to 55 s with `retry = true`; PC sleep ends via the 5 s awake note and wall clock (SPEC-48).
- **Devices page, list, palette:** `deviceOffers` adds `audio` for a Companion-only phone when `companion.control?.sound` is true; card, list and palette use the same rule, tested per row. Mirror's helper copy drops "No sound" ("No recording this way."); Flex keeps "No sound and no recording this way." (Flex sound is out of scope); phones without `sound` keep the old line, true again.
- **Android limits shown:** from Overview Android version and `sound`: Android ≤10 "Sound needs Android 11 or newer. The picture still comes."; Android 11 "Android 11 needs the phone unlocked when sound starts."; code 0/start timeout "No sound on this phone. The picture still comes." while the picture continues.
- **Settings followed:** `noAudio` is followed (no sound on Mirror/Show screen when off). `audioBuffer` is followed: the Mirror mode's stored setting is the Phone Sound `JitterBuffer` floor — `Auto` = 100 ms (phone floor), `50` / `100` / `200` ms fixed, clamped 40–200 ms; Mirror sound and Audio only read the same setting. "Phone stays audible": no stored setting exists, so nothing to follow; phone speakers stay silent as under `adb`'s default source. Sound over `adb` is untouched.

### 3.7 Edge cases (each has a test)

| Case | Result |
|---|---|
| Call on the phone | Session stays; capture continues (at worst silence); no focus request on the phone; sound resumes after; picture/input unaffected. |
| Headphones in/out | Route change only; short gap concealed; no end, no restart; sound continues on the new route. |
| Phone locks | Audio only works while locked (wake lock only); locking never ends it; Mirror keeps its dim-screen lock. |
| PC sleeps | After wake (wall gap ≥ 55 s) sound is `ended`; no retry; phone cleans up within 60 s; no speakers were muted. |
| Wi-Fi gone and back | Phone keeps 60 s; PC retries 2/5/10/20 s up to 55 s with `retry = true`; return clears/refills the buffer; past 55 s both end cleanly and notices go. |
| Sound starts after picture | Video/input run; buffer fills from the first audio frame; no video stall. |
| Sound never comes (code 0/no frames) | After the disabled code or a 3 s no-frame start timeout sound ends with the no-sound text; Mirror stays live. |
| Two PCs ask | One session; the other gets `Busy`. |
| Permission off mid-session | Sound ends at once ("Stopped on the phone."); Mirror keeps picture/input; retries refused. |

## 4. Privacy and security

Sound goes only to a paired PC on the existing encrypted link; rights are checked on the phone per session; an ongoing public notice names the PC and has Stop; turning a right off ends sound at once. No sound content, PCM bytes or per-packet sizes in logs or state.

## 5. Tests (must exist)

- New PC feed through the shared buffer, virtual time: 1 % loss, 90 ms bursts, 100 ppm clock off for two hours.
- Every row of fixed points 1, 6 and 8: permissions per way (who may, question, off during session), exclusion both orders (PC sound vs phone sound, two phone-sound sources, phone-side Busy), all §3.7 cases.
- Stop and the retry after it; two PCs; older peers both ways (JSON omits new fields when false; old readers ignore them); sound after picture; sound never comes; no sound content in logs.
- Settings mapping (`noAudio` followed; `audioBuffer` Auto = 100 ms and 50/100/200 ms followed, clamped 40–200 ms) and the Devices/list/palette `audio` rule per row; Android-version note rule (10, 11, 12+); `BuildConfig.HELPER` off sends/offers nothing.

## 6. Show screen without the helper (documented only; not built before approval)

Android's own screen consent (`MediaProjection`, Android 10+) can also capture app audio with `AudioPlaybackCaptureConfiguration`: it needs the `RECORD_AUDIO` runtime permission and captures only apps that allow playback capture (apps can opt out), only `USAGE_MEDIA`/`GAME`/`UNKNOWN`, never calls or alarms, per-session consent, and behavior varies by app and maker. Limits: partial sound, an extra runtime permission the Companion does not ask for today. Not built here; Show screen without the helper sends no sound and its question does not promise it.

## 7. Plan (after approval)

1. **Phone side:** helper audio args/socket/words, audio-only server, `Control.sound`, screen session sound flag, question text, notice, Stop/refused, `mayHearSound` right and PC-screen row, exclusion with `SoundSession`; Kotlin tests behind the helper flag.
2. **PC side:** wire fields and reader, `phone_sound.rs` (parser to `JitterBuffer` frames, session/retry/Stop, exclusion), shared output helper, card/list/palette rule and copy, commands; TS and Rust tests.

Commits: this spec, then one per side. Another worker's files (`JitterBuffer` tuning, `ModeSettingsPanel.tsx`, `PhoneMirroringSection.tsx`) are not touched.
