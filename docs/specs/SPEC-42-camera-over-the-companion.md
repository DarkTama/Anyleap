# SPEC-42: Camera over the Companion

Status: Implemented (2026-12-27), not in a release, no test with a real phone. In v2 (QUEUE item 18, first half). Implements SPEC-35 §4.4 for the camera and extends SPEC-32. The view-only mirror has its own spec, [SPEC-43](SPEC-43-view-only-mirror.md): screen capture asks for consent at every start and ends when the phone is locked. The session rules of §4.4 are now shared by both (`data/CameraRules.kt`).

## 1. Problem

Camera Studio needs `adb`. A phone that is only paired through the Companion, or whose Wireless Debugging is off, cannot be used as a webcam.

## 2. Goal

The phone's camera becomes "AnyLeap Camera" on the PC over the phone link. The user presses Start on the PC and taps one notification on the phone. Everything Camera Studio does with the picture stays: lens, size, frame rate, torch, rotation, zoom, framing, pause, photo.

**Not in this spec:** the microphone, high-speed capture above the phone's normal range, Windows 10 (no native virtual camera there), the mirror. A phone that `adb` reaches keeps today's path, with all of these.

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
- `FromPc::Camera { want }`: answered with `Bytes { size: None, mime: "video/h264" }`, then packets `[pts_flags: u64 BE][size: u32 BE][Annex-B]` with the flags `scrcpy_stream.rs` reads. The PC keeps its half of the stream open and writes the `pts` (u64 BE) of the newest packet it has read, at most every 100 ms.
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
- Stop on the phone, or another app taking the camera, ends the stream cleanly. The PC then ends its session and does not ask again.
- The phone chooses the nearest size and frame rate it supports; limits: 1920x1080, 60 frames a second, 20 Mbit/s. Pictures are sent as the sensor sees them, as today.

### 4.5 The PC
- The pipeline (`vcam/pipeline.rs`) takes its packets from either path. Everything behind it stays.
- New state "waiting for the phone". Stop works at any moment, also while waiting.
- Declined, nobody tapped, busy and "stopped on the phone" are final and have their own text. A lost link is retried as today.
- The Devices tab shows Camera Studio for a phone without `adb` when its Companion speaks protocol 11; an older one gets "Update the Companion on the phone". The microphone control is hidden on this path. If the virtual camera is not set up, the panel offers the existing setup.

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
