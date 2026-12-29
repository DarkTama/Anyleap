# SPEC-50: The phone's sound on the PC without `adb`

Status: Draft for approval (2026-12-29). Not built yet. Wave 1 of v2 (QUEUE item 19a). Builds on SPEC-45 (phone helper), SPEC-48 (PC sound on the phone), SPEC-43 (Show screen) and SPEC-44 (Devices page). `PHONE_PROTO_VERSION` stays 14 (unreleased); the new messages ride in it.

## 1. Problem and goal

A phone the Companion alone reaches plays no sound on the PC: Mirror and Flex through the helper say "No sound and no recording this way". The phone's sound should reach the PC in three places:

- **Mirror** through the helper (with or without the per-PC control right; the view-only window of SPEC-43/45 is the same stream): sound comes with it, as over `adb`.
- **Show screen** through the helper: the phone's question says that sound is sent too.
- **Audio only** for such a phone: sound alone, also offered on the Devices page, in the phone list and in the command palette by the same pure rule as the other offers.

Not in this spec: recording on the PC, the phone's microphone, Flex sound, a new Windows output device (SPEC-49), and building Show screen audio through Android's own screen permission (see §7).

## 2. What is known (facts used)

- The bundled mirror server 5.0.1 (Apache-2.0) already has an audio stream. `audio=true` (default) makes it open a second abstract socket (`scrcpy_<scid>`, after video, before control; with `video=false` first) and send `[codec id: u32 BE]` then per packet `[pts_flags: u64 BE][size: u32 BE][payload]` (bit 62 = config, bit 61 = key). Codec id 0 or 1 means disabled/error: it writes 0 on Android 10 and older and keeps the video going.
- `audio_codec=raw`, `audio_source=output` (the default, Android's `REMOTE_SUBMIX`) is PCM 16-bit LE, 48 kHz, stereo, in packets of up to 1024 frames (4096 bytes = 21.33 ms); it silences the phone's own speakers, as Mirror over `adb` does today (no `--audio-dup`).
- Audio capture is supported from Android 11: on 12+ out of the box; on 11 the phone must be unlocked when the session starts (the server briefly puts up a fake popup); on 10 and lower it disables the audio stream and the picture continues. The `shell` user has the capture rights (SPEC-45 §3.1).
- Today's Mirror sound settings are `noAudio` ("Play phone audio on this PC") and `audioBuffer` (`auto`/50/100/200; Auto = 150 ms on Wi-Fi). There is no stored "phone stays audible" setting in AnyLeap.
- `JitterBuffer` in `crates/anyleap-proto/src/audio.rs` (shared with SPEC-39/48) is the one buffer: 5 ms frames (240 stereo frames = 960 bytes) keyed by `seq`, adaptive target 40–150 ms, but its tuning constants belong to another worker and are not changed here. SPEC-39's Main-PC playback (`kvm/audio.rs`) already opens the Windows default render endpoint, follows a change of default output, and adjusts the clock rate.

## 3. Design

```text
phone: mirror server 5.0.1 (raw PCM, 48 kHz stereo)
          │ audio socket (helper process)
          ▼
Companion (LinkService, helper session)
          │ QUIC, paired link: server audio stream unchanged
          ▼
PC: raw-PCM reader → 5 ms frames (seq) → JitterBuffer → render output (default device)
```

### 3.1 Wire and formats (protocol 14, both sides gated)

- Phone->PC sound is the server's audio stream itself: `raw` PCM, 48 kHz, stereo, 16-bit LE (1.536 Mbit/s). **Compression is not used**: the server offers Opus too, but the PC has no Opus decoder and adding one is a new native dependency; raw needs none, and the rate is named here.
- `FromPc::Mirror` gets `sound: bool` (optional, omitted when false, so an older phone reads the same head). `FromPc::Screen` is unchanged (no sound built, §7).
- New `FromPc::PhoneSound { mirror: bool, retry: bool }`: answered `Bytes { size: None, mime: "audio/pcm" }`, then the server audio stream on the phone's half until Stop/end. `mirror: true` attaches to this PC's running mirror session through the helper (Mirror or Show screen) and takes its permission and notice; `mirror: false` is Audio only (own permission, question and notice). `FromPc::PhoneSoundEnd {}` answers `Saved`.
- `PhoneMsg::Control` gains `sound: bool` (optional, omitted when false): the Companion has the helper build **and** the mirror server's audio path. `PhoneMsg::Control` is already gated by protocol 14; older PCs ignore the extra field.
- Older peers, both ways: an older PC sends no `sound`, no `PhoneSound`; the phone relies on `sound` being absent = false. A new PC sends `sound: true` / `PhoneSound` only when the phone's `Control` says `sound`; an older Companion is sent nothing new. Tested both ways.

### 3.2 Delay, sync, loss

- The PC parses server packets into the shared `JitterBuffer`'s 5 ms frames: payload bytes accumulate and are cut every 960 bytes; `seq` counts frames from the stream start (one per 5 ms; a gap in the server's PTS advances `seq` by the gap). `seq` then stands for time exactly as for SPEC-39.
- Aimed delay: 40 ms typical (the buffer's floor), growing to at most 150 ms on loss/jitter and shrinking back after 60 s of calm by the buffer's own rules and ±0.3 % speed control. Picture is never delayed or held for sound: at 60 fps the video path adds 17–33 ms (one or two frames), so A/V skew stays within ~60 ms normally; under trouble audio may lag up to ~135 ms and recovers without touching video. Starting sound after the picture begins refills the buffer from the first frame; a stream that never arrives leaves the picture and input untouched.
- Sound never writes back-pressure to video or input (separate QUIC stream, independent tasks; video `Pace`/receipts unchanged).
- A lost or late packet costs at most one 5 ms frame concealed by the shared buffer (a click), never a pause or restart. Stream end, refusal or a dead phone ends only sound; Mirror keeps its picture and control. On the PC side the audio task is cancel-on-drop and the JitterBuffer is cleared when the stream ends.

### 3.3 The three ways and permissions (checked on the phone, every session)

| Way | Who may | Question on the phone | Notice while sound goes |
|---|---|---|---|
| Mirror through helper | This PC has **May control this phone** (as today) | None (as today) | The mirror notice names the PC (text says sound too) with **Stop** |
| Show screen through helper | No control right needed | Per session, the existing screen question; its text now says the screen **and sound** are sent | Mirror notice "Screen and sound sent to NAME", **Stop** |
| Audio only | Per PC, **May send this phone's sound to this PC** (new right under Allowed on the PC's page, **off by default**) | Once per start while the right is off: "Send the sound of this phone to NAME?" **Allow**/**Decline** (65 s), like SPEC-48's sound request | Own ongoing public notice "Sound sent to NAME" with **Stop** |

- Re-read on the phone at every request and every stream: turning **May send this phone's sound to this PC** off ends that PC's sound (Audio only) at once and refuses its retries; turning **May control this phone** off ends that PC's mirror session (and its sound) as today. Show screen's sound ends with its Stop or session end.
- **Stop** ends the sound (Mirror: ends the session as Stop does today) and adds the PC to a refused set: that PC's automatic retries (`retry = true`) answer `NotAllowed` until its user asks again manually (`retry = false`, i.e. presses Start again). Same rule as SPEC-42 §4.4 / SPEC-45 §4.5.
- The phone's server uses `audio=true` only when the request asked for sound and the stored setting allows it; otherwise `audio=false` exactly as today. For Audio only the helper starts the server with `video=false, audio=true, control=false`.

### 3.4 Mutual exclusion (both orders, tested)

- **PC, PC sound vs phone sound:** starting any phone sound (Mirror with sound, Show screen with sound, Audio only) while **PC sound on this phone** (SPEC-48) is asking/live/lost is refused, naming it; starting PC sound is refused while any phone sound is active or asking. Extends `check_pc_sound_vs_phone_audio` and its callers to the new helper sessions.
- **PC, two sources of one phone's sound:** only one of `adb` audio-only, `adb` mirror with sound, helper Mirror/Show screen with sound, helper Audio only may run per phone. The second start is refused naming the running one, in both orders.
- **Phone:** the outgoing sound session (Audio only or helper mirror with sound) and PC sound played on this phone (SPEC-48 `SoundSession`) exclude each other in both orders: the later request gets `Busy`. Only one outgoing sound session per phone: another PC gets `Busy`.

### 3.5 Phone side

- All new phone code is behind `BuildConfig.HELPER` (`Control.sound` is false without it); no helper build asks for nothing new and offers nothing.
- The helper's fixed command list gains one fixed word with no free text to open the running mirror's audio socket, and one for an audio-only server (`audio only` parameters fixed, no shell line). The helper's existing mirror session owns the audio socket (second server connection), deletes/cleans it with the session; the Companion pipes it to the attached `PhoneSound` request(s) only for the owning PC.
- Audio only holds a partial wake lock and Wi-Fi lock like SPEC-48's PC sound; it does not wake or light the screen and works while the phone is locked. The mirror's existing dim-screen lock is unchanged.
- No audio content in logs: counts, states and result codes only. The Kotlin forwarder never prints payload or size beyond counts.

### 3.6 PC side

- **Output in one place:** extract the default-endpoint playback loop of `kvm/audio.rs` into one render-output helper (default render device, follows a change of default output by polling as today, rate adjustment with step fallback, pro-audio priority) used by both SPEC-39 playback and phone sound; a later SPEC-49 device plugs into the same chooser. Phone sound uses its own `JitterBuffer` instance (not shared with SPEC-39) and does not touch the linked-PC speaker mute.
- **Commands and state:** `phone_sound_start(device_id)` (Audio only), `phone_sound_stop(device_id)`, `phone_sound_state(device_id)` with `idle | asking | live | lost | ended`, plus `PhoneSoundEnd` to stop. Mirror/Show screen with sound attach after their stream is live and detach when it ends, without ending video. Retries `[2, 5, 10, 20] s` up to 55 s with `retry = true` (no new question), PC sleep ends (the 5 s awake note and wall clock check of SPEC-48).
- **Devices page, phone list, command palette:** one pure rule in `deviceOffers` adds `audio` for a Companion-only phone when `companion.control?.sound` is true; same rule for the card, the list button and the palette's modes, with a test per row. Mirror through helper's copy drops "No sound" (now "No recording this way."); Flex keeps "No sound and no recording this way." (Flex sound is not in this spec); older phones without `sound` keep the old line, which is then true again.
- **Android limits shown:** from the phone's Overview Android version and the `sound` capability, the card and the Show screen window show: Android 10 and lower: "Sound needs Android 11 or newer. The picture still comes."; Android 11: "Android 11 needs the phone unlocked when sound starts."; if the server answers code 0 mid-start: sound state ends with "No sound on this phone. The picture still comes." and the picture keeps coming.
- **Settings followed (fixed point 3):** `noAudio` off = no sound on Mirror/Show screen through the helper, same stored setting as `adb`. `audioBuffer`: **cannot** set the shared `JitterBuffer`'s target without changing its tuning (another worker's file) — the buffer stays adaptive 40–150 ms; named here as not followed (on Wi-Fi `adb` Auto is 150 ms, ours converges to what the link needs). "Phone stays audible": no such stored setting exists today, so nothing to follow; phone speakers are silent while sound is sent, as `adb`'s default source does.
- Sound over `adb` is untouched; sharing only the new output helper and the existing `JitterBuffer`/frame codecs.

### 3.7 Edge cases (each has a test)

| Case | Result |
|---|---|
| A call on the phone | Session stays; capture keeps running (at worst silence); no phone focus request; sound resumes after the call. Picture and input unaffected. |
| Headphones in or out | Route change only: a short gap is concealed by the buffer; no session end, no restart; sound continues on the new route. |
| Phone locks | Audio only keeps working locked (wake lock only, no bright lock). Mirror keeps its existing dim-screen lock. Locking never ends Audio only. |
| PC sleeps | Sound ends at once after wake (wall-clock gap ≥ 55 s), no retry, state `ended` naming sleep/loss; phone cleans up within its 60 s wait; no PC speakers were muted. |
| Wi-Fi gone and back | Phone keeps the session 60 s; PC retries 2/5/10/20 s up to 55 s with `retry = true`; on return the buffer clears and refills; past 55 s both end cleanly and notices go. |
| Sound starts after picture | Picture and input run; buffer fills from the first audio frame; sound joins late without stalling video. |
| Sound never comes (code 0 / no frames) | Picture keeps coming; after the answer's disabled code or a 3 s no-frame start timeout the sound state ends with the "No sound" text; Mirror stays live. |
| Two PCs ask for sound | One session; the other gets `Busy`. |
| Permission off during session | Sound ends at once on the PC ("Stopped on the phone."); Mirror keeps its picture and input; retries refused. |

## 4. Not in this spec

Recording on the PC, the phone's microphone, Flex sound, a separate Windows output device (SPEC-49), Show screen sound through Android's own projection (§7), Mac/Linux playback (default output helper is Windows; other platforms compile and report unsupported).

## 5. Privacy and security

Sound is sent only to a paired PC on the existing encrypted link; permissions are checked on the phone per session; an ongoing public notice names the PC and has Stop; turning a right off ends sound at once. No audio content, sizes per packet or PCM bytes in logs or state; logs hold counts, states and result codes only.

## 6. Tests (must exist)

- Shared buffer behaviour through the new PC feed, virtual time: 1 % loss, 90 ms bursts, clock 100 ppm off for two hours (fails on a naive path first).
- Every row of fixed points 1, 6 and 8: permissions per way (who may, question, turn off during session), mutual exclusion in both orders (PC sound vs phone sound; two phone-sound sources; phone-side Busy), and all edge cases of §3.7.
- Stop and the retry after it; two PCs; older peers both ways (wire JSON omits new fields when false / is ignored by old readers); sound starts after picture; sound never comes; no sound content in logs (Debug hides payloads; log lines contain no PCM).
- Settings mapping (`noAudio` followed; `audioBuffer` documented as adaptive) and the Devices/list/palette `audio` rule with a row test each; Android-version note rule (10, 11, 12+).
- Phone side behind `BuildConfig.HELPER`: flag off offers/sends nothing.

## 7. Show screen without the helper (documented only, not built before approval)

Android's own screen consent (`MediaProjection`, SPEC-43, Android 10+) can also capture app audio with `AudioPlaybackCaptureConfiguration` (API 29+): it needs the `RECORD_AUDIO` runtime permission (or Android's capture policy) and sends sound only of apps that allow playback capture (apps and their SDK can opt out, even targeting Android 10+); it cannot capture voice calls or alarm streams, and only `USAGE_MEDIA`/`GAME`/`UNKNOWN` audio; it needs the screen consent per session and works while the app's own recording is active. Limits: partial sound, an extra runtime permission the Companion does not ask for today, and behavior that differs per app and phone maker. Not built in this spec; Show screen without the helper sends no sound and its question does not promise it.

## 8. Plan (after approval)

1. **Phone side** (`feat(companion): ... (SPEC-50)`): helper server args `audio`/`raw`, audio socket and fixed helper word, audio-only server; `Control.sound`; screen session sound flag, question text, notice, Stop/refused set, permission `mayHearSound` with PC screen row; mutual exclusion with `SoundSession`; Kotlin pure-rule tests behind the helper flag.
2. **PC side** (`feat(companion): ... (SPEC-50)`): `FromPc::Mirror.sound`, `PhoneSound`/`PhoneSoundEnd`, `Control.sound` reading; `phone_sound.rs` (server audio parser to `JitterBuffer` frames, session/retry/stop, mutual exclusion); shared output helper; Devices card/list/palette rule and copy; Tauri commands; TS and Rust tests.

Commits: this spec, then one per side. Files of another worker (`JitterBuffer` tuning, `ModeSettingsPanel.tsx`, `PhoneMirroringSection.tsx`) are not touched.
