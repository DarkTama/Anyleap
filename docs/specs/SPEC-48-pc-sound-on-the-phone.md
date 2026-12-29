# SPEC-48: PC sound on the phone

Status: Proposed (2026-12-29). In v2 (QUEUE item 19c). Extends SPEC-35 and [SPEC-39](SPEC-39-audio-bridge-without-dropouts.md).

## 1. Problem

A user who wants to hear their PC's sound on their phone has no way to send it over the Companion link: `SPEC-25b` (`SPEC-39`) bridges audio between two PCs, and `SPEC-34` sends phone audio to the PC over `adb`.

## 2. Goal

The phone plays what the PC plays over the Companion link, without `adb` and without the phone helper. The user starts and stops it from a **PC sound on this phone** card on the Devices page, or taps **Stop** in the phone's notification. While it plays, the PC's own speakers are silent unless **Also play on this PC** is on; their prior mute state is always restored, including after a crash.

**Not in this spec:** the phone's microphone, the phone's sound on the PC, and a separate output device in Windows' Sound settings. The capture side takes its source as a parameter (`SystemExceptSelf` or a named device) so a later spec can pass another device.

## 3. What Android requires

From Android's documentation (`targetSdk` 37 in `android-companion`):

| Topic | Requirement & Android 14–17 behavior | Source |
|---|---|---|
| Foreground service type & permission | Declare `FOREGROUND_SERVICE` and normal permission `FOREGROUND_SERVICE_MEDIA_PLAYBACK`; service uses `android:foregroundServiceType="mediaPlayback"` and `ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK`. | Android Developers — *Foreground service types: Media playback* (`developer.android.com/develop/background-work/services/fgs/service-types`) |
| Starting playback from running `LinkService` in background (Android 14–17) | An already-running `connectedDevice` foreground service (`LinkService`) is **not** an exemption to start a separate `mediaPlayback` service from the background (`ForegroundServiceStartNotAllowedException`). On Android 15+, `BOOT_COMPLETED` cannot launch a `mediaPlayback` service. On Android 17 (API 37, **Background audio hardening**), background playback, `requestAudioFocus()`, and volume APIs require a visible activity or a running foreground service with **while-in-use (WIU)** capabilities (started while visible or from a user action such as a notification tap); without WIU, playback fails silently and `requestAudioFocus()` returns `AUDIOFOCUS_REQUEST_FAILED`. | Android Developers — *Restrictions on starting a foreground service from the background* (`developer.android.com/develop/background-work/services/fgs/restrictions-bg-start`); *Background audio hardening* (`developer.android.com/about/versions/17/behavior-changes-all`) |
| Audio focus rules | Build `AudioFocusRequest(AUDIOFOCUS_GAIN)` with `AudioAttributes` (`USAGE_MEDIA`, `CONTENT_TYPE_MUSIC`) and `setAcceptsDelayedFocusGain(true)`. `AUDIOFOCUS_LOSS_TRANSIENT` (e.g. a phone call) pauses playback and resumes on `AUDIOFOCUS_GAIN`. `AUDIOFOCUS_LOSS` (another app takes sound) pauses/ends playback without auto-resuming. Android 12+ ducks automatically on `AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK`. | Android Developers — *Manage audio focus* (`developer.android.com/media/optimize/audio-focus`) |

**Design consequence:** playback runs inside the already-running `LinkService` (manifest type `connectedDevice|mediaPlayback`). `LinkService` starts as `connectedDevice` only (including at boot) and promotes itself with `FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK` when playback runs (wrapped safely if a boot-started process restricts type promotion, keeping `connectedDevice`). When `requestAudioFocus()` fails with `AUDIOFOCUS_REQUEST_FAILED` on Android 17 because `LinkService` started at boot without WIU, the phone asks with a tap notification (whose tap grants WIU) or fails cleanly rather than playing silent frames.

## 4. Design

```text
PC: capture (except AnyLeap + children) ─► PauseClock ─► [seq:4][len:2][PCM 960B] ─► QUIC stream
Phone: LinkService ─► JitterBuffer (anyleap-proto) ─► AudioTrack (USAGE_MEDIA, media volume)
```

### 4.1 Wire (protocol 13, `PC_SOUND_PROTO`)
- `PHONE_PROTO_VERSION` becomes `13`; `PC_SOUND_PROTO = 13`. An older Companion (`proto < 13`) is never sent PC sound requests and its card shows `"Update the Companion on the phone."`
- `FromPc::PcSound { sample_rate, channels, frame_ms, retry }` (`sample_rate = 48_000`, `channels = 2`, `frame_ms = 5`; `retry` omitted when false):
  - Answered with `TransferAnswer::Bytes { size: None, mime: "audio/pcm" }` on accept, `NotAllowed` (declined, blocked, or post-Stop retry), `Busy` (another PC active), or `Failed`.
  - After the answer frame, the PC streams audio frames `[seq: u32 BE][len: u16 BE][pcm: 960 bytes]` (48 kHz, stereo, 16-bit LE, 5 ms) on its `SendStream`. Silence is omitted; `PauseClock` advances `seq` across pauses in 5 ms steps.
  - Phone keeps its `SendStream` open while playing and calls `finish()` on a clean Stop (phone **Stop**, permission revoked, or `AUDIOFOCUS_LOSS`), letting the PC distinguish intentional Stop from Wi-Fi loss.
- `FromPc::PcSoundEnd {}`: user stopped or PC exited; answered with `Saved` (best effort, 1 s timeout).

### 4.2 Shared buffer (`crates/anyleap-proto`)
- Move `JitterBuffer`, `Stats`, `next_rate`, `PauseClock`, and the audio constants (`48_000` Hz, `2` channels, `5` ms, `960` bytes) from `src-tauri/src/kvm/` into `crates/anyleap-proto/src/audio.rs` so both KVM (`SPEC-39`) and PC sound share the single implementation.
- Expose a UniFFI receiver handle (`PcSoundPlayer`) that reads frames into `JitterBuffer` and lets Android's playback thread pop 5 ms frames, query `speed()`, and report device rate-adjustment support (`step_mode` fallback).

### 4.3 The PC
- **Capture & loop prevention:** `CaptureSource::SystemExceptSelf` uses WASAPI process loopback (`PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE` on AnyLeap's PID) so phone sound played by AnyLeap or its child processes (`scrcpy`) never loops back. `CaptureSource::Device(id)` opens a named render device for future reuse.
- **Speaker mute & crash safety:** while streaming with **Also play on this PC** off, mute the default render endpoint using `decide_apply_mute` and persist `pc_sound_mute_marker.json` first. Restore the prior mute state on Stop, **Also play on this PC** toggled on, Wi-Fi loss/retry drop, sleep, stream end, app exit, and next startup crash-marker recovery.
- **Devices card & retries:** **PC sound on this phone** appears on the Devices page when the Companion is connected (with or without `adb`), with Start/Stop, **Also play on this PC** toggle, and live status (`asking`, `live`, `reconnecting`, `paused`, `ended`). A lost stream retries after `[2, 5, 10, 20]` s up to 55 s with `retry = true`; sleep or longer outages stop and keep speakers restored.

### 4.4 The phone
- **Per-PC rule:** `PairedPc.mayPlaySound` defaults to `false`, editable under **Allowed** as **May play sound here** on the PC's page.
- **First start vs later starts:** when `mayPlaySound` is `false` and `retry == false`, show a high-priority notification `"Sound request from NAME"` (**Allow** / **Decline**, 65 s timeout); tapping **Allow** sets `mayPlaySound = true` and starts playback. When `mayPlaySound` is `true`, playback starts without asking. Retries (`retry == true`) never ask.
- **Notification & Stop:** while playing (or waiting up to 60 s after a broken stream), show a public ongoing notification (`VISIBILITY_PUBLIC`) with **Stop**. Tapping **Stop** or turning off **May play sound here** closes the stream cleanly and refuses that PC's `retry = true` requests until a manual start (`retry = false`) arrives.
- **Lock screen, volume & calls:** playback uses `AudioTrack` (`USAGE_MEDIA`), controlled by the phone's media volume and kept alive with the screen locked via `LinkService` + a partial wake lock only during the 60 s reconnect wait. `AUDIOFOCUS_LOSS_TRANSIENT` (call) pauses `AudioTrack` and discards arriving frames while keeping the session open, resuming on `AUDIOFOCUS_GAIN` with a cleared `JitterBuffer`. `AUDIOFOCUS_LOSS` ends the session cleanly so the PC restores its speakers.

## 5. Privacy and security

No audio content is stored or logged; logs record states, counts, and result codes only. Only a paired PC explicitly allowed by **May play sound here** can play audio, and only while the phone's ongoing notification with **Stop** is shown.

## 6. Tests

- **Shared `JitterBuffer` (`anyleap-proto`):** loss (1%), reordering, 90 ms bursts, pauses (60 / 300 / 2,000 ms), clock drift (±100 ppm / 2 h), and `seq` wrap-around with the exact `SPEC-39` simulation numbers unchanged.
- **Protocol & compatibility:** older peer both ways (`proto < 13` PC never sends `PcSound`; `proto < 13` phone gets "Update the Companion").
- **Session & lifecycle:** PC without permission (asks once, Allow persists, Decline refuses); second PC gets `Busy`; Stop on PC or phone (and post-Stop retry refused); Wi-Fi gone and back (retries within 55 s without re-asking); PC sleeps past retry deadline; call during playback (`AUDIOFOCUS_LOSS_TRANSIENT` pauses and `AUDIOFOCUS_GAIN` resumes; `AUDIOFOCUS_LOSS` stops cleanly); speakers put back after abort and crash marker recovery.
