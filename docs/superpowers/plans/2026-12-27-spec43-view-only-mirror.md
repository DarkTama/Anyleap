# SPEC-43: View-only mirror, Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: executing-plans. Steps use checkbox (`- [ ]`) syntax. One commit per task.

**Goal:** The screen of a phone without `adb` shows in a window on the PC after one tap and Android's consent.

**Architecture:** SPEC-42's stream with another source and another sink. The phone writes captured H.264 into the pipe that `serve_video` already serves. On the PC an async task passes packets through a Tauri channel to a window that decodes them with `VideoDecoder` and reports what it has taken.

**Tech Stack:** Rust, React, Kotlin (`MediaProjection`, `MediaCodec`). No new dependency.

**Spec:** `docs/specs/SPEC-43-view-only-mirror.md`

## Global Constraints

- `PHONE_PROTO_VERSION` 12, `SCREEN_PROTO` 12; `CAMERA_PROTO` stays 11. No new head goes to an older peer.
- `want`: `max_side` 640 to 1920, `fps` 1 to 60, `bit_rate` 500,000 to 20,000,000. The PC asks for 1600, 60, 8,000,000.
- The PC waits 90 s for the answer; the phone keeps a session 60 s after a broken stream, by a clock that runs in deep sleep; the PC retries after 2, 5, 10, 20 s and never later than 55 s after the loss.
- Receipts at most every 100 ms, for the newest picture the decoder has taken.
- One `createVirtualDisplay` per consent, ever.
- Camera (both ways), Mirror, Flex and their windows behave as before.
- Logs: counts, sizes, states, result codes. No names or addresses, nothing of the screen's content.
- The running AnyLeap, its adb server and its ports are not touched. No real phone. CI uses clippy 1.101.
- No third-party product names in new text beyond file names that exist.

## Review Focus

- The window is minimised or its script is stuck for 10 s: memory does not grow, and the picture is current shortly after.
- The phone's screen is off for a minute without a lock: the session is still there and the picture comes back.
- The phone is turned while the PC is behind: the window gets the new size with its configuration and key frame.
- The window is closed while the phone still shows the question, or Android's: the question goes away, a late "Start" shares nothing.
- The link drops for 10 s: the picture comes back without a tap; after 60 s it does not, and no question appears by itself.

---

### Task 1: Wire and PC

**Files:** `crates/anyleap-proto/src/{video,transfer,client,phone,lib}.rs`, `.github/workflows/android-ci.yml`; new `src-tauri/src/phone_link/screen.rs`; `phone_link/{mod,server,linking,dev_server}.rs`, `lib.rs`; new `src/components/ScreenWindow.tsx`, `src/lib/screenDecoder.ts`; `src/main.tsx`, `src/lib/{types,tauri}.ts`, `deck/{StudioDeck,CompanionStatus}.tsx`; tests.

**Produces:**
```rust
// video.rs
pub const SCREEN_PROTO: u32 = 12;
pub struct ScreenWant { pub max_side: u32, pub fps: u32, pub bit_rate: u32 }  // serde + uniffi::Record
pub fn check_screen(want: ScreenWant) -> Option<ScreenWant>;
// transfer.rs
FromPc::Screen { want: ScreenWant }, FromPc::ScreenEnd {}
// server.rs: open_camera's body shared, not copied
pub async fn open_screen(&self, device_id: &str, want: ScreenWant) -> Result<CameraStream, CameraRefusal>;  // rename both types if that reads better
pub async fn end_screen(&self, device_id: &str);
// linking.rs, CompanionInfo
pub screen: bool,   // connected and protocol 12 or newer
// screen.rs, commands
async fn screen_open(device_id: String);      // opens or focuses the window
fn screen_start(device_id: String, channel: Channel<InvokeResponseBody>);  // replaces a running one
fn screen_taken(device_id: String, pts: u64);
fn screen_stop(device_id: String);
// on the channel: Json = {"state": "asking"|"live"|"lost"|"ended", "why": string|null}; Raw = [pts_flags u64 BE][Annex-B]
```
```ts
// screenDecoder.ts: no DOM; the decoder class is passed in
export class ScreenDecoder { constructor(deps: { Decoder: typeof VideoDecoder; draw(f: VideoFrame): void; taken(ptsUs: number): void }); push(packet: ArrayBuffer): void; close(): void }
```

- [ ] `check_screen` at each limit from both sides; the heads refused by an older reader without hurting the connection; a `File` answer to `Screen` goes through `serve_video`; a refused `want` is `Failed` without asking the app.
- [ ] `Pace` with silence: a pause of 60 s between two pictures, the first one read, drops nothing. A picture dropped just before a silence: the next key frame passes.
- [ ] Session task in `screen.rs` against the loopback phone: asking, live, every refusal, clean end final; loss retried on the plan's times (paused clock) and given up at 55 s; no packet for 60 s is not a loss; closing the window while asking stops the stream at the phone, while live also sends `ScreenEnd` (best effort, 1 s).
- [ ] A window that takes nothing: the phone's side stops sending after 800 ms of pictures, and what waits on the PC stays under that; after it takes again, the first picture is a key frame.
- [ ] Creating the window from a command must not block the main thread. The window's end (closed, crashed, app exit) ends the session.
- [ ] `ScreenDecoder` with a stand-in decoder: configuration sets the codec string from the parameter set and goes in front of the next key frame; nothing before the first key frame; an error waits for the next key frame; a new configuration mid-stream; `taken` when the decoder's queue has taken the picture (also when it gives no output), at most every 100 ms, the last one never lost.
- [ ] `ScreenWindow`: every state of SPEC-43 §4.3 with its text, Stop, Ask again; the picture keeps its shape at any window size; the window takes the picture's shape at the first picture and when the phone is turned, unless maximised. Load `ui-ux-pro-max` first.
- [ ] Devices tab: **Show screen** under the rules of §4.3; the `adb` sentences in `CompanionPanel` stay true.
- [ ] `dev_server`: `screen|<max side>|<fps>|<seconds>|<read delay ms>` and `screenend`, saved as `.h264` with counts, like the camera.
- [ ] The Kotlin app compiles; the new heads are answered `NotAllowed` until Task 2.

### Task 2: The Companion, the emulator and the documents

**Files:** `data/CameraRules.kt` (the session made generic over its `want`, its tests kept), new `platform/{ScreenService,ScreenControl,ScreenEncoder}.kt`, `ui/screen/ScreenConsentActivity.kt`; `platform/{PcRequests,Link,LinkService,CameraControl}.kt`, `CompanionApp.kt`, `AndroidManifest.xml`; JVM tests; documents.

- [ ] One state machine for camera and screen. What differs (projection kept while waiting, released at the end) lives in `ScreenControl`.
- [ ] `FOREGROUND_SERVICE_MEDIA_PROJECTION`; service and activity not exported; `PendingIntent` immutable and explicit; PC and token checked before Android's question and with its answer. Load `android-permissions-security` and `android-intent-security`.
- [ ] `ScreenEncoder`: size from the captured content within `max_side`; a new size replaces the encoder on the same virtual display; the one-second rule of §4.2 as a tested pure function; packets through `PacketWriter`.
- [ ] Screen kept on while pictures are sent, let go in every other state.
- [ ] Emulator walk through `emu.sh` against `dev_server`: tap and consent, Decline, Cancel in Android's question, PC gives up during each question, whole screen and one app, turning, still screen, still screen without the encoder's repeat after a drop, screen off and on, PIN lock, short screen timeout, link cut 10 s and 65 s, slow reader, Stop on both sides, Stop in Android's own sign, camera and screen together, unpairing. Saved streams decoded by the ignored Media Foundation test.
- [ ] Documents: the same list as SPEC-42 Task 3, with SPEC-42 (pointer), and the status of SPEC-43.
