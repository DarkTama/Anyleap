# SPEC-51: The phone's microphone on the PC without `adb`

Status: Approved (2026-12-29), implemented, not in a release. Wave 2 of v2 (QUEUE item 19g). Builds on SPEC-42 (camera over the Companion), SPEC-48 and SPEC-50. `PHONE_PROTO_VERSION` becomes 15.

## 1. Problem and goal

A phone only the Companion reaches cannot be a microphone on the PC (SPEC-42 left it out). The phone's microphone should reach the PC over the Companion link, without `adb` and without the phone helper, and be usable by other apps on the PC.

**In this spec:** the Companion captures the phone's microphone with `AudioRecord` (`RECORD_AUDIO`), streams raw PCM over a dedicated QUIC stream on the paired link, and the PC renders it into one Windows **render output** the user chooses. On the default output the user hears the phone on the PC (Stereo Mix or endpoint loopback can capture it too). On a virtual audio cable's playback endpoint the phone becomes a Windows microphone input for any app through the cable's recording endpoint, with no driver from us; SPEC-49's device can join the same list later. The card states this plainly.

**Not in this spec:** our own virtual audio device (SPEC-49), recording to files, echo cancellation or noise suppression, choosing among the phone's microphones, and any change to SPEC-42's camera, SPEC-48's PC sound or SPEC-50's phone sound.

## 2. What Android requires

| Topic | Rule |
|---|---|
| `RECORD_AUDIO` | Dangerous runtime permission. Asked only when the user taps Allow for microphone sharing (a small permission screen), never at install or onboarding. Refused → `Failed`. |
| Foreground service | `FOREGROUND_SERVICE_MICROPHONE` and service type `microphone` (`MicService`, own service like `CameraService`). Ongoing public notification with **Stop** while live or waiting. |
| Starting from the background (Android 14+) | System refuses a microphone service start without a user action. When the right is on and the start is refused, the phone falls back to a one-tap "Allow microphone for NAME" notice for that start. |
| Calls and other apps | No audio focus request (do not interrupt music). During a call Android may silence or withhold the input; `AudioRecord` keeps reading/trying, the session stays open, silence flows, and sound returns after the call. |
| Headset | Android routes the input itself (Bluetooth/wired); no restart, at most a short gap concealed by the PC buffer. |
| Lock | Capture continues while locked; partial wake lock and high-performance Wi-Fi lock while live or waiting; no screen wake. |

## 3. Wire (protocol 15, `PHONE_MIC_PROTO = 15`)

- `PHONE_PROTO_VERSION = 15`; `PHONE_MIC_PROTO = 15`. Older peers, both ways: a PC receives nothing new from a Companion below 15; a Companion sends no mic request or field to a PC below 15 (`Control.mic` is omitted there); a new Companion still works with protocol ≤ 14 PCs as today.
- `PhoneMsg::Control` gains `mic: bool` (optional, omitted when false): this phone can send its microphone over the Companion (always true in a protocol 15 Companion, no helper needed).
- `FromPc::PhoneMic { retry: bool }` (`retry` omitted when false): answered with `TransferAnswer::Bytes { size: None, mime: "audio/pcm" }` and then the raw PCM stream; or `NotAllowed` (declined, notifications blocked, right off, post-Stop retry), `Busy` (another PC's mic session, or PC sound played on this phone asking/live/waiting), `Failed` (no permission, microphone unavailable, service refused).
- PCM format: **48 kHz, 2 channels, 16-bit little-endian**, no header = 192 000 B/s = 1.536 Mbit/s. The phone captures stereo when the device opens it, else mono duplicated into both channels. The stream is byte-continuous; the PC cuts 960 B (5 ms) frames.
- `FromPc::PhoneMicEnd {}`: answered `Saved`. The PC stopped listening or ended the session.

## 4. Phone side (Companion only; no helper)

- **Right:** `PairedPc.mayUseMic` (default `false`) under **Allowed** as **May use this phone's microphone**. Turning it off ends that PC's session at once and refuses its retries.
- **Ask:** right off and `retry == false`: one question per start, `"Microphone request from NAME"` (Allow / Decline, 65 s); Allow stores the right and starts. Retries never ask and are `NotAllowed` while the right is off. Notifications blocked: `NotAllowed`.
- **Right on:** starts without a question. If Android refuses the background microphone-service start, the phone shows a one-tap `"Allow microphone for NAME"` notice (Allow starts `MicService`; no right is asked again). If it is not tapped within the wait, the PC times out and the phone cleans up.
- **Service and Stop:** `MicService` (type `microphone`) shows the public ongoing `"Microphone sent to NAME"` (while waiting for a retry: `"Waiting for NAME"`) with **Stop**. Stop ends capture at once, closes the stream cleanly and refuses that PC's retries until a manual start (`retry = false`) or `PhoneMicEnd`. Unpairing, permission off or `LinkService` ending ends the session too. A broken stream closes the microphone and keeps the service for 60 s, as the camera does.
- **Capture:** `AudioRecord` (source `MIC`, 48 kHz, `CHANNEL_IN_STEREO`, PCM 16-bit; mono fallback duplicated), read on an audio-priority thread and written as raw PCM into a pipe whose read end is answered with `answerFile(..., "audio/pcm")`. A closed pipe read end (PC gone) ends the capture and counts as a broken stream. Logs hold counts, states and result codes only: never PCM bytes.
- **Exclusion:** the microphone session and **PC sound played on this phone** (SPEC-48) exclude each other both ways (`Busy`). One microphone session per phone: a second PC gets `Busy` (a waiting session holds the phone for its 60 s, as the camera does). The camera over the Companion (SPEC-42), screen/mirror/Flex through the helper and the phone's outgoing sound (SPEC-50) are independent and may run beside it.

| Edge case | Behaviour |
|---|---|
| Call on the phone | Session stays; capture keeps reading (silence while the call holds the input); sound resumes after; no restart. |
| Headset plugged or removed | Android routes the input; no end, no restart; at most a short gap. |
| Phone locked | Capture continues; locks held while live or waiting; nothing lights the screen. |
| PC sleeps | Wall-clock gap ≥ 55 s ends the PC session without retry; the phone's 60 s wait ends; notification goes. |
| Wi-Fi gone and back | Phone keeps the session 60 s; PC retries 2/5/10/20 s up to 55 s with `retry = true`; buffer refills; past 55 s both end cleanly. |
| Two PCs ask | One session; the other gets `Busy`. |
| Right off mid-session | Ends at once; PC says `"Stopped on the phone."`; retries refused. |

## 5. PC side

- **New module `phone_link/phone_mic.rs`** with commands `phone_mic_start(device_id, output: Option<String>)`, `phone_mic_stop(device_id)`, `phone_mic_state(device_id)` and `phone_mic_outputs()` (active Windows render endpoints: id, name, is default), and event `phone-mic-state` `{ deviceId, state: idle|asking|live|lost|ended, why, output }`. `output: None` = current Windows default output; `Some(id)` = that render endpoint.
- **Reader:** raw PCM cut into 960-byte (5 ms) frames, `seq` counting 5 ms frames from stream start, pushed into a fresh `JitterBuffer::new()` per session (**no `JitterBuffer` tuning change**). Sound that starts later joins at its first frame. The output thread uses the same render loop as phone sound (own additive helper in `kvm/audio.rs`: default device follows a changed default, a named endpoint is reopened if it comes back, rate adjust with step fallback, pro-audio priority). No speaker mute, no volume change, no SPEC-39 buffer. Windows only.
- **Routing:** the selected render endpoint is the only output. The card has an **Output** select (persisted in the app's settings), disabled while live (`"Stop to change the output."`). Default output = listen on this PC; a virtual audio cable's playback endpoint = the phone is a Windows microphone for other apps. Never a separate hidden monitor path.
- **Card/offers:** new `mic` card **Phone microphone** (`"Use the phone's microphone on this PC."`) offered for a connected Companion-only phone when `Control.mic` is true; hidden for older Companions and over `adb` (the `adb` paths stay as they are). Start/Stop, Output select, status: `"Waiting for Allow on the phone."` (asking), `"Connection lost. Reconnecting..."` (lost), then `why`. Texts: `"Stopped on the phone."`, `"The microphone was declined on the phone. Start again and allow it on the phone."`, `"Nobody answered on the phone in time. Start again and answer on the phone."`, `"Another computer or another sound session is using this phone's microphone. Stop it, then start again."`, `"The phone is not connected. Open AnyLeap Companion on the phone and check that it is on the same Wi-Fi as this PC."`, `"Update the Companion on the phone to use its microphone."`, `"The phone could not start its microphone. Open AnyLeap Companion on the phone, then start again."`
- **Retries and sleep:** `[2, 5, 10, 20]` s up to 55 s past the first loss with `retry = true`; 5 s awake check plus wall clock detects PC sleep; any clean end or refusal ends the session and clears the buffer. `phone_mic_start` checks connection, protocol and `Control.mic` before it starts.
- **Older peers:** a phone without `Control.mic` or below protocol 15 is never sent `PhoneMic`/`PhoneMicEnd` and is offered no card; `Control.mic` is absent on the wire to any PC below 15.

## 6. Privacy and security

Audio goes only to a paired PC on the existing encrypted link; the phone checks its right for every session; an ongoing public notification names the PC with a **Stop** button; turning the right off ends it at once. `RECORD_AUDIO` is asked only when the user allows sharing. The PC writes no recording; it renders to the endpoint the user picked. No PCM, packet sizes or audio content in logs, state or events.

## 7. Tests (must exist)

- **Proto/wire:** round trips; `Control.mic` omitted when false and unread by a protocol-14 PC; `PhoneMic`/`PhoneMicEnd` skipped by an older phone reader; `PHONE_MIC_PROTO = 15 = PHONE_PROTO_VERSION`; PC sends nothing to proto 14 or `Control.mic == false`.
- **Phone rules (`MicRulesTest`, JVM):** right off asks once per start; Allow persists and starts; Decline → `NotAllowed`; right on starts unasked; blocked notices → `NotAllowed`; retry while right off → `NotAllowed`; post-Stop retry refused until manual start or `PhoneMicEnd`; Ask timeout and `Gone`; permission off and right off end the session; second PC → `Busy`; microphone vs PC sound both orders → `Busy`; broken stream waits 60 s and a retry resumes; Stop during the wait; background start refused → one-tap notice; RECORD_AUDIO denied → `Failed`.
- **PC:** PCM chunker across awkward reads (4096 B, odd sizes); feed through `JitterBuffer` under 1 % loss, 90 ms bursts and 100 ppm drift for 2 h in virtual time; retry schedule and sleep; Stop and post-Stop text; older-Companion gating; `phone_mic_outputs` mapping; no PCM/sizes in state or events; `deviceOffers` mic rule per row; card states in `ReadyCards.test.tsx`.
- **SPEC-50 leftover (this round):** Android-version note on the Audio only card for Companion-only phones from the Overview: Android ≤ 10 `"Sound needs Android 11 or newer. The picture still comes."`, Android 11 `"Android 11 needs the phone unlocked when sound starts."`, Android 12+ none (`deviceOffers.test.ts`, `ReadyCards.test.tsx`).

## 8. Plan

1. This spec (commit, approval).
2. **Phone side:** proto version/fields/messages; `MicRules.kt` + tests; `MicControl`, `MicCapture`, `MicService` + notices, `MicPermissionActivity`; manifest permissions/service; `mayUseMic` right and switch; `PcRequests` routing and exclusions; wire `Control.mic`.
3. **PC side + SPEC-50 note:** `phone_mic.rs`, server open/end, render-output helper, commands/event, React hook, card and offers, the Android-version note and tests.

Not touched: `JitterBuffer` tuning, `MirrorHost.kt`, `Mirror.kt`, `phone_link/screen.rs`, `ScreenWindow.tsx`, `FlexLinkWindow.tsx`, `useScreenInput.ts` (Worker 5).
