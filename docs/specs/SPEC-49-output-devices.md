# SPEC-49: Windows virtual output devices via Synchronous Audio Router

Status: Settled (2026-12-29). In v2 (QUEUE item 19d). Builds on [SPEC-48](SPEC-48-pc-sound-on-the-phone.md), [SPEC-25b](SPEC-25b-audio-and-media-keys.md) and [SPEC-39](SPEC-39-audio-bridge-without-dropouts.md).

## 1. Problem

Windows' Sound settings, the per-app volume mixer and default-output selection only know real audio endpoints. Today **PC sound on this phone** (SPEC-48) captures the whole PC mix and mutes the physical speakers, and the KVM audio bridge (SPEC-25b/SPEC-39) captures the whole Linked PC mix. A program cannot pick the phone or the Main PC as an output, and Windows cannot route one app there.

## 2. Goal (classic scenario)

Use **Synchronous Audio Router (SAR) 0.14.0** (MIT kernel driver, WHCP Microsoft-signed, no company licence) as a host-managed virtual audio driver. AnyLeap is the user-mode host that creates and removes render endpoints on demand; it never ships or installs the driver here (the user installs the official signed package). Two entries:

- **Path A - Phone virtual output (`<Phone name>`) for PC-to-Phone sound:** with SAR installed and accessible, **PC sound on this phone** creates a Windows playback device named after the phone and streams what Windows plays to it over the existing SPEC-48 path. The PC's physical speakers are **never muted**. The user can pick the phone device in Windows Sound or Volume Mixer to send only selected apps to the phone. Optionally **Also play on this PC** replays the same frames to the physical speakers with a **110 ms** delay (phone jitter cushion 100 ms + Wi-Fi half-RTT) so PC and phone stay in sync.
- **Path B - Main PC virtual output (`<Main PC name>`) on the Linked PC for the KVM audio bridge:** opt-in setting **Show Main PC as a Windows output device** (default off). With SAR installed, while the bridge runs the Linked PC creates a Windows playback device named after the Main PC and feeds its 5 ms frames into the existing KVM audio datagram sender, without muting the Linked PC's physical speakers.

Fallback: when SAR is absent or not accessible (or the user selects **All PC sound** on Path A, or the Path B toggle is off), the existing WASAPI loopback capture and `SpeakerMuteState` path is used unchanged. The UI keeps working with no driver installed and adds a one-line note that the optional driver enables a Windows output device.

**Not in this spec:** installing or bundling the driver binary, more than one phone entry, the phone's microphone, auto-routing of apps, macOS or Linux, `adb`.

## 3. Verified SAR 0.14.0 behaviour (this laptop, 2026-12-29)

Measured with the throwaway MIT host (not committed), from `driver/docs/behavior.md`:

| Fact | Result |
|---|---|
| Control interface access for a non-elevated process | `CreateFileW` read/write on `\\?\...#{C16E8D6C-C4CC-4C76-B11C-79B8414EA968}\{0EB287D4-6C04-4926-AE19-3C066A4C3F3A}` succeeds; no administrator needed. |
| Creating a render endpoint | 48 kHz, 16-bit stereo, period 480 frames (10 ms), minimum 2 periods: appears in Windows after ~770 ms (polled every 50 ms). Same `sar-id` reuses the same Windows endpoint. |
| Streaming | 0 gaps, 0 jumps, ~12-15 ms from first written frame to host read; no ASIO card or external clock needed (the host's QPC period clock is the clock). |
| Teardown | Endpoint leaves the active list ~14-220 ms after the control handle closes (stop exit or crash); no process hangs. |
| Default output side effect | **Every time a SAR endpoint appears** (even with the same `sar-id`), Windows switches Default render (`console`, `multimedia`, `communications`) to the new endpoint. |
| Friendly name cache | Windows caches the friendly name per `sar-id`: changing only the name with the same `sar-id` keeps the old displayed name. A different name needs a different `sar-id` (`AnyLeap-Phone-<id>` / `AnyLeap-PC-<id>`). |
| Endpoint removal | Closing the control handle withdraws the endpoint; Windows picks another active default, so nothing is swallowed silently. |

Consequence that drives the design: **snapshot the previous default render endpoint IDs before creating a SAR endpoint and restore them immediately after the SAR endpoint appears** via the undocumented `IPolicyConfig::SetDefaultEndpoint` COM call, best effort. If that call is unavailable, log once (state/result code only) and continue without failing the session. Only a user choice of **Switch default output** (not exposed in this scope) skips the restore.

## 4. SAR host client (`src-tauri/src/sar/`)

Windows-gated (`#[cfg(windows)]`); pure protocol logic compiles on every platform and non-Windows builds get stubs that compile with zero warnings.

- `probe() -> SarStatus { installed, accessible }`: finds the control interface class (`CM_Get_Device_Interface_ListW`, path ends with the reference string), then tries to open it read/write and closes it. Never panics; never logs paths, audio or personal data.
- `run_endpoint(EndpointRequest, stop) -> Result<(), String>`: the safe host. Opens one control handle per endpoint (closing it withdraws the endpoint), sets the buffer layout (1 MiB audio area of 16 cells, period 480 frames x 2 bytes, 48 kHz, 16-bit, min 2 periods; 20-byte request), creates the playback endpoint (type 2, index 0, stereo; 268-byte request with 63-UTF-16-unit `id` and `name`), checks the 16-byte layout reply (`registerBase` = rounded buffer size, `actualSize` = `registerBase` + 64 KiB, 64 KiB-aligned `virtualAddress`, `VirtualQuery` read/write), and runs the QPC period clock loop (high-resolution waitable timer, MMCSS "Pro Audio", at most 4 caught-up periods per wake). Every register record field is bounds-checked (channels 1-2, frame-aligned size, cell-aligned offset inside the audio area, position, period <= size), the `generation` counter is re-read after copying and a changed value discards the period. Only `positionRegister` is written back; the client notification event is signalled at the end of the buffer (and the middle when `notificationCount == 2`). Each 10 ms period is split into two 960-byte (5 ms) stereo 16-bit LE PCM chunks passed to a callback. No audio bytes are logged.
- Endpoint identity and names: `AnyLeap-Phone-<sanitised device_id>` / `AnyLeap-PC-<sanitised key>` (ASCII alphanumeric, `-`, `_`; at most 63 UTF-16 units); display name is the phone's or Main PC's name, controls replaced by spaces, trimmed, at most 63 UTF-16 units, never empty.
- Default protection: `audio::defaults()` snapshots `console/multimedia/communications`; after the endpoint appears in Windows (matched by SAR id property, else description among new endpoints, 5 s timeout), `restore_defaults()` calls `IPolicyConfig::SetDefaultEndpoint` for each role whose current default differs from the snapshot. Repeated at teardown. Pure `defaults_to_restore(snapshot, current, switch_default)` carries the logic and its tests.
- Local replay (Path A "Also play on this PC"): pure `SyncDelay` ring of 5 ms frames with `SYNC_DELAY_MS = 110` (= 22 frames). Captured frames pass through it and the delayed frames are written to the snapshotted physical default render endpoint on a small WASAPI shared-mode player thread (48 kHz stereo 16-bit, poll 5 ms). When the toggle is off, frames are not queued and the delay is cleared.
- Tauri command `get_sar_status()` (registered in `lib.rs`; not a `phone_*` command, so the `NOT_SERVED` guard is untouched).

## 5. Integration

### 5.1 Path A - PC sound on this phone (`phone_link/sound.rs`)

`pc_sound_start(device_id, also_play_on_pc, mode?)`, `mode: "virtual" | "all_pc"`:
- `resolve_pc_sound_mode(mode, probe())`: explicit `all_pc` -> all-PC loopback; explicit `virtual` needs `installed && accessible`, otherwise falls back to all-PC; omitted -> virtual when usable, else all-PC.
- Virtual mode: `PcSounds` records `mode` in `PcSoundState`; `run` creates the SAR endpoint named after the phone (`AnyLeap-Phone-<device_id>`), streams every 5 ms chunk into `SoundQueue` (seq increments, same SPEC-48 `send_sound`/`PcSound` wire, 200 ms cap unchanged), reports `pc_speakers: "unmuted"` and never acquires `SpeakerMuteState`. `also_play_on_pc` toggles the local replay flag live (`pc_sound_set_also_play_on_pc`).
- All-PC mode: unchanged `SystemExceptSelf` capture with mute/also-play behavior.

### 5.2 Path B - KVM audio bridge on the Linked PC (`kvm/audio.rs`)

New local setting `continuityAudioOutputDevice` (default `false`) in `KvmSettings` / `kvmDefaultSettings.json`, applied to `audio::set_output_device`. On `AudioStart` (the Linked PC side), when enabled **and** SAR is installed and accessible:
- create a SAR endpoint named after the Main PC (`AnyLeap-PC-<Main PC name>`), resolved from the linked peer name;
- convert each 5 ms chunk with `encode_audio_datagram(seq, pcm)` into the existing broadcast sender (`PauseClock` sequence numbering, 0x41 datagrams, adaptive `JitterBuffer` on the Main PC unchanged);
- never mute the Linked PC's speakers, emit `streaming`/level updates as before, and stop when the endpoint closes (`AudioStop`, disconnect, capture restart).
Otherwise the existing `run_loopback_capture` + mute path is untouched.

## 6. UI (Ink & Gold)

- **PC sound on this phone** card (`ReadyCards.tsx`):
  - SAR installed and accessible: selector **Output device** / **All PC sound** (disabled while a session runs) and note `Pick <Phone name> in Windows Sound or Volume Mixer to send specific apps to this phone.` In Output device mode with **Also play on this PC** checked, the hint says the PC plays the same sound about 110 ms later to stay in sync with the phone.
  - SAR absent or inaccessible: current behavior unchanged plus one muted line: `Installing the optional Synchronous Audio Router driver enables a dedicated Windows output device.` (when installed but not accessible: a short line that the Windows output device could not be reached).
- **Computers > Audio bridge** (Linked PC): toggle **Show Main PC as a Windows output device**, disabled with the same explanation when SAR is not installed. Wording names no third-party product other than the driver itself.

## 7. Privacy and security

No audio content, PCM bytes, device paths or personal data in logs; logs hold state and result codes only (`SAR_DEFAULT_RESTORE`, `AUDIO_CAPTURE_MODE`). The driver binary/MSI is never bundled in git. The host talks only to the local SAR control interface and opens it only after an explicit user start (PC sound or the audio bridge toggle). Endpoints belong to the running AnyLeap process and disappear when it exits or crashes (`behavior.md` §11). No registry edits, no files written for SAR.

## 8. Tests

- Pure Rust (`sar/proto.rs`): request layouts (20/16/268/16/28 bytes and offsets), UTF-16 field limits (1-63 units, no NUL), layout-reply geometry checks, record bounds (all bad fields, cell edge), position wrap and notification crossing, ring copy wrap, period clock drift-free over an hour and catch-up/skip, `SyncDelay` = 22 frames and FIFO order, endpoint id/name sanitising and 63-unit cap, default-restore selection (normal, already matching, partial, `switch_default`), PC sound mode fallback (present/absent, explicit `all_pc`/`virtual`, unknown) and Path B toggle resolve.
- Rust module tests: `PcSounds` state carries `mode`, virtual capture queue fallback tests (pure helpers), no mute holder in virtual mode (state `pc_speakers == "unmuted"`), existing SPEC-48 loopback tests untouched.
- Vitest: `ReadyCards` with SAR present shows the mode selector and "Pick <name>..." note, updated hint with "Also play on this PC", SAR absent shows the install note and no selector; `WindowsOutputToggle` enabled and disabled states; `usePcSound` sends the chosen mode.
- Not covered by unit tests (needs the real driver on Windows, build and smoke test only): endpoint appear/teardown timings, `IPolicyConfig` restore on real Windows audio, actual 110 ms audible sync.

## 9. Real-PC smoke test (after build)

Install SAR 0.14.0 (user), then: (1) start **PC sound on this phone** -> device `<Phone name>` appears, default returns to the previous speakers, pick it in Volume Mixer for one app, sound on phone with no speaker mute; (2) toggle **Also play on this PC** -> PC and phone in sync; (3) stop -> device disappears, defaults unchanged; (4) Linked PC toggle on, audio bridge on -> `<Main PC name>` appears, Linked PC speakers stay unmuted, Main PC plays it; (5) uninstall/disable SAR -> both paths fall back to all-PC loopback with no error.
