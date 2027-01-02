# SPEC-42: Camera over the Companion, Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: executing-plans. Steps use checkbox (`- [ ]`) syntax. One commit per task.

**Goal:** A phone paired through the Companion, without `adb`, is the PC's "AnyLeap Camera" after one tap on the phone.

**Architecture:** The PC opens a request stream (`FromPc::Camera`); the phone answers with an endless `Bytes` body of framed H.264 that its app writes into a pipe. A small Rust loop between pipe and stream drops pictures when the PC falls behind. The PC's existing camera pipeline reads packets from either `adb` or the link.

**Tech Stack:** Rust (`anyleap-proto`, `src-tauri`), React, Kotlin with Camera2 and MediaCodec. No new dependency.

**Spec:** `docs/specs/SPEC-42-camera-over-the-companion.md`

## Global Constraints

- `PHONE_PROTO_VERSION` 11, `CAMERA_PROTO` 11. No new head or answer goes to an older peer.
- Packet: `[pts_flags u64 BE][size u32 BE][payload]`, config bit 62, key frame bit 61, bit 63 never set; payload at most 4 MiB on this path.
- Drop above 800 ms, go on under 200 ms at a key frame; receipts at most every 100 ms; the PC waits 60 s for the tap; the phone keeps its service 60 s after a broken stream; no packet for 8 s is a broken stream.
- Limits of `want`: 160 to 1920 by 120 to 1080, even numbers; 1 to 60 frames a second; 500,000 to 20,000,000 bit/s (default 8,000,000 at 1080p, 4,000,000 below); camera id at most 64 bytes.
- The camera path over `adb` behaves as before in every case.
- Logs: counts, sizes, result codes. No PC or phone names, no addresses.
- The running AnyLeap, its adb server and its ports are not touched. No real phone. CI uses clippy 1.101.
- No third-party product names in new text beyond file names that exist.

## Review Focus

- Stop on the PC while the phone still shows the question: the PC is free at once and the notification disappears.
- Stop on the phone: the PC must not ask again after its back-off.
- The link drops for 10 s: the picture comes back without a tap, and only one camera session exists afterwards.
- A saved phone with debugging off: the link is used, not a dead `adb` serial.
- The PC stops reading (asleep, breakpoint): the phone neither blocks for good nor sends minutes-old pictures afterwards.

---

### Task 1: Wire and video stream in `anyleap-proto`

**Files:** new `crates/anyleap-proto/src/video.rs` (+ tests); `transfer.rs`, `client.rs`, `phone.rs`, `lib.rs`; `.github/workflows/android-ci.yml` (name check).

**Produces:**
```rust
// transfer.rs
FromPc::Cameras {}, FromPc::Camera { want: CameraWant }, FromPc::CameraEnd {}, TransferAnswer::Busy
// video.rs
pub const CAMERA_PROTO: u32 = 11;
pub struct CameraWant { pub camera_id: Option<String>, pub facing: String, pub width: u32, pub height: u32, pub fps: u32, pub bit_rate: Option<u32>, pub torch: bool }  // serde + uniffi::Record
pub struct CameraWire { pub id: String, pub facing: String, pub sizes: Vec<String>, pub fps: Vec<u32>, pub torch: bool }  // serde camelCase + uniffi::Record
pub fn check_want(want: CameraWant) -> Option<CameraWant>;     // limits; None = refuse
pub fn cap_cameras(list: Vec<CameraWire>) -> Vec<CameraWire>;  // 16 cameras, 64 sizes, 32 rates, short texts
pub struct Packet { pub config: bool, pub key: bool, pub pts_us: u64, pub payload: Vec<u8> }
pub async fn read_packet<R: AsyncRead + Unpin>(r: &mut R) -> io::Result<Option<Packet>>;  // None: clean end
pub async fn serve_video<R: AsyncRead + Unpin>(send: SendStream, recv: RecvStream, body: R) -> VideoEnd;  // phone side
pub struct Receipts;  // PC side: Receipts::new(SendStream); async fn read(&mut self, pts_us: u64)
// client.rs, PhoneLink
pub fn answer_cameras(&self, request: u64, cameras: Vec<CameraWire>);
```

- [ ] `read_packet`: config, key frame, plain, clean end at a border, cut header, cut payload, over 4 MiB, bit 63 set (error).
- [ ] `check_want` and `cap_cameras`: each limit from both sides.
- [ ] The dropping as a pure type (`Pace`: `fn sent(pts)`, `fn read(pts)`, `fn passes(&Packet) -> bool`), tested without a network: no receipts yet, 801 ms behind, key frame while still behind, key frame after catching up, config always passes, a restarted clock (pts goes back).
- [ ] `serve_video` over the loopback pair: all packets arrive when the reader keeps up; a reader that pauses 3 s gets, after it resumes, no picture older than the gap allows and starts with a key frame; the body's end is a clean end; the reader's stop ends the writer.
- [ ] Heads: an older `FromPc` reader (types copied from v1.4.0) refuses the new heads without hurting the connection. `Camera` streams get priority 0, above files (-1).
- [ ] `client.rs`: a `File` reply to a `Camera` head goes through `serve_video`; a refused `want` is answered `Failed` without asking the app; `on_request_gone` comes when the PC gives up before the answer.
- [ ] The UniFFI name check knows `answer_cameras`, `CameraWant` and `CameraWire`. The Kotlin app still compiles (new heads answered `NotAllowed` until Task 3).

### Task 2: The PC

**Files:** new `src-tauri/src/vcam/link_stream.rs`; `vcam/{pipeline,mod,win11}.rs`, `commands.rs`, `phone_link/{server,linking,dev_server}.rs`; `src/components/CameraStudioPanel.tsx`, `CameraLaunchDialog.tsx`, `deck/{StudioDeck,CompanionStatus}.tsx`, `src/lib/{types,deviceStatus}.ts`, tests.

**Consumes:** Task 1. **Produces:**
```rust
// server.rs
pub async fn open_camera(&self, device_id: &str, want: CameraWant) -> Result<CameraStream, CameraRefusal>;
pub enum CameraRefusal { TooOld, Offline, Declined, NobodyTapped, Busy, Failed }
// linking.rs, CompanionInfo
pub camera: bool,   // connected and protocol 11 or newer
// vcam: where a start goes, decided from the device list
pub enum CameraRoad { Adb { serial: String }, Link { device_id: String }, Nothing { old_companion: bool } }
pub fn choose_camera_road(serial: &str, devices: &[DeviceInfo]) -> CameraRoad;
```

- [ ] `choose_camera_road`: adb live; companion serial only; saved phone with debugging off and Companion connected; both live (adb); old Companion; nothing.
- [ ] `open_camera`: 60 s for the answer, one test per refusal, dropping the future while waiting stops the stream at the phone.
- [ ] `link_stream.rs`: blocking `read_packet` for the pipeline's thread, 8 s without a packet is an error, the stop flag ends both the waiting and the reading within 200 ms, receipts are sent. Clean end is reported apart from a broken one.
- [ ] Pipeline: one enum over both sources, no copy of the loop. State `waiting_for_phone`. Refusals and the clean end are final; a lost link follows the existing back-off. Stop sends `CameraEnd` (best effort, 1 s); a restart for torch, lens or size does not.
- [ ] No sidecar for the microphone on the link. `list_device_cameras` asks the phone on the link. Without a registered virtual camera a link start says so instead of opening a window.
- [ ] UI: Camera Studio in the Devices tab for a phone without `adb`; waiting text "Tap **Start camera** in the notification on NAME" with Cancel; the texts of SPEC-42 §4.5; microphone control hidden; the two `adb` sentences in `CompanionPanel` no longer name the camera when it works without. Load `ui-ux-pro-max` first.
- [ ] `dev_server`: `cam|<facing>|<WxH>|<fps>|<torch>|<seconds>|<read delay ms>`, `cams` and `camend` in the `ask` file; the packets are saved as `.h264`, the counts printed.

### Task 3: The Companion, the emulator and the documents

**Files:** new `platform/CameraService.kt`, `platform/CameraEncoder.kt`, `data/CameraRules.kt`, `ui/camera/CameraPermissionActivity.kt`; `platform/{PcRequests,Link}.kt`, `CompanionApp.kt`, `AndroidManifest.xml`; JVM tests; documents.

- [ ] `CameraRules.kt` (no `android.*`): choosing camera, size and frame rate; the session as a state machine (`Idle`, `Asking`, `Running`, `Waiting`) with the events of SPEC-42 §4.4; every transition tested, two PCs included.
- [ ] Manifest: `FOREGROUND_SERVICE_CAMERA`, `WAKE_LOCK`; service and activity not exported. Load `android-permissions-security` and `android-intent-security`; `PendingIntent` immutable and explicit, the PC and request in it checked against the state again on arrival.
- [ ] `CameraService`, `CameraEncoder`: Camera2 into the encoder's surface, key frame every second, config in its own packet, packets written to the pipe off the main thread. A broken pipe closes the camera at once.
- [ ] Emulator walk through `emu.sh` against `dev_server`: tap, decline, PC gives up, camera permission missing, notifications off, screen off with a PIN, torch or size change without a tap, link cut for 10 s, Stop on both sides, slow reader. The saved stream is decoded by the Media Foundation decoder in an ignored test and its pictures counted.
- [ ] Documents: `README.md`, `CONTEXT.md`, `PRIVACY.md`, `docs/PRIVACY-AUDIT.md`, `SECURITY.md`, `docs/PLAN.md`, `docs/BACKLOG.md`, `docs/QUEUE.md`, SPEC-35 §4.4 and tracker, SPEC-32 (pointer), ADR-0011 (video streams), `docs/MANUAL-TEST-CHECKLIST.md`, `docs/WIRELESS.md`, the status of SPEC-42.
