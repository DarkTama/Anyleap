# SPEC-35: Optional Android Companion App & Shared QUIC Protocol

> **Status:** Accepted — Phase 0 implemented (2026-12-03)
> **Scope:** `crates/anyleap-proto/`, `android-companion/`, `src-tauri/src/phone_hub/`, `src/components/phone/`, `.github/workflows/android-ci.yml`
> **Related:** [ADR-0008](../adr/0008-android-companion-shared-rust-proto.md), [ADR-0003](../adr/0003-quic-transport-for-computer-link.md), [ADR-0007](../adr/0007-dpapi-encrypted-notification-store.md), [SPEC-19](SPEC-19-computer-link-pairing.md), [SPEC-31](SPEC-31-default-transfer-folders.md), [SPEC-32](SPEC-32-native-virtual-camera.md), [SPEC-33](SPEC-33-notifications-and-money.md)

---

## 1. Problem & Hybrid Positioning

Today, AnyLeap operates 100% zero-install over USB or Wireless Debugging (`adb` + `scrcpy`), which remains a core strength for first-run simplicity. However, relying exclusively on `adb` introduces four structural limitations for day-to-day Phone Hub usage:

1. **Missed notifications & Money transactions while away from PC:** `adb shell dumpsys notification` only captures what is currently active in the shade when the phone is connected on the same LAN. Financial notifications dismissed while away from home are permanently lost from the **Money** tab (SPEC-33).
2. **Polling latency & one-way messaging:** Notifications and Messages are read-only and polled periodically rather than pushed in real time with inline reply (`RemoteInput`) and two-way dismiss sync.
3. **Wireless Debugging port churn:** On many Android ROMs, Wireless Debugging disables itself after network changes or reboots, breaking background Phone Hub continuity.
4. **Slow phone-initiated transfers:** `adb pull/push` is slower than direct LAN QUIC streams and lacks an Android Share Sheet (**"Send to PC"**) entry point.

### Design Principle: Zero-Install Default + Optional Companion ("Boost Mode")
- **Zero-install ADB remains the default.** Users never have to install an Android APK to mirror, use Desktop Flex, or use Phone Hub.
- **AnyLeap Companion** is an optional native Android app that upgrades non-mirroring Phone Hub features to a persistent, encrypted QUIC LAN channel, while keeping `adb`/`scrcpy` as the primary engine for full-control **Phone Mirror** and **Desktop Flex** (and as automatic fallback when the Companion is absent).

---

## 2. Monorepo & Hybrid Stack Architecture

```
Anyleap/
├── src/                        # React Desktop UI
├── src-tauri/                  # Rust Desktop Host
├── crates/
│   ├── anyleap-vcam-ipc/       # Existing shared IPC crate (SPEC-32)
│   ├── anyleap-vcam/           # Existing MF COM DLL crate (SPEC-32)
│   └── anyleap-proto/          # NEW: Shared QUIC transport, SPEC-19 pairing, framing & sync types
└── android-companion/          # NEW: Kotlin + Jetpack Compose + cargo-ndk UniFFI bindings
```

1. **Shared Rust Core (`crates/anyleap-proto`):**
   - Single source of truth for QUIC transport (`quinn`), TLS certificate fingerprint pinning, SPEC-19 PIN pairing, length-prefixed framing, and Phone Hub / sync payloads.
   - Compiled for Android (`arm64-v8a` primary ABI, optional `armeabi-v7a`) via `cargo-ndk` and exposed to Kotlin through **UniFFI**.
   - Avoids duplicating cryptographic/pairing logic in a second language (~2–4 MB native `.so` overhead for `arm64-v8a`).
2. **Android UI & OS Integration (`android-companion/`):**
   - **Kotlin + Jetpack Compose** (Material 3 styled with AnyLeap **Ink & Gold** tokens).
   - Direct access to Android system APIs: `NotificationListenerService`, `RemoteInput`, `ForegroundService`, `MediaStore`, `NsdManager`, Android Keystore, and CameraX/ML Kit for QR pairing.
3. **Isolated Android CI (`.github/workflows/android-ci.yml`) & Workspace Impact:**
   - Because `.github/workflows/ci.yml` runs `cargo clippy`, `cargo check`, and `cargo test` with `--workspace --locked`, adding `crates/anyleap-proto` as a root workspace member means the Rust crate and its UniFFI dependency **will** be compiled and checked on Desktop PRs.
   - To keep Desktop PRs fast, **Gradle / Android SDK / `cargo-ndk`** cross-compilation is isolated into `.github/workflows/android-ci.yml`, path-filtered to `crates/anyleap-proto/**`, `android-companion/**`, `.github/workflows/android-ci.yml` and `Cargo.lock`.

---

## 3. Transport Isolation & Multi-PC Connectivity

### 3.1 Security & Transport Isolation from PC-to-PC KVM
- **Separate ALPN (`anyleap-phone/1`) for least-privilege security:** PC-to-PC KVM uses ALPN `anyleap-kvm/1` (reaching `SendInput` input-injection and PC-to-PC file/clipboard handlers). Using a dedicated ALPN `anyleap-phone/1` structurally prevents a paired phone from ever reaching KVM input-injection or PC-to-PC handlers, while also keeping heavy phone transfers (Gallery batches, file drops, or future v2 H.264 streams) off the KVM endpoint.
- **Phone discovery subsystem (to be designed):** Today, PC-to-PC KVM discovery uses **UDP broadcast on port `4179`** (`PeerBeacon` in `src-tauri/src/kvm/discovery.rs`), **not** mDNS, and the workspace has no mDNS crate. Phase 1/discovery design must explicitly choose and specify phone discovery (e.g., adding a dedicated mDNS `_anyleap-phone._udp` subsystem or a distinct UDP/NsdManager beacon) so phones appear under **Devices / Phone** rather than **Computers**.

### 3.2 Simultaneous Multi-PC Connections
- The Companion stores a list of trusted `pairedPeers` (e.g., Desktop PC + Laptop) using SPEC-19 TLS fingerprint pinning.
- **Fan-out capabilities (multi-PC active):** Notifications, Messages, Money sync events, Overview telemetry, and Share Sheet target selection (`"Send to Desktop"` / `"Send to Laptop"`) operate concurrently across all online paired PCs.
- **Exclusive capabilities (single-PC lock):** Hardware-bound streams reserved for v2 (Camera / Screen Share) enforce an `in_use_by` lock so only one PC consumes the phone sensor at a time.

---

## 4. Scope & Feature Matrix (v1 vs v2)

| Capability | v1 (Companion MVP) | Fallback without APK | Notes |
|---|---|---|---|
| **QR / PIN Pairing & Persistent LAN Link** | Yes (`ForegroundService`) | `adb pair` / `adb connect` | Survives Wireless Debugging off/reboot |
| **Notifications + Inline Reply + 2-Way Dismiss** | Yes (`NotificationListenerService` + `RemoteInput`) | `adb dumpsys` (read-only) | Real-time push (<50 ms on LAN) |
| **Money Offline Queue & Multi-PC Sync** | Yes (Android Keystore encrypted) | ADB live-only | Captures opt-in financial notifications 24/7 (see §4.1) |
| **Overview Telemetry & DND Toggle** | Yes (Battery, RAM, Storage, Info, DND) | ADB full toggles | Wi-Fi/Bluetooth toggles remain ADB-only (Android 10+/13+ restriction) |
| **Gallery, Files & Share Sheet ("Send to PC")** | Yes (`MediaStore` + LAN QUIC) | `adb pull` / `adb push` | Lands in AnyLeap receive folder (SPEC-31) |
| **Clipboard (Phone → PC)** | Yes (explicit Share/Quick Tile) | `adb` / `scrcpy` | Respects Android 10+ background clipboard restrictions |
| **Phone Mirror & Desktop Flex (Full Input)** | Keep via `adb` / `scrcpy` | `adb` / `scrcpy` | Companion v2 may add view-only `MediaProjection` |
| **Camera Studio (Webcam)** | Keep via `adb` / `scrcpy` | `adb` / `scrcpy` | **v2:** `StreamKind::VideoH264` reserved in `anyleap-proto` |

### 4.1 Offline Money Queue & Multi-PC Sync Protocol
1. **Opt-in capture only:** Companion only persists notifications matching user-configured financial app packages (Bank, E-wallet, Paylater, Credit card) from `SPEC-33`.
2. **Encrypted at rest on phone:** Queued items are stored locally with an AES-GCM key backed by **Android Keystore**, never in plaintext.
3. **Monotonic sequence & per-PC cursor:** Each captured event gets a monotonic `seq: u64`. Each paired PC maintains its own `ack_seq` cursor:
   - On reconnect, Desktop sends `MoneySyncRequest { since_seq: last_acked_seq }`.
   - Phone replies with `MoneySyncBatch { events, latest_seq }` and Desktop deduplicates before persisting into its DPAPI-encrypted Money store.
   - Both Desktop and Laptop independently catch up on every missed transaction without duplicates.
4. **Retention & pruning:** Events acknowledged by all paired PCs (or older than configurable TTL, default 30 days) are automatically pruned.

### 4.2 Reserved v2 Video Framing (`StreamKind::VideoH264`)
- `anyleap-proto` reserves `StreamKind::VideoH264` with the exact `[pts_flags: u64 BE][size: u32 BE][H.264 Annex-B]` packet framing used by `src-tauri/src/vcam/scrcpy_stream.rs`, allowing v2 `Camera2`/`MediaCodec` webcam streaming (including `0.6x` optical zoom and live torch) to plug straight into `mf_decoder.rs` → `anyleap_vcam.dll` (SPEC-32).

---

## 5. Distribution & Store Compliance Strategy

1. **Phase A (GitHub Releases & Direct Install):**
   - Ship signed `AnyLeap-Companion.apk` alongside Windows installers on GitHub Releases, plus one-click install from AnyLeap Desktop via `adb install` or QR download.
2. **Phase B (Play Store Readiness):**
   - Publish hosted **Privacy Policy** and **Terms of Service** URLs (extending PR #122 documentation).
   - Complete Data Safety declarations and personal-account Closed Testing (12 opted-in testers for 14 consecutive days).
   - Prefer scoped `MediaStore` + Storage Access Framework (SAF) over `MANAGE_EXTERNAL_STORAGE` / `QUERY_ALL_PACKAGES` for Play Store builds, keeping full filesystem browsing optional or sideload-only if policy-restricted.

---

## 6. Phased Delivery Plan

> **Reprioritized:** The maintainer reprioritized on 2026-12-03: Phase 0 started before **SPEC-34 Phase 2** (Bluetooth audio mode).

- **Phase 0 (`anyleap-proto` & Build Pipeline) — Implemented:** Extract/define shared QUIC + SPEC-19 pairing/pinning in `crates/anyleap-proto`, verify UniFFI + `cargo-ndk` `.so` (`arm64-v8a`) generation, and add path-filtered `.github/workflows/android-ci.yml`. *(Defer Phase 1–3 message/payload types until their respective phases.)*
- **Phase 1 (Companion Core, Pairing, Discovery & Notifications):** Design & implement the phone discovery subsystem (`NsdManager` / beacon), scaffold `android-companion/` (Kotlin + Compose Ink & Gold), QR/PIN pairing, multi-PC connection manager, Overview stats, and real-time Notifications + Reply + 2-way Dismiss.
- **Phase 2 (Offline Money Sync):** Implement Android Keystore-encrypted transaction queue + `since_seq`/`ack_seq` sync integrated with Desktop SPEC-33 Money store.
- **Phase 3 (Gallery, Files & Share Sheet):** High-speed LAN Gallery/Files + `"Send to PC"` Share Sheet + Desktop transport selector (prefer Companion when online, seamless fallback to ADB).
- **Phase 4 / v2 (ADB-Free Camera & View-Only Mirror):** `Camera2`/`MediaCodec` H.264 stream feeding `anyleap_vcam.dll` + optional `MediaProjection` view-only mirror.
