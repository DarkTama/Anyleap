# SPEC-35 Phase 1a — Desktop phone link (Rust only) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Load the `anyleap-android` and `test-driven-development` skills first. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The desktop runs a phone-link QUIC server that pairs a phone by QR token or PIN, pins its certificate, and admits only paired phones — proven with a Rust stand-in phone in loopback tests.

**Architecture:** New wire messages live in `crates/anyleap-proto/src/phone.rs`. A new desktop module `src-tauri/src/phone_link/` owns its own identity, trust store and QUIC endpoint on UDP 4181 (ALPN `anyleap-phone/1`), separate from KVM. The endpoint listens only while at least one phone is paired or a pairing window is open. No UI and no Phone Hub events in this plan.

**Tech Stack:** Rust, quinn 0.11, rustls 0.23 (ring), serde_json, tokio, Tauri 2 commands.

**Spec:** `docs/superpowers/specs/2026-12-04-spec35-companion-primary-design.md` (§7.1, §7.4 item 1) and `docs/specs/SPEC-35-android-companion.md`.

**Phase 1 split (coordinator decision, 2026-12-04):** 1a desktop link (this plan, no SDK, no phone) → 1b Companion app: on-phone platform proofs first, then scaffold, link client, pairing screens (needs the Android SDK) → 1c Overview payload, one-entry identity, adb indicator, desktop pairing UI.

## Global Constraints

- Work on a branch-less detached HEAD from `origin/feat/spec35-companion`; push commits directly to `feat/spec35-companion` (fast-forward, no PR, no force).
- Commit scope `(companion)`; no third-party product names anywhere.
- KVM code (`src-tauri/src/kvm/**`) is not modified. The phone link never uses ALPN `anyleap-kvm/1`, port 4177 or 4179.
- Phone link port: UDP **4181**. ALPN: **`anyleap-phone/1`**.
- Protocol version constant `PHONE_PROTO_VERSION: u32 = 1`, minimum accepted `PHONE_PROTO_MIN: u32 = 1`.
- PIN: 6 digits, 5 failures → new PIN + 60 s lockout (`anyleap_proto::pin::PinGate`, shared across connections).
- QR token: 32 random bytes, lowercase hex (64 chars), **single use**, valid **120 s**.
- Nothing about phone content is logged; logs name device ids only.
- Gates before every push: `cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check`, `cargo fmt -p anyleap-proto -- --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo check --workspace --all-targets --locked`, `cargo test -p anyleap-proto --locked`, `cargo test --manifest-path src-tauri/Cargo.toml phone_link --locked`, `npm test`, `npm run build`.

## Review Focus

1. A connection whose certificate is not paired and that carries no valid proof must receive exactly one `Refused` and be closed; no other message is processed. (Task 3 test `unknown_phone_without_proof_is_refused`.)
2. PIN brute force spread over many connections must still hit the lockout. (Task 3 test `pin_lockout_counts_across_connections`.)
3. A QR token must not work twice or after 120 s. (Task 3 tests `qr_token_is_single_use`, `qr_token_expires`.)
4. A future Companion sending message kinds this desktop does not know must not be disconnected. (Task 1 test `unknown_kind_is_skipped`; Task 3 test `unknown_message_after_welcome_keeps_connection`.)
5. With no paired phone and no pairing window, nothing listens on 4181. (Task 4 test `server_listens_only_when_needed`.)

---

### Task 1: Wire messages and FFI feature gate in `anyleap-proto`

**Files:**
- Create: `crates/anyleap-proto/src/phone.rs`
- Modify: `crates/anyleap-proto/src/lib.rs`, `crates/anyleap-proto/src/framing.rs`, `crates/anyleap-proto/Cargo.toml`, `.github/workflows/android-ci.yml`, `.claude/skills/anyleap-android/SKILL.md` (commands section)
- Test: in-file `#[cfg(test)]` modules

**Interfaces — Produces:**
```rust
pub const PHONE_PROTO_VERSION: u32 = 1;
pub const PHONE_PROTO_MIN: u32 = 1;
pub const PHONE_LINK_PORT: u16 = 4181;
pub const QR_TOKEN_TTL_SECS: u64 = 120;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PairingProof { Pin { pin: String }, QrToken { token: String } }

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RefuseReason { NotPaired, BadProof, LockedOut, ProtocolTooOld }

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PhoneMsg {
    Hello { proto: u32, device_id: String, name: String, proof: Option<PairingProof> },
    Welcome { proto: u32, pc_id: String, pc_name: String },
    Refused { reason: RefuseReason },
}

pub struct QrPayload { pub hosts: Vec<String>, pub port: u16, pub pc_fingerprint: String, pub token: String, pub pc_name: String }
impl QrPayload { pub fn to_uri(&self) -> String; pub fn parse(uri: &str) -> Option<QrPayload>; }
// framing.rs
pub async fn read_frame_skip_unknown<R, T>(r: &mut R) -> std::io::Result<Option<T>>;
```
URI format: `anyleap-phone://pair?v=1&h=<host1>,<host2>&p=<port>&fp=<64 hex>&t=<64 hex>&n=<percent-encoded name>`.

- [ ] **Step 1: Write failing tests**
  - `phone::tests::hello_round_trips_json` — `PhoneMsg::Hello` with `Some(PairingProof::Pin{pin:"123456"})` survives `serde_json` round trip; JSON contains `"kind":"hello"`.
  - `phone::tests::qr_uri_round_trips` — payload with two hosts, port 4181, name `"Desk PC & Co"` → `to_uri` → `parse` equals original.
  - `phone::tests::qr_parse_rejects_bad_input` — `parse` returns `None` for wrong scheme, `v=2`, fingerprint or token not 64 lowercase hex, missing `h`.
  - `framing::tests::unknown_kind_is_skipped` — stream with frame `{"kind":"future_thing"}` then a `Welcome` frame → `read_frame_skip_unknown::<_, PhoneMsg>` returns the `Welcome`.
- [ ] **Step 2: Run** `cargo test -p anyleap-proto --locked` — Expected: FAIL (items not defined).
- [ ] **Step 3: Implement** `phone.rs` and `read_frame_skip_unknown` (same body shape as `src-tauri/src/kvm/protocol.rs` `read_frame_skip_unknown`, without the KVM debug log; skipped frames are not logged with content). Percent-encode/decode by hand for `n` (no new dependency).
- [ ] **Step 4: FFI gate.** Make `uniffi` an optional dependency behind feature `ffi` (default off); `cli = ["ffi", "uniffi/cli"]`; gate `uniffi::setup_scaffolding!()` and every `#[uniffi::export]`/`#[derive(uniffi::Record)]` item in `lib.rs` with `#[cfg(feature = "ffi")]` (the plain Rust functions stay available). In `android-ci.yml` add `--features ffi` to the host test and `cargo ndk … build` commands (bindgen already uses `cli`). Update the same commands in the skill's command block, and replace the skill's "Local toolchain" table with (checked 2026-12-04): Android SDK at `%LOCALAPPDATA%\Android\Sdk` (`ANDROID_HOME` set, user scope), platforms android-36/36.1/37.0, build-tools 36.0.0/37.0.0, NDK `30.0.16248370` (`ANDROID_NDK_HOME` set), cargo-ndk 4.1.2, Rust target `aarch64-linux-android` installed, local `cargo ndk -t arm64-v8a build -p anyleap-proto --release --locked` works (~1 min); SDK `platform-tools` is deliberately NOT on PATH (its adb 37.0.3 differs from the bundled 37.0.1; use `%LOCALAPPDATA%\AnyLeap\adb.exe`); no Gradle on PATH (the Phase 1b project brings `gradlew`).
- [ ] **Step 5: Run** `cargo test -p anyleap-proto --locked` and `cargo test -p anyleap-proto --features ffi --locked` — Expected: PASS both.
- [ ] **Step 6: Commit** (include this plan file as `docs/superpowers/plans/2026-12-04-spec35-phase1a-desktop-link.md`) `feat(companion): add phone link messages, QR payload and ffi feature gate to anyleap-proto (SPEC-35)`

### Task 2: Desktop phone-link identity and trust store

**Files:**
- Create: `src-tauri/src/phone_link/mod.rs`, `src-tauri/src/phone_link/store.rs`
- Modify: `src-tauri/Cargo.toml` (add `anyleap-proto = { path = "../crates/anyleap-proto" }`, default features), `src-tauri/src/lib.rs` (`mod phone_link;`)
- Test: in-file tests in `store.rs`

**Interfaces — Produces:**
```rust
pub struct LinkIdentity { pub id: anyleap_proto::tls::Identity }
impl LinkIdentity { pub fn load_or_create(dir: &Path) -> Result<Self, String>; pub fn pc_id(&self) -> String /* first 16 hex of fingerprint */; pub fn fingerprint(&self) -> String; }

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PairedPhone { pub device_id: String, pub name: String, pub fingerprint: String, pub last_address: Option<String>, pub paired_at_ms: i64 }

pub struct PhoneTrustStore { /* Mutex<Vec<PairedPhone>>, path */ }
impl PhoneTrustStore {
    pub fn load(dir: &Path) -> Self;
    pub fn by_fingerprint(&self, fp: &str) -> Option<PairedPhone>;
    pub fn upsert(&self, p: PairedPhone);
    pub fn remove(&self, device_id: &str) -> bool;
    pub fn list(&self) -> Vec<PairedPhone>;
    pub fn is_empty(&self) -> bool;
}
```
Files live in `app_data_dir()/phone_link/`: `identity.der` + `identity.key` (write key with the same care as KVM identity; never log it) and `phones.json`.

- [ ] **Step 1: Failing tests** in a temp dir: `identity_persists_across_loads` (same fingerprint on second load); `trust_store_round_trips_and_removes` (upsert two, reload from disk, `by_fingerprint` finds one, `remove` → gone after reload); `corrupt_trust_file_loads_empty` (garbage `phones.json` → empty store, no panic).
- [ ] **Step 2: Run** `cargo test --manifest-path src-tauri/Cargo.toml phone_link --locked` — FAIL.
- [ ] **Step 3: Implement** `store.rs`; `anyleap_proto::tls::Identity` needs `from_der(cert, key)` if absent — add it in the crate with a test there.
- [ ] **Step 4: Run** tests — PASS.
- [ ] **Step 5: Commit** `feat(companion): add desktop phone link identity and trust store (SPEC-35)`

### Task 3: Server handshake and pairing

**Files:**
- Create: `src-tauri/src/phone_link/server.rs`, `src-tauri/src/phone_link/pairing.rs`
- Test: `src-tauri/src/phone_link/tests.rs` (`#[cfg(test)] mod tests;` in `mod.rs`)

**Interfaces:**
- Consumes: Task 1 `PhoneMsg`, `PairingProof`, `RefuseReason`, `read_frame_skip_unknown`; Task 2 store/identity; `anyleap_proto::{tls::{server_config, client_config, peer_fingerprint}, pin::PinGate, framing::{write_frame, read_frame_capped}}`.
- Produces:
```rust
pub struct PairingSession { pub gate: PinGate, pub token: String, pub expires_at: Instant }
pub struct PairingWindow; // Mutex<Option<PairingSession>> holder
impl PairingWindow {
    pub fn open(&self) -> (String /*pin*/, String /*token*/, Instant /*expires*/);
    pub fn close(&self);
    pub fn is_open(&self) -> bool;               // false once expired
    pub fn check(&self, proof: &PairingProof) -> Result<(), RefuseReason>; // token: single use, consumed on success; PIN via PinGate; LockedOut when gate locked
}
pub struct LinkServer { /* endpoint, store, window, identity, connected: Mutex<HashMap<String, quinn::Connection>> */ }
impl LinkServer {
    pub async fn start(bind: SocketAddr, identity: Arc<LinkIdentity>, store: Arc<PhoneTrustStore>, window: Arc<PairingWindow>) -> Result<Arc<Self>, String>;
    pub fn local_port(&self) -> u16;
    pub fn connected_device_ids(&self) -> Vec<String>;
    pub fn disconnect(&self, device_id: &str);
    pub fn stop(&self);
}
```
Handshake (per connection): accept one bi stream within 10 s; read first frame with `read_frame_capped` (cap 16 KiB) within 10 s; it must be `Hello`. Order of checks: `proto < PHONE_PROTO_MIN` → `ProtocolTooOld`; fingerprint already paired → accept (proof ignored); else `proof` must be `Some` and `window.check` must pass → store `upsert` (device_id, name, fingerprint, remote ip, now) → accept; else `Refused{NotPaired}` if no proof, or the reason from `check`. Refuse = write `Refused`, finish stream, close connection with code 2. Accept = write `Welcome{proto: PHONE_PROTO_VERSION, pc_id, pc_name}`, record in `connected` (a newer connection for the same device_id replaces and closes the older), then loop on `read_frame_skip_unknown` until EOF (no message kinds handled yet in 1a). `device_id` must equal the first 16 hex chars of the presented certificate fingerprint, else `NotPaired`.

- [ ] **Step 1: Failing tests** (loopback on `127.0.0.1:0`, stand-in phone built with `anyleap_proto::tls::client_config`, helper `async fn dial(port, &Identity, PhoneMsg) -> Option<PhoneMsg>` returning the first reply):
  - `qr_pairing_then_reconnect_without_proof` — open window; Hello with valid token → `Welcome`; store has the phone; new connection with `proof: None` → `Welcome`.
  - `pin_pairing_works` — Hello with the window's PIN → `Welcome`.
  - `unknown_phone_without_proof_is_refused` — `Refused{NotPaired}`; connection closed afterwards (a second frame write fails or read returns EOF).
  - `wrong_pin_is_bad_proof` → `Refused{BadProof}`.
  - `pin_lockout_counts_across_connections` — 5 wrong PINs on 5 separate connections, then the correct PIN on a 6th → `Refused{LockedOut}`.
  - `qr_token_is_single_use` — token pairs phone A; phone B with same token → `Refused{BadProof}`.
  - `qr_token_expires` — test-only constructor sets `expires_at` in the past → `Refused{BadProof}`.
  - `device_id_must_match_certificate` — Hello with a device_id not derived from the cert → `Refused{NotPaired}`.
  - `old_protocol_is_refused` — `proto: 0` → `Refused{ProtocolTooOld}`.
  - `unknown_message_after_welcome_keeps_connection` — after `Welcome`, send `{"kind":"future_thing"}`; `connected_device_ids()` still contains the phone after 200 ms.
  - `unpaired_phone_is_refused_after_remove` — pair, `store.remove`, reconnect without proof → `Refused{NotPaired}`.
- [ ] **Step 2: Run** `cargo test --manifest-path src-tauri/Cargo.toml phone_link --locked` — FAIL.
- [ ] **Step 3: Implement** `pairing.rs` and `server.rs` per the Interfaces and handshake above (pattern reference: `src-tauri/src/kvm/server.rs` connection handler, ~lines 185–260, without copying KVM types).
- [ ] **Step 4: Run** tests — PASS (run twice to catch flakiness).
- [ ] **Step 5: Commit** `feat(companion): add phone link server handshake with QR and PIN pairing (SPEC-35)`

### Task 4: Lifecycle and Tauri commands

**Files:**
- Modify: `src-tauri/src/phone_link/mod.rs`, `src-tauri/src/lib.rs` (manage state, register commands, start on app setup)
- Test: `src-tauri/src/phone_link/tests.rs`

**Interfaces — Produces** (Tauri commands; camelCase serde on returned structs):
```rust
#[derive(Serialize)] #[serde(rename_all = "camelCase")]
pub struct PairingInfo { pub pin: String, pub qr_uri: String, pub expires_at_ms: i64 }
#[tauri::command] pub async fn phone_link_start_pairing(app: AppHandle) -> Result<PairingInfo, String>;
#[tauri::command] pub async fn phone_link_cancel_pairing(app: AppHandle) -> Result<(), String>;
#[tauri::command] pub fn phone_link_list_phones(app: AppHandle) -> Vec<PairedPhone>; // plus `connected: bool` via a wrapper struct PhoneStatus { #[serde(flatten)] phone, connected }
#[tauri::command] pub async fn phone_link_unpair(app: AppHandle, device_id: String) -> Result<(), String>;
pub(crate) fn should_listen(store_empty: bool, window_open: bool) -> bool; // = !store_empty || window_open
```
Event (not keyed by adb serial): `phone-link-status` payload `{ deviceId, name, connected }` on connect/disconnect.
Rules: on app setup start the server iff `should_listen`; `start_pairing` opens the window and starts the server if stopped; the QR `hosts` are the PC's non-loopback IPv4 addresses (reuse the address-listing helper the KVM side already uses if one exists; otherwise enumerate interfaces with what `src-tauri` already depends on — no new crate); when the window closes/expires and the store is empty, stop the server; `unpair` removes from store, disconnects the phone, and stops the server if nothing is left.

- [ ] **Step 1: Failing tests:** `should_listen_truth_table` (4 cases); `server_listens_only_when_needed` — a lifecycle helper with an empty store: not bound to its port; after opening a window: a client handshake reaches `Refused{NotPaired}` (proves listening); after cancel with empty store: dial fails/times out within 2 s.
- [ ] **Step 2: Run** — FAIL.
- [ ] **Step 3: Implement** lifecycle in `mod.rs`, register the four commands in `lib.rs` `generate_handler!`, bind `0.0.0.0:4181`; if the port is taken, return a readable error from `start_pairing` ("Port 4181 is in use") instead of panicking.
- [ ] **Step 4: Run** all gates from Global Constraints, plus `cargo build --manifest-path src-tauri/Cargo.toml --release --locked` once to prove the release profile builds with `anyleap-proto` linked (report its duration and that it succeeded).
- [ ] **Step 5: Docs in the same commit:** tracker `docs/progress/SPEC-35-progress.md` — split Phase 1 into 1a/1b/1c (1a `merged` with this commit's SHA filled in the next commit or written as "this commit"), add the 1b first task "on-phone platform proofs" (notification text parity by hash/length, notification access after non-store install, overnight service survival, allowed foreground-service type for a 24/7 LAN link + Play declaration, UniFFI 0.29→0.33 decision) and 1c items; note that `src-tauri` now links `anyleap-proto` (FFI gated off). `CONTEXT.md`: add **Pairing window** (QR token single use 120 s + PIN, opened from the desktop).- [ ] **Step 6: Commit** `feat(companion): start the phone link server on demand and add pairing commands (SPEC-35)` and push all task commits: `git push origin HEAD:refs/heads/feat/spec35-companion`.

## Notes for the executor

- Windows Firewall: the repo adds no firewall rules (checked 2026-12-04); a first listen on 4181 may show the OS allow-prompt once. Do not add firewall code in this plan; mention in the report if a prompt appeared during local runs.
- The PC announcement (discovery) is deliberately not in this plan; it lands in 1b where the phone side can test it. Reconnect in 1b uses the last known address from the QR/previous session.
- Report per task: commit SHA, test names run and their result, gate tails, and the CI run URLs after the push.
