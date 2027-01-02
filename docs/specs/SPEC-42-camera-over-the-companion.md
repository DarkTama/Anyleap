# SPEC-42: Camera over the Companion

Status: Implemented (2026-12-27), not in a release. A first test with a real phone led to the changes at the end of §4; they are not tried on one yet. In v2 (QUEUE item 18, first half). Implements SPEC-35 §4.4 for the camera and extends SPEC-32. The view-only mirror has its own spec, [SPEC-43](SPEC-43-view-only-mirror.md): screen capture asks for consent at every start and ends when the phone is locked. The session rules of §4.4 are now shared by both (`data/CameraRules.kt`).

## 1. Problem

Camera Studio needs `adb`. A phone that is only paired through the Companion, or whose Wireless Debugging is off, cannot be used as a webcam.

## 2. Goal

The phone's camera becomes "AnyLeap Camera" on the PC over the phone link. The user presses Start on the PC and taps one notification on the phone. Everything Camera Studio does with the picture stays: lens, size, frame rate, torch, rotation, zoom, framing, pause, photo.

**Not in this spec:** the microphone, more than 60 frames a second, Windows 10 (no native virtual camera there), the mirror. A phone that `adb` reaches keeps today's path, with all of these.

## 3. What Android allows

Checked with a throwaway app on an Android 16 emulator, `targetSdk` 36:

| Case | Result |
|---|---|
| A `camera` service started from the background, no tap | refused (`SecurityException`) |
| The same service started by the button of a notification, no activity visible | 30 frames a second |
| Screen off, PIN lock on | goes on |
| Camera closed and opened again inside the running service, also after 25 s, locked | works |
| App swiped from recents | goes on |

So one tap starts a session, and the service must stay alive as long as the session may come back. Not proven: Android 10 to 15 and 17, and the test phone's own battery rules.

## 4. Design

```text
PC: Start ──FromPc::Camera──> phone: notification "NAME wants to use the camera"
                                   tap ──> CameraService ──> camera ──> H.264 encoder ──> pipe
PC: decoder <──packets── same stream <── Rust, drops when the PC falls behind <────────────┘
              ──"read up to pts"──>
```

### 4.1 Which path
At each start: `adb` reaches the phone now → today's path. Otherwise the Companion is connected and speaks protocol 11 → the link. Otherwise the error says what is missing. A saved phone whose debugging is off counts as not reached.

### 4.2 Wire (protocol 11)
- `FromPc::Cameras {}`: answered with `Bytes`, a JSON list of cameras (id, facing, sizes, frame rates, torch).
- `FromPc::Camera { want, retry }` (`retry`: §4.4; left out when false): answered with `Bytes { size: None, mime: "video/h264" }`, then packets `[pts_flags: u64 BE][size: u32 BE][Annex-B]` with the flags `scrcpy_stream.rs` reads. The PC keeps its half of the stream open and writes the `pts` (u64 BE) of the newest packet it has read, at most every 100 ms.
- `FromPc::CameraEnd {}`: the user stopped the camera on the PC. Answered with `Saved`.
- `TransferAnswer::Busy`: another PC or another app has the camera. Only sent to a peer of protocol 11.
- An older phone is sent none of these.

### 4.3 Falling behind
When the newest encoded picture is more than 800 ms ahead of what the PC has read, the phone's Rust side drops packets. It goes on with the first key frame after the gap between sent and read is under 200 ms. Key frames come once a second. Codec configuration is never dropped. The rule limits the pictures that wait, not the time they need: the delay is about 0.8 s times bit rate over throughput. It stays under two seconds while the Wi-Fi carries at least 40% of the bit rate (1.6 Mbit/s at 720p), at the price of a jerky picture. Below that it grows (5 to 8 s at 500 kbit/s in a simulation). Lowering the encoder's bit rate while pictures are dropped would fix that and needs no change on the wire; it waits for the test with the real phone.

### 4.4 The phone
- Every new session needs a tap, also while the app is open. The notification names the PC by the name stored on the phone, has **Start camera** and **Decline**, and needs the phone unlocked (Android 12 and newer). It goes away when the PC gives up (60 s) or cancels.
- No camera permission yet: the tap opens a small screen that asks for it and then starts the service. Notifications blocked: the request is declined.
- `CameraService` (type `camera`) shows "Camera in use by NAME" with **Stop**. It holds a CPU and a Wi-Fi lock only while frames are sent.
- One session at a time. A second request of the same PC replaces the stream without a tap (lens, size, torch, reconnect). Another PC gets `Busy`.
- A stream that breaks closes the camera at once and keeps the service for 60 s ("Waiting for NAME"), because the PC tries again after 2, 5, 10 and 20 s. `CameraEnd`, Stop, unpairing or the end of the 60 s end the service.
- Stop on the phone ends the stream cleanly. The PC then ends its session and does not ask again. A camera that the phone takes back is waited for (below).
- When the stream is already broken, the PC does not hear that Stop and asks again. So the PC marks what it asks again by itself (`retry`), never a start by its user. After **Stop**, noticed outage or not, the phone refuses that PC's marked requests until an unmarked one arrives, which asks as always, or the PC says that the session ended. A screen share that Android ends by itself counts as a Stop (SPEC-43). Other PCs are not affected. A PC or phone without the field works as before: an unmarked request is a start.
- The phone chooses the nearest size and frame rate it supports; limits: 1920x1080, 60 frames a second, 20 Mbit/s. Pictures are sent as the sensor sees them, as today.

### 4.5 The PC
- The pipeline (`vcam/pipeline.rs`) takes its packets from either path. Everything behind it stays.
- New state "waiting for the phone". Stop works at any moment, also while waiting.
- Declined, nobody tapped, busy and "stopped on the phone" are final and have their own text. A lost link is retried as today.
- The Devices tab shows Camera Studio for a phone without `adb` when its Companion speaks protocol 11; an older one gets "Update the Companion on the phone". The microphone control is hidden on this path. If the virtual camera is not set up, the panel offers the existing setup.

## After the first test with a phone (2026-12-27)

Where this differs from §4, this counts.

**A. A smooth preview.** Rust pushes pictures, about 640 px wide and at most 30 a second, over a channel to the open panel of a visible window, for both paths. A picture is its width and height (`u32`, little endian) and then NV12 with even sides: every nth pixel of the virtual camera's picture, not converted or encoded. The panel draws it as a `VideoFrame`. The frame is declared BT.709, limited range: the virtual camera names no matrix, and Windows then assumes that one. The photo button keeps its JPEG, converted with BT.601 as before. A thread of its own scales the pictures down and holds no lock the pipeline takes. The newest one wins; the panel reports how many it drew, and nothing is sent while two are unreported.

**B. Unlisted lenses, a log line only.** At the first request for the lens list after the app starts, the phone reads the characteristics of the ids "0" to "9" that are not listed, opens none of them and logs per id: readable, facing, lowest zoom ratio (Android 11 and newer), focal length, sensor width. Nothing changes for the user or on the wire.

**C. A camera taken for a moment.** When the phone takes the camera during a stream, the phone breaks the stream (not a clean end) and waits its 60 s, as after a lost link.
- The PC tries again after 2, 5, 10 and 20 s. While the answer is "busy" it goes on until 55 s after the loss and says "The phone is using its camera. The picture comes back by itself." from the first such answer; then it says that the camera is in use and ends the session, with its entry in the activity log. The phone is told to stop waiting.
- A retry that finds the camera in use is answered "busy" and the 60 s run on from the first loss. A first request that finds it in use is answered "busy" and ends, as before.
- **Stop** during the wait refuses that PC's retries like any Stop (§4.4).
- The notification says "Waiting for NAME" meanwhile. The screen session is not touched: it never loses its source this way.
- A Companion without this change ends the stream cleanly, and the PC ends the session as before.

## The ultrawide lens (QUEUE 19g)

Seen on one phone: the ultrawide has an id of its own that Android leaves out of the camera list, and the listed rear camera reports zoom ratios from 0.6.

- A listed camera whose smallest zoom ratio is below 1 (Android 11 and newer) gets a second entry right after it. Its id is the camera id, `@` and the ratio (`0@0.6`). Opening it opens the listed camera and sets that zoom ratio. The hidden id is never opened.
- No second entry when a listed camera of the same side already sees more than a quarter wider (sensor width / focal length), or when a listed camera already has that id.
- The phone never takes the id apart: it looks it up in its own list, so a made-up or stale id ends at the camera of the asked side, at normal zoom.
- Wire: `CameraWire.zoom` (optional, above 0 and below 1) lets the PC write "Rear 0.6x". No new protocol number. An older PC shows the entry under its id and sends it back as it is. An older Companion sends no field.
- Over `adb` such an id from the settings is not passed on; the side decides.
- Torch: the switch is offered only for an entry whose camera has one.

**A real phone still has to show:** that the ratio switches to the ultrawide (a wider picture, not the main lens shrunk), and that the torch works at 0.6x.

## 60 frames a second (QUEUE 19g)

Seen on one phone: the normal frame rate ranges end at 30, and 60 appears only among the high-speed sizes.

- Only where no normal range reaches 60: the sizes (within the limits of §4.4) that have a high-speed range ending at exactly 60 are offered. A range that stays at 60 is preferred. A size that only does 120 is not offered.
- The phone opens a constrained high-speed session when 60 is the rate nearest to the wish and the chosen size is one of these. The zoom entry never does.
- A refused high-speed session is opened once more as a normal one at 30, at the same size. A refusal of that one ends as before. A camera in use is not a refusal.
- Wire: `CameraWire.highSpeed` (optional) names the sizes; `fps` stays as it was, so an older PC offers what it did. The PC offers 60 only for the named sizes.
- The phone says that it fell back in the answer of the stream, as `video/h264;fps=30`. The PC shows that the picture runs at 30, without an error. A PC that does not know the parameter ignores it.
- Torch stays: Android allows the torch mode in a high-speed session.

**A real phone still has to show:** that the high-speed session feeds the encoder 60 pictures a second, at both offered sizes, with the torch on, and in poor light; and whether a phone that refuses does so when the session is made (then the fallback works) or only as a camera error afterwards (then the session ends as failed).

## 5. Privacy and security

- The PC cannot turn the camera on: only the tap can. While it is on, the phone shows AnyLeap's notification and Android's own camera sign.
- Frames go only to the PC named in the notification, on the paired and encrypted link. Nothing is stored on the phone; the PC stores only photos the user takes.
- Everything in `want` is checked on the phone; packets are limited in size on the PC. Logs hold counts and result codes.

## 6. Tests

Unit and loopback tests for the wire, the dropping, the waits and the path choice; the phone walked on the emulator against the stand-in PC, whose saved stream is decoded and counted. **Waits for Tama:** the real phone (lens list, heat, screen off for ten minutes, weak Wi-Fi, a video call), both PCs asking.

## 7. Decisions for Tama

1. **A tap for every session** and no extra switch per PC. Proposed: yes; Android asks for the tap anyway.
2. **`adb` first when it is there**, so nothing gets worse for a phone with debugging on. Proposed: yes.
3. **No microphone on this path** for now. Proposed: accept for v2 or add it later as its own item.
4. **A camera taken for a moment no longer ends the session** (2026-12-27): unlocking the phone ended the stream in the first test. An app that keeps the camera now ends it after about a minute instead of at once. Proposed: yes.
