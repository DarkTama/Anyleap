---
name: anyleap-android
description: Use when changing android-companion/, crates/anyleap-proto/, .github/workflows/android-ci.yml, or desktop code that talks to the phone link (SPEC-35), including testing on the real Android phone.
---

# AnyLeap Android (SPEC-35)

Read this before the first edit. `AGENTS.md` still applies.

## Layout and branches

- Spec `docs/specs/SPEC-35-android-companion.md`, ADR `docs/adr/0008-android-companion-shared-rust-proto.md`, tracker `docs/progress/SPEC-35-progress.md`, design `docs/superpowers/specs/2026-12-04-spec35-companion-primary-design.md`, ADR `docs/adr/0009-companion-primary-phone-hub.md`.
- Integration branch `feat/spec35-companion`: commit directly to it (this overrides AGENTS.md §1.5). The tracker holds the full branch workflow.
- Open no PR for SPEC-35 work. The one exception is the final PR to `main`, which the coordinator opens.
- Never push to `main`.
- Update the tracker in the same commit.
- Commit scope `(companion)`.
- No third-party product names in code, comments or docs (AGENTS.md §1.3).
- `android-companion/` Gradle project (own wrapper), package `dev.anyleap.companion`, `minSdk` 29, `compileSdk`/`targetSdk` 37, `arm64-v8a` only. Versions in `gradle/libs.versions.toml`; the Compose BOM must still compile against SDK 37.0.
  - Layout under `app/src/main/java/dev/anyleap/companion/`: `ui/` (Compose screens, `ui/theme/`), `data/` (identity, paired PCs; no `android.*` imports, so it is JVM-testable).
  - Gradle task `buildRustLib` (runs before every build) puts the `.so` in `app/src/main/jniLibs` and the bindings in `app/build/generated/uniffi`; it needs `cargo-ndk` and `ANDROID_NDK_HOME`.
  - Build and test, from the repo root: `android-companion/gradlew -p android-companion testDebugUnitTest assembleDebug`. APK: `android-companion/app/build/outputs/apk/debug/app-debug.apk`.
  - JVM tests cannot load the `.so`: pass Rust calls in as constructor parameters.

## Rust core: `crates/anyleap-proto`

- `src/tls.rs` (identity, fingerprint pinning, QUIC configs), `src/pin.rs` (PIN gate), `src/framing.rs`, `src/lib.rs` (UniFFI exports).
- The phone link speaks ALPN `anyleap-phone/1` only. `anyleap-kvm/1` is the PC-to-PC link and reaches input injection: keep the two endpoints, configs and handlers separate.
- Code copied from `src-tauri/src/kvm/` is marked `ponytail:`. A fix in either copy must be checked against the other until Phase 1 removes the duplication.
- A new UniFFI export also goes into the name check in `android-ci.yml`.

Commands from `.github/workflows/android-ci.yml`:

```bash
cargo test -p anyleap-proto --features ffi --locked
export ANDROID_NDK_HOME="$ANDROID_NDK_LATEST_HOME"   # CI runner variable
cargo ndk -t arm64-v8a build -p anyleap-proto --features ffi --release --locked   # cargo-ndk 4.1.2
cargo run -p anyleap-proto --features cli --bin uniffi-bindgen --locked -- \
  generate --library target/aarch64-linux-android/release/libanyleap_proto.so \
  --language kotlin --no-format --out-dir target/kotlin
```

The AGENTS.md §2 Rust commands use `--manifest-path src-tauri/Cargo.toml`. For this crate also run what desktop CI runs: `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo check --workspace --all-targets --locked`, and `cargo fmt -p anyleap-proto -- --check`.

## Local toolchain (maintainer's Windows machine, checked 2026-12-04)

| Tool | State |
|---|---|
| Android SDK | `%LOCALAPPDATA%\Android\Sdk` (`ANDROID_HOME` set, user scope), platforms android-36/36.1/37.0, build-tools 36.0.0/37.0.0 |
| NDK | `30.0.16248370` (`ANDROID_NDK_HOME` set) |
| `cargo-ndk` | 4.1.2 |
| Rust target `aarch64-linux-android` | installed |
| `.so` build | `cargo ndk -t arm64-v8a build -p anyleap-proto --features ffi --release --locked` (~1 min) |
| `adb` | SDK `platform-tools` is deliberately NOT on PATH (its 37.0.3 differs from the bundled 37.0.1): use `%LOCALAPPDATA%\AnyLeap\adb.exe` |
| `gradle` | not on PATH (the Phase 1b project brings `gradlew`) |

Bindings can be checked locally against the host library: `cargo build -p anyleap-proto --features ffi --release --locked`, then the bindgen command with `--library target/release/anyleap_proto.dll`.

## Test phone

The phone is the maintainer's work phone (TECNO CM7), reached over wireless debugging with the bundled `%LOCALAPPDATA%\AnyLeap\adb.exe`.

- **Ask first.** Before any phone use, ask the coordinator or maintainer and state the duration. At most about 20 minutes per worker, in one block, after code and unit tests pass. One round only.
- **Leave the phone as it is.** Phone settings and system behaviour (rotation, density, launcher, global settings) stay unchanged. Analyse side effects on other apps before any command that acts on the phone.
- **Opt-in tests.** Real-device tests are `#[ignore]` and read `ANYLEAP_E2E_SERIAL` (pattern: `src-tauri/src/phone_hub/e2e_tests.rs`).
- **Counts only.** Notification text, messages, money amounts and file names are personal data: keep them out of test output, logs and reports.
- **After any Flex session on the TECNO** run `adb shell am force-stop com.transsion.hilauncher`, then `adb shell input keyevent 3`, and report that you did (otherwise the launcher stays shrunk).
- **New or changed adb/scrcpy arguments:** run them against the bundled binary before handing over a build.

## UI

- Ink & Gold tokens have one source: the `:root` block of `src/index.css`. Spec `docs/specs/SPEC-26-ink-gold-theme.md` gives roles, contrast and flat-surface rules; `src/lib/themeTokens.test.ts` guards them.
- Key names: surfaces `--ink-950/900/800/700`; text `--text-strong`, `--text`, `--text-muted`; accent `--gold-400`, `--gold-600` (sparingly), `--mist-300`; status `--status-success/warning/danger`.
- Compose theme: `android-companion/app/src/main/java/dev/anyleap/companion/ui/theme/` (`InkGold.kt` values, `Theme.kt`); `ThemeTokensTest` fails when it differs from `src/index.css`.
- Ship only end-to-end working flows. Controls for later phases stay hidden: no "coming soon" switches, no phase names in user-facing copy.

## Skills by step

Load the skill when you reach the step.

| Step | Skill |
|---|---|
| Shape a feature | `brainstorming` |
| Stress-test the design | `grill-with-docs` |
| New terms or decisions (`CONTEXT.md`, ADRs) | `domain-modeling` |
| Desktop ↔ `anyleap-proto` seam | `codebase-design` |
| UI mockup before building | `prototype` |
| Written plan | `writing-plans`, then `executing-plans` |
| Pairing, trust, framing, sync logic | `test-driven-development` |
| Bug or failing test | `systematic-debugging` or `diagnosing-bugs` |
| Manifest, `ForegroundService`, runtime permissions, caller UID checks | `android-permissions-security` |
| Exported components, Intents, `PendingIntent` | `android-intent-security` |
| Compose insets, IME, system bars | `edge-to-edge` |
| Desktop React UI | `ui-ux-pro-max` |
| Before the PR | `verification-before-completion`, `code-review`, `pr` |
| Pairing, TLS or notification data, before the PR | the `/security-review` command (Claude Code built-in); agents without it read `~/.agents/skills/security-audit/SKILL.md` |

`PendingIntent`: `FLAG_IMMUTABLE` by default; `FLAG_MUTABLE` only for inline notification reply, with an explicit target.
