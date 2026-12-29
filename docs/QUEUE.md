# Work Queue

Single source of truth for what is being built next and where each item stands.
Update the row whenever an item changes state. Workflow per item:
spec drafted → spec approved → implementation (Orca worker) → verified (tests + review) → shipped.

**Status legend:** `queued` · `spec-draft` · `spec-approved` · `in-progress` · `review` · `merged` · `shipped` · `blocked`

| # | Item | Spec / ADR | Status | Notes |
|---|------|-----------|--------|-------|
| 1 | KVM transport → QUIC + authenticated pairing | SPEC-19, ADR-0003 | shipped | **Security-critical.** Shipped in v1.0.0. |
| 2 | Quick adb wins pack: link handoff, per-app windows, phone toggles (Wi-Fi/BT/DND), battery alerts, screen recording, place/end call | SPEC-20 | shipped | Shipped in v1.0.0. All adb/scrcpy one-liners; no companion app. Owns `sh_quote`. |
| 3 | Dashboard patterns: device hero card, activity timeline, command palette (Ctrl+K), connection doctor | SPEC-18 | shipped | Shipped in v1.0.0. Owns `logActivity()`. |
| 4 | Phone files browser + photo gallery + read-only notifications over adb | SPEC-21 | shipped | Shipped in v1.0.0. New "Phone" tab. Notifications are read-only. |
| 0 | **Computer Link input fidelity & reliability fixes** (16 audit findings) | SPEC-22 | shipped | **Priority.** Shipped in v1.0.0. Part A (input core) and Part B (clipboard/discovery/settings/UI). |
| 7 | Shared Mouse & Keyboard UX, role-aware links, fingerprint reconnect & offset-aware layout | SPEC-23 | shipped | Shipped in v1.0.0 (#10). Role-aware Main PC / Linked PC UX, certificate fingerprint reconnect, offset-aware layout. |
| 8 | "Ink & Gold" app theme + interaction polish | SPEC-26 | shipped | Shipped in v1.0.0 (#11). Replaces Graphite palette (SPEC-17); flat tokens + design-engineering interaction polish. |
| 12 | New app icons from the Ink & Gold logo kit | — | shipped | Shipped in v1.0.0 (#12). Brand assets (`assets/brand/`), app/tray/web icons, header logo, and README refresh. |
| 9 | Per-monitor layout mapping | SPEC-24 | shipped | Shipped in v1.0.0 (#14). Display-settings-style layout and seam-based cursor leaps. |
| — | **Release v1.0.0** | — | shipped | Version bump + release after pre-release polish (#15, #16). |
| — | **Release v1.0.1 (notification parser fix, stable phone identity + auto reconnect)** | — | shipped | Version bump + patch release (#17, #18, #19). |
| 10a | Continuity — Drag & drop files across PCs, file clipboard, pointer scheme sync | SPEC-25a, ADR-0004 | shipped | Shipped in v1.1.0 (#22). Edge catcher OLE drop target, pre-staging (`stagingLimitMb`), CF_HDROP clipboard, `SetSystemCursor` + `SPI_SETCURSORS` restore. |
| 10b | Continuity — Audio bridge + media keys follow active audio | SPEC-25b, ADR-0004 | shipped | Shipped in v1.1.0 (#23). WASAPI loopback 48 kHz stereo PCM over QUIC datagrams (`0x41`), jitter buffer, keyboard-hook media key routing. |
| 10c | Continuity — Session sync (lock/sleep together) + Open on Linked PC | SPEC-25c, ADR-0004 | shipped | Shipped in v1.1.0 (#20). Hidden window session/power notifications, HKCU Explorer context menu + single-instance `--open-on-linked`, URL/executable safety guards. |
| — | **Release v1.1.0 (Continuity: cross-PC files, audio bridge, session sync & Open on Linked PC)** | SPEC-25 | shipped | Version bump + feature release (#20, #21, #22, #23, #24, #25). |
| — | OSS readiness — Contributor, security & community docs | — | shipped | No version bump needed (#26). `CONTRIBUTING.md`, `SECURITY.md`, `CODE_OF_CONDUCT.md`, `CODEOWNERS`, issue templates. |
| — | OSS readiness — CI PR checks & PR template | — | shipped | No version bump needed (#27). `.github/workflows/ci.yml` + `.github/pull_request_template.md`. |
| — | OSS readiness — `rustfmt` & `clippy` baseline | — | shipped | No version bump needed (#44). Crate-wide formatting and CI enforcement. |
| — | OSS readiness — Dependency policy & Tauri version guard | — | shipped | No version bump needed (#43, #48). Dependabot grouping/policy, `scripts/check-tauri-versions.mjs`, crate/npm alignment. |
| — | Security & dependency patches (`undici`, `rustls`, `zip`, Tauri alignment, npm advisories) | — | shipped | Released in v1.1.1 (#42, #48, #54). |
| — | **Release v1.2.3 (SPEC-31 default transfer folders with Show in folder, drag & drop upload on the Phone tab, Shift/Ctrl multi-select in Gallery and Files; SPEC-30 smooth scrolling for the mouse wheel; touchpad scrolling gets its own speed and skips wheel smoothing)** | — | shipped | Patch release. |
| — | **Release v1.2.2 (SPEC-30 scroll speed for Flex; PC keyboard typing in embedded mirrors; Flex recovers after the phone sleeps and stays embedded on reopen; phone keyboard keeps working during Flex; installer no longer fails on a locked AdbWinApi.dll; clipboard Transfer Bar no longer sticks with no PC linked; group-chat notification parsing fix)** | — | shipped | Patch release. |
| — | **Release v1.2.1 (fix: Flex sessions no longer crash with 'unsupported width/height' when the window gets very small or is minimized)** | — | shipped | Patch release. |
| — | **Release v1.2.0 (Phone Hub, pinned apps, open apps in Flex/Mirror, per-mode Settings redesign and new mirror control bar, scrcpy 5.0.1, wireless auto-reconnect, KVM fixes: cursor return, monitor hot-plug, taskbar hover, admin/UAC input-blocked notices)** | — | shipped | Minor release. |
| — | **Release v1.1.1 (security & dependency patch: zip 9.5 in updater, rustls 0.23.46, Tauri plugins aligned, npm toolchain advisories)** | — | shipped | Version bump + security & dependency patch release (#56). |
| 11 | Phone hub | SPEC-27 | in-progress | In progress (27a backend data service; 27b/27c UI). |
| 5 | Native virtual webcam (Media Foundation) | SPEC-15 | queued | Windows 11 only; phone camera AND Linked PC webcam. Existing spec. |
| 6 | PC display streaming | SPEC-13 | queued | Reuse the QUIC connection from #1 (SPEC-19). |
| 13 | Cross-platform macOS/Linux input adapters — Apple Silicon Computer Link | SPEC-36 | spec-approved | Phase 0 (build/packaging/CI) + Phase 1 (bidirectional Core KVM) planned; spec and plan approved and merged (#151); the contributor implements and tests on a Mac. Linux deferred to a separate spec. |
| 14 | Android companion app (notification replies, SMS, calls, QUIC link reusing SPEC-19 pairing) | SPEC-35, ADR-0008 | shipped | Shipped in v1.4.0 (#154); history in `docs/progress/SPEC-35-progress.md`. Revised 2026-12-04: Companion-primary (ADR-0009). |
| 15 | v2: less memory in the tray, step 1 (WebView2 memory target low while hidden) | SPEC-35 tracker, "v2" | merged | Measured on one PC; numbers in the tracker. |
| 16 | v2: background work from the main window into Rust (automatic link and saved layout, toasts, administrator notice, session clean-up, activity log) | SPEC-38 | implemented | After 15. All parts implemented; the checks with two PCs, the real phone and a walk through the windows are open. What still needs the main window: SPEC-38 §6.3. |
| 16a | v2: Audio bridge between PCs without drop-outs | SPEC-39; extends SPEC-25b | implemented | Listening check on two PCs with the debug log on is open. |
| 16b | v2: the cursor crosses at the same physical height, screens drawn at real size | SPEC-40, ADR-0015 | implemented | The checks on two PCs are open. |
| 17 | v2: Money added by hand | `docs/specs/SPEC-41-money-by-hand.md` | implemented | Open: a test with a real phone and a PC on a backed-up book, the walk through the PC page in the app, and the choices in SPEC-41 §7. |
| 18 | v2: camera without `adb`, then the view-only mirror | `docs/specs/SPEC-42-camera-over-the-companion.md`, `docs/specs/SPEC-43-view-only-mirror.md` | implemented | Neither is in a release. Open: tests with the real phone and both PCs (checklist sections M and N). |
| 19 | v2: phone helper, and mirror with control without a PC's `adb` | `docs/specs/SPEC-45-phone-helper-and-control.md`, ADR-0016 | steps 2 to 5 built | The first experiment on a real phone passed (SPEC-45 §3.1), the proof on an emulator and the real phone (§3.2). §8 step 2 (pairing, helper, Turn off, page) is built behind the flag and passed on an emulator, not on a real phone (SPEC-45 "Found while building"). §8 step 3 (the helper returns by itself) is built too and was not tried on an emulator or a phone (SPEC-45 "Found while building"). §8 steps 4 (the picture through the helper) and 5 (control) are built and not tried on a device; open helper Mirror and Flex windows show on the Devices page and phone list as running with Stop. Next: those runs, then §8 step 6. |
| 19a | v2: the phone's sound without `adb`, also for Show screen | `docs/specs/SPEC-50-phone-sound-without-adb.md` | implemented | Not in a release. Mirror through the helper, Show screen through the helper and Audio only over the Companion (Android 11+, respects the Mirror `Audio buffer`); per-PC `mayHearSound`, Stop refuses retries, exclusive with PC sound on the phone. Open: edge tests and a real-phone run; no Flex sound. |
| 19h | v2: control through the helper, what the phone side lacks: phone clipboard to the PC by itself, pasting a picture, dropping an APK to install, End call, physical keyboard mode | SPEC-45 "Not yet" | built in part | Phone clipboard sync during a controlled Mirror/Flex (64 KiB cap, never logged), Flex screen off and End call are built. Still open: pasting a picture, dropping an APK to install, physical keyboard mode. |
| 19i | v2: control through the helper, mirror settings (size, bit rate, codec, stay awake, show touches, full screen, screen off at start) | SPEC-45 "Not yet" | implemented | Mirror settings sent with a helper Mirror request and retry, clamped on both sides; full screen and screen off at start included. Not tried on a real phone. |
| 19j | v2: control through the helper, PC only: dropping a file, scroll speed and paged scrolling, a modifier held alone and the tilt gesture, the window inside the main window and the floating bar | SPEC-45 "Not yet" | built in part | Dropped files, stored scroll speed and paged scrolling over helper windows are built on the PC. Still open: a modifier held alone and the tilt gesture, the window inside the main window and the floating bar. |
| 19k | v2: recording on the PC for a session through the helper | SPEC-45 "Not yet" | built in part | Video-only WebM recording on the PC for helper Mirror/Flex is built; recording with sound remains open. |
| 19b | v2: Flex without `adb` | `docs/specs/SPEC-45-phone-helper-and-control.md` (steps 6 and 7) | implemented | Not in a release. Start, resize, open app, home, taskbar, phone load, screen off, screenshots, video-only recording, file drops and clipboard sync through the helper. Not tried on a real phone. |
| 19e | AnyFlex, a launcher of our own for the Flex display | `docs/specs/SPEC-46-anyflex-launcher.md` | implemented | Launcher on the phone, the PC side and its own wallpaper (§8) built; not yet in a release. Open: the test block on a real phone. Works with `adb`, so it does not wait for 19. |
| 19f | v2: Flex taskbar, phone load, and whether a phone supports Flex | `docs/specs/SPEC-47-flex-taskbar-and-support.md` | implemented | Not in a release. Works over `adb` and through the helper (19b). Open on a real phone: All apps, Android 10 to 15, what reading the load costs, the panel with a portrait-only app. |
| 19c | v2: PC sound to the phone | `docs/specs/SPEC-48-pc-sound-on-the-phone.md` | implemented | Not in a release. Open: the check with Windows and a real phone (start, call, sleep, headphones). |
| 19d | v2: phone and Linked PC as entries of their own in Windows' output devices | `docs/specs/SPEC-49-output-devices.md` | implemented | Not in a release. Host in `src-tauri/src/sar/`; phone entry (PC sound output device mode) and opt-in Main PC entry on the Linked PC; defaults snapshotted and restored; falls back to all-PC loopback without Synchronous Audio Router. Open: check with the real driver and a phone. |
| 19g | v2: camera over the Companion, the missing parts: the 0.6x ultrawide, 60 fps, the phone's microphone | SPEC-42, SPEC-51 | implemented | 0.6x, 60 fps and the phone microphone (`docs/specs/SPEC-51-phone-mic-without-adb.md`) built; not tried on a real phone. |
| 20 | v2: the Devices page by what works now | `docs/specs/SPEC-44-devices-page-by-path.md` | implemented | Not in a release. Open: the walk with the real phone (checklist section O). |

## Out of scope (requires an Android companion app)

Notification replies, SMS/chat, answering calls, find-my-phone ringing, media session control.
