# SPEC-35 Progress — Android Companion App

- **Spec:** [SPEC-35](../specs/SPEC-35-android-companion.md)
- **ADR:** [ADR-0008](../adr/0008-android-companion-shared-rust-proto.md)
- **Design:** [Companion-primary Phone Hub](../superpowers/specs/2026-12-04-spec35-companion-primary-design.md), [ADR-0009](../adr/0009-companion-primary-phone-hub.md)
- **Integration branch:** `feat/spec35-companion`
- **Last updated:** 2026-12-04

**Status legend:** `queued` · `spec-draft` · `spec-approved` · `in-progress` · `review` · `merged` · `shipped` · `blocked`

## Branch workflow

- Commits go directly to `feat/spec35-companion`: no phase PRs and no phase branches on origin.
- One squashed commit per phase or task, pushed after the coordinator verifies the diff and gates.
- When the branch falls behind, merge `origin/main` into it and push the merge commit directly.
- CI runs on every push to the branch.
- The only PR is the final one, `feat/spec35-companion` → `main`, squash merged after the maintainer approves.
- Before the final PR: remove `feat/spec35-companion` from the push triggers in `.github/workflows/ci.yml` and `.github/workflows/android-ci.yml`.
- Update this file in the same commit as each phase or task.

## Phases

| Phase | Scope | Status | Branch / PR | Notes |
|---|---|---|---|---|
| 0 | `anyleap-proto` crate and Android build pipeline | merged | `0bd42c8` (#144) | Define not extract; `src-tauri` untouched; `android-ci` green, `.so` 1.3 MB. |
| 1a | Desktop phone link (Rust only): `phone_link`, QR/PIN pairing, trust store | merged | `5be3fa7` | Loopback-tested with a stand-in phone; `src-tauri` now links `anyleap-proto` (FFI gated off). |
| 1b | On-phone platform proofs, Companion scaffold, link client, pairing screens | queued | — | Needs the Android SDK and the test phone. |
| 1c | Overview payload, one-entry identity, `adb` awareness and assist, link latency, desktop pairing UI | queued | — | |
| 2 | Notifications, Messages, reply, dismiss, DND | queued | — | |
| 3 | Money on the phone and per-PC sync | queued | — | |
| 4 | Media and sharing | queued | — | |
| 5 | Cutover and final PR | queued | — | |
| v2 | ADB-free camera and view-only mirror | queued | — | |

## Checklists

### Phase 0 (merged, 0bd42c8)
- [x] `crates/anyleap-proto`: QUIC TLS config and certificate fingerprint pinning on ALPN `anyleap-phone/1`
- [x] SPEC-19 PIN gate and length-prefixed framing
- [x] UniFFI exports and Kotlin binding generation
- [x] `arm64-v8a` `.so` built with `cargo-ndk`
- [x] Path-filtered `.github/workflows/android-ci.yml`

### Phase 1a — Desktop phone link (merged, 5be3fa7)
- [x] `phone_link` QUIC server (UDP 4181, `anyleap-phone/1`), own identity and trust store
- [x] QR token / PIN pairing, certificate pinning, refusal of unpaired phones
- [x] Pairing window: one pairing per window
- [x] At most 8 unpaired connections waiting in the handshake
- [x] Listens only while a phone is paired or a pairing window is open
- [x] Commands `phone_link_start_pairing`, `_cancel_pairing`, `_list_phones`, `_unpair`; event `phone-link-status`

### Phase 1b — Proofs and Companion link
- [ ] First: on-phone platform proofs — notification text parity (compare by hash/length), notification access after a non-store install, overnight service survival, allowed foreground-service type for a 24/7 LAN link and its Play declaration, UniFFI 0.29 → 0.33 decision
- [ ] Proof: the system adb-connected notification is visible to the listener, USB and wireless (record package/channel/text of that notification only, never other notification content)
- [ ] Proof: can the app discover its own `_adb-tls-connect._tcp` service through `NsdManager` (record yes/no only)
- [x] Scaffold `android-companion/` (Kotlin + Jetpack Compose, Ink & Gold)
- [x] PC announcement: UDP 4182 beacon every 2 s while the server listens, private-LAN interfaces only
- [x] Desktop "Pair a phone" dialog: QR, PIN (follows a lockout change), short code, countdown, paired-phone list with Remove
- [x] Rust link client (`PhoneLink`): pinned connect, reconnect per PC, discover, unpair both ways (UniFFI 0.33)
- [x] `ForegroundService` (`connectedDevice`), multi-PC, Home, unpair both ways, rediscovery after an address change
- [ ] On-phone check of 1b-2: pair (QR and PIN), screen off, Wi-Fi off/on, process death, unpair both ways; reboot by the maintainer
- [x] Pairing screens (QR / PIN)
- [x] Keystore-wrapped private key
- [x] Permission onboarding
- [x] Android backup disabled

### Phase 1c — Overview and desktop UI
- [ ] Overview as the first live payload
- [ ] One device entry: identity linking with the `adb` entry and `hw_serial` history
- [ ] `adb` awareness both sides + foreign-device warning (phone and PC)
- [ ] `adb` assist: report the wireless debugging port; report debugging turned off (PC message, phone notification that opens the setting)
- [ ] Link latency on both sides from QUIC RTT, good/fair/poor (thresholds in the 1c plan); `adb` round-trip suggests the mirror preset
- [ ] Foreign-device warning banner and notification on Home; amber "debugging is off" row; latency chips and `adb` lines (not built in 1b-2)
- [ ] Known gap: desktop unpair of an offline phone: the phone keeps retrying until the PC listens again
- [ ] Known gap: phone unpair while offline leaves the phone listed on the desktop

### Phase 2 — Notifications
- [ ] Real-time push and Messages
- [ ] Inline reply and two-way dismiss
- [ ] DND toggle
- [ ] Notification forwarding filter on the phone
- [ ] "May manage settings" switch per PC (arrives with the first manageable setting; not built in 1b-2)

### Phase 3 — Money
- [ ] Parser moved into `anyleap-proto`
- [ ] Encrypted full history on the phone
- [ ] Money dashboard (optional biometric lock) and Money sources on the phone
- [ ] `since_seq` / `ack_seq` sync into each PC's DPAPI store
- [ ] Manage switch enforced for source edits from a PC

### Phase 4 — Media & sharing
- [ ] Gallery with Photo Picker fallback
- [ ] Share to PC
- [ ] PC → phone into Download
- [ ] Clipboard phone → PC
- [ ] Apps list

### Phase 5 — Cutover
- [ ] Prove on the test phone (gates cutover): notification text parity with `dumpsys` for configured financial apps
- [ ] Prove on the test phone (gates cutover): notification access after a non-store install
- [ ] Prove on the test phone (gates cutover): the `ForegroundService` survives overnight
- [ ] Prove on the test phone: identity edge cases (never on `adb`; Companion reinstall) give no second entry or split history
- [ ] Companion install over `adb` from the desktop
- [ ] Remove `adb` Phone Hub paths, Files tab and Wi-Fi/Bluetooth toggles
- [ ] Remove the integration-branch CI push triggers
- [ ] Docs sync (README, CONTEXT, PLAN/BACKLOG, QUEUE)
- [ ] Final PR to `main`

### v2
- [ ] `Camera2` / `MediaCodec` H.264 stream feeding `anyleap_vcam.dll` (`StreamKind::VideoH264`)
- [ ] `in_use_by` lock so one PC consumes the sensor at a time
- [ ] Optional view-only `MediaProjection` mirror

## Later (not scheduled)

- Companion re-enables wireless debugging itself after a one-time `WRITE_SECURE_SETTINGS` grant over `adb`. Rejected for now: the grant is not limited to debugging, widens the blast radius, and Play may object.

## Carry-over decisions for Phase 1b

- Decide the UniFFI 0.29 → 0.33 bump before any Kotlin consumer exists.
- Make `generate_identity` return a `Result` instead of panicking.
- Choose the PC announcement mechanism (new UDP beacon vs mDNS; design §8). KVM discovery on UDP 4179 stays separate.
- `Cargo.lock` is in the `android-ci` path filter, so desktop dependency bumps also run `android-ci` (intentional).
