# SPEC-35 Phase 0 — `anyleap-proto` crate & Android build pipeline

> Spec: `docs/specs/SPEC-35-android-companion.md` §6 Phase 0 · ADR: `docs/adr/0008-android-companion-shared-rust-proto.md`
> Branch: `feat/spec35-proto-phase0` from latest `origin/main` · Commit scope: `(companion)`
> Maintainer decision 2026-12-03: Phase 0 starts now, ahead of SPEC-34 Phase 2 (reprioritized per the §6 precondition clause).

## Goal

A new workspace crate `crates/anyleap-proto/` that **defines** the phone link primitives, proves they cross-compile to an Android `arm64-v8a` `.so` with generated Kotlin bindings, and has a path-filtered Android CI workflow.

**Approach: define, not extract.** `src-tauri/` is NOT modified in this phase. The crate copies the needed logic from the desktop KVM code (sources cited below). Rewiring `src-tauri` onto the crate is deferred to Phase 1, when a phone actually connects; that change will need a two-PC KVM regression test. Mark the duplicated items with a `// ponytail: duplicated from src-tauri/src/kvm/<file>; dedup when src-tauri adopts anyleap-proto (SPEC-35 Phase 1)` comment.

## Setup (do this first)
```
git fetch origin
git switch -c feat/spec35-proto-phase0 origin/main
git log -1 --oneline     # must be the current origin/main tip (511e5ad or newer); stop and report if not
```

## Source facts (origin/main 511e5ad — locate each item by symbol name; line numbers are approximate)

| What | Where |
|---|---|
| KVM ALPN `b"anyleap-kvm/1"` | `src-tauri/src/kvm/identity.rs:13` |
| `fingerprint(cert)` = SHA-256 of DER, lowercase hex | `identity.rs:20-25` |
| Self-signed identity via `rcgen::generate_simple_self_signed` | `identity.rs:42` |
| `AnyCert` permissive verifier (auth happens on fingerprint, not CA) | `identity.rs:148-220` |
| `transport_tuning::build_transport_config` (keep-alive 2 s, idle 15 s, windows, Cubic) | `identity.rs:228-262` |
| `server_config` / `client_config` (ring provider, mutual cert, ALPN set) | `identity.rs:268-297` |
| `peer_fingerprint(&quinn::Connection)` | `identity.rs:222-226` |
| `ct_eq` constant-time compare | `identity.rs:299-302` |
| PIN: `generate_pin()` 6 digits via `OsRng`; `check_pin` with `MAX_PIN_FAILURES = 5`, then new PIN + `PAIR_LOCKOUT = 60 s` (500 ms under `cfg(test)`) | `src-tauri/src/kvm/server.rs:19-23, 52-74` |
| Framing: `u32` BE length + JSON body, `MAX_FRAME = 16 MiB`, clean EOF before a frame → `Ok(None)`, oversize rejected before allocating | `src-tauri/src/kvm/protocol.rs:418-480` |
| Desktop dep versions: `quinn 0.11` (`runtime-tokio`, `rustls-ring`, no default features), `rustls 0.23` (`ring`, `std`), `rcgen 0.13`, `sha2 0.10`, `rand 0.8` (for `OsRng`), `tokio 1`, `serde 1`, `serde_json 1` | `src-tauri/Cargo.toml:33-43` |
| Release workflow builds only `-p anyleap-vcam` and the Tauri app, no `--workspace` → the new cdylib does not enter release builds | `.github/workflows/release.yml:130` |
| Workspace members | root `Cargo.toml:2` |
| Desktop CI runs `cargo clippy/check/test --workspace --locked` → this crate is built on every desktop PR (accepted in SPEC-35 §2.3) | `.github/workflows/ci.yml:69-75` |
| CI conventions: `actions/checkout@v4`, `dtolnay/rust-toolchain@stable`, `Swatinem/rust-cache@v2`, `permissions: contents: read`, concurrency group | `.github/workflows/ci.yml:1-35` |

Use the same dependency versions and features as `src-tauri/Cargo.toml` so `Cargo.lock` does not gain duplicate major versions.

## Tasks

### 1. Crate skeleton
- `crates/anyleap-proto/Cargo.toml`: `crate-type = ["lib", "cdylib"]`, deps as above plus `uniffi` (latest 0.2x release, proc-macro mode, no UDL). Add a `uniffi-bindgen` binary target (`src/bin/uniffi-bindgen.rs` calling `uniffi::uniffi_bindgen_main()`) behind an optional crate feature `cli = ["uniffi/cli"]` with `required-features = ["cli"]` on the `[[bin]]`, so desktop `--workspace --all-targets` builds skip it. Android CI runs it with `--features cli`.
- Add `"crates/anyleap-proto"` to root `Cargo.toml` `members`. Update `Cargo.lock` (one non-`--locked` build), commit it.

### 2. Modules (keep to these files)
- `src/tls.rs` — `PHONE_ALPN: &[u8] = b"anyleap-phone/1"`, `fingerprint`, `ct_eq`, `Identity { cert, key }` with `generate()` (in-memory; file persistence is the app's job — phone uses Keystore, desktop has its own), `AnyCert`, `transport_config()`, `server_config(&Identity)`, `client_config(&Identity)` (both set ALPN to `PHONE_ALPN` only), `peer_fingerprint`.
- `src/pin.rs` — `generate_pin()` and a `PinGate` holding the PIN + failure count + lockout with the same semantics as `server.rs` `check_pin` (whole check under one lock).
- `src/framing.rs` — `MAX_FRAME`, async `write_frame` / `read_frame` / `read_frame_capped` (same wire format as desktop).
- `src/lib.rs` — `uniffi::setup_scaffolding!()` and the exported surface below; re-export the modules for Rust users.

**Do not add** Phone Hub message types (Overview, Notification, Money sync, File transfer) or `StreamKind::VideoH264`. SPEC-35 §6 defers them to their own phases.

### 3. UniFFI surface (minimal, sync only)
- `proto_version() -> String` (crate version)
- `phone_alpn() -> String`
- `cert_fingerprint(cert_der: Vec<u8>) -> String`
- `generate_identity() -> PhoneIdentity` — record `{ cert_der: Vec<u8>, key_der: Vec<u8>, fingerprint: String }`

No async/QUIC connection API over FFI in Phase 0; that is Phase 1 design.

### 4. Tests (`cargo test -p anyleap-proto`)
- `fingerprint` of a fixed byte string equals its known SHA-256 hex.
- `ct_eq`: equal, different, different length.
- Framing: round-trip; frame over cap rejected; clean EOF before a frame → `Ok(None)`; truncated body → error.
- `PinGate`: correct PIN accepted; 5 wrong attempts rotate the PIN and lock out; lockout expires (use a short test lockout like `server.rs` does).
- Loopback QUIC on `127.0.0.1:0` with two generated identities: handshake succeeds, negotiated ALPN is `anyleap-phone/1`, each side's `peer_fingerprint` equals the other's `fingerprint`.
- Least-privilege proof: a client whose ALPN is `anyleap-kvm/1` **fails** to connect to the phone server config.
- UniFFI exports: `generate_identity().fingerprint == cert_fingerprint(cert_der)`.

### 5. `.github/workflows/android-ci.yml`
- Triggers: `pull_request` and `push` to `main`, `paths: ['crates/anyleap-proto/**', 'android-companion/**', '.github/workflows/android-ci.yml', 'Cargo.lock']`. Same `permissions` and `concurrency` style as `ci.yml`.
- `ubuntu-latest`: checkout → rust toolchain with target `aarch64-linux-android` → rust-cache → `cargo test -p anyleap-proto --locked` → install `cargo-ndk` (pinned version, `--locked`) → build with the runner's preinstalled NDK (`ANDROID_NDK_LATEST_HOME`): `cargo ndk -t arm64-v8a build -p anyleap-proto --release --locked` → generate Kotlin bindings with the crate's `uniffi-bindgen` from the built `.so` → assert the generated Kotlin contains `generateIdentity`, `certFingerprint`, `phoneAlpn` and `protoVersion` (grep; fail the job if any is missing) → print `.so` size → upload `.so` + generated Kotlin as a workflow artifact.
- Do not modify `ci.yml`.

### 6. Docs (AGENTS.md §1.4)
- `docs/specs/SPEC-35-android-companion.md` §6: replace the precondition line with a note that the maintainer reprioritized on 2026-12-03 and Phase 0 started before SPEC-34 Phase 2; mark Phase 0 "Implemented". Set the top-level Status to `Accepted — Phase 0 implemented (2026-12-03)`. Set ADR-0008 Status to `Accepted (2026-12-03)`. In SPEC-35 §2.3, update the `android-ci.yml` path list to the one used in task 5.
- `CONTEXT.md`: add glossary entries for **AnyLeap Companion** (optional Android app, "Boost Mode"), **`anyleap-proto`** (shared Rust crate), **Phone link ALPN `anyleap-phone/1`**.
- `docs/PLAN.md` / `docs/BACKLOG.md`: add or update the SPEC-35 entry if those files track specs.
- README: no change (nothing user-facing yet); say so in the PR body.
- Commit this plan file as `docs/superpowers/plans/2026-12-03-spec35-phase0-proto.md`.

## Verification gates (all must pass; report the tail of each)
1. `npm test`
2. `cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check` **and** `cargo fmt -p anyleap-proto -- --check`
3. `cargo clippy --workspace --all-targets --locked -- -D warnings` (what desktop CI runs)
4. `cargo check --workspace --all-targets --locked`
5. `npm run build`
6. `cargo test -p anyleap-proto --locked`
7. `git diff --stat origin/main` shows no file under `src-tauri/`.
8. The Android `.so` cannot be built on the Windows dev machine (no NDK). After pushing, wait for `android-ci` and `ci` on the PR and report their conclusions with run URLs. If `android-ci` fails, fix and push again (amend, keep one commit).

## Delivery
- One squashed commit: `feat(companion): add anyleap-proto crate with phone QUIC pinning, framing and UniFFI bindings (SPEC-35)`.
- Push and `gh pr create` against `main`. PR body: summary, SPEC-35, the five §2 gate results plus gates 6–8, the "define not extract" note, and what still needs manual testing (none for Phase 0; no phone needed).
- Do not merge. No third-party product names anywhere (AGENTS.md §1.3; `src/lib/noThirdPartyNames.test.ts` enforces it).
