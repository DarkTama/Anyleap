# SPEC-36: Windows ↔ macOS (Apple Silicon) Computer Link & Cross-Platform KVM

> **Status:** Draft (2026-12-09) — proposed; not approved until the docs PR (this spec + its plan) is merged
> **Implemented so far:** — (Phases 0–4 pending; execution plan: [2026-12-09-macos-apple-silicon-kvm.md](../superpowers/plans/2026-12-09-macos-apple-silicon-kvm.md))
> **Scope:** `src-tauri/tauri.conf.json`, `src-tauri/tauri.windows.conf.json`, `src-tauri/Cargo.toml`, `src-tauri/src/kvm/`, `src/components/computers/`, `src/components/settings/`, `.github/workflows/ci.yml`, `.github/workflows/release.yml`
> **Target Architecture:** Apple Silicon (`aarch64-apple-darwin`) primary — built and manually verified on a MacBook Pro M1 Pro. Intel macOS (`x86_64-apple-darwin`) uses the same macOS APIs and is expected to build, but is **builds, untested** (no Intel CI runner and no Intel hardware in the verification matrix).
> **Related:** [SPEC-02](SPEC-02-cross-platform-build.md), [SPEC-19](SPEC-19-kvm-quic-transport-and-pairing.md), [SPEC-22](SPEC-22-kvm-input-fidelity-and-fixes.md), [SPEC-23](SPEC-23-shared-mouse-keyboard-ux.md), [SPEC-24](SPEC-24-per-monitor-layout.md), [SPEC-25a](SPEC-25a-files-and-pointer.md), [SPEC-25b](SPEC-25b-audio-and-media-keys.md), [SPEC-25c](SPEC-25c-session-and-open-on-linked.md), [ADR-0002](../adr/0002-seamless-edge-leap-and-input-routing.md), [ADR-0003](../adr/0003-quic-transport-for-computer-link.md), [ADR-0004](../adr/0004-continuity-transfers-and-audio-bridge.md), [ADR-0009](../adr/0009-macos-cgevent-input-adapter.md), `docs/QUEUE.md` (#13)

---

## 1. Problem & Current-State Audit

Today, AnyLeap's **Shared Mouse & Keyboard** (Computer Link / Virtual KVM) and **Continuity** features work exclusively between Windows PCs (`x86_64-pc-windows-msvc`). Users who work with a **Windows PC alongside an Apple Silicon MacBook** cannot link the two machines.

### 1.1 Verified Codebase Readiness Audit

| Subsystem | Current State | File(s) |
|---|---|---|
| **LAN Discovery (UDP 4179)** | **Cross-platform** (`tokio::net::UdpSocket` + `if-addrs`) | `src-tauri/src/kvm/discovery.rs` |
| **QUIC Transport & Pairing (UDP 4177)** | **Cross-platform** (`quinn`, `rustls`/`ring`, `rcgen`, SHA-256 fingerprint pinning, 6-digit PIN) | `src-tauri/src/kvm/client.rs`, `server.rs`, `identity.rs` |
| **Unidirectional File Streams & Staging** | **Cross-platform** (Tokio async I/O + sanitized staging paths) | `src-tauri/src/kvm/files.rs`, `staging.rs` |
| **Sidecar Fetcher (`adb` / `scrcpy`)** | **Apple Silicon aware** (`aarch64-apple-darwin` triple + SHA-256 for `scrcpy-macos-aarch64-v5.0.1.tar.gz`) | `scripts/fetch-binaries.js` |
| **Tauri Bundle Config** | **Blocked on macOS** — declares Windows-only resource globs (`binaries/dll/*.dll`, `binaries/vcam/*.dll`) validated by `tauri_build` at compile time | `src-tauri/tauri.conf.json` |
| **CI & Release Workflows** | **Windows-only releases** (`windows-latest`); Linux `cargo check` only; zero macOS runners | `.github/workflows/ci.yml`, `release.yml` |
| **Input Capture (Main PC)** | **Windows-only** (`SetWindowsHookExW`: `WH_MOUSE_LL`, `WH_KEYBOARD_LL`); non-Windows spawns no hook thread | `src-tauri/src/kvm/hooks.rs` |
| **Input Injection (Linked PC)** | **Windows-only** (`SendInput`, `SetCursorPos`); non-Windows returns `false` / `(0, 0)` no-ops | `src-tauri/src/kvm/injector.rs` |
| **Keyboard Wire Format** | **Windows-specific** — `KvmPacket::KeyEvent` sends Win32 `wVk`, Windows scan code, and `extended` flag | `src-tauri/src/kvm/protocol.rs` |
| **Monitor Enumeration** | **Windows-only** (`EnumDisplayMonitors`); non-Windows falls back to a hardcoded `1920x1080` monitor (`\\.\DISPLAY1`) | `src-tauri/src/kvm/monitors.rs` |
| **Clipboard Sync** | **Windows-only** (`OpenClipboard`, `CF_UNICODETEXT`, `CF_DIB`, `CF_HDROP`); non-Windows returns `None`/no-op | `src-tauri/src/kvm/clipboard.rs` |
| **Audio Bridge & Media Keys** | **Windows-only OS layers** — WASAPI process loopback/render, CoreAudio-less playback, and `VK_MEDIA_*` / `VK_VOLUME_*` key injection. `media_keys.rs` already holds pure cross-platform routing logic (active-audio source selection and key routing decisions); only its Windows OS layer is platform-specific, and the macOS `NX_KEYTYPE_*` layer lands in Phase 3. | `src-tauri/src/kvm/audio.rs`, `media_keys.rs` |
| **Drag & Drop, Session Sync, Open on Linked, Cursor Sync** | **Windows-only** (OLE `IDropTarget`/`DoDragDrop`, WTS/`LockWorkStation`/`SetSuspendState`, `ShellExecuteW`, Registry `.cur`/`.ani`) | `dragdrop.rs`, `session_sync.rs`, `open_on_linked.rs`, `cursor_scheme.rs` |
| **Local Hostname Detection** | Checks `COMPUTERNAME` then `HOSTNAME` (often unset for GUI `.app` launches on macOS) | `src-tauri/src/kvm/commands.rs` |

---

## 2. Goals and Non-Goals

### Goals
- **G1 (Native Apple Silicon Build & Packaging):** Compile, test, and package AnyLeap natively for `aarch64-apple-darwin` (`.app` / `.dmg` + Tauri updater artifacts) without breaking any Windows build or quality gate.
- **G2 (Bidirectional Windows ↔ macOS KVM):** Support both directions seamlessly over the existing encrypted `anyleap-kvm/1` QUIC transport:
  - **Windows Main PC → MacBook Linked PC** (Windows mouse & keyboard control macOS).
  - **MacBook Main PC → Windows Linked PC** (MacBook trackpad/mouse & keyboard control Windows).
  - **MacBook ↔ MacBook** works automatically as a byproduct of implementing both sides.
- **G3 (Backward-Compatible Protocol Evolution):** Keep full compatibility with existing Windows v1.x peers on `anyleap-kvm/1` using additive `#[serde(default)]` fields and capability negotiation.
- **G4 (Native macOS Ergonomics):** Proper Retina logical-point coordinate mapping, native double/triple-click state, drag event semantics, accurate Windows ↔ macOS modifier remapping (`Ctrl`/`Win`/`Alt` ↔ `Cmd`/`Control`/`Option`), MacBook-safe emergency release shortcuts, and clear TCC permission onboarding.
- **G5 (Phased Continuity Parity):** Deliver clipboard (text, PNG images, file copy-paste), Open URL/File, Session Lock/Sleep, and ScreenCaptureKit Audio Bridge incrementally after core KVM is rock-solid.

### Non-Goals
- Re-implementing Windows-only phone subsystems in this spec: native virtual camera (`CMIOExtension` on macOS), Windows DPAPI encrypted notification store (`phone_hub/vault.rs`), embedded `SDL_app` reparenting (`embed.rs`), or Windows scroll-feel hooks (`wheel_swipe.rs`). On macOS, standard standalone `scrcpy` mirroring via `adb` remains available while Windows-only controls are cleanly hidden/disabled.
- Linux Wayland/X11 KVM adapters (deferred to a separate spec; the OS adapter trait/module layout introduced here keeps Linux pluggable later).
- Cross-PC OLE-style file drag & drop in v1 (deferred to Phase 4 after core KVM + clipboard file transfer are verified).
- Cursor `.cur`/`.ani` scheme sync to/from macOS (remains Windows↔Windows only).
- Forking or modifying `scrcpy`.

---

## 3. Phase 0: Build, Packaging & Apple Silicon Readiness

### 3.1 Split Platform-Specific Tauri Resources
`tauri_build` validates all `bundle.resources` globs at compile time. Today `src-tauri/tauri.conf.json` lists Windows DLLs unconditionally:
```json
"resources": {
  "binaries/scrcpy-server": "scrcpy-res/scrcpy-server",
  "binaries/dll/*.dll": "",
  "binaries/vcam/*.dll": "vcam",
  "binaries/*.png": ""
}
```

**Change:**
1. Keep platform-neutral config in `src-tauri/tauri.conf.json`:
   - `externalBin`: `["binaries/adb", "binaries/scrcpy"]`
   - `resources`: `{ "binaries/scrcpy-server": "scrcpy-res/scrcpy-server" }`
   - `bundle.macOS`: set `minimumSystemVersion: "13.0"` (macOS Ventura+, required for Apple Silicon `ScreenCaptureKit` audio capture and modern CoreGraphics/TCC APIs), `entitlements`, and `infoPlist` merge path (`src-tauri/Info.plist`).
2. Create `src-tauri/tauri.windows.conf.json` (auto-merged by Tauri v2 on Windows builds):
   - Windows-only `resources` (`binaries/dll/*.dll`, `binaries/vcam/*.dll`, `binaries/*.png`) and `bundle.windows.nsis.installerHooks`.
   - `bundle.targets`: `["nsis"]` **only**. Tauri merges platform config by replacing arrays wholesale, so the Windows overlay must restate every target it needs; `app`/`dmg` are macOS targets and `deb`/`appimage` are Linux targets, so none of them belong here.
3. Verify `scripts/fetch-binaries.js` on `darwin` + `arm64`:
   - Stages `adb-aarch64-apple-darwin`, `scrcpy-aarch64-apple-darwin`, and `scrcpy-server` (already implemented), plus `chmod 0o755`.
   - Ensure `commands.rs` resolves bundled sidecars inside `AnyLeap.app/Contents/MacOS/` and `AnyLeap.app/Contents/Resources/scrcpy-res/scrcpy-server` (extending SPEC-02 resolution).
4. **Window icon after moving `binaries/*.png` to the Windows overlay:** verify that the bundled `scrcpy` still shows a window icon on macOS and prints no missing-icon/resource warning. If it does, stage the minimal PNG next to the macOS sidecar in `tauri.conf.json` rather than moving the glob back to the shared file.

### 3.2 macOS Rust Dependencies (`src-tauri/Cargo.toml`)
Add a dedicated target section without affecting Windows builds or `Cargo.lock` Windows features:
```toml
[target.'cfg(target_os = "macos")'.dependencies]
core-foundation = "0.10"
core-graphics = "0.24"
objc2 = "0.6"
objc2-foundation = "0.3"
objc2-app-kit = "0.3"
# Phase 3 (Audio Bridge):
# objc2-screen-capture-kit, coreaudio-rs / cpal
```
*(Exact minor versions pinned and audited against `Cargo.lock` during Phase 0/1 implementation.)*

### 3.3 Hostname Resolution on macOS
In `src-tauri/src/kvm/commands.rs`, GUI `.app` bundles launched from Finder/Launchpad do not inherit `HOSTNAME` from shell profiles. On macOS, resolve the local computer name in order:
1. `SCDynamicStoreCopyComputerName` / `NSHost.currentHost.localizedName` (user-friendly name, e.g. `"MacBook Pro"`).
2. POSIX `gethostname()` fallback (stripping `.local`).
3. Existing `"AnyLeap-PC"` fallback.

### 3.4 `Info.plist`, Entitlements & Code Signing (Apple Silicon)
Create `src-tauri/Info.plist` (merged into `AnyLeap.app/Contents/Info.plist`):
- `NSLocalNetworkUsageDescription`: *"AnyLeap uses your local network to discover and securely connect to your other computers for Shared Mouse & Keyboard."*
- **No audio usage key in Phase 0.** `NSAudioCaptureUsageDescription` belongs to Core Audio process taps (macOS 14.2+), while ScreenCaptureKit audio capture is gated by the **Screen & System Audio Recording** TCC permission and needs no `Info.plist` key. The Phase 3 implementation picks the audio API (ScreenCaptureKit `SCStream` vs Core Audio process tap) and adds the matching plist key and privacy string in the same change, so no premature key is shipped.

**Signing & TCC stability on Apple Silicon:**
- Apple Silicon enforces code signatures on all ARM64 binaries. Ad-hoc signatures change CDHash on every rebuild, causing macOS TCC to silently revoke **Accessibility** and **Input Monitoring** grants.
- Local development uses a persistent self-signed certificate in the login keychain (`APPLE_SIGNING_IDENTITY`) or documents re-toggling TCC after dev rebuilds.
- Official GitHub Releases (Phase 4) sign with a **Developer ID Application** certificate and notarize via `xcrun notarytool` (`Hardened Runtime` enabled, **App Sandbox disabled** — `CGEventTap` and `CGEventPost` cannot operate inside the macOS App Sandbox).

### 3.5 CI & Release Workflows
- **`.github/workflows/ci.yml`:** Add a **required** `macos-check` job on `macos-14` (Apple Silicon):
  - Runs `npm ci` (its `postinstall` already runs `scripts/fetch-binaries.js`, so no separate fetch step is needed), `npm test`, `npm run build`, `cargo fmt --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo check --workspace --all-targets --locked`, and `cargo test --workspace --locked`.
  - `macos-check` must be green **without** `continue-on-error` when Phase 0 merges. Unlike the existing informational `linux-check` job, it is never a permanently informational job — `continue-on-error` may only appear on throwaway iteration commits.
- **`.github/workflows/release.yml` (Phase 4):** Add a `macos-14` release job producing `AnyLeap_<version>_aarch64.dmg` + `.app.tar.gz` + Minisign signature merged into `latest.json` (`darwin-aarch64`).

---

## 4. Wire Protocol Evolution (`anyleap-kvm/1`)

All extensions remain strictly backward-compatible with v1.x Windows peers via `#[serde(default)]` and `read_frame_skip_unknown`.

### 4.1 Peer Platform & Capability Advertisement
Extend `KvmPacket::Pair` and `KvmPacket::PairAck` (`src-tauri/src/kvm/protocol.rs`):
```rust
Pair {
    computer_id: String,
    name: String,
    pin: String,
    #[serde(default)]
    monitors: Vec<MonitorDisplay>,
    #[serde(default)]
    platform: Option<String>, // "windows" | "macos" | "linux"
    #[serde(default)]
    capabilities: Vec<String>,
},
```
*(Same optional fields added to `PairAck`.)*

**Capability tokens:**
- `"hid_keys"` — supports canonical USB HID Usage Page `0x07` codes in `KeyEvent`.
- `"png_clipboard"` — supports `"png"` format in `StreamHeader::ClipboardImage`.
- `"file_clipboard"` — supports `FileClipOffer` / `ClipFetchRequest`.
- `"drag_drop"` — supports cross-PC drag & drop (`DragOffer`).
- `"audio_bridge"` — supports `AudioStart` / `0x41` PCM datagrams.
- `"session_sync"` — supports `SessionLock` / `SessionSleep`.
- `"open_on_linked"` — supports `OpenUrl` / `OpenFile`.
- `"cursor_scheme"` — supports `CursorSchemeOffer` (Windows-only).

Older Windows v1.x peers send `platform: None, capabilities: []`, which the receiver interprets as `platform = "windows"` with legacy v1.x Windows capabilities (excluding `"hid_keys"` and `"png_clipboard"`).

### 4.2 Canonical Cross-OS Keyboard Events (`KeyEvent` & `keymap.rs`)
Extend `KvmPacket::KeyEvent`:
```rust
KeyEvent {
    key_code: u16,
    scan_code: u16,
    is_down: bool,
    extended: bool,
    #[serde(default)]
    hid_usage: Option<u16>, // USB HID Keyboard/Keypad Usage Page (0x07)
},
```

Introduce a pure, platform-independent `src-tauri/src/kvm/keymap.rs` module (unit-tested on Windows, macOS, and Linux):
1. **Canonical representation:** USB HID Usage Page `0x07` (`0x04..=0xE7`) uniquely identifies physical keys across Windows and macOS regardless of keyboard layout.
2. **Sender behavior:**
   - **Windows Main PC (never remaps):** Continues sending the physical `key_code`, `scan_code`, `extended`, AND populates `hid_usage = win_scancode_to_hid(scan_code, extended, key_code)`. Windows contains no modifier table, so Windows↔Windows behaviour is unchanged byte-for-byte.
   - **macOS Main PC (owns the cross-OS mapping):** Resolves `hid = mac_cgkeycode_to_hid(cg_keycode)`, then — **only when the peer is Windows** — `hid = remap_modifiers(hid, peer_platform, policy)`. Both wire fields are derived from the **already-remapped** HID: `hid_usage = hid`, and legacy `key_code`/`scan_code`/`extended` via `hid_to_win(hid)`. Because the legacy fields are derived after remapping, `⌘C` on a MacBook reaches an un-updated Windows v1.x Linked PC as `Ctrl+C`, not `Win+C`.
3. **Receiver behavior:**
   - **Windows Linked PC (never remaps):** Injects `key_code`/`scan_code`/`extended` exactly as received via `SendInput` and ignores `hid_usage` (the macOS sender has already produced the Windows-native shape). This is what keeps Windows v1.x peers fully compatible.
   - **macOS Linked PC (owns the cross-OS mapping):** Resolves `hid = hid_usage.or_else(|| win_scancode_to_hid(scan_code, extended, key_code))`, then — **only when the peer is Windows** — `hid = remap_modifiers(hid, peer_platform, policy)`, maps `hid_to_mac_cgkeycode(hid)`, and injects via `CGEventCreateKeyboardEvent`.
4. **Modifier Remapping Policy (macOS-owned, cross-OS links only):**
   - The remap table lives **entirely on the macOS side**, in both roles (Main PC sender and Linked PC receiver). Windows code never reads a remap policy, which is what preserves backward compatibility with Windows v1.x peers.
   - Configurable in **Settings → Shared mouse & keyboard** on macOS only (`crossOsModifierMap`: `"os_native"` default | `"physical"`). The control is **hidden on Windows** (single owner), and the stored value is ignored by a Windows peer.
   - **`os_native` (Default):**
     - Windows `Ctrl` ↔ macOS `Command` (`⌘`) — so `Ctrl+C/V/Z/S/T/W` on a Windows keyboard naturally acts as `⌘C/V/Z/S/T/W` on MacBook, and `⌘C/V` on a MacBook keyboard acts as `Ctrl+C/V` on Windows.
     - Windows `Win` (`Super`) ↔ macOS `Control` (`⌃`) — preserves terminal `⌃C` / macOS Control shortcuts.
     - Windows `Alt` ↔ macOS `Option` (`⌥`) — 1:1 physical and semantic match.
   - **`physical`:** Strict 1:1 physical key mapping (`Ctrl`↔`Control`, `Win`↔`Command`, `Alt`↔`Option`) for users who already remap modifiers in macOS System Settings.
   - **Same-OS links** (Windows↔Windows or macOS↔macOS) never remap modifiers.

### 4.3 Scroll Wheel Normalization
- `KvmPacket::MouseWheel { delta: i32 }` retains Windows `±120` per notch convention (`+120` = scroll up / content down).
- Add optional `KvmPacket::MouseWheelH { delta: i32 }` for horizontal scrolling (MacBook trackpad two-finger horizontal swipe → Windows `MOUSEEVENTF_HWHEEL`, and Windows tilt-wheel → macOS horizontal scroll). Unknown packets are already safely skipped by `read_frame_skip_unknown` on older peers.
- On macOS, convert between `±120` units and CoreGraphics scroll deltas (`kCGScrollEventUnitPixel` for smooth trackpad gestures and `kCGScrollEventUnitLine` for discrete mouse wheels), with a configurable **"Match macOS natural scrolling"** toggle (default: preserve sender intent).

### 4.4 Cross-OS Clipboard Image Format (`"png"` vs `"dib"`)
- `StreamHeader::ClipboardImage { format: String }` already carries `format`.
- Update internal `TransferEvent::ClipboardImage` to carry `format: String` alongside `data: Vec<u8>`.
- When the linked peer advertises `"png_clipboard"`, both Windows and macOS encode outgoing clipboard images as `"png"` (reusing the `image` crate already in `src-tauri/Cargo.toml`) and decode `"png"` back to native `CF_DIB` (Windows) or `NSPasteboardTypePNG` (macOS).
- When linked to a legacy Windows peer without `"png_clipboard"`, Windows continues sending raw `"dib"` unchanged.

### 4.5 Cross-OS `InputBlocked` Reasons
Reuse `KvmPacket::InputBlocked { foreground_process, reason }` with macOS-specific reasons:
- `"accessibility_denied"` — Linked MacBook lacks macOS **Accessibility** permission.
- `"input_monitoring_denied"` — Main MacBook lacks macOS **Input Monitoring** permission.
- `"secure_input"` — macOS `IsSecureEventInputEnabled()` is active (e.g., password prompt, lock screen, or Terminal Secure Keyboard Entry).

### 4.6 Pointer Delta Units (`UdpMouseDelta`) & Retina Scaling
`UdpMouseDelta` carries **Windows raw physical pixels**. macOS injects through CoreGraphics in **logical points**, which are ~2× smaller on a Retina display, so forwarding raw pixels verbatim makes the pointer feel ~2× too fast over a MacBook Linked PC (and ~2× too slow when a MacBook Main PC drives a 1× Windows display).

- **Wire unit stays raw and unit-agnostic:** the packet is never redefined, so Windows peers are unaffected. The **physical-pixel equivalent** is the canonical wire unit.
- **macOS Linked PC (receiver):** `points = wire_px / target_scale_factor`, where `target_scale_factor` is the target `MonitorDisplay.scale_factor` (default `1.0` for legacy peers or when absent). Apply a **fractional remainder accumulator** (`f32` per axis) so sub-point deltas carry into the next packet instead of being truncated to zero at high report rates.
- **macOS Main PC (sender):** `wire_px = mac_points × local_scale_factor`, using the `scale_factor` of the monitor under the cursor, plus the same fractional remainder accumulator.
- **macOS pointer sensitivity:** `macPointerSensitivity: 0.5 … 2.0` (step `0.25`, default `1.0x`), **multiplied after** the `scale_factor` step in both roles, so `2.0x` means a 2× faster pointer and `0.5x` a 2× slower one. The setting is macOS-only and hidden on Windows; Windows code never applies pointer scaling.
- Windows keeps treating incoming deltas as pixels exactly as it does today; the normalization lives entirely in the macOS adapter.

---

## 5. Phase 1: Core Bidirectional KVM on macOS (`aarch64-apple-darwin`)

### 5.1 OS Adapter Organization
Keep pure cross-platform logic in existing modules (`input_logic.rs`, `keymap.rs`, `protocol.rs`, `client.rs`, `server.rs`, `discovery.rs`, `identity.rs`, `files.rs`, `staging.rs`, `media_keys.rs`) and add `#[cfg(target_os = "macos")]` implementations alongside existing `#[cfg(windows)]` code (split into `macos_*.rs` helper submodules where files are large, such as `hooks_macos.rs` and `injector_macos.rs`, so Windows files remain easy to read and review).

`media_keys.rs` is already split: active-audio source selection and key-routing decisions are pure cross-platform logic, while the OS layer (`VK_MEDIA_*` / `VK_VOLUME_*` injection and audio-session activity detection) is Windows-only until Phase 3 adds the macOS `NX_KEYTYPE_*` path (the reason §1.1 still lists it under Windows-only OS layers).

### 5.2 Monitor Enumeration & Retina Coordinate Space (`monitors.rs`)
- Query active displays via `CGGetActiveDisplayList`.
- For each `CGDirectDisplayID`:
  - `bounds = CGDisplayBounds(id)` → returns **logical points** with primary display origin `(0, 0)` and Y increasing downward (matching Windows virtual-desktop orientation).
  - `is_primary = CGDisplayIsMain(id) != 0`.
  - Stable identifier: `CGDisplayCreateUUIDFromDisplayID` (hex UUID string prefixed `macos-display-`), falling back to `macos-display-<id>`.
  - Optional `#[serde(default)] scale_factor: Option<f32>` computed from `CGDisplayModeGetPixelWidth / bounds.size.width` (e.g. `2.0` on Apple Silicon Retina displays).
- **Why logical points on macOS:** `CGEvent` cursor locations, `CGEventCreateMouseEvent`, and `CGWarpMouseCursorPosition` all operate in **CoreGraphics logical points**, not Retina backing pixels. Reporting logical points in `MonitorDisplay` keeps seam edge crossings, `along_px` entry placement, and return detection 1:1 exact without 2× scaling drift across mixed-DPI MacBook + external monitors.
- Register `CGDisplayRegisterReconfigurationCallback` so monitor plug/unplug and resolution/scaling changes refresh `local_monitors` and push updated seams automatically (matching SPEC-24 Windows hot-plug behavior).

### 5.3 Input Injection — MacBook as Linked PC (`injector_macos.rs`)
- Create a shared `CGEventSource` (`kCGEventSourceStateHIDSystemState`) and stamp every injected event with a non-zero `kCGEventSourceUserData` magic constant (`ANYLEAP_INJECTED_TAG = 0x414C_4B56`) so any local `CGEventTap` ignores self-injected events.
- **Cursor position & movement:**
  - Maintain logical cursor position `(cx, cy)` initialized on `CursorEnter` (clamped to target monitor seam `along_px`) and updated on every `UdpMouseDelta`.
  - **Delta normalization:** convert incoming wire pixels to logical points per §4.6 `points = (wire_px / target_monitor.scale_factor) × macPointerSensitivity` through an `f32` fractional remainder accumulator, so Retina targets move at the same visual speed as a Windows display and a higher sensitivity factor makes the pointer faster.
  - **Drag event type correctness:** On macOS, moving the mouse while button 1/2/3 is held **must** emit `kCGEventLeftMouseDragged` / `kCGEventRightMouseDragged` / `kCGEventOtherMouseDragged` rather than `kCGEventMouseMoved`; otherwise text selection, window dragging, and Finder drags fail.
  - Set `kCGMouseEventDeltaX` / `kCGMouseEventDeltaY` on synthesized move/drag events and call `CGWarpMouseCursorPosition` + `CGAssociateMouseAndMouseCursorPosition(true)` when jumping on `CursorEnter` so the visible cursor sprite updates immediately.
- **Mouse buttons & multi-click synthesis:**
  - Maintain `(last_down_time, last_down_pos, last_button, click_count)` against macOS double-click interval (~500 ms) and radius (~5 pt), setting `kCGMouseEventClickState` on both Down and Up events so double-click and triple-click work natively in macOS apps.
- **Keyboard injection:**
  - Resolve the wire HID usage, apply `remap_modifiers(hid, peer_platform, policy)` when the peer is Windows (macOS owns the mapping, §4.2), then map through `hid_to_mac_cgkeycode`.
  - Track active modifier flags (`CGEventFlags`: `Shift`, `Control`, `Option`, `Command`, `AlphaShift`) inside the injector state.
  - For modifier keys, emit `kCGEventFlagsChanged` with updated flags; for regular keys, emit `kCGEventKeyDown` / `kCGEventKeyUp` with the current modifier flags applied via `CGEventSetFlags`.
  - On `ReleaseAll` / `EmergencyRelease` / disconnect, release every tracked held key and clear modifier flags.
- **Seam return detection:**
  - While `receiver_entered == true`, check boundary hits against active `LinkedSeam` segments (reusing `input_logic.rs` seam math); when crossing back, emit `CursorReturn` and park/leave the cursor cleanly at the seam edge.
- **Blocked input detection:**
  - Before injecting, check `AXIsProcessTrusted()` (`"accessibility_denied"`) and `IsSecureEventInputEnabled()` (`"secure_input"`), rate-limited to once per 2 s via existing `note_input_blocked`.

### 5.4 Input Capture — MacBook as Main PC (`hooks_macos.rs`)
- Spawn a dedicated OS thread running `CFRunLoopRun()` with a `CGEventTapCreate` on `kCGHIDEventTap` (`kCGHeadInsertEventTap`, `kCGEventTapOptionDefault`) listening to:
  - `kCGEventMouseMoved`, `kCGEventLeft/Right/OtherMouseDown/Up/Dragged`, `kCGEventScrollWheel`, `kCGEventKeyDown`, `kCGEventKeyUp`, `kCGEventFlagsChanged`.
- **Self-event filter:** Immediately pass through any event whose `kCGEventSourceUserData == ANYLEAP_INJECTED_TAG`.
- **Tap timeout resilience:** Handle `kCGEventTapDisabledByTimeout` and `kCGEventTapDisabledByUserInput` inside the callback by calling `CGEventTapEnable(tap, true)` immediately and logging a diagnostic event. Keep the callback strictly non-blocking (enqueue to bounded channels).
- **Edge leap & trapping:**
  - While untrapped (`TrapPhase::Idle`): feed `CGEventGetLocation(event)` into the shared `input_logic.rs` seam dwell/deadzone state machine.
  - On leap (`TrapPhase::Trapped`):
    1. Call `CGAssociateMouseAndMouseCursorPosition(false)` and `CGDisplayHideCursor(kCGNullDirectDisplay)` so the local MacBook cursor stays hidden and frozen while hardware deltas keep flowing.
    2. Read raw relative deltas directly from `CGEventGetIntegerValueField(event, kCGMouseEventDeltaX / Y)` (avoids cursor-warp feedback loops!).
    3. Forward deltas, mouse buttons, scroll events, and translated `KeyEvent`s to the Linked PC and return `NULL` from the tap callback to suppress local delivery. Normalize outgoing deltas to the wire physical-pixel equivalent per §4.6 (`× local monitor scale_factor × macPointerSensitivity`, with a fractional remainder accumulator), and apply `remap_modifiers` to keys **before** deriving the legacy Windows fields.
- **MacBook-friendly Emergency Release:**
  - MacBook built-in keyboards lack `Scroll Lock` and `Pause` keys. Support:
    - `Ctrl + Option + Esc` (equivalent to `Ctrl + Alt + Esc` on Windows — always active).
    - `Scroll Lock` / `Pause` when an external full-size keyboard is connected.
    - In-app **Bring cursor back** button (`kvm_emergency_release`).
  - **Fail-safe cleanup:** Always restore `CGAssociateMouseAndMouseCursorPosition(true)` and `CGDisplayShowCursor(kCGNullDirectDisplay)` on `CursorReturn`, emergency release, peer disconnect, `stop_hooks`, panic hook, or app exit.

### 5.5 macOS Permission (TCC) Pre-flight & UI Onboarding
Add a Tauri command `kvm_get_platform_permissions()` returning:
```ts
interface PlatformPermissions {
  platform: "windows" | "macos" | "linux";
  accessibility: "granted" | "denied" | "not_applicable";
  inputMonitoring: "granted" | "denied" | "not_applicable";
  screenAudioRecording: "granted" | "denied" | "not_applicable";
}
```
- On Windows, all fields return `"not_applicable"` (zero UI change on Windows).
- On macOS, the **Computers** tab renders a compact inline setup banner (Ink & Gold styling) whenever required permissions are `"denied"`:
  - **Accessibility** (required for Linked PC & Main PC) → **"Open Accessibility Settings"** (`x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility`).
  - **Input Monitoring** (required for Main PC) → **"Open Input Monitoring Settings"** (`x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent`).
  - Includes a **"Check again"** button and a short note if LAN discovery sees no PCs on macOS Sequoia+ (*check Privacy & Security → Local Network*).

---

## 6. Phases 2 & 3: Continuity Parity on macOS

### 6.1 Phase 2 — Clipboard, Open URL/File & Session Sync
1. **Clipboard (`clipboard.rs`):**
   - Use `NSPasteboard.generalPasteboard()` checked via `changeCount` every 200 ms **only while a peer session is connected** (zero idle polling).
   - Echo suppression records the `changeCount` produced by AnyLeap's own inbound write instead of relying solely on a timer.
   - Supported types:
     - `NSPasteboardTypeString` ↔ `KvmPacket::ClipboardText`
     - `NSPasteboardTypePNG` / `NSPasteboardTypeTIFF` → PNG ↔ `StreamHeader::ClipboardImage { format: "png" }`
     - `NSPasteboardTypeFileURL` ↔ `FileClipOffer` / `ClipFetchRequest` / staging directory (reusing `stagingLimitMb`, **Fetch**, **Cancel**, and **Transfer Bar**).
2. **Open URL & Open File (`open_on_linked.rs`):**
   - Preserve existing URL scheme allowlist (`http`, `https`, `mailto`) and executable blocklist (extend blocklist with macOS executable/script extensions: `.app`, `.command`, `.pkg`, `.dmg`, `.sh`, `.scpt`, `.workflow`, `.action`, `.terminal`).
   - Open via `NSWorkspace.sharedWorkspace.openURL:` (or `/usr/bin/open`) and reveal files via `/usr/bin/open -R <path>`.
3. **Session Lock & Sleep Sync (`session_sync.rs`):**
   - Subscribe to `NSWorkspaceWillSleepNotification` and `com.apple.screenIsLocked` (`NSDistributedNotificationCenter`).
   - Inbound `SessionLock`: invoke macOS lock screen (`SACLockScreenImmediate` or `pmset displaysleepnow` fallback).
   - Inbound `SessionSleep`: invoke `IOPMSleepSystem` / `pmset sleepnow`.
   - Keep existing echo-suppression windows; unlock is never automated.

### 6.2 Phase 3 — Audio Bridge & Media Keys
1. **Linked MacBook → Main Windows Audio Capture (`audio.rs`):**
   - Use Apple's **ScreenCaptureKit** (`SCStream` on macOS 13+, native on Apple Silicon) configured for audio-only capture (`capturesAudio = true`, `excludesCurrentProcessAudio = true`, `sampleRate = 48000`, `channelCount = 2`, 10 ms frames → existing `0x41` QUIC datagrams).
   - Requires **zero third-party virtual audio drivers** (no kernel or HAL audio plugin).
   - Optional Linked Mute via CoreAudio `kAudioDevicePropertyMute` on the default output device, persisted via the existing crash-recovery marker file (`audio_mute_marker.json`) so local speakers are always unmuted after a crash.
   - Request **Screen & System Audio Recording** permission lazily only when the user enables Audio Bridge.
2. **Main MacBook Playback (`audio.rs`):**
   - Play decoded 48 kHz stereo PCM frames from the existing sequence-ordered `jitter_buffer` via CoreAudio (`AudioUnit` / `cpal`).
3. **Media & Volume Keys (`media_keys.rs`):**
   - Map `VK_VOLUME_MUTE/DOWN/UP` and `VK_MEDIA_PLAY_PAUSE/NEXT/PREV/STOP` ↔ macOS `NX_KEYTYPE_*` (`NSSystemDefined` subtype 8 events) and local audio-activity detection.

### 6.3 Deferred to Phase 4
- **Cross-PC Drag & Drop (`dragdrop.rs`):** Invisible borderless `NSWindow` edge catcher implementing `NSDraggingDestination` for `NSPasteboardTypeFileURL`.
- **Signed & Notarized macOS Releases:** Apple Developer ID signing + notarization + updater manifest (`darwin-aarch64`).

---

## 7. Phased Delivery Plan

| Phase | Deliverable | Exit Criteria |
|---|---|---|
| **Phase 0** | `tauri.windows.conf.json` split, macOS hostname fallback, `Info.plist`, `macos-14` CI job | Clean `cargo check/clippy/test` and `tauri build` on `aarch64-apple-darwin`; Windows CI 100% unchanged |
| **Phase 1** | `keymap.rs` + protocol capability/HID extensions, `monitors.rs` (CoreGraphics), `injector_macos.rs`, `hooks_macos.rs`, TCC permission banner | Bidirectional Windows 11 x64 ↔ Apple Silicon MacBook mouse, multi-click, drag, wheel, keyboard, modifier remap, seam leap/return, emergency release |
| **Phase 2** | macOS clipboard (text/PNG/files), Open URL/File (+ macOS blocklist), Session Lock/Sleep sync | Cross-OS copy-paste of text, screenshots, and files (> and < `stagingLimitMb`), URL/file handoff, lock/sleep sync |
| **Phase 3** | ScreenCaptureKit audio capture + CoreAudio playback + macOS media keys | Bidirectional Audio Bridge (48 kHz stereo) with Linked Mute + crash restore + active-audio media keys |
| **Phase 4** | Developer ID signing, notarization, GitHub Release `.dmg` + updater `darwin-aarch64`, optional Drag & Drop | Public signed Apple Silicon `.dmg` installer with working in-app updater |

---

## 8. Verification & Test Plan

### 8.1 Automated Unit & Integration Tests (All Platforms)
- **`keymap.rs`:** Exhaustive round-trip tests for alphanumeric, function, navigation, numpad, ISO/JIS, and modifier keys (Windows ↔ HID ↔ macOS `CGKeyCode`), plus `os_native` vs `physical` modifier remapping and legacy v1.x fallback without `hid_usage`.
- **`protocol.rs`:** Backward-compatibility serde tests verifying legacy Windows v1.x `Pair`/`KeyEvent` JSON deserializes cleanly and new fields default safely; `StreamHeader::ClipboardImage` `"png"` vs `"dib"` negotiation.
- **`input_logic.rs`:** Seam computation and `along_px` mapping between mixed-scale displays (e.g., Windows `2560×1440` next to MacBook Apple Silicon `1512×982` logical points).
- **`open_on_linked.rs`:** Safety guard tests rejecting `.app`, `.command`, `.pkg`, `.dmg`, `.sh`, `.scpt` on macOS in addition to Windows executables.
- **CI Gates (`AGENTS.md` §2):** All 5 quality gates green on Windows (`windows-latest`) AND Rust/frontend gates green on Apple Silicon (`macos-14`).

### 8.2 Manual Two-Machine Verification Matrix (Windows 11 x64 ↔ MacBook Apple Silicon)
1. **Discovery & Pairing:** Auto-discovery over LAN (UDP 4179), 6-digit PIN pairing, automatic fingerprint reconnect, **Forget** revocation.
2. **Windows Main → MacBook Linked:** Edge leap across 2D multi-monitor seams (built-in Retina + external monitor), smooth pointer motion at the **same visual speed as the Windows display** (no ~2× over-speed on Retina at `macPointerSensitivity = 1.0x`), `along_px` entry alignment, double/triple-click in Finder & browser, window dragging, scroll wheel, `Ctrl+C/V/Z` → `⌘C/V/Z` typing, `Ctrl+Alt+Esc` release, lock-screen `InputBlocked` notice.
3. **MacBook Main → Windows Linked:** Trackpad/mouse leap into Windows, raw delta smoothness at the **same visual speed as the macOS display** (no half-speed drift on a 1× Windows display), `⌘C` → `Ctrl+C` and `⌘C/V` → `Ctrl+C/V`, `Ctrl+Option+Esc` release, cursor visibility & association restored after sudden network drop.
4. **Continuity (Phases 2–3):** Cross-OS text, PNG screenshot, and large file copy-paste (`Fetch` + `Cancel` + `Show in Finder`/`Explorer`), Open URL/File with blocked-executable warning, Lock/Sleep sync, Audio Bridge latency & Linked Mute crash recovery.
