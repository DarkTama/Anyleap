# SPEC-35 Phase 5a: Install the Companion from the PC — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: `executing-plans`. Load `anyleap-android` first. Steps use checkbox (`- [ ]`) syntax.

**Goal:** A phone connected over `adb` gets or updates AnyLeap Companion with one click on the PC.

**Architecture:** The desktop build carries the matching Companion APK as an optional bundled resource. A new `phone_link/install.rs` finds it, asks the phone what is installed, and runs `adb install -r`. One card in the UI shows the state in Overview and in the "Pair a phone" panel. A build without the APK shows no card at all.

**Tech Stack:** Tauri 2, Rust, React, Gradle (Android Gradle plugin, R8), GitHub Actions.

**Spec:** `docs/specs/SPEC-35-android-companion.md` §5 and Phase 5; design `docs/superpowers/specs/2026-12-04-spec35-companion-primary-design.md` item 11. Mockup: `phase5a-mockup.html` in the coordinator's handoff folder.

Not in this plan: removing the `adb` Phone Hub paths, Files tab, Wi-Fi/Bluetooth toggles and CI triggers. Those wait for the proof on the real phone.

## Global Constraints

- **Never uninstall.** The Companion's data (Money history, pairings) is not backed up, so an uninstall destroys it. No code path runs `uninstall`, `pm clear`, `install -d` or `install -g`, and no text on screen tells the user to uninstall without saying that the history on the phone is lost.
- Install and open only. No permission is granted over `adb`; the phone owns its settings.
- The webview passes a serial, never a file path. The APK path comes from the resource folder alone.
- Every `adb` command names its serial (`-s`), which passes `validate_serial`.
- Nothing starts by itself: an install happens only after a click.
- New `adb` arguments are run against the bundled `adb` on the emulator before they are used.
- No signing key, password or keystore path is committed.

## Decisions (taken by the coordinator, open to the maintainer's change)

1. **The APK is bundled,** not downloaded: it always matches the desktop's protocol version, works offline, and needs no second verification scheme. Cost: every desktop download grows by the size of the APK. Task 1 measures it; if the release APK is over 25 MB, stop and ask the coordinator.
2. **The bundle entry lives in an overlay,** `src-tauri/companion.conf.json`, given to `tauri build --config`. The base config stays as it is, so CI placeholders, `tauri dev` and builds without an APK do not break.
3. **`versionCode` = major × 10000 + minor × 100 + patch, `versionName` = the version,** both read from `package.json` (the release workflow already writes the tag there). Everything installed so far has code 1, so it counts as older.
4. **Release signing comes from environment variables** (`ANYLEAP_ANDROID_KEYSTORE`, `ANYLEAP_ANDROID_KEYSTORE_PASSWORD`, `ANYLEAP_ANDROID_KEY_ALIAS`, `ANYLEAP_ANDROID_KEY_PASSWORD`). Without them the release APK stays unsigned and is not bundled. The maintainer creates the key.
5. **The maintainer has to settle the key before a build with real Money history goes on the phone.** An app signed with another key cannot replace the installed one without an uninstall. Debug keys differ between the laptop and CI.
   The same key must later be the app signing key in the store: it is handed to the store's signing service when the app is registered there, instead of letting the store create a new one. Otherwise the two versions cannot replace each other either.
6. **After a first install the PC opens the Companion on the phone,** so the user can pair at once. After an update it does not: the app's update receiver starts the service again.

## Review Focus

- The installed Companion has another signature: the card says so, nothing is removed, and there is no retry button that would do the same again.
- The installed Companion is newer than the bundled one: no "Update", and no downgrade.
- The phone asks for a confirmation or stops answering: the card says "Check the phone", gives up after 3 minutes, and ends the `adb` process.
- The phone disconnects during the copy: a plain failure with "Try again"; the installed version stays.
- A phone that is not arm64 or is older than Android 10: the reason instead of a button.

---

### Task 1: The Companion release build and its version

**Files:**
- Modify: `android-companion/app/build.gradle.kts`, `android-companion/app/proguard-rules.pro`
- Modify: `.github/workflows/android-ci.yml`

**Interfaces:**
- Produces: `android-companion/app/build/outputs/apk/release/app-release.apk` (or `app-release-unsigned.apk`) with `output-metadata.json` beside it, holding `elements[0].versionCode` and `versionName`.

- [ ] **Step 1:** Derive `versionCode` and `versionName` from `package.json` (Decision 3). A version with a suffix such as `1.4.0-rc1` uses the numbers before `-`. The build fails with a clear message when minor or patch is above 99.
- [ ] **Step 2:** Check: `gradlew -p android-companion assembleDebug`, then `output-metadata.json` shows 10300 and `1.3.0` for the present `package.json`.
- [ ] **Step 3:** Add the `release` build type: `isMinifyEnabled = true`, `isShrinkResources = true`, the existing `proguard-rules.pro` and `proguard-android-optimize.txt`. Signing config from the four variables, only when all four are set.
- [ ] **Step 4:** Keep rules for what is reached by name: JNA, the generated bindings (`uniffi.**`), `shell.EndDnd`. Read the libraries' own published rules first; add nothing that a library already ships.
- [ ] **Step 5:** `assembleRelease`, record the APK size, and list which part is largest.
- [ ] **Step 6:** Sign a copy outside the repository with a throwaway key (`apksigner`, key in the D: work folder) and try it on the emulator against `dev_server`: pairing, a made-up notification, a Money batch, one file each way, and `EndDnd` through `app_process`. A crash caused by R8 shows only here.
- [ ] **Step 7:** `android-ci.yml` also runs `assembleRelease`, so a broken rule file is seen; no signing in CI.
- [ ] **Step 8:** Commit `feat(companion): build a release APK whose version follows the desktop (SPEC-35)`.

### Task 2: Find, compare and install

**Files:**
- Create: `src-tauri/src/phone_link/install.rs`, `src-tauri/companion.conf.json`, `scripts/stage-companion.mjs`
- Modify: `src-tauri/src/phone_link/mod.rs`, `src-tauri/src/lib.rs` (commands), `.github/workflows/release.yml`

**Interfaces:**
- Consumes: `output-metadata.json` of Task 1; `commands::adb_cmd`, `phone_hub::validate_serial`.
- Produces commands `phone_link_install_state(serial) -> InstallState` and `phone_link_install_companion(serial) -> InstallState`; `phone_link_open_companion(serial) -> ()`.
- `InstallState` (serde, camelCase, tag `state`): `noPackage` (this build has no APK), `missing { bundled }`, `outdated { installed, bundled }`, `current { installed }`, `newer { installed, bundled }`, `unsupported { why: "abi" | "android" }`. Versions are `versionName` strings; comparison uses the code.
- `InstallError` (string sent to the UI): `signature`, `storage`, `refused`, `timeout`, `disconnected`, `busy`, `failed`.

- [ ] **Step 1: Failing tests** for the pure parts, with the phone behind a closure as in `end_dnd.rs`:
  - `installed_version` reads `pm list packages --show-versioncode dev.anyleap.companion`: the exact package only (`dev.anyleap.companion.test` is not it), empty output is "missing", CRLF accepted, odd output is an error and not "missing".
  - `support` from `ro.product.cpu.abilist` (needs `arm64-v8a`) and `ro.build.version.sdk` (needs 29).
  - `state_for`: 1 against 10300 is outdated, equal is current, higher is newer.
  - `classify_failure`: `INSTALL_FAILED_UPDATE_INCOMPATIBLE` is `signature`; `INSTALL_FAILED_INSUFFICIENT_STORAGE` is `storage`; `INSTALL_FAILED_USER_RESTRICTED` and `INSTALL_FAILED_ABORTED` are `refused`; `device offline`, `device '…' not found` and `closed` are `disconnected`; anything else is `failed`. An exit code 0 with `Failure` in the output is a failure.
  - The install never sends `uninstall`, `-d` or `-g`, whatever the phone answers (record the commands).
  - `newer` and `unsupported` refuse the install in the backend too, not only in the UI.
- [ ] **Step 2:** Implement. The bundled pair is `<resource_dir>/companion/companion.apk` and `<resource_dir>/companion/output-metadata.json`; either missing or unreadable is `noPackage`. `install -r` with a 3-minute limit and `kill_on_drop`; one install per serial at a time (`busy`). After success the state is read again from the phone and returned; only `current` counts as success. A first install then runs `am start -n dev.anyleap.companion/.MainActivity` (check the name in the manifest); a failing start is not a failed install.
- [ ] **Step 3:** `scripts/stage-companion.mjs <apk>` copies the APK and its metadata to `src-tauri/binaries/companion/` (ignored by git) and refuses an unsigned APK. `companion.conf.json` maps that folder to `companion/`. Check with `npx tauri build --bundles nsis --config src-tauri/companion.conf.json …` that the files arrive in the installed folder, and that a build without the overlay still works.
- [ ] **Step 4:** `release.yml`: when the four signing secrets exist, build and sign the release APK, stage it, pass the overlay to the Tauri build, copy the folder into the portable ZIP and upload the APK to the release. When they do not exist, the release works as today and a warning says that the Companion is not included. Secrets reach the steps through `env`, never through a command line.
- [ ] **Step 5:** An `#[ignore]` test on the emulator that refuses any serial not starting with `emulator-`: missing → install → current; an APK with another key → `signature` and the installed app with its data still there; a higher installed code → `newer`.
- [ ] **Step 6:** Commit `feat(companion): install the Companion on a phone connected over adb (SPEC-35)`.

### Task 3: The card

**Files:**
- Create: `src/components/phone/CompanionInstallCard.tsx`, `src/components/phone/__tests__/CompanionInstallCard.test.tsx`
- Modify: `src/components/phone/OverviewView.tsx`, `src/components/phone/CompanionPairPanel.tsx`, `src/lib/tauri.ts`

**Interfaces:**
- Consumes: the three commands of Task 2.
- Produces: `CompanionInstallCard({ serial, deviceName, onPair? })`, which renders nothing for `noPackage`, for `current` in Overview, and for a serial from `isCompanionSerial`.

- [ ] **Step 1: Failing tests:** nothing shown for `noPackage`; Install, Update and "up to date" states; the button is off and says "Check the phone if it asks" while running; each error has its own sentence; `signature` shows no button and says the phone's Money history would be lost by removing the old app; a second click during an install starts nothing; an answer for a serial that is no longer shown is dropped.
- [ ] **Step 2:** Build the card after the mockup, with the tokens of SPEC-26. In Overview it sits above the Companion cards. In `CompanionPairPanel` it lists every phone that is ready over `adb`, above the QR code, only for `missing` and `outdated`.
- [ ] **Step 3:** After a first install the card says "Installed. Allow notifications on the phone, then pair it" and offers "Pair this phone".
- [ ] **Step 4:** Commit `feat(companion): offer the Companion install in Overview and pairing (SPEC-35)`.

### Task 4: Proof and documents (coordinator)

- [x] Emulator: a clean AVD goes from no app to a paired phone using only the PC and the phone screen.
- [x] Tracker with the evidence; manual checklist for the real phone; `README.md`, `CONTEXT.md`.
- [x] Tell the maintainer what the signing key means and which four secrets to create.
