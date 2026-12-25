# SPEC-35 Phase 1b-2 — Companion app: pairing and link, end to end Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: superpowers:executing-plans. Load with the Skill tool (they must appear as Skill calls): `anyleap-android`, `test-driven-development`, and per task the skills named there.

**Goal:** A user installs AnyLeap Companion, grants permissions, pairs with AnyLeap Desktop by QR or PIN, and the phone keeps a live link to every paired PC across screen-off, Wi-Fi changes and reboots; either side can unpair.

**Architecture:** The QUIC link client lives in Rust (`crates/anyleap-proto`, new module `client.rs`) behind a UniFFI object `PhoneLink` with a callback listener; Kotlin owns UI, permissions, Android Keystore and the `connectedDevice` foreground service. The desktop gains a pairing beacon, an `Unpair` message and the "Pair a phone" dialog. The phone dials PCs (ADR-0009).

**Tech Stack:** Rust (quinn 0.11, rustls 0.23, UniFFI **0.33**), Kotlin, Jetpack Compose Material 3, AGP 9.5 / Gradle 9.6 wrapper (as proven by the 1b-1 probe), CameraX + zxing-cpp Android wrapper `io.github.zxing-cpp:android:3.2.1`, React/Tauri for the desktop dialog.

**Spec:** `docs/superpowers/specs/2026-12-04-spec35-companion-primary-design.md`; approved mockup https://claude.ai/artifact/5e7NaUhBpKUX2ugWBMtaQ1 (local copy: scratchpad `companion-mockup.html`); 1b-1 findings `scratchpad/probe/REPORT-1b1.md`, `REPORT-session1.md`.

## Global Constraints

- Commits go straight to `feat/spec35-companion` (fast-forward, no PR, never main). Scope `(companion)`. No third-party product/package names in repo files.
- `minSdk 29`, `targetSdk 37`, `compileSdk 37`; package id `dev.anyleap.companion`; single build (no flavors); `arm64-v8a` only.
- Foreground service type **`connectedDevice`** (`FOREGROUND_SERVICE_CONNECTED_DEVICE` + `CHANGE_WIFI_MULTICAST_STATE`); `ACCESS_LOCAL_NETWORK` requested at runtime (target 37); `POST_NOTIFICATIONS`; `RECEIVE_BOOT_COMPLETED`; `CAMERA` asked only on the QR screen. **No** `REQUEST_IGNORE_BATTERY_OPTIMIZATIONS`: the background row opens the battery settings list.
- `android:allowBackup="false"` + data-extraction rules excluding all files (mandatory).
- Private key never on disk in plaintext: wrapped with an Android Keystore AES-256-GCM key, alias `anyleap_identity_wrap`.
- UI follows the approved mockup screens 1, 2a, 2b, 3, 5, 6, 7 with Ink & Gold tokens from `src/index.css`. **No placeholder UI**: these mockup parts are NOT built in 1b-2 because their logic lands later — the "May manage settings" switch (first manageable setting arrives in Phase 2), latency chips and adb lines (1c), foreign-device banner and notification (1c), the amber debugging row (1c). Copy fix on screen 1: Notification access = "Sends your notifications to your PCs and lets AnyLeap spot unknown debugging connections." The restricted-settings hint shows only when the toggle is actually blocked.
- PC discovery: UDP beacon on port **4182**, sent by the desktop every 2 s **whenever the phone-link server listens** (a phone is paired or a pairing window is open), only on private-LAN IPv4 interfaces (10/8, 172.16/12, 192.168/16; skip VPN/virtual adapters). Reconnect order: last known address, then all stored hosts, with backoff (5 s doubling to 5 min) and immediate retry on network change, screen-on and boot. When every stored host fails and the screen is on (or the app is open), the phone runs `discover(3)` and, for a beacon whose `pc_id` and fingerprint match a paired PC, replaces that PC's stored hosts. **Ceiling (recorded, not fixed):** if a PC's address changes while the phone's screen stays off, the phone reconnects only at the next screen-on or network change, because broadcasts are mostly lost with the screen off (1b-1: 3 of ~125 received).
- Short code = first **20** hex of the PC fingerprint as `XXXX-XXXX-XXXX-XXXX-XXXX` (uppercase; 12 until the pairing security fix).
- UniFFI 0.33 has never run on a device; if the on-phone check fails because of it, fall back to 0.29.5 and report.
- Disk: check `C:` free space ≥ 6 GB before any cargo or Gradle build; stop and report if lower.
- Privacy: no notification content anywhere in this phase; logs carry device/PC ids only.
- Gates before each push: fmt (both), `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo check --workspace --all-targets --locked`, `cargo test -p anyleap-proto --features ffi --locked`, `cargo test --manifest-path src-tauri/Cargo.toml phone_link --locked`, `npm test`, `npm run build`, and from Task 3 on `android-companion/gradlew -p android-companion testDebugUnitTest assembleDebug`. Check `C:` free space ≥ 6 GB before Gradle work.

## Review Focus

1. A PC whose certificate fingerprint differs from the pinned one must be rejected **before** the phone sends `Hello` (no proof, no device name leaves the phone). (Task 1 `fingerprint_mismatch_sends_nothing`.)
2. PIN pairing has no pinned fingerprint up front: the phone pins the fingerprint from the beacon it picked (or, for a manual address, from `fetch_fingerprint` — a handshake that sends nothing), and the PIN screen shows that PC's short code **before Pair is enabled**, so the user compares it with the desktop dialog before the PIN leaves the phone. (Task 1 `pin_pair_pins_beacon_fingerprint`, `fetch_fingerprint_sends_nothing`; Task 2 dialog test; Task 6.)
6. A PC whose address changed (DHCP, other network) must be found again without re-pairing. (Task 1 `stale_address_recovers_via_beacon`.)
3. After the desktop unpairs the phone, the phone stops retrying that PC (no endless reconnect loop) and shows it as removed. (Task 1 `desktop_unpair_stops_retries`.)
4. Two PCs paired: one offline must not delay or block the other. (Task 1 `one_offline_pc_does_not_block_another`.)
5. Process death / reboot: the service restores all paired PCs from storage and reconnects without user action. (Task 7 on-phone check.)

---

### Task 1: Rust link client + UniFFI 0.33 (worker A)

Skills: `test-driven-development`, `codebase-design`.

**Files:** Create `crates/anyleap-proto/src/client.rs`, `crates/anyleap-proto/src/beacon.rs`; modify `phone.rs` (add `PhoneMsg::Unpair {}`), `lib.rs` (exports), `Cargo.toml` (uniffi `0.33`, tokio features `rt-multi-thread`, `net`, `time`, `sync`, `macros` as needed); tests: in-crate unit tests + `src-tauri/src/phone_link/tests.rs` (end-to-end against the real `LinkServer`).

**Interfaces — Produces (exported under `feature = "ffi"`, plain Rust API always):**
```rust
pub struct PcTarget { pub pc_id: String, pub name: String, pub hosts: Vec<String>, pub port: u16, pub fingerprint: String } // uniffi::Record
pub enum PairProof { Pin { pin: String }, QrToken { token: String } }                                                         // uniffi::Enum
pub enum LinkState { Connecting, Online, Offline { reason: String }, Removed }                                                // uniffi::Enum
pub enum LinkError { Refused { reason: String }, Unreachable { detail: String }, FingerprintMismatch, Protocol { detail: String } } // uniffi::Error
pub struct PcBeaconInfo { pub pc_id: String, pub name: String, pub host: String, pub port: u16, pub fingerprint: String }       // uniffi::Record
pub trait LinkListener: Send + Sync { fn on_state(&self, pc_id: String, state: LinkState); }                                 // callback interface
pub struct PhoneLink; // uniffi::Object, owns a tokio runtime (2 worker threads)
impl PhoneLink {
  pub fn new(cert_der: Vec<u8>, key_der: Vec<u8>, device_name: String, listener: Box<dyn LinkListener>) -> Arc<Self>; // constructor
  pub fn pair(&self, target: PcTarget, proof: PairProof) -> Result<PcTarget, LinkError>; // blocking; returns target with pc_id/name from Welcome
  pub fn set_pcs(&self, pcs: Vec<PcTarget>);  // replaces the set; one reconnect loop per PC
  pub fn nudge(&self);                         // retry all now (network change, screen on)
  pub fn unpair(&self, pc_id: String);         // sends Unpair if online, drops the PC
  pub fn discover(&self, seconds: u32) -> Vec<PcBeaconInfo>; // listen UDP 4182, dedupe by pc_id
  pub fn fetch_fingerprint(&self, host: String, port: u16) -> Result<String, LinkError>; // TLS handshake only, sends no frame
  pub fn update_hosts(&self, pc_id: String, hosts: Vec<String>);                       // after a matching beacon
  pub fn shutdown(&self);
}
pub struct QrPairing { pub target: PcTarget, pub token: String } // uniffi::Record
pub fn parse_pairing_qr(uri: String) -> Option<QrPairing>;
pub fn short_code(fingerprint: String) -> String;      // "XXXX-XXXX-XXXX-XXXX-XXXX" uppercase, first 20 hex
// beacon.rs (plain Rust, used by desktop): pub struct PcBeacon { proto, pc_id, name, port, fingerprint } with encode()/decode() as JSON ≤ 512 bytes
```
Behaviour: after the TLS handshake compare `peer_fingerprint` with `target.fingerprint` (when non-empty) and close with `FingerprintMismatch` before writing anything; then `Hello{proto, device_id, name, proof}`; `Welcome` → Online; `Refused{NotPaired}` on a reconnect → `Removed` and stop that loop; other refusals → `Offline{reason}` with backoff. `Unpair` received from the PC → `Removed`.

- [ ] Step 1: bump uniffi to 0.33, rebuild host + `cargo ndk` `.so`, regenerate Kotlin, confirm the 4 existing exports still appear (android-ci grep list) — commit `chore(companion): bump uniffi to 0.33 (SPEC-35)` and include this plan file as `docs/superpowers/plans/2026-12-04-spec35-phase1b2-companion-app.md`.
- [ ] Step 2: failing tests (end-to-end in `src-tauri/src/phone_link/tests.rs`, real `LinkServer` on loopback): `qr_pair_then_online`, `pin_pair_pins_beacon_fingerprint`, `fingerprint_mismatch_sends_nothing` (server sees no Hello), `fetch_fingerprint_sends_nothing`, `reconnect_after_server_restart` (Online again ≤ 5 s after `nudge`), `stale_address_recovers_via_beacon` (stored host wrong, beacon to loopback carries the right one → Online), `phone_unpair_removes_phone_on_desktop`, `desktop_unpair_stops_retries` (state `Removed`, no further connection attempts in 3 s), `one_offline_pc_does_not_block_another`; unit: `short_code_format`, `parse_pairing_qr_matches_desktop_uri`, `beacon_round_trip_and_size_cap`. Add every new export name to the `android-ci.yml` Kotlin name check.
- [ ] Step 3: implement; desktop server handles `Unpair` (remove from store, close, emit `phone-link-status` connected=false).
- [ ] Step 4: gates; commit `feat(companion): add phone link client, beacon and unpair over the phone link (SPEC-35)`.

### Task 2: Desktop beacon + "Pair a phone" dialog (worker A, after Task 1)

Skills: `ui-ux-pro-max`, `emil-design-eng`, `test-driven-development`.

**Files:** modify `src-tauri/src/phone_link/mod.rs` (beacon sender task per Global Constraints: every 2 s while the server listens, private-LAN interfaces only), `PairingInfo` gains `shortCode: String`; the panel also lists paired phones (`phone_link_list_phones`, connected state from `phone-link-status`) with a Remove button calling `phone_link_unpair` after a confirm; `src/components/PairDialog.tsx` (add a "Phone (Companion)" choice next to the existing adb pairing — do not change the adb flow) + new `src/components/phone/CompanionPairPanel.tsx`; QR rendering with an already-installed dependency if one exists, otherwise a small vetted one (state which and why); tests `src/components/phone/__tests__/CompanionPairPanel.test.tsx`.

Behaviour per mockup 7: QR + PIN `481 306` style + short code "Check the phone shows XXXX-XXXX-XXXX-XXXX-XXXX" + countdown from `expiresAtMs`, "Code expired" + New code at 0, "One phone per code", Cancel calls `phone_link_cancel_pairing`; listens to `phone-link-status` and on a newly paired phone shows "Paired with <name>" and closes after 2 s.

- [ ] Tests: renders PIN and short code from mocked `phone_link_start_pairing`; countdown reaches "Code expired" with fake timers and New code calls start again; Cancel calls cancel; paired event shows success; Remove asks to confirm then calls `phone_link_unpair`. Rust: `beacon_only_while_listening`, `beacon_skips_non_private_interfaces` (pure function over an interface list).
- [ ] Gates; commit `feat(companion): add desktop pairing beacon and Pair a phone dialog (SPEC-35)`.

### Task 3: Android project scaffold (worker B, parallel with Tasks 1–2)

Skills: `edge-to-edge`, `android-permissions-security`.

**Files:** create `android-companion/` (settings.gradle.kts, gradle wrapper checked in with distribution checksum, `app/` module, version catalog). A Gradle task `buildRustLib` runs `cargo ndk -t arm64-v8a -o app/src/main/jniLibs build -p anyleap-proto --features ffi --release` and the bindgen into `app/build/generated/uniffi` (added as a source dir); `preBuild` depends on it. Compose theme `ui/theme/` with Ink & Gold colours copied from `src/index.css` (comment pointing at the source), dark only, edge-to-edge. Manifest per Global Constraints. `.github/workflows/android-ci.yml`: add JDK 21 + `./gradlew -p android-companion testDebugUnitTest assembleDebug` and upload the APK; keep existing steps. `.gitignore` for build outputs and `jniLibs`. Update the skill `anyleap-android` "TBD" lines (layout, build/test commands, SDK levels, theme file path).

- [ ] Empty app launches to a themed screen in a JVM/Robolectric-free smoke: `testDebugUnitTest` has one test for the theme token values matching `src/index.css` (parse the CSS file in the test).
- [ ] Gates incl. Gradle; commit `feat(companion): scaffold the Android Companion app with Rust core build and CI (SPEC-35)`.

### Task 4: Identity vault + paired PC store (worker B)

Skills: `android-permissions-security`, `test-driven-development`.

**Files:** `app/src/main/java/dev/anyleap/companion/data/IdentityVault.kt`, `PairedPcStore.kt`; tests in `app/src/test/...`.
```kotlin
interface KeyWrapper { fun wrap(plain: ByteArray): ByteArray; fun unwrap(blob: ByteArray): ByteArray } // KeystoreKeyWrapper in prod, fake in tests
class IdentityVault(dir: File, wrapper: KeyWrapper) { fun loadOrCreate(): Identity /* cert, key, fingerprint via Rust */ }
data class PairedPc(val pcId: String, val name: String, val hosts: List<String>, val port: Int, val fingerprint: String, val lastAddress: String?, val pairedAtMs: Long)
class PairedPcStore(file: File) { fun list(): List<PairedPc>; fun upsert(pc: PairedPc); fun remove(pcId: String); val changes: StateFlow<List<PairedPc>> }
```
Files in `filesDir`: `identity.cert`, `identity.key.wrapped`, `pcs.json` (atomic write via temp + rename).
- [ ] Tests: `vault_persists_identity_and_never_writes_plain_key` (fake wrapper marks bytes; assert file content ≠ plain), `store_round_trip_and_atomic_replace`, `corrupt_store_reads_empty`.
- [ ] Commit `feat(companion): add Keystore-wrapped identity and paired PC store (SPEC-35)`.

### Task 5: Onboarding permissions screen (worker B)

Skills: `android-permissions-security`, `edge-to-edge`.

Mockup screen 1 with the copy fix. Rows: Local network (runtime, API 37 only), Show notifications (13+), Notification access (opens `Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS`; status from `NotificationManagerCompat.getEnabledListenerPackages`; restricted-settings hint only if the user returns and it is still off and the platform reports it as restricted), Run in background (opens battery settings list; recommended). A minimal `NotificationListenerService` class is declared so the access row is real; it does nothing with content in this phase. Continue enables when required rows are granted; rows re-check on resume.
- [ ] Unit test for the "required rows → Continue enabled" state mapping per API level (29, 33, 37).
- [ ] Commit `feat(companion): add permission onboarding (SPEC-35)`.

### Task 6: Pairing screens (worker B, after Task 1 is pushed)

Skills: `edge-to-edge`, `android-intent-security`.

Mockup 2a (CameraX + zxing-cpp; verify its license is permissive and record it in `THIRD-PARTY-NOTICES.md` without naming it in code comments beyond the dependency line), 2b (holds a `MulticastLock` only while on screen, calls `PhoneLink.discover(3)` in a loop, PC list, 6-digit PIN, "Enter address manually"). On 2b, selecting a PC (or entering an address, which runs `fetch_fingerprint` first) shows "Check that your PC shows XXXX-XXXX-XXXX" **before** the Pair button enables. After success: "Paired with Desk-Tama". Pair runs `PhoneLink.pair` on `Dispatchers.IO`; success → `PairedPcStore.upsert` → `PhoneLink.set_pcs` → Home. Errors per mockup copy (wrong/expired PIN, PC unreachable, fingerprint mismatch: "This PC's identity does not match. Pairing stopped.").
- [ ] Unit tests for error → message mapping and QR parse delegation.
- [ ] Commit `feat(companion): add QR and PIN pairing screens (SPEC-35)`.

### Task 7: Link service, Home, unpair (worker B)

Skills: `android-permissions-security`, `android-intent-security`, `edge-to-edge`.

`LinkService` (`connectedDevice`): starts after onboarding and on `BOOT_COMPLETED`; owns `PhoneLink`; feeds `set_pcs` from the store; `ConnectivityManager.NetworkCallback` + screen-on receiver → `nudge()`; ongoing notification per mockup 6 ("Connected to A, B" / "Waiting for your PCs", silent, tap opens Home; `PendingIntent.FLAG_IMMUTABLE`). Home per mockup 3 without the deferred parts: name, Online/Offline (+ "seen <relative>"), ⋮ → Unpair → dialog per mockup 5 → `PhoneLink.unpair` + store remove. A PC reported `Removed` shows a one-time "Desk-Tama removed this phone" and is deleted from the store.
- [ ] Unit tests: notification text for 0/1/2 online PCs; Removed → store delete.
- [ ] On-phone check (after an `ask` to the coordinator, ≤ 20 min, maintainer present, only after the 1b-1 probe is uninstalled): the maintainer closes the installed AnyLeap first (same app id and data dir); the worker runs the desktop from this branch with `npm run tauri dev` (its first listen on 4181 shows a firewall prompt the maintainer must allow). Install the APK via adb; onboarding; QR pair; Remove on the desktop → phone shows removed; PIN pair again (short codes match); screen off 2 min → Online after unlock; Wi-Fi off/on → observe the reconnect from the desktop's `phone-link-status` (wireless adb will drop; reconnect adb afterwards); process death: verify first that the chosen method really ends a foreground-service process (e.g. `adb shell run-as dev.anyleap.companion kill -9 <pid>` on the debug build), else report Review Focus 5 as inconclusive; unpair from the phone → gone on the desktop. Reboot is a manual checklist item for the maintainer. Record states only.
- [ ] Commit `feat(companion): add link service, home screen and unpair (SPEC-35)`; tracker update in the same commit: 1b-2 items, deferred mockup parts listed under 1c / Phase 2.

## Execution

Two workers in parallel: **A** = Tasks 1–2 (Rust + desktop) in the existing `spec35-phase1a` worktree (warm cargo target), **B** = Tasks 3–5, then 6–7 after A has pushed Task 1 (B rebases on it). B starts from the 1b-1 probe project (`scratchpad/probe/`) for the working Gradle, cargo-ndk and bindgen wiring. Each pushes its own commits fast-forward; on a non-fast-forward, rebase onto `origin/feat/spec35-companion` and rerun gates.
