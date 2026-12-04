# ADR-0008: Android Companion with Shared Rust Protocol Core (`anyleap-proto`) via UniFFI

- **Status:** Accepted (2026-12-03)
- Partially superseded by [ADR-0009](0009-companion-primary-phone-hub.md) (Companion-primary; §5 'Optional Companion / Boost Mode' no longer holds)
- **Deciders:** AnyLeap maintainers
- **Related:** [ADR-0003](0003-quic-transport-for-computer-link.md), [ADR-0007](0007-dpapi-encrypted-notification-store.md), [SPEC-35](../specs/SPEC-35-android-companion.md)

## Context

AnyLeap Desktop already implements QUIC transport (`quinn`), TLS certificate fingerprint pinning, and PIN pairing (`SPEC-19`) in Rust. Adding an optional Android Companion app (`SPEC-35`) requires speaking the exact same encrypted protocol, supporting persistent multi-PC connections, and integrating deeply with Android system APIs (`NotificationListenerService`, `RemoteInput`, `ForegroundService`, `MediaStore`, Android Keystore).

Pure Kotlin/Java QUIC options are limited (`Cronet` is HTTP/3 client-only; third-party JVM QUIC wrappers would require re-implementing `SPEC-19` cryptography and framing in a second language, risking subtle security mismatches).

## Decision

1. **Monorepo hybrid stack:** Keep `android-companion/` inside the AnyLeap repository alongside a new Cargo workspace crate `crates/anyleap-proto/`.
2. **Shared Rust protocol via UniFFI + `cargo-ndk`:** Implement QUIC transport, `SPEC-19` pairing/pinning, framing, and sync protocol types once in `crates/anyleap-proto/`, and expose them to Kotlin via UniFFI (`arm64-v8a` primary ABI).
3. **Kotlin + Jetpack Compose for Android UI & OS APIs:** Build the Android UI, system services, and encrypted offline storage (`Android Keystore`) directly in Kotlin/Compose.
4. **Security, transport & CI isolation:**
   - Enforce least-privilege security via a dedicated ALPN (`anyleap-phone/1`) separate from PC-to-PC KVM (`anyleap-kvm/1`), structurally blocking paired phones from KVM input-injection (`SendInput`) handlers.
   - Keep PC-to-PC KVM discovery on its existing **UDP broadcast port `4179`** (`PeerBeacon`), and design a separate phone discovery subsystem (e.g., mDNS `_anyleap-phone._udp` via `NsdManager` or a dedicated phone beacon) in Phase 1.
   - Isolate Gradle / Android SDK / `cargo-ndk` cross-compilation in a path-filtered `.github/workflows/android-ci.yml` workflow (`ci.yml --workspace` will still compile and check `crates/anyleap-proto` in Rust on Desktop PRs).
5. **Optional Companion ("Boost Mode"):** Zero-install `adb`/`scrcpy` remains the default mode for Desktop Flex, full-control Mirror, and no-APK setups.

## Consequences

- **Positive:** Single source of truth for cryptographic pairing and wire framing; existing Rust protocol tests protect both Desktop and Android; Desktop and Android changes ship atomically in one PR without submodule drift.
- **Negative:** Adds ~2–4 MB native `.so` per ABI (`arm64-v8a`) and requires `cargo-ndk` + Android SDK in `android-ci.yml`.
- **Reversibility:** Desktop continues functioning independently via `adb`/`scrcpy` if the Companion is uninstalled or disabled.
