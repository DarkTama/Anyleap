# SPEC-35 Progress — Android Companion App

- **Spec:** [SPEC-35](../specs/SPEC-35-android-companion.md)
- **ADR:** [ADR-0008](../adr/0008-android-companion-shared-rust-proto.md)
- **Integration branch:** `feat/spec35-companion`
- **Last updated:** 2026-12-03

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
| 1 | Companion core, pairing, discovery, notifications | queued | — | |
| 2 | Offline Money sync | queued | — | |
| 3 | Gallery, Files and Share Sheet | queued | — | |
| 4 / v2 | ADB-free camera and view-only mirror | queued | — | |

## Checklists

### Phase 0 (merged, 0bd42c8)
- [x] `crates/anyleap-proto`: QUIC TLS config and certificate fingerprint pinning on ALPN `anyleap-phone/1`
- [x] SPEC-19 PIN gate and length-prefixed framing
- [x] UniFFI exports and Kotlin binding generation
- [x] `arm64-v8a` `.so` built with `cargo-ndk`
- [x] Path-filtered `.github/workflows/android-ci.yml`

### Phase 1
- [ ] Phone discovery subsystem (`NsdManager` / beacon), listed under Devices / Phone
- [ ] Scaffold `android-companion/` (Kotlin + Jetpack Compose, Ink & Gold)
- [ ] QR / PIN pairing and persistent LAN link (`ForegroundService`)
- [ ] Multi-PC connection manager
- [ ] Overview telemetry and DND toggle
- [ ] Real-time notifications with inline reply and 2-way dismiss
- [ ] Clipboard phone → PC (explicit Share / Quick Tile)

### Phase 2
- [ ] Opt-in capture of configured financial apps only
- [ ] Android Keystore-encrypted offline transaction queue
- [ ] Monotonic `seq` and per-PC `ack_seq` sync (`MoneySyncRequest` / `MoneySyncBatch`)
- [ ] Pruning: acknowledged by all PCs or older than TTL (default 30 days)
- [ ] Deduplicated integration with the desktop SPEC-33 Money store

### Phase 3
- [ ] Gallery and Files over LAN QUIC (`MediaStore`)
- [ ] "Send to PC" Share Sheet with PC target selection, landing in the SPEC-31 receive folder
- [ ] Desktop transport selector: Companion when online, ADB fallback

### Phase 4 / v2
- [ ] `Camera2` / `MediaCodec` H.264 stream feeding `anyleap_vcam.dll` (`StreamKind::VideoH264`)
- [ ] `in_use_by` lock so one PC consumes the sensor at a time
- [ ] Optional view-only `MediaProjection` mirror

## Carry-over decisions for Phase 1

- Rewire `src-tauri` onto `anyleap-proto` (dedup the `ponytail:` duplicated code), with a two-PC KVM regression test.
- Decide the UniFFI 0.29 → 0.33 bump before any Kotlin consumer exists.
- Make `generate_identity` return a `Result` instead of panicking.
- Decide Android Keystore wrapping of the private key instead of raw bytes over FFI.
- Design the phone discovery subsystem (PC discovery is UDP broadcast on port 4179, not mDNS).
- `Cargo.lock` is in the `android-ci` path filter, so desktop dependency bumps also run `android-ci` (intentional).
