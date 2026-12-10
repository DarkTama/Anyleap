# SPEC-36 Implementation Plan — Apple Silicon macOS Support for Computer Link (Virtual KVM)

- **Spec:** [docs/specs/SPEC-36-macos-apple-silicon-kvm.md](../../specs/SPEC-36-macos-apple-silicon-kvm.md)
- **Date:** 2026-12-09
- **Target:** `aarch64-apple-darwin` (Apple Silicon) primary — built and manually verified on a MacBook Pro M1 Pro. `x86_64-apple-darwin` uses the same code paths and is expected to build, but is **builds, untested** (no Intel CI runner, no Intel hardware in the matrix).
- **Scope of this plan:** **Phase 0** (build / packaging / CI) and **Phase 1** (bidirectional Core KVM Windows ↔ macOS). Phases 2–3 get their own plans (PR 1b) and Phase 4 (signing / notarization / release) gets its own plan after Phase 3.
- **Status:** Draft (2026-12-09). The spec, this plan, and ADR-0009 are in review in PR #151; no implementation branch or PR (PR 2 onward) starts until that docs PR is merged.
- **Recommended Skills for Executor:** `test-driven-development`, `verification-before-completion`

---

## 1. Objective & Definition of Done

**Objective:** A user with a Windows 11 x64 PC and an Apple Silicon MacBook can run AnyLeap on both machines, pair them over LAN, and drive one machine's mouse, keyboard, and scroll wheel from the other in **both directions** — without regressing any existing Windows behaviour or quality gate.

**Definition of Done (Phase 0 + Phase 1):**

1. `npm run tauri build` produces a working `AnyLeap.app` / `.dmg` for `aarch64-apple-darwin` locally (unsigned is acceptable for Phase 0/1; Developer ID signing is Phase 4).
2. `.github/workflows/ci.yml` has a green `macos-14` job running the same five Rust/frontend gates as `windows-latest`.
3. `windows-latest` CI stays 100% green with **zero** behavioural change; the Windows NSIS installer still ships `adb`, `scrcpy`, `scrcpy-server`, `binaries/*.dll`, `binaries/vcam/*.dll`, `binaries/*.png`.
4. Bidirectional KVM works per SPEC-36 §8.2 on real hardware: pointer motion, multi-click, window drag, wheel, keyboard, `os_native` modifier remapping, seam leap/return across mixed-DPI displays, emergency release, and TCC onboarding.
5. Every PR is one squashed Conventional Commit, opened against `main` from `origin/main`, with the five quality gates reported in the PR body (AGENTS.md §1.2, §1.5, §2).

**Explicitly out of scope for this plan:** clipboard sync, Open URL/File, session lock/sleep, audio bridge, media keys, cross-PC drag & drop, `.cur`/`.ani` cursor schemes, notarization, release workflow changes. Those stay Windows-only and must be cleanly hidden on macOS (Phase 1 task P1.7).

---

## 2. Contribution & PR Strategy

AGENTS.md §1.5 requires one atomic squashed commit per feature and prohibits direct pushes to `main`. SPEC-36 is large enough that a single PR would be unreviewable, so this plan lands **five PRs** in a strict sequence (plus one parallel docs PR for Phases 2–3). Each PR is independently green and independently revertable.

| # | Branch | Type / Scope | Contents | Depends on |
|---|---|---|---|---|
| **PR 1** | `docs/spec-36-macos-kvm` | `docs(kvm)` | `docs/specs/SPEC-36-*.md`, this plan, `docs/adr/0009-macos-cgevent-input-adapter.md`, doc sync in `CONTEXT.md` / `docs/PLAN.md` / `docs/QUEUE.md` (#13 → `spec-draft`). **No code, no README build instructions yet.** | — |
| **PR 1b** | `docs/spec-36-phase2-phase3-plans` | `docs(kvm)` | Phase 2 plan (`macos-continuity-parity`) and Phase 3 plan (`macos-audio-bridge`) under `docs/superpowers/plans/`, plus the `CONTEXT.md` / `docs/PLAN.md` entries that reference them. Docs only; drafted **in parallel** with PR 2–5 once PR 1 is merged. | PR 1 |
| **PR 2** | `feat/kvm-macos-build-phase0` | `feat(kvm)` | Phase 0: `tauri.conf.json` split, `src-tauri/tauri.windows.conf.json`, `src-tauri/Info.plist`, macOS `Cargo.toml` target deps, hostname fallback, `fetch-binaries.js` macOS verification, `macos-14` CI job. | PR 1 |
| **PR 3** | `feat/kvm-macos-protocol-keymap` | `feat(kvm)` | Phase 1a: `keymap.rs`, platform/capability negotiation + `hid_usage` + `MouseWheelH` in `protocol.rs`, macOS monitor enumeration (`monitors.rs`), capability-aware `kvmStore`, and the macOS-only modifier/pointer settings. **No input hooks or injection yet** — Windows behaviour unchanged. | PR 2 |
| **PR 4** | `feat/kvm-macos-linked-pc` | `feat(kvm)` | Phase 1b: `injector_macos.rs` (MacBook as **Linked PC**), `ReleaseAll` / cursor visibility / modifier-flag state. Verifiable with Windows Main → Mac Linked. | PR 3 |
| **PR 5** | `feat/kvm-macos-main-pc` | `feat(kvm)` | Phase 1c: `hooks_macos.rs` (MacBook as **Main PC**), TCC permission command + **Computers** tab onboarding banner, emergency release, fail-safe cleanup, macOS capability UI gating. | PR 4 |

**Why split the spec PR from Phase 0:** AGENTS.md §3.1 requires an approved spec before implementation; a docs-only PR unblocks parallel workers (each worker branches from `origin/main` and needs the spec present) and keeps the review of ~330 lines of specification separate from build-system churn.

**Why split Phase 1 into three PRs:** PR 3 is 100% cross-platform pure logic (unit-testable on `windows-latest`, `macos-14`, and Linux), PR 4 is injection-only, PR 5 is capture-only. Splitting keeps the macOS `CGEventTap` concurrency review (the riskiest code) isolated.

**Merge order:** PR 1 → 2 → 3 → 4 → 5; PR 1b may be opened at any point after PR 1 and merged independently. Always `git rebase` onto the latest `origin/main` before opening the next PR. Never merge a PR on your own — report the link and wait for explicit approval (AGENTS.md §1.5).

**Contribution path:** external contributors use the fork workflow described in `CONTRIBUTING.md`, opening PRs against the upstream repository's `main`.

**Commit message templates:**

```text
docs(kvm): author SPEC-36 Apple Silicon macOS Computer Link support, implementation plan, and ADR-0009 (SPEC-36)
feat(kvm): split Tauri bundle config and add macOS Apple Silicon build + CI support (SPEC-36)
feat(kvm): add canonical HID keymap, platform capability negotiation, and CoreGraphics monitors (SPEC-36)
feat(kvm): inject mouse, keyboard, and scroll input on macOS Linked PCs (SPEC-36)
feat(kvm): capture macOS input via CGEventTap and add TCC permission onboarding (SPEC-36)
```

---

## 3. Verified Baseline (as of `511e5ad`)

These facts were re-confirmed while writing this plan; every task below builds on them.

| Area | Verified state | File |
|---|---|---|
| Bundle resources | Windows DLL globs are unconditional; `bundle.targets` mixes `nsis`/`deb`/`appimage` with `app`/`dmg`; `bundle.windows.nsis.installerHooks` is global | `src-tauri/tauri.conf.json` |
| Rust deps | Only `[target.'cfg(windows)'.dependencies]` exists; no macOS section | `src-tauri/Cargo.toml` |
| Virtual camera crate | `anyleap-vcam` is a `cdylib` whose only real deps are Windows-only; must be proven buildable/skippable on macOS | `crates/anyleap-vcam/Cargo.toml`, `crates/anyleap-vcam-ipc/src/lib.rs` |
| CI | `windows` job (full gates) + `linux-check` (informational `cargo check`); no macOS runner | `.github/workflows/ci.yml` |
| Release | `runs-on: windows-latest` only | `.github/workflows/release.yml` |
| Protocol | `Pair` / `PairAck` carry only `computer_id`, `name`, `pin`, `monitors`; `KeyEvent` has `key_code`/`scan_code`/`is_down`/`extended`; `TransferEvent::ClipboardImage { data }` vs `StreamHeader::ClipboardImage { format }` | `src-tauri/src/kvm/protocol.rs:73-96`, `:330`, `:390`, `read_frame_skip_unknown:481` |
| Monitors | `MonitorDisplay` has no `scale_factor`; non-Windows falls back to a hardcoded `1920x1080` | `src-tauri/src/kvm/monitors.rs:1-23` |
| Injection | Windows `SendInput` behind `#[cfg(windows)]`; `#[cfg(not(windows))]` no-ops | `src-tauri/src/kvm/injector.rs:429-620` |
| Capture | `HookController` (`:785`), `start_hooks` (`:1061`), `stop_hooks` (`:1354`) — Windows-only bodies | `src-tauri/src/kvm/hooks.rs` |
| Hostname | `COMPUTERNAME` → `HOSTNAME` → `"AnyLeap-PC"` | `src-tauri/src/kvm/commands.rs:1672-1674` |
| Sidecars | `darwin`/`arm64` triple + `scrcpy-macos-aarch64-v5.0.1.tar.gz` SHA-256 already handled | `scripts/fetch-binaries.js:47-68` |
| Command registry | `kvm_*` commands registered in one `invoke_handler` | `src-tauri/src/lib.rs:111-143` |
| Module surface | Flat `pub mod` list in `kvm/mod.rs` (no platform submodules yet) | `src-tauri/src/kvm/mod.rs` |

---

## 4. Phase 0 — Build, Packaging & Apple Silicon Readiness

**Exit criteria:** `cargo check/clippy/test --workspace` and `npm run tauri build` succeed on `aarch64-apple-darwin`; `macos-14` CI is green; the Windows installer contents and CI are byte-for-byte equivalent in behaviour.

### P0.1 — Split platform-specific Tauri bundle config

**Files:** `src-tauri/tauri.conf.json`, `src-tauri/tauri.windows.conf.json` *(new)*

1. `src-tauri/tauri.conf.json` keeps only platform-neutral config:
   - `bundle.externalBin`: `["binaries/adb", "binaries/scrcpy"]`
   - `bundle.resources`: `{ "binaries/scrcpy-server": "scrcpy-res/scrcpy-server" }`
   - Move `nsis` out of `bundle.targets` (leave `["app", "dmg", "deb", "appimage"]`; Tauri ignores non-applicable targets, but keeping `nsis` out of the shared file prevents a macOS build attempting an NSIS target).
   - Add `bundle.macOS`: `{ "minimumSystemVersion": "13.0", "entitlements": null }` (entitlements file wired in Phase 4).
2. `src-tauri/tauri.windows.conf.json` *(new)* — auto-merged by Tauri v2 on Windows builds:
   ```json
   {
     "bundle": {
       "targets": ["nsis"],
       "windows": { "nsis": { "installerHooks": "nsis/hooks.nsh" } },
       "resources": {
         "binaries/dll/*.dll": "",
         "binaries/vcam/*.dll": "vcam",
         "binaries/*.png": ""
       }
     }
   }
   ```
   Tauri merges platform config by **replacing arrays wholesale**, so the Windows overlay must restate every target it needs: `["nsis"]` only — `app`/`dmg` belong to macOS and `deb`/`appimage` to Linux.
3. **Verify merge semantics, not assumptions:** build the Windows installer and diff the produced file list (`7z l AnyLeap_*_x64-setup.exe`) against `main`; build the macOS `.app` and confirm `Contents/Resources/scrcpy-res/scrcpy-server` exists and no `vcam` directory is produced.
4. **Window icon on macOS after moving `binaries/*.png` to the Windows overlay:** confirm the bundled `scrcpy` still shows a window icon and prints no missing-icon/resource warning on macOS. If it warns, stage the minimal PNG next to the macOS sidecar instead of moving the glob back into the shared config.
5. Keep the Linux `linux-check` CI job's placeholder files unchanged.

**Tests:** This is config; verification is the two packaging diffs above plus `tauri build` on both OSes.

### P0.2 — Verify macOS sidecar staging

**Files:** `scripts/fetch-binaries.js` *(only if a gap is found)*

1. Run `npm run fetch-binaries` on `darwin/arm64`; assert `src-tauri/binaries/adb-aarch64-apple-darwin`, `scrcpy-aarch64-apple-darwin`, and `scrcpy-server` exist and are mode `0o755`.
2. Confirm `src-tauri/binaries/*` stays gitignored and that `postinstall` works on a clean macOS checkout (CI covers this in P0.6).
3. Confirm the macOS sidecar still renders its window icon after `binaries/*.png` moved to the Windows overlay (see P0.1 step 4), and that no missing-icon warning is printed when launching `scrcpy`.
4. Only edit the script if a permission or path bug appears — do not refactor it in this PR.

### P0.3 — macOS Rust target dependencies

**Files:** `src-tauri/Cargo.toml`, `Cargo.lock`

```toml
[target.'cfg(target_os = "macos")'.dependencies]
core-foundation = "0.10"
core-graphics = "0.24"
objc2 = "0.6"
objc2-foundation = "0.3"
objc2-app-kit = "0.3"
```

- Verify the resolved versions in `Cargo.lock` and confirm the Windows dependency set is unchanged (`git diff Cargo.lock` must only add macOS-only entries).
- Confirm `crates/anyleap-vcam` and `anyleap-vcam-ipc` compile on macOS. If the `cdylib` cannot build, gate the crate with `#![cfg(windows)]`-style guards **or** add `--exclude anyleap-vcam` to the macOS CI clippy/test commands — decide based on the actual error, and document the choice in the PR body.
- Add `objc2-screen-capture-kit` / audio crates only in Phase 3, not here.

### P0.4 — Hostname resolution on macOS

**Files:** `src-tauri/src/kvm/commands.rs`

1. Extract the inline lookup at `commands.rs:1672-1674` into `fn local_computer_name() -> String` with a small pure helper `fn pick_computer_name(sc_name: Option<String>, posix: Option<String>) -> String` (trim `.local`, reject empty/whitespace, fall back to `"AnyLeap-PC"`).
2. `#[cfg(target_os = "macos")]` source: `SCDynamicStoreCopyComputerName` (CoreFoundation) → `NSHost.currentHost.localizedName` → `gethostname()`.
3. `#[cfg(windows)]` keeps `COMPUTERNAME` first, then `HOSTNAME` (no behaviour change).
4. Unit tests for the pure helper: empty strings, `"MacBook-Pro.local"` → `"MacBook-Pro"`, whitespace, `None` fallback.

### P0.5 — `Info.plist`

**Files:** `src-tauri/Info.plist` *(new)*

- `NSLocalNetworkUsageDescription`: *"AnyLeap uses your local network to discover and securely connect to your other computers for Shared Mouse & Keyboard."*
- **No audio usage key in Phase 0.** `NSAudioCaptureUsageDescription` belongs to Core Audio process taps (macOS 14.2+), while ScreenCaptureKit audio capture is gated by the **Screen & System Audio Recording** TCC permission and needs no `Info.plist` key. Phase 3 chooses the audio API (ScreenCaptureKit `SCStream` vs Core Audio process tap) and adds the matching plist key and privacy string in the same change.
- Verify the plist is merged into `AnyLeap.app/Contents/Info.plist` by inspecting the built bundle (Tauri merges `src-tauri/Info.plist` automatically).

### P0.6 — `macos-14` CI job

**Files:** `.github/workflows/ci.yml`

Add a **required** `macos-check` job (`runs-on: macos-14`):

```yaml
- npm ci                 # postinstall already runs scripts/fetch-binaries.js
- npm test
- npm run build
- cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check
- cargo clippy --workspace --all-targets --locked -- -D warnings
- cargo check --workspace --all-targets --locked
- cargo test --workspace --locked
```

- `continue-on-error` may be used only on throwaway iteration commits while bringing the job up; **the merged Phase 0 commit must have it removed**, so `macos-check` is a required job — never a permanent informational one (unlike `linux-check`).
- No separate `npm run fetch-binaries` step: `npm ci`'s `postinstall` already runs it, matching SPEC-36 §3.5.
- Do **not** run a full `tauri build` in CI yet (runner minutes + code signing); do it locally once and record the result in the PR body. A `macos-bundle` job is a Phase 4 deliverable alongside signing.
- Confirm `npm run check:tauri-versions` passes on macOS (it is currently only run in the Windows job).

### P0.7 — Documentation sync for Phase 0

PR 1 already landed the spec, ADR-0009, the `CONTEXT.md` glossary entries, the `docs/PLAN.md` section, and `docs/QUEUE.md` #13 as `spec-draft`. P0.7 only flips and extends that state once the macOS build actually works:

- `README.md`: add the `### macOS (Apple Silicon) — build from source` section (macOS 13+ / Xcode Command Line Tools / Rust / Node, `npm ci`, `cargo check --target aarch64-apple-darwin`, `npm run tauri build -- --target aarch64-apple-darwin`, and the TCC-grant note). Keep the single `Status & safety` banner sentence at *planned* until Phase 4 ships a signed `.dmg`.
- `docs/QUEUE.md` #13: `spec-draft` → `in-progress`.
- `docs/specs/SPEC-36-*.md`: `Status: Draft` → `Status: In Progress`. Do **not** write `Implemented so far:` until Phase 1 merges; similarly keep `docs/PLAN.md` at `Proposed:` → `In progress:` for the build/packaging bullet only.
- `CONTEXT.md`: no change expected — PR 1 already added the macOS glossary.

### Phase 0 verification checklist

```powershell
# Windows (must be unchanged)
npm test
cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets --locked -- -D warnings
cargo check --manifest-path src-tauri/Cargo.toml
cargo test --manifest-path src-tauri/Cargo.toml
npm run build
npm run tauri build   # inspect NSIS file list

# macOS 14+ / Apple Silicon (new)
npm ci          # postinstall already runs scripts/fetch-binaries.js
npm test && npm run build
cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo check --workspace --all-targets --locked
cargo test --workspace --locked
npm run tauri build -- --target aarch64-apple-darwin   # .app + .dmg
```

---

## 5. Phase 1 — Core Bidirectional KVM

**Exit criteria (SPEC-36 §7):** Windows 11 x64 ↔ Apple Silicon MacBook mouse motion, multi-click, drag, wheel, keyboard, modifier remap, seam leap/return, and emergency release all work in both directions; TCC permissions are discoverable and actionable from the UI.

### P1.1 — `keymap.rs` (pure, platform-independent)

**Files:** `src-tauri/src/kvm/keymap.rs` *(new)*, `src-tauri/src/kvm/mod.rs`

Public API (exact names to be finalised in review, but the plan commits to these semantics):

```rust
pub fn win_scancode_to_hid(scan_code: u16, extended: bool, vk: u16) -> Option<u16>;
pub fn hid_to_win(hid: u16) -> Option<(u16 /*vk*/, u16 /*scan*/, bool /*extended*/)>;
pub fn mac_cgkeycode_to_hid(cg_keycode: u16) -> Option<u16>;
pub fn hid_to_mac_cgkeycode(hid: u16) -> Option<u16>;
pub enum ModifierPolicy { OsNative, Physical }
pub fn remap_modifiers(hid: u16, peer_platform: Platform, policy: ModifierPolicy) -> u16;
```

- Coverage: alphanumeric, modifiers, function keys `F1..=F20`, navigation cluster (arrows, Home/End/PgUp/PgDn/Insert/Delete), numpad, ISO/JIS extra keys.
- `remap_modifiers` is **only ever called by the macOS adapters** (Main PC sender and Linked PC receiver); Windows code never calls it. It fires only on cross-OS links (`Platform::Windows` ↔ `Platform::MacOs`), and same-OS links return `hid` unchanged. Keeping the table macOS-side is what preserves Windows v1.x compatibility.
- Tests (run on Windows, macOS, and Linux): round-trip properties, table uniqueness (no two CG keycodes map to one HID usage and vice versa), the full `os_native` and `physical` matrices, and legacy fallback when `hid_usage` is `None`.

### P1.2 — Protocol & capability negotiation

**Files:** `src-tauri/src/kvm/protocol.rs`, `client.rs`, `server.rs`, plus frontend types

1. `KvmPacket::Pair` / `PairAck`: add `#[serde(default)] platform: Option<String>` and `#[serde(default)] capabilities: Vec<String>`.
2. `KvmPacket::KeyEvent`: add `#[serde(default)] hid_usage: Option<u16>`.
3. New `KvmPacket::MouseWheelH { delta: i32 }` (older peers skip it via `read_frame_skip_unknown`).
4. New `kvm/capabilities.rs` (or a `pub mod capabilities` block in `protocol.rs`) with the tokens from SPEC-36 §4.1 as `const &str` values and:
   - `fn normalize_peer_platform(p: &Option<String>) -> Platform` (`None` → `Windows`),
   - `fn legacy_v1_capabilities() -> Vec<String>` (everything except `hid_keys` / `png_clipboard`).
5. `client.rs` / `server.rs`: populate the new fields on outbound `Pair`/`PairAck`; store negotiated peer platform + capabilities in session state and expose a getter used by the injector.
6. Serde tests: legacy v1.x JSON payloads (without the new fields) deserialize; unknown future variants are skipped by `read_frame_skip_unknown`; `ClipboardImage` `"png"`/`"dib"` round-trip (format only — behaviour lands in Phase 2).
7. Frontend: extend `src/services/kvmService.ts` types and `src/stores/kvmStore.ts` with `peerPlatform` / `peerCapabilities`; add the **macOS-only** settings `crossOsModifierMap: "os_native" | "physical"` and `macPointerSensitivity: 0.5..2.0` (default `1.0`), persisted through the existing settings plumbing (`MouseKeyboardSection.tsx`) and **hidden on Windows** — macOS is the single owner of both. Vitest coverage for the store defaults, the settings round-trip, and that the controls do not render on Windows.
8. Pointer units: no new wire field. `UdpMouseDelta` stays raw physical-pixel-equivalent; the macOS adapter derives scaling from `MonitorDisplay.scale_factor` plus `macPointerSensitivity` per SPEC-36 §4.6.

### P1.3 — macOS monitor enumeration (`monitors.rs`)

**Files:** `src-tauri/src/kvm/monitors.rs`

1. Add `#[serde(default)] scale_factor: Option<f32>` to `MonitorDisplay` (Windows keeps `None`).
2. `#[cfg(target_os = "macos")]` `get_local_monitors()`: `CGGetActiveDisplayList` → `CGDisplayBounds` (logical points) → `CGDisplayIsMain` → `CGDisplayCreateUUIDFromDisplayID` for a stable `macos-display-<uuid>` id (fallback `macos-display-<id>`); `scale_factor = CGDisplayModeGetPixelWidth / bounds.width`.
3. Register `CGDisplayRegisterReconfigurationCallback` on app start; on change, refresh monitors and re-emit the same topology event the Windows hot-plug path uses (SPEC-24 parity).
4. Keep the `#[cfg(not(windows))]` hardcoded fallback for Linux only — macOS must never hit it.
5. Tests: pure conversion helpers (`CGPoint`/`CGRect` → `ScreenRect`) and the `scale_factor` computation, tested with synthetic values so no display hardware is required.

### P1.4 — Input injection on macOS (Linked PC)

**Files:** `src-tauri/src/kvm/injector_macos.rs` *(new)*, `src-tauri/src/kvm/injector.rs`, `src-tauri/src/kvm/mod.rs`

1. Split `injector.rs` into a thin platform dispatcher + `injector_macos.rs`; keep Windows code and its `#[cfg(windows)]` blocks untouched to minimise review noise.
2. Public API change: `inject_key(...)` must accept `hid_usage: Option<u16>` in addition to the legacy fields, and `inject_mouse_wheel_h(delta)` is added. Update the Windows implementation to ignore `hid_usage` (**behaviour identical, no modifier remap on Windows**) and add a regression test asserting the same `INPUT` struct is produced for legacy inputs.
3. macOS implementation per SPEC-36 §5.3:
   - shared `CGEventSource(kCGEventSourceStateHIDSystemState)`, every event stamped `kCGEventSourceUserData = 0x414C_4B56`;
   - logical cursor `(cx, cy)` clamped on `CursorEnter`, updated by `UdpMouseDelta`;
   - delta normalization per SPEC-36 §4.6 (`points = (wire_px / target_monitor.scale_factor) × macPointerSensitivity`) with an `f32` fractional remainder accumulator per axis, so Retina targets move at the same visual speed as a Windows display and a higher sensitivity factor means a faster pointer;
   - `LeftMouseDragged` / `RightMouseDragged` / `OtherMouseDragged` while a button is held, `kCGMouseEventDeltaX/Y` set, `CGWarpMouseCursorPosition` + `CGAssociateMouseAndMouseCursorPosition(true)` on entry;
   - click-state tracker (`last_down_time`, `last_down_pos`, `last_button`, `click_count`, ~500 ms / ~5 pt) applied to both down and up;
   - keyboard resolution: `hid = hid_usage.or_else(win_scancode_to_hid)`, then `remap_modifiers` **only when the peer is Windows** (macOS owns the mapping), then `hid_to_mac_cgkeycode`; modifier flag tracking with `kCGEventFlagsChanged` for modifiers and `CGEventSetFlags` on regular keys;
   - `release_all()` on `ReleaseAll` / `EmergencyRelease` / disconnect;
   - seam return via `input_logic.rs` math; `AXIsProcessTrusted()` / `IsSecureEventInputEnabled()` checks rate-limited to 2 s through `note_input_blocked`.
4. Testability: extract `ClickStateTracker` and `ModifierFlags` as pure structs with unit tests on all platforms; the CGEvent calls stay thin and are manually verified.

### P1.5 — Input capture on macOS (Main PC)

**Files:** `src-tauri/src/kvm/hooks_macos.rs` *(new)*, `src-tauri/src/kvm/hooks.rs`, `src-tauri/src/kvm/mod.rs`

1. `HookController::start_hooks` / `stop_hooks` gain `#[cfg(target_os = "macos")]` bodies that spawn a dedicated `CFRunLoopRun()` thread with `CGEventTapCreate(kCGHIDEventTap, kCGHeadInsertEventTap, kCGEventTapOptionDefault, …)`.
2. Mask: `MouseMoved`, `Left/Right/OtherMouseDown/Up/Dragged`, `ScrollWheel`, `KeyDown`, `KeyUp`, `FlagsChanged`.
3. Self-event filter: pass through events whose `kCGEventSourceUserData == 0x414C_4B56`.
4. `kCGEventTapDisabledByTimeout` / `kCGEventTapDisabledByUserInput` → re-enable the tap immediately (`CGEventTapEnable(tap, true)`) and log a `DebugEvent`; the callback stays strictly non-blocking (bounded channel to the async runtime). The Windows cursor-drift watchdog (#141/#143) is a hook-specific mechanism and does not cover a disabled tap, so macOS needs this re-arm plus a periodic heartbeat that verifies the tap is still enabled (see §7).
5. Trapping per SPEC-36 §5.4: idle → `input_logic.rs` dwell/deadzone; trapped → `CGAssociateMouseAndMouseCursorPosition(false)` + `CGDisplayHideCursor`, read `kCGMouseEventDeltaX/Y`, normalize them to wire pixels per SPEC-36 §4.6 (`× local monitor scale_factor × macPointerSensitivity`, fractional remainder accumulator), forward deltas/buttons/scroll/keys, return `NULL` to suppress local delivery.
6. Emergency release: `Ctrl+Option+Esc` always; `Scroll Lock` / `Pause` when an external keyboard sends them; existing `kvm_emergency_release` command path.
7. Fail-safe cleanup on `CursorReturn`, emergency release, peer disconnect, `stop_hooks`, panic hook, and app exit: `CGAssociateMouseAndMouseCursorPosition(true)` + `CGDisplayShowCursor(kCGNullDirectDisplay)`.
8. Tests: pure shortcut detection (`Ctrl+Option+Esc` + modifiers), trap-state transitions, and delta clamping — no event tap required.

### P1.6 — TCC permission pre-flight & onboarding UI

**Files:** `src-tauri/src/kvm/commands.rs`, `src-tauri/src/lib.rs`, `src/services/kvmService.ts`, `src/components/computers/ComputersView.tsx`, `src/components/computers/MacPermissionBanner.tsx` *(new)*

1. New Tauri command `kvm_get_platform_permissions()` registered in `lib.rs`:
   - Windows: every field `"not_applicable"` (zero UI change);
   - macOS: `accessibility` via `AXIsProcessTrusted()`, `inputMonitoring` via `IOHIDCheckAccess(kIOHIDRequestTypeListenEvent)`, `screenAudioRecording` via `CGPreflightScreenCaptureAccess()`;
   - Linux: `"not_applicable"`.
2. Frontend banner (Ink & Gold, existing card primitives) shown only when a required permission is `"denied"`, with deep links `x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility` / `…Privacy_ListenEvent`, a **Check again** button, and the Local Network hint for macOS Sequoia+.
3. Vitest: renders nothing on Windows, renders the correct rows on macOS, and the "Check again" action re-invokes the command (mock `invoke`).
4. **Updater gate on macOS:** disable the `tauri-plugin-updater` check on macOS until the Phase 4 release job publishes a `darwin-aarch64` entry in `latest.json`, otherwise every check fails with an error toast. Hide the **Update** UI affordance on macOS in the same change and re-enable it in the Phase 4 plan.

### P1.7 — Capability-based UI gating on macOS

**Files:** `src/stores/kvmStore.ts`, `src/components/settings/MouseKeyboardSection.tsx`, `src/components/settings/ClipboardFilesSection.tsx`, `src/components/settings/AudioMediaPowerSection.tsx`, `src/components/computers/ComputersView.tsx`

- Hide (not merely disable) Windows-only controls on macOS until their phase lands: cursor scheme, drag & drop, audio bridge, media keys, Open URL/File, session sync, clipboard image format.
- Drive it from the platform value returned by `kvm_get_platform_permissions()` (single source of truth) rather than `navigator.userAgent`.
- Vitest snapshots for both platform variants; Windows DOM must be unchanged (snapshot review).

### P1.8 — Verify no Windows regression in the KVM hot path

- Re-read the Windows `injector.rs` / `hooks.rs` diffs line by line in the PR; the only intended change is the `inject_key` signature and the new `MouseWheelH` hook.
- Assert in review that **no modifier remap table and no `crossOsModifierMap` / `macPointerSensitivity` read exists in any Windows code path** — Windows must inject the legacy fields verbatim and treat deltas as pixels.
- Run the existing KVM unit tests plus the two-machine manual matrix (§6) on Windows↔Windows.

### P1.9 — Documentation sync

- `README.md` → `## Features`: describe Windows ↔ Apple Silicon Shared Mouse & Keyboard, with a **"requires macOS 13+ and manual TCC grants"** caveat; do not claim a signed release.
- `CONTEXT.md`: only update if Phase 1 introduced terminology not already added in PR 1.
- `docs/PLAN.md`: mark the macOS milestone Phase 0/1 as shipped.
- `docs/QUEUE.md` #13: update to "Phase 1 shipped, Phases 2–4 pending".
- `docs/specs/SPEC-36-*.md`: `Status: In Progress` with an `Implemented so far: Phase 0 + Phase 1` line; Phases 2–4 stay listed as pending until their own PRs land.
- ADR-0009 already landed in PR 1; only flip its `Status:` to `Accepted` if the Phase 1 implementation matches the recorded decisions.

---

## 6. Manual Two-Machine Verification Matrix

Hardware available (confirmed 2026-12-09): a **MacBook Pro M1 Pro** running macOS 13+ plus a Windows 11 x64 PC. Run this matrix after PR 4 (Linked PC) and re-run after PR 5 (Main PC). It mirrors SPEC-36 §8.2 and cannot be automated; record the macOS version and the display layout used in each PR body.

| # | Scenario | Expected |
|---|---|---|
| 1 | LAN discovery + 6-digit PIN pairing, then automatic fingerprint reconnect, then **Forget** | Peer appears/connects/revokes correctly on both OSes |
| 2 | Windows Main → Mac Linked: leap across Retina + external monitor seams | Pointer lands at `along_px` with no 2× drift; **pointer speed matches the Windows display** (no ~2× over-speed on Retina at `macPointerSensitivity = 1.0x`); perimeter crossing returns cleanly |
| 3 | Double/triple-click in Finder and a browser | Both register natively |
| 4 | Window drag and text selection on the Mac | Uses `*MouseDragged`, no dropped drag |
| 5 | Scroll wheel + trackpad horizontal swipe | Vertical and horizontal scroll behave per configured natural-scrolling setting |
| 6 | `Ctrl+C/V/Z` from a Windows keyboard | Acts as `⌘C/V/Z` on the Mac |
| 7 | `Ctrl+Alt+Esc` / `Ctrl+Option+Esc` emergency release | Cursor returns and is visible on both machines |
| 8 | macOS lock screen / password prompt while linked | `InputBlocked` notice with `secure_input` / `*_denied` reason; no stuck modifiers |
| 9 | Mac Main → Windows Linked: trackpad leap into Windows | Raw deltas smooth at the **same visual speed as the Mac display** (no half-speed drift on a 1× Windows display), no warp feedback loop |
| 10 | `⌘C/V` from the Mac keyboard | Acts as `Ctrl+C/V` on Windows |
| 11 | Sudden network drop while trapped | Cursor association and visibility restored on both sides |
| 12 | TCC denied → banner → grant → **Check again** | Banner disappears, KVM works without restarting the app |

---

## 7. Risk Register

| Risk | Impact | Mitigation |
|---|---|---|
| Ad-hoc code signatures change the CDHash on every rebuild, silently revoking TCC grants | Dev-loop friction, false "input does not work" reports | **Decision 2026-12-09: ad-hoc signing is accepted for Phases 0–1** (Developer ID is deferred to Phase 4). Mitigate with a persistent self-signed cert in the login keychain (`APPLE_SIGNING_IDENTITY`) for dev builds, keep the TCC onboarding banner + **Check again** as the recovery path, and document re-toggling TCC after rebuilds in the PR body |
| `CGEventTap` requires Accessibility permission before it returns events | Cannot be exercised in CI | Keep all tap logic behind pure, unit-tested state machines; the tap callback stays a thin adapter; manual matrix covers it |
| `CGEventTap` timeouts silently disable capture | Cursor gets stuck on the Main PC | macOS re-arms the tap inside the callback (`CGEventTapEnable(tap, true)`) and a periodic heartbeat re-checks that it is still enabled. The Windows cursor-drift watchdog (#141/#143) targets `WH_MOUSE_LL`/`WH_KEYBOARD_LL` only and does **not** transfer to CoreGraphics, so macOS needs its own detection plus a user-visible notice |
| Tauri platform config merge behaves differently than assumed (arrays replace, objects merge) | Windows installer loses DLLs | Explicit installer file-list diff in P0.1 and CI packaging check |
| `anyleap-vcam` `cdylib` fails to build on macOS | Blocks `cargo check --workspace` and the macOS CI job | Decide on `#![cfg(windows)]` guards vs `--exclude anyleap-vcam` in P0.3 based on the real error, and document it |
| `Cargo.lock` churn from new macOS deps | Noisy diffs, dependabot conflicts | Pin minor versions, audit the lockfile diff, land PR 2 quickly |
| macOS runner cost/time | Slow CI | Phase 0 runs only the five gates; full `.dmg` bundling stays local until the Phase 4 release job |
| Mixed-DPI coordinate drift (Retina 2× vs external 1×) | Seams land at the wrong pixel | `MonitorDisplay` reports logical points + `scale_factor`; add a unit test using a synthetic `1512×982` next to `2560×1440` |
| Pointer speed mismatch (Windows raw px vs macOS logical points) | Cursor feels ~2× too fast over a Retina Linked PC, or half-speed when a Mac Main PC drives a 1× Windows display | SPEC-36 §4.6 normalization by `scale_factor` with an `f32` fractional remainder accumulator, plus macOS-only `macPointerSensitivity` (`0.5x–2.0x`, default `1.0x`); verify with §6 rows 2 and 9 |
| `CGDisplayHideCursor` ignored while AnyLeap is not frontmost (Main Mac, `TrapPhase::Trapped`) | A frozen, visible cursor on the MacBook with no indication that input is remote | **Verify on the M1 Pro in PR 5.** If WindowServer ignores the hide request from a background process, fall back to one of: parking the decoupled cursor at a display corner via `CGWarpMouseCursorPosition` so it is not visible in the working area, hiding it with `NSCursor.hide` for the trapped interval, or covering the seam edge with a temporary transparent borderless `NSWindow`; re-assert on a short timer and record which option was needed in the debug log and the ADR follow-up |
| Secure Event Input on the Main Mac (`IsSecureEventInputEnabled()`) stops keyboard events reaching the tap | Keys silently stop forwarding while the pointer still moves; the user assumes the link is broken | Detect the flag (rate-limited) and surface the existing `InputBlocked { reason: "secure_input" }` notice on both PCs; **verify in PR 5** with a password prompt and Terminal Secure Keyboard Entry |
| Audio permission vs `Info.plist` key mismatch | Shipping `NSAudioCaptureUsageDescription` for an API that does not use it (or omitting it for one that does) is misleading and a review red flag | Phase 0 ships **no** audio key. Phase 3 picks ScreenCaptureKit `SCStream` (Screen & System Audio Recording TCC, no plist key) or a Core Audio process tap (macOS 14.2+, needs `NSAudioCaptureUsageDescription`) and adds the matching key and privacy string in the same change |
| Auto-updater on macOS before Phase 4 | The in-app updater looks for a `darwin-aarch64` target that `latest.json` does not publish yet, so every check fails with an error toast | Gate update checks off on macOS until the Phase 4 release job publishes `darwin-aarch64` (P1.6 item 4 hides the Update affordance too) and revisit the enablement in the Phase 4 plan |
| Legacy Windows v1.x peers receive unknown packets | Broken links after an update | Additive `#[serde(default)]` fields plus `read_frame_skip_unknown`; explicit legacy serde tests in P1.2 |
| Scope creep toward Phases 2–4 | Phase 1 never ships | §1 non-goals are enforced by P1.7 UI gating; Phases 2–4 get their own plans |

---

## 8. Decisions

Maintainer decisions recorded during review of the docs PR (no implementation starts before that PR merges):

| # | Question | Decision |
|---|---|---|
| 1 | Apple Silicon hardware for the manual matrix | **Yes — MacBook Pro M1 Pro (macOS 13+).** PR 4 and PR 5 must include completed §6 results before merge; no "manual verification pending" merges. |
| 2 | Code signing for Phases 0–1 | **Ad-hoc signing approved.** Developer ID + notarization stays a Phase 4 deliverable; a persistent self-signed cert is recommended for local dev to avoid TCC churn. |
| 3 | PR granularity | **Approved: five PRs** (PR 1 docs, PR 2 Phase 0, PR 3 Phase 1a, PR 4 Phase 1b, PR 5 Phase 1c). |
| 4 | Phase 2/3 planning | **Draft in parallel** as docs-only PR 1b after PR 1 merges; no Phase 2/3 code before Phase 1 ships. |
| 5 | Modifier remap ownership | **macOS only**, in both roles (sender and receiver). Windows contains no remap table and injects the legacy fields verbatim, so Windows v1.x peers keep working unchanged. `crossOsModifierMap` is a macOS-only setting and is hidden on Windows. |
| 6 | Status wording | `SPEC-36` stays **`Draft`** while this docs PR is open, and `docs/QUEUE.md` #13 stays **`spec-draft`**; `docs/PLAN.md` uses **`Proposed:`** until approval. After the PR merges: `Draft` → `In Progress` (PR 2), then `Implemented so far: Phase 0 + Phase 1` once Phase 1 merges. Never write "Settled" before approval. |
| 7 | Where the ADR lives | **In PR 1** (`docs/adr/0009-macos-cgevent-input-adapter.md`). It is not an implementation-phase deliverable, so P1.9 only flips its `Status:` to `Accepted` if Phase 1 matches the recorded decisions. |

---

## 9. Execution Order (summary)

```text
PR 1  docs(spec-36)                    spec + plan + ADR-0009 + doc sync
  ├─ PR 1b docs(spec-36 phase 2/3)     parallel: Phase 2 + Phase 3 plans only
  └─ PR 2  feat(kvm) Phase 0           build config, Info.plist, deps, hostname, macos CI
       └─ PR 3  feat(kvm) Phase 1a     keymap + protocol/capabilities + monitors + settings
            └─ PR 4  feat(kvm) Phase 1b  injector_macos (Linked PC)      ← manual §6
                 └─ PR 5  feat(kvm) Phase 1c  hooks_macos (Main PC) + TCC UI
                      └─ manual matrix §6 on M1 Pro → Phase 2 code
```

Each arrow is a rebase onto the latest `origin/main` plus a full five-gate run before the PR is opened. PR 1b does not block PR 2.
