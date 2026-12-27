# Plan — AnyLeap *(working title)*

_Planning doc. Last updated: 2026-06-22._

## Vision

A friendly desktop app that connects an Android phone to a PC **wirelessly with as little friction as a vendor "PC connection" feature**, then mirrors and controls it via scrcpy — with **every scrcpy option available as a GUI control**, never as a typed command.

The differentiator is not mirroring (scrcpy already nails that) — it's the **connection experience**: scan a QR or tap once, and you're mirroring; reconnect automatically next time.

## Problem

- scrcpy is powerful but CLI-only; remembering flags and pairing wirelessly is tedious.
- Vendor solutions (Tecno OneLeap, `pcconnection.online`) are proprietary, locked to specific brands, and effectively deprecated/unreliable.
- The author had a Python GUI wrapper before but lost it and never pushed it.

## Goals

1. **Effortless wireless connect** — QR-code pairing and pairing-code pairing, mDNS auto-discovery, saved devices, auto-reconnect on launch.
2. **No command line, ever** — all scrcpy settings as typed GUI controls, tiered so beginners aren't overwhelmed.
3. **Universal** — works with any Android 11+ device over standard ADB; not tied to any vendor.
4. **Polished & cross-platform-ready** — Windows first (author's OS), but the stack (Tauri) keeps macOS/Linux open.

## Core architectural decisions (settled)

| Decision | Choice | Rationale |
|----------|--------|-----------|
| Engine | **Use scrcpy as-is** (drive its CLI) | Rebuilding the mirroring engine = years of work; scrcpy is excellent & Apache-2.0. |
| Relationship | **Wrap, don't fork** | Keep our GUI in a separate layer; inherit every upstream scrcpy update for free. |
| App framework | **Tauri** (Rust core + web UI) | Small native binary, modern UI, cross-platform; our backend is thin (just process orchestration). |
| Frontend | **React + shadcn/ui** | Best accessible form-control ecosystem for a settings-heavy app + a pairing wizard. |
| Wireless pairing | **Delegate to adb CLI** (adb-qr model) | No need to implement SPAKE2/mDNS ourselves; works reliably incl. on Windows. |
| Multi-PC Link (KVM) | **QUIC (UDP 4177)** | One encrypted, fingerprint-pinned connection: control stream, datagram mouse deltas, per-file uni streams (ADR 0002, 0003, SPEC-19). |

## Scope

### v1.0 — Workstation Hub (Android + Multi-PC Link)
- **Computer Link (Virtual KVM)**: Roam mouse and keyboard across connected PCs, 2D monitor layout canvas, clipboard sync.
- **Continuity (v1.1.0 / SPEC-25)**: Cross-PC file copy-paste (with prefetch limit, Fetch prompt, Cancel, and transfer bar), Experimental cross-PC drag & drop, Linked→Main audio bridge with Linked-speaker mute, active-audio media key routing, lock/sleep session sync, Open on Linked PC (Explorer context menu + Command Palette URL handoff), and optional pointer scheme sync.
- Device list: USB devices + wireless devices (via `adb mdns services`) in one view.
- Pairing wizard:
  - **QR code** (primary) — phone scans a QR shown by the app.
  - **Pairing code** (fallback) — enter the 6-digit code the phone shows.
- **Saved devices + auto-reconnect** on launch (the payoff: effortless after first time).
- **One-click Mirror** — launch scrcpy with a curated **core** settings subset.
- **Session management** — list running mirrors, stop/kill them.
- Per-device saved config + **import/export** of settings.
- **Quality presets** (Low / Medium / High / Highest + Custom), game-settings style, so non-technical users pick one option instead of tuning flags.
- **Plain-language help text** (what it does + an example) on each core setting, shown as an ⓘ tooltip.

### v2+ — "Full control"
- Full **schema-driven settings form** covering the entire scrcpy flag set (see [SETTINGS-MAP.md](SETTINGS-MAP.md)).
- **Settings search / quick-jump** — find any setting by name, description, or scrcpy flag and jump straight to it; keeps the full list usable once everything is exposed.
- In-window **control bar** (rotate, screenshot, file push/APK install, etc.) — escrcpy-style.
- Reverse tethering (share PC internet to phone) via Gnirehtet.
- **Use-case profiles** ("gaming", "low-bandwidth", "recording") — bundles of *many* settings for a scenario; distinct from the v1 quality presets, which only cover the fidelity/performance knobs.
- macOS / Linux builds.

### Non-goals
- **Not** forking or modifying scrcpy's engine.
- **Not** integrating with Tecno OneLeap's proprietary protocol (closed, vendor-locked — we build the universal equivalent instead).
- **Not** building notification/SMS/call mirroring (that's KDE-Connect territory; out of scope).
- **Not** rebuilding a video pipeline — scrcpy owns mirroring.

## Success criteria (v1)

- A first-time user can pair a phone wirelessly via QR in under a minute, no typing of IPs.
- On second launch, a previously-paired phone reconnects and is mirrorable in one click.
- A user can change common settings (resolution, bitrate, fps, stay-awake, turn-screen-off) without seeing a flag.

## Per-mode mirroring settings (SPEC-28)

Settled: each mirroring mode owns its settings (`modeDefaults`), launch settings are resolved per mode, and the global quality preset is replaced by a derived per-mode Quality choice (ADR-0005). Phases 1 (data model, migration, Phone mirroring section) and 2 (sections, rail, filter, relabels, Advanced) are implemented; phase 3 (mirror window control bar: 60 px grouped icon sidebar, More popover, accessible tooltips) is implemented on its branch. SPEC-30 Phase 1 adds per-mode density-independent scroll speed and style controls on top of `modeDefaults`, Phase 2 adds optional smooth scrolling (`AxisSmoother`, touchpad bypass, and live **Smooth scrolling** switch), and the touchpad follow-up classifies injected/sub-notch touchpad input separately with its own **Touchpad speed** (`0.5x–3x`, default `1x`) while leaving Phase 3 inertia unbuilt.

## Default transfer folders (SPEC-31)

Settled: `transferFolders` in `settings.json` + `src-tauri/src/transfer_paths.rs` provide one configurable PC receive folder (default `<Downloads>\AnyLeap`), an opt-in **Ask where to save each time** switch (default off), a configurable phone upload folder (default `/sdcard/Download`), automatic collision renaming (`name (1).ext`), fallback notices on missing/unwritable folders, and **Show in folder** actions across Phone Hub, screenshots, and multi-PC transfers.

## Platform expansion — macOS Apple Silicon (SPEC-36)

Proposed: Apple Silicon support lands in five phases — **0** build / packaging / CI (`tauri.windows.conf.json` split, `Info.plist`, `macos-14` CI job); **1** bidirectional Core KVM (`keymap.rs` HID usage, capability negotiation, CoreGraphics monitors, `injector_macos.rs`, `hooks_macos.rs`, TCC onboarding); **2** clipboard / Open on Linked PC / session sync; **3** ScreenCaptureKit audio bridge + media keys; **4** Developer ID signing, notarization, `.dmg` and the `darwin-aarch64` updater target. Canonical key identity on the wire is USB HID Usage Page `0x07`, advertised with additive `platform` / `capabilities` fields so Windows v1.x peers keep working unchanged. Windows-only continuity features stay Windows-only and are hidden on macOS until their phase lands. Linux stays deferred to a separate spec.

## Optional Android Companion (SPEC-35)

Cutover (2026-12-24, v1.4.0): the Phone tab takes its data from the Companion only; `adb`/`scrcpy` stays for Mirror, Flex, Audio only, Camera Studio, installing the Companion, ending Do Not Disturb and device connection. Since SPEC-42 (not yet released) Camera Studio also takes the camera from the Companion when `adb` does not reach the phone.

Settled: mirroring needs nothing installed; phone data comes from the optional **AnyLeap Companion** app, which shares one Rust protocol crate (`crates/anyleap-proto`, UniFFI) over its own ALPN `anyleap-phone/1` (ADR-0008, ADR-0009). Phases 0–5 are implemented. The camera without `adb` (SPEC-42, v2) and the view-only mirror without `adb` (SPEC-43, v2) are implemented, not yet released and not tried on a real phone; a mirror with control without `adb` is not planned here (QUEUE item 19 is research). Money added by hand, on the phone and on a PC (SPEC-41, v2), is implemented and not yet released.

### Background work in Rust (SPEC-38)

Settled: work that must go on without a window belongs to the Rust process, `kvm_prefs.json` holds the PC link settings, and a PC has one link at a time (ADR-0014). The link engine, the notifications for a phone, battery alerts, the small and session windows, the activity log and phone reconnect are implemented; walks through the running app are open, and the main window is not yet destroyed in the tray (SPEC-38 §6.3).

### Screens at their real size (SPEC-40)

Settled: when every monitor of both PCs reports its size, the layout and the crossing work in millimetres; else in pixels as before (ADR-0015). Implemented; the checks on two PCs are open.

## Milestones

1. **M0 — Docs & decisions** (this commit): plan, architecture, wireless flows, settings map.
2. **M1 — Skeleton**: Tauri app boots; bundles/locates `adb` + `scrcpy`; lists USB devices; can launch scrcpy with defaults.
3. **M2 — Wireless core**: mDNS discovery; pairing-code flow; `adb connect`; saved devices + auto-reconnect.
4. **M3 — QR pairing**: generate QR; poll `adb mdns services`; pair + connect end-to-end.
5. **M4 — Core settings UI**: curated settings tier wired into the scrcpy launch.
6. **M5 — Polish**: session management, per-device config, import/export, error states.

## Open questions

- Final app name (AnyLeap is a placeholder).
- Which exact scrcpy settings the author used most → seed the "core" tier (see [SETTINGS-MAP.md](SETTINGS-MAP.md)).
- Bundle scrcpy/adb with the installer vs. fetch on first run (see [ARCHITECTURE.md](ARCHITECTURE.md)).
