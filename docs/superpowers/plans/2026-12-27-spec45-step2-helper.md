# SPEC-45 step 2: pairing, key, helper, Turn off. Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: superpowers:executing-plans.

**Goal:** The Companion pairs with its own phone's Wireless Debugging, starts a helper with `shell` rights, signs in to it, and can turn all of it off again.

**Architecture:** The `adb` side (key exchange, TLS, messages) lives in the shared Rust library, which exports only whole actions, never "run this command". The helper is a Kotlin class in the Companion's package, started by `app_process`. Sign-in is plain Kotlin on both sides, so the JVM tests cover it.

**Tech Stack:** Rust (`rustls` 0.23 with `ring`, `rcgen`, new: `curve25519-dalek` 4), UniFFI, Kotlin, Compose.

**Spec:** `docs/specs/SPEC-45-phone-helper-and-control.md` (§3.2, §4.1 to §4.3, §5). Return after a restart or a Wi-Fi change is step 3, the mirror server step 4, permission per PC step 5.

## Global Constraints

- The app connects to `127.0.0.1` only. From mDNS it takes a port, never an address.
- No export and no helper word takes a command, a path or a free argument.
- Never logged: code, token, key, proof, exported key material. Errors carry a kind, not the bytes.
- Android 11 and newer; on Android 10 the page says so. No API above 30 without a version check.
- **Behind a build flag** until step 5 makes the helper useful: `BuildConfig.HELPER`, true for a local debug build and when `ANYLEAP_HELPER=1` is set, which only a manual run of the `release` workflow with its input `helper` ticked (off by default) does, never a tag. Without it: no row in Settings, no key, no notification, no helper. (A debug build cannot replace the signed Companion on a phone without losing its data, so the flag must work in a signed build.)
- Two repairs are **not** behind the flag, because they are right for everybody: `DebugPortFinder` skipping dead ports, `ForeignWatch` knowing the Companion's own connection. They go on the manual test list of v2.
- Existing behaviour stays: link, camera, screen, notifications, debugging state.
- Never `reference` code under GPL. The AOSP `adb` pairing and BoringSSL SPAKE2 sources (Apache-2.0) are the reference; the file header names them.

## Review Focus

- The Companion's own connection to `adbd` raises Android's debugging notice: it must not be reported as a foreign debugger.
- mDNS lists a dead port first (seen on the real phone): the live one must be found, also by the existing `DebugPortFinder`.
- Code typed late, twice, with spaces, or after the dialog was closed.
- Another local app listens on the helper's old port, or imitates `adbd`: no token reaches it.
- **Turn off** while a pairing or a start is running.

**Order:** Tasks 1 and 2 are one piece of work and end with the test against a real `adbd`. Tasks 3 to 6 start after the coordinator has read that.

### Task 1: key exchange (`crates/anyleap-proto/src/adb/spake.rs`)

**Produces:** `pub(crate) struct Spake`, `Spake::client(password: &[u8]) -> Spake`, `fn message(&self) -> [u8; 32]`, `fn finish(self, theirs: &[u8; 32]) -> Result<[u8; 64], AdbError>`; `struct PairCipher` with `new(&[u8; 64])`, `seal`, `open`.

- Names `adb pair client\0`, `adb pair server\0` (NUL counted). Transcript hash as in the proof app (`D:/anyleap-build/spec45-proof/app/app/src/main/java/dev/anyleap/proof/Spake.kt`), which a real `adbd` accepted.
- `dalek` reduces scalars, so BoringSSL's "scalar hack" is replaced by an equal one: use the prime-order part of M and N (`8⁻¹ · (8·M)`) with `w mod l`, and `x · 8(Q − wN)` for the shared point. Constant-time operations only; `w` and `x` are wiped (`zeroize`).
- Cipher: HKDF-SHA256 without salt, info `adb pairing_auth aes-128-gcm key`, AES-128-GCM, nonce = counter per direction, 64 bits little-endian, padded.
- [ ] Tests first: fixed password and fixed private scalar give the message and key that `Spake.kt` gives for the same input (three vectors, one with each low-bit case of the password scalar; make them with a throwaway JVM run and note how); client against a test-only server role; wrong password gives different keys; a point not on the curve and a wrong length are refused.

### Task 2: `adb` client (`adb/pairing.rs`, `adb/client.rs`, `adb/mod.rs`)

**Produces (exported):**
```rust
enum AdbError { NotAdbd, WrongCode, NotPaired, NotShell, HelperDidNotStart, Timeout, Io }
fn adb_certificate(key_pkcs8: Vec<u8>) -> Result<Vec<u8>, AdbError>          // self-signed, RSA-2048 key made in Kotlin
fn adb_pair(port: u16, code: String, cert: Vec<u8>, key: Vec<u8>, public_key: String) -> Result<(), AdbError>
fn adb_answers(port: u16) -> bool                                            // CNXN is answered by STLS; sends nothing secret
trait ShellCheck { fn seen(&self, nonce: String) -> bool; }                  // callback: reads the global setting
fn adb_start_helper(port: u16, cert: Vec<u8>, key: Vec<u8>, apk: String, token: String, check: Box<dyn ShellCheck>) -> Result<u16, AdbError>
```
- TLS 1.3 only, client certificate, server certificate not checked (it is random; pairing binds it through the exported key material, label `adb-label\0`, 64 bytes, no context). The connection is trusted only after the shell check. This verifier type is private to `adb/` and used nowhere else.
- `public_key` is the key in `adb`'s own text format (modulus, R² mod n, n0inv, exponent; base64, then a space and the fixed name `AnyLeap@phone`). `ring` cannot compute it, so Kotlin does, from public values only (`data/AdbPublicKey.kt`, pure; test vector from the proof's `Keys.adbPublicKey`). Rust checks form and length.
- Sizes and message headers are checked before memory is reserved (pairing at most 16 KiB, messages at most 1 MiB); every read has a limit in time, 10 s for a whole action, 20 s for the start.
- `adb_start_helper`: shell check with a random value through `settings put global anyleap_shell_check <hex>`, `check.seen`, `settings delete` also on failure; then the start with `CLASSPATH=<apk> setsid app_process /system/bin dev.anyleap.companion.shell.Helper`, token as the first line on stdin, never in the command. The shell stays (`sleep 20`) and the stream is closed when `ready <port>` arrives. `apk` must match `^/data/app/[A-Za-z0-9_=~./-]+\.apk$` without `..`; `token` 64 hex characters.
- [ ] Tests first, against a stand-in `adbd` on loopback (TLS server with the pairing server role): right and wrong code; key never paired (alert on the first read) gives `NotPaired`; plain listener and silent listener give `NotAdbd` in time; `seen` false gives `NotShell` and the stand-in never sees the token; helper that says nothing; odd `apk` and `token` refused before connecting; oversized header.
- [ ] **Against a real `adbd` before anything else is built on it:** an ignored test that reads ports and code from the environment, run against `spike36p` through `emu forward`: pair, wrong code, `adb_answers`, a key that was never paired, and one fixed harmless command in place of the helper (test code only). The stand-in and the client come from the same hand and could share a mistake.
- [ ] Export names added to the check in `.github/workflows/android-ci.yml`. `curve25519-dalek` (BSD-3-Clause) and the AOSP/BoringSSL attribution in `THIRD-PARTY-NOTICES.md`.

### Task 3: sign-in and helper (`data/HelperProof.kt`, `shell/Helper.kt`)

**Produces:** `fun proof(token: ByteArray, role: Role, port: Int, app: ByteArray, helper: ByteArray): ByteArray` (HMAC-SHA256 over a fixed context string, role, port, both nonces); `class HelperSession(port: Int, token: ByteArray) { fun ask(word: HelperWord): String? }`; `enum class HelperWord { Ping, Grant, QuitWifiOn, QuitWifiOff }`; `object Helper { @JvmStatic fun main(args) }` with its loop in a testable class that gets its actions passed in.

- Helper: listens on `127.0.0.1`, port 0; prints `ready <port>` only after it listens; lets go of stdin, stdout and stderr. 3 s in all for a sign-in, at most 8 waiting, lines at most 200 characters, `MessageDigest.isEqual`.
- `Grant`: `pm grant` with this package's fixed name and `WRITE_SECURE_SETTINGS`. `QuitWifiOn` and `QuitWifiOff`: `pm revoke` of the same, answer with its result, close the connection, then as the last act `settings put global adb_wifi_enabled` with 1 or 0, and exit. In this order, because with USB debugging off the last write ends `adbd` and the helper with it.
- It ends when its package file is gone (looked at every 30 s) and 1 h after the last good sign-in. At its start it ends older helpers of the same class and the same user, found by the exact command line in `/proc`.
- It writes no file. Its log goes to logcat, words and result codes only.
- [ ] Tests first: the order revoke, answer, write, for both words, and a failing revoke is answered as such; good sign-in; wrong token, repeated proof, swapped role, silence, slow drip over 3 s in all, nine at once, line too long, unknown word; after each the helper still answers; the app side sends no proof to a listener that cannot prove itself; the 1 h rule and the missing package with a passed-in clock.
- [ ] `proguard-rules.pro` keeps `shell.Helper` and its `main`, as for `EndDnd`; check the release dex.

### Task 4: set-up and Turn off (`data/HelperSetup.kt`, `platform/HelperControl.kt`, `platform/PairingNotice.kt`, `platform/DebugPortFinder.kt`)

**Produces:** `sealed interface HelperState { Unsupported, Off, WaitingForCode, Working(step), Ready, Failed(reason) }`; `class HelperSetup` (pure, all actions passed in) with `begin()`, `code(text)`, `turnOff()`, `state: StateFlow<HelperState>`; `HelperControl` wires it to Android.

- Key: RSA-2048 from `KeyPairGenerator`, sealed with `KeystoreKeyWrapper("anyleap_adb_wrap")`, in `noBackupFilesDir`; token and helper port sealed the same way. Files written with `writeAtomically`.
- Code: notification with an inline reply, own channel, not on the lock screen; the `PendingIntent` is explicit and mutable for this one use, its receiver not exported. Digits only after removing spaces, exactly six. For phones that hide the reply, the notification's own tap opens a small window beside Settings (`FLAG_ACTIVITY_LAUNCH_ADJACENT`). Measure on the emulator whether the code survives that window, split screen or not; if it does not, leave the window out and say so in the report. No code field on the page itself: leaving Android's dialog ends the code. The page says to pull the notifications down by hand, since Do Not Disturb hides the pop-up (seen on the real phone).
- `DebugPortFinder` asks `adb_answers` before it accepts a port and goes on to the next entry when it is dead; it keeps looking while Wireless Debugging is on and none answered. If mDNS gives none for the connect port, a loopback search with `bind()` over 30000 to 65535, off the main thread, once per attempt. The pairing port comes from mDNS only.
- `ForeignWatch`: a connection of the Companion's own counts as claimed, until 5 s after it closed.
- `turnOff()`: cancels what runs, sends the helper the quit word for what Wireless Debugging was when set-up began, then deletes key, token and port. Only the helper writes that setting here; the app has no right left to. If the helper does not answer, that is said, with the way to take the right back by hand; it is not shown as done.
- `Ready` is only what a good `Ping` said in this process, never what the files say. At the start of the app the state is asked anew.
- [ ] Tests first for `HelperSetup`: files present but no helper is not Ready; each failure of Task 2 leads to its own state and text; second code while working; code after the dialog closed; `turnOff` in each state; helper not answering. For the finder: dead port first, live second; only dead ports; port changed. For `ForeignWatch`: own connection.

### Task 5: page (`ui/settings/HelperScreen.kt`)

- **Control from a PC**, a row in Settings under `BuildConfig.HELPER`. What it can do, in the words of SPEC-45 §5; the steps of §4.1 with a button that opens Developer options; the state; **Turn off** with the sentence about **Forget**.
- Each state has its own text and one clear next action. Labels for screen readers, large font, light on motion.
- [ ] A state-to-text test. On the emulator: set-up from start to Ready, wrong code, Turn off; screenshots.

### Task 6: checks

- [ ] `npm test`, `npm run build` (nothing there should change), `cargo fmt` for both packages, clippy, `cargo test --workspace --locked`, `cargo test -p anyleap-proto --features ffi --locked`, `testDebugUnitTest assembleDebug`, `assembleRelease` (unsigned) with the dex check.
- [ ] Emulator `spike36p` (a build that checks keys): the full way twice, the second time from a clean app; the negative cases of the proof; nothing left after **Turn off**. Then a build without the flag once: no entry in Settings, no helper process.
- [ ] Android 11: once on an API 30 image that checks keys, if there is one; otherwise it stays open in SPEC-45 §3.3.
- [ ] `android-permissions-security`, `android-intent-security` and a security review of the diff before the PR.
- [ ] `CONTEXT.md` (Phone helper no longer "planned"), SPEC-45 "Found while building", QUEUE.
