# SPEC-48: PC sound on the phone

Status: Approved (2026-12-29), not in a release. In v2 (QUEUE item 19c). Extends SPEC-35 and [SPEC-39](SPEC-39-audio-bridge-without-dropouts.md).

## 1. Problem

A user who wants to hear their PC's sound on their phone has no way to send it over the Companion link: `SPEC-25b` (`SPEC-39`) bridges audio between two PCs, and `SPEC-34` sends phone audio to the PC over `adb`.

## 2. Goal

The phone plays what the PC plays over the Companion link, without `adb` and without the phone helper. The user starts and stops it from a **PC sound on this phone** card on the Devices page, or taps **Stop** in the phone's notification. While it plays, the PC's own speakers are silent unless **Also play on this PC** is on; their prior mute state is always restored, including after a crash.

**Expected delay & bridge exclusion:** `40` to `150` ms in `JitterBuffer` plus capture, network, and Android device output latency. Sound that this PC plays from a linked PC via `SPEC-39` comes from AnyLeap itself and is not sent on.

**Not in this spec:** the phone's microphone, the phone's sound on the PC, and a separate output device in Windows' Sound settings. The capture side takes its source as a parameter (`SystemExceptSelf` or a named device) so a later spec can pass another device.

## 3. What Android requires

From Android's documentation (`targetSdk` 37 in `android-companion`):

| Topic | Requirement & Android 14–17 behavior | Source |
|---|---|---|
| Foreground service type & permission | Declare `FOREGROUND_SERVICE` and normal permission `FOREGROUND_SERVICE_MEDIA_PLAYBACK`; service uses `android:foregroundServiceType="mediaPlayback"` and `ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK`. | Android Developers — *Foreground service types: Media playback* (`developer.android.com/develop/background-work/services/fgs/service-types`) |
| Starting playback from running `LinkService` in background (Android 14–17) | An already-running `connectedDevice` foreground service (`LinkService`) is **not** an exemption to start a separate `mediaPlayback` service from the background (`ForegroundServiceStartNotAllowedException`). On Android 15+, `BOOT_COMPLETED` cannot launch a `mediaPlayback` service. On Android 17 (API 37, **Background audio hardening**), background playback, `requestAudioFocus()`, and volume APIs require a visible activity or a running foreground service with **while-in-use (WIU)** capabilities (started while visible or from a user action such as a notification tap); without WIU, playback fails silently and `requestAudioFocus()` returns `AUDIOFOCUS_REQUEST_FAILED`. | Android Developers — *Restrictions on starting a foreground service from the background* (`developer.android.com/develop/background-work/services/fgs/restrictions-bg-start`); *Background audio hardening* (`developer.android.com/about/versions/17/behavior-changes-all`) |
| Audio focus rules | Build `AudioFocusRequest(AUDIOFOCUS_GAIN)` with `AudioAttributes` (`USAGE_MEDIA`, `CONTENT_TYPE_MUSIC`) and `setAcceptsDelayedFocusGain(true)`. `AUDIOFOCUS_LOSS_TRANSIENT` (e.g. a phone call) pauses playback and resumes on `AUDIOFOCUS_GAIN`. `AUDIOFOCUS_LOSS` (another app takes sound) ends playback without auto-resuming. Android 12+ ducks automatically on `AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK`. | Android Developers — *Manage audio focus* (`developer.android.com/media/optimize/audio-focus`) |

**From documentation only (not tried on a device):** changing the running service's foreground type (`connectedDevice` → `connectedDevice|mediaPlayback`), audio focus after a start at boot (`BOOT_COMPLETED`), and Android 17 behavior.

**Design consequence:** playback runs inside `LinkService` (`connectedDevice|mediaPlayback`), which starts as `connectedDevice` only (including at boot) and promotes itself with `FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK` when playback runs (falling back to keeping `connectedDevice` if promoted type is refused). If `requestAudioFocus()` returns `AUDIOFOCUS_REQUEST_FAILED`, the phone fails cleanly (or asks for a tap) rather than playing silent frames.

## 4. Design

```text
PC: capture (except AnyLeap + children) ─► PauseClock ─► 200 ms cap ─► [seq:4][len:2][PCM 960B]
Phone: LinkService ─► JitterBuffer (anyleap-proto) ─► AudioTrack (USAGE_MEDIA, media volume)
```

### 4.1 Wire (protocol 13, `PC_SOUND_PROTO`)
- `PHONE_PROTO_VERSION = 13`; `PC_SOUND_PROTO = 13`. Older Companions (`proto < 13`) receive no PC sound requests and show `"Update the Companion on the phone."`
- `FromPc::PcSound { sample_rate, channels, frame_ms, retry }` (`48_000`, `2`, `5`; `retry` omitted when false):
  - Answered with `TransferAnswer::Bytes { size: None, mime: "audio/pcm" }`, `NotAllowed` (declined, blocked, or post-Stop retry), `Busy` (another PC active), or `Failed`.
  - PC streams `[seq: u32 BE][len: u16 BE][pcm: 960 bytes]` (48 kHz, stereo, 16-bit LE, 5 ms) on its `SendStream`. Silence is omitted; `PauseClock` advances `seq` in 5 ms steps. PC buffers at most **200 ms** (40 frames) awaiting send: beyond that it drops the oldest whole frames and advances `seq` by the dropped count.
  - Phone keeps its `SendStream` open and calls `finish()` on a clean Stop (phone **Stop**, permission off, or `AUDIOFOCUS_LOSS`), distinguishing Stop from Wi-Fi loss.
- `FromPc::PcSoundEnd {}`: PC stopped or exited; answered with `Saved` (1 s timeout).

### 4.2 Shared buffer (`crates/anyleap-proto`)
- Move `JitterBuffer`, `Stats`, `next_rate`, `PauseClock`, and audio constants into `crates/anyleap-proto/src/audio.rs` so `SPEC-39` and PC sound share one implementation. Expose a UniFFI receiver (`PcSoundPlayer`) for Android's playback thread.

### 4.3 The PC
- **Capture & no circular fallback:** `CaptureSource::SystemExceptSelf` uses WASAPI process loopback (`PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE` on AnyLeap's PID) so AnyLeap and child processes (`scrcpy`) never loop back. `CaptureSource::Device(id)` opens a named render device for future reuse. Unlike `SPEC-39`, PC sound **never** falls back to endpoint loopback: if process loopback is unavailable, start fails with a clear error; if only speaker muting fails, sound plays with PC speakers on and the card states so.
- **One shared speaker mute:** `SPEC-39` bridge and PC sound share one speaker-mute owner (`SpeakerMute`) with the set of active holders and one marker file (`audio_mute_marker.json`, backward-compatible with pre-update markers lacking `holders`). The first holder stores the prior mute state and mutes; the last holder restores it (on Stop, **Also play on this PC** on, drop/sleep, exit, and crash recovery). If the default output changes while playing (e.g. headphones plugged in), the old device's prior state is restored and the new default device is muted. If the user unmutes by hand while playing, speakers stay unmuted until the next start.
- **Mutual exclusion with phone sound:** if AnyLeap already plays this phone's sound (`audio-only` or a mirror with sound), starting PC sound is refused naming which session to stop; conversely, starting `audio-only` or a mirror with sound for this phone is refused while PC sound runs for it.
- **Devices card & retries:** **PC sound on this phone** appears when Companion is connected (with or without `adb`), with Start/Stop, **Also play on this PC** toggle, and status. A lost stream retries after `[2, 5, 10, 20]` s up to 55 s with `retry = true`; sleep or longer outages end and keep speakers restored.

### 4.4 The phone
- **Per-PC rule:** `PairedPc.mayPlaySound` defaults to `false`, editable under **Allowed** as **May play sound here**.
- **First start vs later starts:** when `mayPlaySound` is `false` and `retry == false`, show `"Sound request from NAME"` (**Allow** / **Decline**, 65 s timeout); **Allow** sets `mayPlaySound = true` and starts. When `mayPlaySound` is `true`, playback starts without asking. Retries (`retry == true`) never ask.
- **Notification, locks & Stop:** hold CPU (`PARTIAL_WAKE_LOCK`) and Wi-Fi (`WIFI_MODE_FULL_HIGH_PERF`) locks as long as sound is expected (playing and 60 s reconnect wait), releasing both while a call pauses playback. Show a public ongoing notification (`VISIBILITY_PUBLIC`) with **Stop**. Tapping **Stop** or turning off **May play sound here** closes the stream cleanly and refuses that PC's retries until a manual start.
- **Lock screen, volume & calls:** `AudioTrack` (`USAGE_MEDIA`) plays through `LinkService` with the phone's media volume while locked. `AUDIOFOCUS_LOSS_TRANSIENT` pauses `AudioTrack`, releases the locks, and discards arriving frames while keeping the session open, resuming on `AUDIOFOCUS_GAIN` with a cleared `JitterBuffer`. `AUDIOFOCUS_LOSS` ends the session cleanly so the PC restores its speakers.

## 5. Privacy and security

No audio content is stored or logged; logs hold states, counts, and result codes only. Only a paired PC allowed by **May play sound here** can play audio, with an ongoing **Stop** notification shown.

## 6. Tests

- **Shared `JitterBuffer` (`anyleap-proto`):** 1% loss, reordering, 90 ms bursts, pauses (60 / 300 / 2,000 ms), clock drift (±100 ppm / 2 h), `seq` wrap-around (`SPEC-39` numbers unchanged); PC 200 ms backlog drop with slow receiver.
- **Speaker mute & exclusion:** both start orders and both stop orders for `SPEC-39` + PC sound; crash recovery with 1 holder, 2 holders, and legacy marker; default-device switch and manual unmute; mutual exclusion both ways with phone audio-only/mirror.
- **Protocol & session:** older peer both ways; PC without permission; second PC (`Busy`); Stop on PC or phone (and post-Stop retry refused); Wi-Fi gone and back; PC sleeps past retry window; call (`AUDIOFOCUS_LOSS_TRANSIENT` pause/resume and `AUDIOFOCUS_LOSS` end); speakers put back after abort.
