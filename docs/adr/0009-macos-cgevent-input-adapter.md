# ADR-0009: macOS CoreGraphics Input Adapter, Canonical HID Key Wire Format, and Sandbox-Free Distribution

- **Status:** Proposed (2026-12-09)
- **Deciders:** AnyLeap maintainers
- **Related:** [ADR-0002](0002-seamless-edge-leap-and-input-routing.md), [ADR-0003](0003-quic-transport-for-computer-link.md), [ADR-0004](0004-continuity-transfers-and-audio-bridge.md), [SPEC-36](../specs/SPEC-36-macos-apple-silicon-kvm.md)

## Context

AnyLeap's Computer Link (Shared Mouse & Keyboard) is Windows-only today. Every input seam is written against Win32: low-level capture uses `SetWindowsHookExW` (`WH_MOUSE_LL`, `WH_KEYBOARD_LL`), injection uses `SendInput`, monitor discovery uses `EnumDisplayMonitors`, and the wire `KeyEvent` carries Windows `wVk` virtual-key codes, Windows scan codes, and an `extended` flag.

Adding a macOS adapter (`SPEC-36`) creates four decisions that are expensive to reverse once peers and releases exist in the wild:

1. **What identifies a key on the wire.** Windows virtual-key codes are OS-specific; a keyboard layout difference on either side would silently swap characters. Whatever format ships must keep working with already-installed Windows peers on `anyleap-kvm/1`.
2. **How peers learn each other's platform and abilities.** Any protocol change must not break an un-updated Windows peer that sends the old `Pair`/`KeyEvent` shape.
3. **How injected macOS input avoids being re-captured.** A `CGEventTap` on the HID tap point observes events posted by the app itself; without a filter, injection would loop back into the outbound path and produce multiplying input.
4. **How the macOS app is distributed.** The macOS App Sandbox is mandatory only for Mac App Store distribution, and it forbids the exact APIs this feature needs.

## Decision

### 1. Canonical key identity is USB HID Usage Page `0x07`, with macOS as the only modifier-remap owner

- `KvmPacket::KeyEvent` gains an additive `#[serde(default)] hid_usage: Option<u16>` carrying a USB HID Keyboard/Keypad usage (page `0x07`, `0x04..=0xE7`). The legacy `key_code` / `scan_code` / `extended` fields stay in place and stay populated.
- A pure `src-tauri/src/kvm/keymap.rs` (compiled and unit-tested on Windows, macOS, and Linux) converts Windows scan codes, Windows virtual keys, and macOS `CGKeyCode`s to and from HID usage.
- **Modifier remapping (`Ctrl`↔`⌘`, `Win`↔`⌃`, `Alt`↔`⌥`) is applied only on the macOS side**, in both roles:
  - macOS **sender** remaps first, then derives **both** `hid_usage` and the legacy Windows fields from the already-remapped HID, so a `⌘C` reaches an un-updated Windows v1.x peer as `Ctrl+C`.
  - macOS **receiver** resolves `hid_usage` (falling back to `scan_code` for legacy senders), remaps, then maps to `CGKeyCode`.
  - Windows neither remaps nor reads a remap policy; it injects the legacy fields verbatim. The `crossOsModifierMap` setting is macOS-only and hidden on Windows.
- Rationale: keeping the Windows path byte-identical is the only way to guarantee that existing Windows↔Windows links, including peers that were never updated, keep behaving exactly as they do today. A shared remap table would force a Windows code change and a protocol reinterpretation.

### 2. Platform and capability advertisement is additive and self-describing

- `Pair` / `PairAck` gain `#[serde(default)] platform: Option<String>` (`"windows"` / `"macos"` / `"linux"`) and `#[serde(default)] capabilities: Vec<String>` (`hid_keys`, `png_clipboard`, `file_clipboard`, `drag_drop`, `audio_bridge`, `session_sync`, `open_on_linked`, `cursor_scheme`).
- Legacy fields and legacy peers are preserved: a peer that sends neither field is normalized to `platform = "windows"` with the legacy v1.x Windows capability set (which excludes `hid_keys` and `png_clipboard`).
- Unknown future packets and variants continue to be skipped by `read_frame_skip_unknown`, so adding fields is a one-way-compatible operation.
- Rationale: capability tokens describe what a peer *actually* does rather than inferring it from a version number, and they let each optional subsystem (clipboard images, audio, drag & drop) be gated per peer instead of per release.

### 3. Injected macOS events carry a dedicated marker to prevent capture loops

- Every injected event is created from a shared `CGEventSource` (`kCGEventSourceStateHIDSystemState`) and stamped with `kCGEventSourceUserData = 0x414C_4B56` (`ANYLEAP_INJECTED_TAG`).
- The capture tap passes such events straight through and never forwards them.
- Rationale: a loop between injection and capture is not a cosmetic bug — it can double every keystroke, or feed an infinite pointer stream into the peer. A user-data tag is the only mechanism CoreGraphics provides that survives the event's trip through WindowServer and remains readable in the tap callback.

### 4. App Sandbox stays disabled; macOS ships through a signed, notarized `.dmg`

- The app runs with **Hardened Runtime enabled** and **App Sandbox disabled**. `CGEventTapCreate` on `kCGHIDEventTap` and `CGEventPost` cannot operate inside the App Sandbox, which is fatal for both Computer Link roles.
- Distribution is a Developer ID Application-signed, notarized `.dmg` (Phase 4), installed by the user and granted Accessibility / Input Monitoring through TCC.
- The macOS App Store is explicitly **not** a distribution target, because satisfying the sandbox there would require dropping the feature rather than reimplementing it.
- Rationale: the alternative is no KVM on macOS at all. Keeping the sandbox off is a deliberate product decision, not an oversight, so it is recorded here rather than rediscovered during release engineering.

## Consequences

- **Positive:**
  - Windows code paths are untouched by macOS work, so Windows↔Windows links and Windows v1.x peers keep working without a migration step.
  - Key mapping becomes a pure, exhaustively unit-testable module that runs on all three CI platforms.
  - Capability negotiation gives a clean place to gate Phases 2–4 features per peer.
  - The injected-event tag and sandbox decision remove the two most likely "works in dev, fails in the field" failure modes before any code is written.
- **Negative:**
  - Two wire representations of the same key exist during the compatibility window; both must be populated by the macOS sender, and tests must cover the legacy path.
  - Modifier semantics differ by direction and must be documented for users (`os_native` vs `physical`), and only macOS users can change the setting.
  - Ad-hoc signed local builds change their CDHash on every rebuild and can lose TCC grants; a persistent self-signed certificate is needed for a comfortable development loop.
  - Sandbox-free distribution means no Mac App Store presence and a manual TCC onboarding flow.
- **Reversibility:**
  - The HID field and capability tokens are additive, so a future protocol revision can ignore them; removing them later requires only that every peer already supports the legacy fields.
  - Pointer delta normalization (`SPEC-36` §4.6) is adapter-local and never changes the wire unit, so it can be retuned or removed without affecting peers.
  - The sandbox decision is reversible only by dropping Computer Link from a hypothetical App Store build; it does not constrain any other feature.
