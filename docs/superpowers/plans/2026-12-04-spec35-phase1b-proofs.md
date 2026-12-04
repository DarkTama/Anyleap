# SPEC-35 Phase 1b-1 — On-phone platform proofs Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans. Load `anyleap-android`, `android-permissions-security`, `systematic-debugging` first. This is a spike: the probe app is throwaway and is NOT committed; only the findings are.

**Goal:** Answer, with evidence from the real test phone and official docs, the platform questions the Companion design depends on, before any product Android code is written.

**Architecture:** A throwaway probe app (Kotlin, no Compose needed, single Activity + one ForegroundService + one NotificationListenerService) built outside the repo, installed over adb on the test phone, plus small PC-side scripts. Results land as a findings section in `docs/progress/SPEC-35-progress.md` (one commit on `feat/spec35-companion`, no PR).

**Tech Stack:** Kotlin, Android Gradle Plugin (current stable), Gradle wrapper (download the official distribution from services.gradle.org), SDK at `%ANDROID_HOME%` (platforms 36/37 installed), bundled adb `%LOCALAPPDATA%\AnyLeap\adb.exe` only.

**Spec:** `docs/superpowers/specs/2026-12-04-spec35-companion-primary-design.md` §5.2, §8; tracker Phase 1b proofs list.

**Phase 1b split:** 1b-1 proofs (this plan) → 1b-2 Companion app scaffold, link client, pairing and home screens per the approved mockup (planned after these results).

## Global Constraints

- Probe project lives at `C:\Users\WORKPLUS\AppData\Local\Temp\claude\f377008d65f3ea6e\9a62dba6-926d-4405-84d0-cc59a00c28d7\scratchpad\probe\` — never inside the repo. Package id `dev.anyleap.probe`. Debug build only (`run-as` must work).
- **Phone rules (anyleap-android skill):** the phone is the maintainer's work phone. Before ANY adb command to the phone, run `orca orchestration ask` with the exact steps and an estimate; one block of at most 20 minutes, after the probe builds. Do not change phone settings other than what the maintainer taps himself; do not run Flex/Mirror.
- **Privacy:** nothing the probe or scripts print, log, store or report may contain notification titles/texts, message content, amounts or contact names. Use lengths and SHA-256 hashes of normalised text only. Third-party package names may appear in the private report to the coordinator, but NEVER in the repo (AGENTS.md §1.3) — the committed findings use categories ("money-source apps", "chat apps", "system").
- Uninstall the probe at the end of the overnight check (`adb uninstall dev.anyleap.probe`) unless the coordinator says otherwise.
- Disk: check `C:` free space before the first Gradle build; stop and report if under 6 GB.

## Review Focus

1. A proof that "passes" only because nothing was tested (e.g. zero matching notifications, no adb notification present) must be reported as **inconclusive**, not as yes.
2. Wireless vs USB adb may differ in the system notification and in NSD self-discovery — record each transport separately; if no USB cable is available, say so.
3. Screen-off and doze change broadcast reception and service survival — the broadcast test must include a screen-off period.
4. Every doc-based answer must cite the official page URL and the date read.
5. Any probe crash or ANR is a finding, not a reason to skip a proof.

---

### Task 1: Desk research (no phone)

**Files:** findings notes in the worker's scratch report only.

- [ ] **Step 1: Foreground service type for a 24/7 LAN link.** From developer.android.com (foreground service types, Android 14/15/16/17 changes, timeouts) and the Play Console policy pages: which type(s) a persistent LAN connection to the user's own PCs may declare (`connectedDevice`, `dataSync`, `specialUse`, other), time limits per type (e.g. dataSync limits on Android 15+), required permissions, and what Play asks for that type. Output: recommended type + fallback, each with URLs.
- [ ] **Step 2: UniFFI 0.29 → 0.33.** Read the uniffi-rs changelog for 0.30–0.33: breaking changes affecting proc-macro exports, Kotlin bindings, callback interfaces and async. Output: recommend bump now or stay, with the concrete changes `crates/anyleap-proto` would need.
- [ ] **Step 3: QR scanning without Google Play services.** Options (bundled ML Kit barcode model vs ZXing core vs others): APK size impact, offline, license, maintenance. Output: recommendation.
- [ ] **Step 4: Local network permission (API 37).** Confirm from official docs whether receiving UDP broadcast/multicast, outbound QUIC to a LAN host, and NSD discovery need `ACCESS_LOCAL_NETWORK` when targeting 37, and what the user sees. Label the answer **"doc-based, not testable on the Android 16 test phone"**.
- [ ] **Step 5: Restricted settings.** From official docs: which install paths put notification access behind "restricted settings" (adb install vs APK opened from a file manager/browser vs store).

### Task 2: Build the probe (no phone)

- [ ] **Step 1:** Gradle project with `minSdk 29`, `targetSdk 37`, `compileSdk 37` (if the current stable AGP cannot compile against 37, use 36 for both and say so). Manifest: `FOREGROUND_SERVICE` + the type permission recommended in Task 1, `POST_NOTIFICATIONS`, `INTERNET`, `ACCESS_NETWORK_STATE`, `ACCESS_WIFI_STATE`, `CHANGE_WIFI_MULTICAST_STATE`, `ACCESS_LOCAL_NETWORK` (if Task 1 Step 4 says so), NotificationListenerService with `BIND_NOTIFICATION_LISTENER_SERVICE`, `android:allowBackup="false"` and data-extraction rules excluding everything.
- [ ] **Step 2: Listener probe** — a random per-run salt generated on first start (stored in app files, deleted at uninstall). On demand (Activity button or `am broadcast` intent) dump active notifications, and continuously log every posted notification, as JSON lines in app-private files: `key`, `package`, `channelId`, `id`, `isOngoing`, `isClearable`, post time, and for `EXTRA_TITLE`, `EXTRA_TEXT`, `EXTRA_BIG_TEXT`: length + salted SHA-256 of the trimmed string. Log posted AND removed events for **all** packages with package/channel/id (no text) so the adb-connected notice can be identified by what disappears when debugging disconnects — do not filter to package `android`.
- [ ] **Step 3: Service probe** — ForegroundService of the chosen type with an ongoing notification; every 5 minutes append: `elapsedRealtime`, wall time, battery %, charging state, screen on/off, device-idle (doze) state, battery-optimisation-exempt state, "listener connected", and a LAN reachability result (TCP connect with 2 s timeout to the laptop's IP on a port the worker keeps a tiny listener on overnight, or, if the laptop sleeps, to the Wi-Fi gateway; record which). Start on button and on `BOOT_COMPLETED` if the type allows. Also record connectivity-change events (for the Wi-Fi toggle in Task 3).
- [ ] **Step 3b: Link smoke test** — in an UNCOMMITTED local change to `crates/anyleap-proto`, add a temporary UniFFI export `probe_dial(host: String, port: u16) -> String` that builds a fresh identity, connects with `client_config` (ALPN `anyleap-phone/1`), sends `Hello{proof: None}` and returns the reply kind or the error text. Build the `.so` with `cargo ndk -t arm64-v8a build -p anyleap-proto --features ffi --release`, generate Kotlin bindings, include both in the probe, and call it from a button. On the laptop, an UNCOMMITTED `#[ignore]` test in `src-tauri/src/phone_link/tests.rs` starts the real `LinkServer` on `0.0.0.0:4181` with an empty store and an open pairing window for 5 minutes and logs each connection's outcome. Expected on the phone: `refused: not_paired`. This proves the `.so` loads on the device, the bindings work, and the Windows firewall lets the phone reach 4181 (record any firewall prompt). Revert both uncommitted changes afterwards (`git status` clean).
- [ ] **Step 4: NSD self-discovery** — `NsdManager.discoverServices("_adb-tls-connect._tcp", …)`; record whether an instance is found, its port, and whether resolving works. Record yes/no + port only.
- [ ] **Step 5: Broadcast receive** — hold a `WifiManager.MulticastLock`, listen on UDP 4182 for 3 minutes, count datagrams received while screen on and while screen off.
- [ ] **Step 6: Settings read** — `Settings.Global` `adb_enabled` and `adb_wifi_enabled` values.
- [ ] **Step 7:** `./gradlew assembleDebug` succeeds; record APK size and build time.
- [ ] **Step 8: Parity comparer** — an UNCOMMITTED `#[ignore]` Rust test in `src-tauri/src/phone_hub/` that runs `dumpsys notification --noredact` through the existing parser (`parse_dumpsys_notifications_rich`, used by `poller.rs`), normalises title/text the same way as the probe, and compares per key with the probe's JSON (pulled via `adb shell run-as dev.anyleap.probe cat files/...`, salt included). **Pass rule, fixed in advance:** for each key present in both, the listener's title/text is non-empty and not shorter than the dumpsys value; exact hash equality is reported but not required. Print counts only (keys compared, pass, fail, per category: money-source apps / chat apps / system / other). The money-source package list comes from the desktop's SPEC-33 Money sources configuration on this laptop (find where `phone_hub/money.rs` loads it); if none is configured, ask the coordinator. Delete pulled files after comparing.
- [ ] **Step 9: Beacon sender** — scratch Python 3 (stdlib only) `beacon.py` sending a small UDP broadcast to port 4182 once per second for 3 minutes.
- [ ] **Step 10:** if an emulator image fits in disk (>6 GB free after the build), smoke-run the probe on an emulator first; otherwise skip and say so.

### Task 3: Phone session (≤ 20 min, after `ask` approval)

The maintainer must be present for steps marked **[human]**. Steps are ordered by value; each proof is independently triggerable so a cut-short session still yields the top results.

- [ ] **Step 1:** `adb install -r` the probe; record the result.
- [ ] **Step 1b:** link smoke test (Task 2 Step 3b) — highest value, do it first.
- [ ] **Step 2 [human]:** maintainer opens Settings → Notification access → enables the probe. Record exactly what happened: allowed directly, or blocked as a "restricted setting" (and whether App info → Allow restricted settings unlocked it). Then the second install path: uninstall, push the APK to `/sdcard/Download`, maintainer opens it from the Files app and installs, and tries notification access again; record. If time does not allow, mark that path **untested**.
- [ ] **Step 3:** grant POST_NOTIFICATIONS (dialog, maintainer taps) and start the service; confirm the ongoing notification shows.
- [ ] **Step 4:** run the listener dump and `parity.py`; record counts. If no money-source app notification is active, mark money parity **inconclusive** and add it to the manual checklist (the maintainer can rerun the dump later when one arrives).
- [ ] **Step 5:** adb-connected system notification: with wireless adb (current), check the `android` package events/active list for a debugging notification; record channelId/id. If a USB cable is available and the maintainer agrees, repeat over USB.
- [ ] **Step 6:** NSD self-discovery result and port vs the port adb is actually using.
- [ ] **Step 7:** run `beacon.py` from the laptop; maintainer turns the screen off for the last 90 s; record counts on/off.
- [ ] **Step 8:** Settings.Global values with wireless debugging on.
- [ ] **Step 8b [human]:** maintainer toggles Wi-Fi off and on once; confirm the service survives and the connectivity events were logged.
- [ ] **Step 9:** leave the probe installed and the service running for the overnight check; report the time the session ended, whether the phone will charge overnight, and whether an adb session stays connected (both suppress doze and must be noted in the findings).
- [ ] **Manual checklist for the maintainer (not done by the worker):** reboot the phone once later and check that the probe's notification comes back; if a money-source notification arrives, tap the probe's "dump" button.

### Task 4: Overnight survival (next morning, ≤ 5 min phone time, after `ask`)

- [ ] **Step 1:** pull the heartbeat file via `run-as`; report: expected vs actual heartbeats, longest gap, whether the service was killed/restarted, listener disconnects, time spent in doze, LAN reachability failures, battery drop per hour, and whether charging/adb kept the phone out of doze (if so, mark survival **inconclusive for the unplugged case**). Rerun the parity comparer against the overnight posted-notification log plus current dumpsys.
- [ ] **Step 2:** uninstall the probe.

### Task 5: Findings commit (no PR)

- [ ] **Step 1:** On a detached HEAD from `origin/feat/spec35-companion`, add a "Phase 1b-1 findings (2026-12-0x)" section to `docs/progress/SPEC-35-progress.md`: each proof → yes / no / inconclusive, the evidence (counts, ids, durations), URLs for doc answers, and the consequence for the design (e.g. FGS type chosen, UniFFI decision, QR library, whether foreign-adb detection and adb-port assist are feasible). Categories only, no third-party package names. Commit this plan file as `docs/superpowers/plans/2026-12-04-spec35-phase1b-proofs.md` in the same commit.
- [ ] **Step 2:** gates: `npx vitest run src/lib/noThirdPartyNames.test.ts`. Commit `docs(companion): record Phase 1b platform proof findings (SPEC-35)`, push fast-forward to `feat/spec35-companion`.

Report to the coordinator (private, may name packages): everything above, plus the skills you loaded.
