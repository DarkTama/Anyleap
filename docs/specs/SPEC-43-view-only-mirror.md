# SPEC-43: View-only mirror over the Companion

Status: Implemented (2026-12-27), not in a release, no test with a real phone. In v2 (QUEUE item 18, second half). Builds on SPEC-42.

## 1. Problem

Mirror needs `adb`. A phone that is only paired through the Companion, or whose Wireless Debugging is off, cannot show its screen on the PC.

## 2. Goal

The phone's screen appears in a window on the PC over the phone link, to look at. The user presses **Show screen** on the PC, taps the notification on the phone and agrees to Android's own question.

**Not in this spec:** touching or typing from the PC, sound, a second display (Flex), recording. Android does not let an ordinary app do the first two for the whole phone; a mirror with control is QUEUE item 19. A phone that `adb` reaches keeps today's Mirror, which does all of it.

## 3. What was measured

Throwaway apps, Android 16 emulator (`targetSdk` 36) and this project's Tauri version on Windows 11:

| Case | Result |
|---|---|
| Button of a notification → activity → Android's question → `mediaProjection` service | works |
| Screen that does not change, `KEY_REPEAT_PREVIOUS_FRAME_AFTER` 100 ms | about 10 pictures a second go on; a key frame only every 5 s; a requested key frame comes at once |
| Phone turned | `onCapturedContentResize`; new encoder, `resize` and `setSurface` on the same display; no new question |
| Surface taken away for 40 s, then a new encoder | goes on, no new question |
| Second `createVirtualDisplay` on the same projection | refused, **and Android ends the projection** |
| Screen off, no lock | no pictures; they come back with the screen |
| Phone locked with a PIN | Android ends the projection within about a second |
| Saved stream through a Tauri channel into `VideoDecoder` of the app's own window, 60 a second | 696 of 696 pictures, in order, both sizes, no error; median 0.6 ms in the decoder, longest gap 81 ms |

Not proven: real phones (their encoders may stop repeating an unchanged picture), Android 10 to 15 and 17. Android before 15 QPR1 is documented to keep the projection while locked.

## 4. Design

```text
PC window: Show screen ──FromPc::Screen──> phone: notification "NAME wants to see this screen"
                                   tap ──> Android's question ──> ScreenService ──> encoder ──> pipe
PC window: VideoDecoder <─channel─ Rust <──packets── same stream <── Rust, drops when behind <──┘
              └──"taken up to pts"──> Rust ──receipt──>
```

### 4.1 Wire (protocol 12)
- `FromPc::Screen { want, retry }` with `ScreenWant { max_side, fps, bit_rate }` (`retry`: SPEC-42 §4.4): answered like `Camera`, same packets, same receipts, same drop rule (SPEC-42 §4.2, §4.3).
- `FromPc::ScreenEnd {}`: the user closed the window. Answered with `Saved`.
- An older phone is sent neither.

### 4.2 The phone
- The session follows the camera's rules (SPEC-42 §4.4) with the same state machine: a question per session with the PC's name, **Show screen** and **Decline**, phone unlocked; one session; the same PC may come back within 60 s of a broken stream; another PC gets `Busy`; Stop, unpairing and the end of the wait end it, and after a Stop that PC's own retries are refused (SPEC-42 §4.4): the app's Stop, and a share that Android ends by itself, since its Stop chip cannot be told from the lock or another app sharing. Camera and screen are separate sessions and may run together.
- Android's own question names AnyLeap, not the PC. So the notification names it, and the activity that opens Android's question checks PC and token before it asks and again with the answer. A question that is over opens nothing. "Cancel" there counts as Decline.
- What the user picks in Android's question counts: the whole screen or one app.
- One consent is one projection with **one** virtual display for the whole session, waiting included. A new stream, size or direction only changes its surface. While waiting there is no surface, but Android's sharing sign stays, because the permission is still held.
- The screen is kept on (dimmed) while pictures are sent; otherwise the phone would lock itself after its timeout and end the session.
- **A picture at least every second.** Each second: no key frame since the last look → ask the encoder for one; no output at all while the screen is on → attach the surface again, which draws once. Without this, a dropped picture on a still screen would stay missing.
- Android ends the projection (lock, its own Stop, another app sharing): the stream ends cleanly and so does the session.

### 4.3 The PC
- **Show screen** is offered in the Devices tab for a connected phone that `adb` does not reach, with "View only". An older Companion gets "Update the Companion on the phone". With `adb` the existing Mirror is offered, as today.
- It opens a window of its own, not the mirror window: that one is made for control (input, wheel, keyboard, recording, restart). The new window has the picture, the state, **Stop** and, after an end, **Ask again**. Nothing else.
- Rust reads the packets and passes them to the window through a channel; the window decodes them. The receipt goes out when the window's decoder has **taken** a picture, not when Rust has read it. So a window that is slow or stuck makes the phone drop, and nothing piles up on the PC. It is not tied to the decoder's output: a decoder that holds back its last picture must not look like a PC that is behind.
- After a decoder error the window waits for the next key frame.
- **Silence is allowed.** A phone with its screen off sends nothing. Only the end of the stream or of the link counts as a loss; the camera's 8 s rule does not apply. After 3 s without a picture the window says "No new picture. The phone's screen may be off, or the app it shares is not in front."
- A lost stream is asked for again after 2, 5, 10 and 20 s, for at most 55 s, so that a retry never puts a new question on the phone. These requests carry `retry`; the first one and **Ask again** do not. Then, and after a clean end, refusal or nobody answering (90 s: there are two things to tap), the window says what happened and offers **Ask again**.
- Closing the window ends the session and tells the phone. The window works without the main window. A window that hangs or crashes and takes nothing for 90 s, although pictures wait, ends the session too, because the phone keeps its screen on for it.
- A web view without `VideoDecoder` says that this PC cannot show the video.

## 5. Privacy and security

- The PC cannot start it: only the tap and Android's own question can, each time. While it lasts the phone shows AnyLeap's notification with **Stop** and Android's sharing sign.
- Everything on the screen is seen, notifications included. Apps that forbid screenshots stay black; newer Android versions hide one-time codes. The text at the question says it.
- Pictures go only to the PC named in the notification, on the paired and encrypted link, and are stored on neither side.
- `want` is checked on the phone. Logs hold counts, sizes, states and result codes.

## 6. Tests

Wire, session, retry window, decoder feeding (with a stand-in decoder) and the stalled window as unit and loopback tests. The phone on the emulator against the stand-in PC, including a run without the encoder's repeat to stand for a phone that stops repeating. **Waits for Tama:** the real phone, delay to the eye, heat, a locked phone, weak Wi-Fi.

## 6.1 Found while building it (Android 16 emulator)

- While a screen is shared, Android 15 and newer hide private notifications, their buttons included (seen on 16). The in-use notification with **Stop** is therefore public, and so is a camera request that arrives during a share. Both name the PC also on a lock screen that hides content.
- Android's question is asked when the activity has the window focus. Asked from `onCreate` it came up empty after a tap on a locked phone.
- With **one app** shared, the PC gets black or no pictures while that app is not visible.
- The 60 s wait is kept on time by a partial wake lock.
- With the encoder's repeat switched off, a still screen shared to a slow reader still ended on the picture the phone showed: the one-second rule drew it again.

## 7. Decisions for Tama

1. **Question and Android's consent at every session.** Android does not allow less.
2. **The phone's screen stays on, dimmed, while it is shown.** Proposed: yes; otherwise it locks and the session ends.
3. **Locking ends it.** Android's rule on new versions; older ones may go on.
4. **The notice with Stop, and a camera request during a share, are readable on the lock screen** (they name the PC), because Android 15 and newer would hide their buttons during a share. Proposed: yes.
5. **View-only appears only when `adb` does not reach the phone.** Proposed: yes, so there are not two mirrors side by side.
