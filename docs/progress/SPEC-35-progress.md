# SPEC-35 Progress — Android Companion App

- **Spec:** [SPEC-35](../specs/SPEC-35-android-companion.md)
- **ADR:** [ADR-0008](../adr/0008-android-companion-shared-rust-proto.md)
- **Design:** [Companion-primary Phone Hub](../superpowers/specs/2026-12-04-spec35-companion-primary-design.md), [ADR-0009](../adr/0009-companion-primary-phone-hub.md)
- **Integration branch:** `feat/spec35-companion`
- **Last updated:** 2026-12-27

**Status legend:** `queued` · `spec-draft` · `spec-approved` · `in-progress` · `review` · `merged` · `shipped` · `blocked`

## Branch workflow

- Commits go directly to `feat/spec35-companion`: no phase PRs and no phase branches on origin.
- One squashed commit per phase or task, pushed after the coordinator verifies the diff and gates.
- When the branch falls behind, merge `origin/main` into it and push the merge commit directly.
- CI runs on the final PR and on `main`, not on pushes to the branch (since `ff45a2f`).
- The only PR is the final one, `feat/spec35-companion` → `main`, squash merged after the maintainer approves.
- Update this file in the same commit as each phase or task.

## Phases

| Phase | Scope | Status | Branch / PR | Notes |
|---|---|---|---|---|
| 0 | `anyleap-proto` crate and Android build pipeline | merged | `0bd42c8` (#144) | Define not extract; `src-tauri` untouched; `android-ci` green, `.so` 1.3 MB. |
| 1a | Desktop phone link (Rust only): `phone_link`, QR/PIN pairing, trust store | merged | `5be3fa7` | Loopback-tested with a stand-in phone; `src-tauri` now links `anyleap-proto` (FFI gated off). |
| 1b | On-phone platform proofs, Companion scaffold, link client, pairing screens | shipped | v1.4.0 (#154) | Done; findings below. |
| 1c | Overview payload, one-entry identity, `adb` awareness and assist, link latency, desktop pairing UI | shipped | v1.4.0 (#154) | Plan `docs/superpowers/plans/2026-12-05-spec35-phase1c.md`. |
| 2 | Notifications, Messages, reply, dismiss, forwarding filter, DND | shipped | v1.4.0 (#154) | Code done; first phone session 2026-12-23 (partly checked, two problems found, see the Phase 2b checklist). Plans `2026-12-10-spec35-phase2a-notifications.md`, `2026-12-22-spec35-phase2b-forwarding.md`, `2026-12-23-spec35-phase2b-dnd.md`. |
| 3 | Money on the phone and per-PC sync | shipped | v1.4.0 (#154) | Tried on an emulator with made-up rows, not on a real phone; see the Phase 3 checklist, which starts with steps before a desktop build is installed. ADR-0010. Plan `docs/superpowers/plans/2026-12-23-spec35-phase3-money.md`; its decisions were taken by the coordinator and are open to change. |
| 4 | Media and sharing | shipped | v1.4.0 (#154) | Walked on emulators (Android 11, 14, 16) with made-up files, debug and release build; not on a real phone, see the Phase 4 checklist. ADR-0011. Plan `docs/superpowers/plans/2026-12-23-spec35-phase4-media-sharing.md`. |
| 5 | Cutover and final PR | shipped | v1.4.0 (#154) | Install from the PC, removal of the `adb` Phone Hub paths and signed release build done; the open manual checks below were skipped, not proven (maintainer decision). |
| v2 | Less memory in the tray; background work into Rust; ADB-free camera and view-only mirror; Money added by hand | in-progress | — | Order in `docs/QUEUE.md`, items 15–19. Money by hand (SPEC-41), the camera (SPEC-42) and the view-only mirror (SPEC-43) implemented, not in a release |

## Checklists

### Phase 0 (merged, 0bd42c8)
- [x] `crates/anyleap-proto`: QUIC TLS config and certificate fingerprint pinning on ALPN `anyleap-phone/1`
- [x] SPEC-19 PIN gate and length-prefixed framing
- [x] UniFFI exports and Kotlin binding generation
- [x] `arm64-v8a` `.so` built with `cargo-ndk`
- [x] Path-filtered `.github/workflows/android-ci.yml`

### Phase 1a — Desktop phone link (merged, 5be3fa7)
- [x] `phone_link` QUIC server (UDP 4181, `anyleap-phone/1`), own identity and trust store
- [x] QR token / PIN pairing, certificate pinning, refusal of unpaired phones
- [x] Pairing window: one pairing per window
- [x] At most 8 unpaired connections waiting in the handshake
- [x] Listens only while a phone is paired or a pairing window is open
- [x] Commands `phone_link_start_pairing`, `_cancel_pairing`, `_list_phones`, `_unpair`; event `phone-link-status`

### Phase 1b — Proofs and Companion link
- [x] On-phone platform proofs (1b-1): see the findings below; overnight service survival moves to the Companion overnight run
- [x] Proof: the system adb-connected notification is visible to the listener: yes for wireless; USB untested (see findings)
- [x] Proof: the app can discover its own `_adb-tls-connect._tcp` service through `NsdManager`: yes
- [x] Scaffold `android-companion/` (Kotlin + Jetpack Compose, Ink & Gold)
- [x] PC announcement: UDP 4182 beacon every 2 s while the server listens, private-LAN interfaces only
- [x] Desktop "Pair a phone" dialog: QR, PIN (follows a lockout change), short code, countdown, paired-phone list with Remove
- [x] Rust link client (`PhoneLink`): pinned connect, reconnect per PC, discover, unpair both ways (UniFFI 0.33)
- [x] `ForegroundService` (`connectedDevice`), multi-PC, Home, unpair both ways, rediscovery after an address change
- [x] Pairing security fix: 20-character code, "Codes match, pair", a confirm dialog after a QR scan, and the PC id taken from its certificate (the scan dialog is not covered by the emulator walk)
- [ ] On-phone check of 1b-2 (partly run 2026-12-04, Android 16 test phone, battery-exempt):
  - passed: pairing, PIN pairing with short code, Remove on the desktop (phone says it was removed and drops the PC), online again after Wi-Fi off/on with the app in front (server list)
  - not run: process death, unpair from the phone, reboot, overnight survival, non-exempt freeze case
- [x] Finding: the ROM freezes the app's whole UID in the background (`cgroup.freeze=1`) despite the foreground service, notification access and the battery exemption; mitigated by a hardware-offloaded, filtered low-power BLE keep-alive scan in `LinkService` (verified 8+ min in Deep Doze on the test phone with `cgroup.freeze=0`; overnight run still pending). Notifications posted while frozen were also verified to be delayed rather than lost once thawed.
- [x] Finding: the "Run in background" row opened the global battery list, where the app is hidden under the default filter; now opens App info directly.
- [ ] Check: after Wi-Fi off/on the maintainer saw "Offline" on the PC while the phone showed Connected; likely the `adb` device card (its connection dropped), not the phone link; confirm which screen
- [x] Pairing screens (QR / PIN)
- [x] Keystore-wrapped private key
- [x] Permission onboarding
- [x] Android backup disabled

### Phase 1c — Overview and desktop UI
- [x] Phone link protocol v2 (`overview`, `watch`, `debug_state`, `adb_presence`; v1 peers skip them)

Link client contract for the Companion (UniFFI):
- `send_overview` / `send_debug_state` never block; the latest value is kept and re-sent on every new connection.
- `set_rtt_reporting(on)` -> `on_rtt(pc, ms)` at once, then every 5 s.
- `on_watch(pc, overview)`: repeat the Overview every 30 s only while at least one online PC is watching; still send it on connect and on battery or screen change.
- Any `on_state` other than `Online` voids that PC's last `on_adb_presence` and `on_watch`.
- Desktop: sends `Watch` and `AdbPresence` after every connection and on change; while a phone is linked it lists adb every 10 s, so the foreign-debugger grace period must exceed that and the app's 15 s refresh. A wireless adb connection from the address of a phone's link is that phone: it is linked and claimed at once. A phone not linked yet that this PC has only over USB is still told `AdbPresence(None)`.

- [x] Companion side (unverified on device): Overview on connect, on battery or screen change and every 30 s while a PC watches; debug state with the wireless debugging port; foreign-device warning (banner and notification, 17 s grace = the desktop's 15 s adb refresh + 2 s); latency chips; "also over debugging" and "debugging is off" lines; `dumpsys activity service dev.anyleap.companion/.platform.LinkService` prints `anyleap-device-id=<id>`
- [ ] Known limits: one paired PC claiming adb hides any other debugger; the USB debugging notice is not recognised; removal of the notice on disconnect is unproven (also cleared when debugging is turned off); no phone notification when debugging is turned off (only the in-app row); a PC that cannot report `adb` (older protocol) makes its own connection look foreign; a removal still pending keeps the link service and its notification up to 30 days with no way to cancel it (accepted)
- [x] Overview as the first live payload (desktop side; unverified on device until the Companion sends it)
- [x] One device entry: identity linking with the `adb` entry and `hw_serial` history (adb dump, or ask once on the desktop; unverified on device)
- [x] `adb` awareness both sides + foreign-device warning (phone and PC); unverified on device
- [ ] `adb` assist: report the wireless debugging port; report debugging turned off (PC message, phone notification that opens the setting)
- [ ] Link latency on both sides from QUIC RTT, good/fair/poor (thresholds in the 1c plan); `adb` round-trip suggests the mirror preset
- [x] Foreign-device warning banner and notification on Home; amber "debugging is off" row; latency chips and `adb` lines; unverified on device
- [x] Desktop unpair of an offline phone is delivered on its next connection (kept 30 days, no beacons for it alone); unverified on device
- [x] Phone unpair of an offline PC is stored on the phone and delivered when the PC is reachable (kept 30 days); the link service keeps running while one is pending (kept by maintainer decision); Home lists each pending removal and the ongoing notification names it when it is all the service is doing; unverified on device

- [x] An `adb` entry listed by its mDNS service name is a wireless transport on the desktop (chips, reconnect, disconnect by advertised address, address linking); unverified on device

### Phase 1c — Manual checklist (maintainer; no worker uses the phone in 1c)

Setup: the desktop from `feat/spec35-companion` and the Companion built from the same head. Every item is **unverified** until ticked here.

- [ ] (unverified) A phone that is on `adb` and paired with the Companion shows as one device entry, with its earlier notification and money history
- [ ] (unverified) Linking worked from the `dumpsys` id, or the desktop asked once whether both are the same phone (record which)
- [ ] (unverified) Pair while `adb` is connected: no red warning in the first minute (a phone not yet linked to its `adb` entry is told "no adb", so the desktop's own connection may be flagged until linking finishes)
- [ ] (unverified) Overview values appear on the desktop and refresh (battery, storage, RAM, Wi-Fi and cellular signal, screen state)
- [ ] (unverified) A wireless connection `adb devices` lists by its service name shows as Wireless, not USB, and no second `IP:port` connection is added beside it
- [ ] (unverified) Disconnect a service-named wireless `adb` device from the desktop: it goes away, or the app says it could not be disconnected (record which, and whether `adb` reconnects it by itself)
- [ ] (unverified) Latency chip on the phone card and on the desktop
- [ ] (unverified) While the PC uses `adb`: "Also connected over ... debugging" on the phone, the `adb` chip on the desktop, and the ongoing notification names it
- [ ] (unverified) Wireless debugging off: amber row on the phone card (only after that PC has used wireless debugging once) and amber note on the desktop
- [ ] (unverified) Wireless debugging on again: the port is reported and the desktop reconnects `adb` without waiting for discovery (record the time)
- [ ] (unverified) The debugging notice going away on `adb` disconnect clears the warning (record whether the notice is removed)
- [ ] (unverified) Foreign warning, only with a second computer free to `adb connect`: banner, "Security" notification and its "Open Developer options" action after about 17 s; no warning when only the paired PC connects. Without a second computer, leave unticked
- [ ] (unverified) Desktop unpair while the phone's Wi-Fi is off: the phone shows it was removed after Wi-Fi is back
- [ ] (unverified) Phone unpair while the PC is closed: Home shows "Removing <PC> — waiting for it to come online"; the PC drops the phone after it is opened again and the row goes away
- [ ] (unverified) After some hours with the screen off: the link is still connected and the process is the same

### Phase 2a — Manual checklist (maintainer; no worker uses the phone in 2a)

Setup: the desktop from `feat/spec35-companion` and the Companion built from the same head (both ends must be this build: an older Companion sends no `from_me`, so each PC reply would show twice). Never note notification or message content here; counts and times only. Every item is **unverified** until ticked here.

- [ ] (unverified) A new notification appears on the PC within 2 s with the phone's screen on, and within 2 s with the screen off (record both times)
- [ ] (unverified) App names show for chat and money notifications (labels come from the phone)
- [x] Clearing a notification on the phone removes it on the PC (maintainer, 2026-12-23)
- [ ] "Dismiss on phone" from the PC removes it on the phone: yes (maintainer, 2026-12-23); unverified: a notification the phone keeps pinned offers no dismiss
- [ ] A reply from the PC arrives in the chat app: yes, one chat (maintainer, 2026-12-23). Unverified: reply from the PC to a one-to-one chat and to a group: it arrives in the chat app and shows once on the PC, also after the app updates its notification; the user's own lines show as "You"
- [ ] (unverified) After a PC reply, the app's updated notification raises no extra desktop toast
- [ ] (unverified) Chat lines carry the right sender names in a group
- [ ] (unverified) While the Companion is connected the desktop does not poll notifications over `adb`; with `adb` also connected and history on, there are no duplicate history entries
- [ ] (unverified) Drop and restore the link (phone Wi-Fi off/on) with a single-line chat open: no twin bubble, conversations stay, a half-typed reply is kept
- [ ] (unverified) Reconnect does not raise toasts for notifications already shown

### Phase 2b — Manual checklist (maintainer; no worker uses the phone in 2b)
The checks below were not run. Code and unit tests only.

- [ ] Turning an app off on the phone clears its notifications from the PC at once: yes (maintainer, 2026-12-23); unverified: it stays off after both the app and the PC restart
- [ ] (unverified) Turning it on again brings its waiting notifications back; ones the PC had already shown raise no toast
- [ ] (unverified) The app list is complete: launcher apps, and an app without a launcher icon once it posts a notification
- [ ] (unverified) With `adb` connected and the Companion stopped, the PC shows no notification of an app that is off
- [ ] (unverified) "May manage settings" off: the PC card is read-only; on: the PC can change the list, and the change shows on the phone and on a second PC
- [ ] (unverified) Turning the switch off while the PC card is open makes it read-only at once
- [ ] (unverified) After unpairing and pairing again the switch is off
- [ ] (unverified) Notification access off on the phone: the PC still shows notifications over `adb`
- [ ] (unverified) Starting the Companion again raises no toasts for notifications already on the phone
- [ ] (unverified) Do Not Disturb on and off from the PC card; no extra access is asked for on the phone
- [ ] Do Not Disturb running from a phone schedule, `adb` connected: off from the PC does **not** end it (test phone, 2026-12-23, 3 tries). The phone answered "needs the user" each time and `adb` changed nothing. Cause: in Android 16 `cmd notification set_dnd off` counts as the user's own switch and ends only Do Not Disturb turned on by hand, not an active schedule; the phone's own history shows "no changes" for each try. An emulator with stock Android 16 shows that a rule-state call from the `adb` shell ends it until the schedule's window is over, while the schedule itself stays on for the next day. Built in `0aa9f08` (a helper class in the Companion's APK, started over `adb`) and shown to work on that emulator; **to be tried again on the test phone**
- [ ] (unverified) Do Not Disturb turned on by hand on the phone, `adb` connected: off from the PC ends it
- [ ] (unverified) The same without `adb`: the PC says it asked on the phone; the notification is visible while Do Not Disturb is on, its tap opens a Do Not Disturb page on this ROM, and it goes away once Do Not Disturb is off
- [ ] (unverified) The PC card follows Do Not Disturb changed on the phone
- [ ] (unverified) After an app update the link comes back without opening the Companion. It did not on the test phone on 2026-12-23; fixed since (`9d3b78b`) and seen to work on an emulator
- [ ] (unverified) How Do Not Disturb started from the PC shows in the phone's settings, and that it can be turned off there

### Phase 3 — Manual checklist (maintainer; no real phone was used in Phase 3)
Tried on an Android 16 emulator with made-up rows only. Nothing below was checked on a real phone.

**Before a Phase 3 desktop build is installed** (the first connection changes the real Money vault):
- [x] One real notification read over `adb` and through the Companion gives the same identity (2026-12-24, salted fingerprints on the test phone: 45 of 45 present on both roads, 3 of them from 2 of the 5 configured Money apps, those 3 also with the same title and text)
- [x] The merge is run on a copy of the vault in a temporary folder; only counts are compared (2026-12-24: load and save, an empty phone, one new row, a twin of every row, the same twins again; nothing lost or doubled. The copy had no bills, nicknames or hand edits, and the twins were built from the rows, so the identity check above is still needed)
- [x] A copy of the vault is kept (2026-12-24)

**With the phone:**
- [ ] Notification text of each configured Money app is the same over both roads. **This gates the cutover**
- [ ] A new transaction appears on the phone and on the PC once, not twice
- [ ] One made while the PC is off appears after it reconnects
- [ ] A correction on the PC shows on the phone and on a second PC; one made while the phone is away arrives later
- [ ] An app that is off under "Notifications sent to PCs" still counts in Money
- [ ] "Copy from this PC" fills the phone's sources; with "May manage settings" off the card is read-only
- [ ] The large income mark follows the limit as typed. Before this phase the PC compared it 100 times too low for currencies with two decimals, so fewer rows are marked now
- [ ] The Money lock asks after the app was in the background; Recents shows no amounts
- [ ] Money history is still there after a reboot and after an app update
- [ ] Not seen on the emulator: Android 10 lock prompt, 3-button navigation, dismissing a bill, editing a nickname, "Money unavailable" and "made by a newer version" states

### Phase 4 — Manual checklist (maintainer; no real phone was used in Phase 4)
Tried on emulators with made-up files only. The results of the emulator walk are listed under Phase 4 below.

**Share to PC**
- [ ] "Send to PC" is in the share menu of the phone's own gallery and file manager; a photo, a video, a document and a text arrive
- [ ] The share is cancelled within the 2 seconds: nothing arrives
- [ ] A real 1 GB video over Wi-Fi: time, speed, and notifications that arrive during it come within 2 s (the emulator reached about 4 MB/s with a debug receiver, which says nothing about the phone)
- [ ] Phone Wi-Fi off in the middle of a file: both sides say it failed and no partial file is visible
- [ ] The app is swiped away during a transfer: it goes on
- [ ] The Clipboard to PC tile works, also from the lock screen (unlock first); a copied password does not show up in the PC's clipboard history
- [ ] With two PCs: text shared to one PC reaches the other through the shared clipboard, a password does not

**Gallery and Apps**
- [ ] Photos off: the PC says so. All: count and albums match the phone's gallery. Only ones I choose: only those, also after a reboot of the phone
- [ ] Which picker this phone shows, and how many picks it keeps
- [ ] With all photos allowed, a photo taken by the phone's camera with location on, saved on the PC, shows no location there; the same for a HEIC photo (not measured on the emulator) and a video
- [ ] Thumbnails are visible in an installed build (the unit test checks only the configuration)
- [ ] A photo taken or deleted on the phone shows up on the PC after opening the Companion or refreshing
- [x] (2026-12-24, wireless debugging off) App names and icons without `adb`
- [ ] Copy in the Gallery (button and Ctrl+C): the photo pastes into a chat app and an editor the right way up, and as a file in Explorer. The clipboard write was only unit-tested around, never run
- [ ] App icons show in Notifications, Messages and Money
- [ ] Messages after 78c75c0: two replies in a row from the PC reach the same person, the chat keeps its name, and "Passed to <app>" goes away once the app shows the reply

**PC to phone**
- [ ] Files dropped on the Phone tab are in Download; two with the same name are both kept; the notice opens the folder

**General**
- [ ] Battery use over a normal day with the gallery used now and then
- [ ] Not seen on a real device: Android 10 to 13


### Phase 5a — Manual checklist (maintainer; no real phone was used in Phase 5a)
- [x] (2026-12-24) First: create the signing key and the four secrets (`docs/RELEASING.md`). The app now on the phone is signed with the debug key and must be uninstalled once; do this before real Money history is on it
- [x] (2026-12-24, ACME X1, Android 16) The install card shows for the phone; Install shows progress, opens the app, and the phone's own prompts are understandable
- [x] (2026-12-24) Onboarding through the phone's Settings screens, then pairing
- [ ] From d347d76 (both sides): with the Companion not opened and the phone's screen off, the phone is connected within about 5 s after AnyLeap starts on the PC: after a normal close, after a quick close and open, after a new build, and after the PC was off for an hour or more. If not, look first whether the Companion's ongoing notification is still there
- [ ] With wireless debugging off nothing asks to pair again; Connect or Mirror says it is not reachable. After removing the PC under Wireless debugging on the phone, Connect offers "Pair wireless debugging" (which message `adb` prints then is not known)
- [ ] With a Companion from 9c7f591 or later and wireless debugging off, a PC that brings a newer one says so, without an Update button (the version comes over the phone link)
- [ ] After a version bump the card offers Update; pairing, settings and Money history are still there
- [ ] The release workflow run by hand with the secrets: no warning, and the installer brings the Companion

### Phase 2 — Notifications
Phase 2a plan: `docs/superpowers/plans/2026-12-10-spec35-phase2a-notifications.md`. Task 1 done: protocol v3 (snapshot, dismiss, reply) and classification in `anyleap-proto`. Task 2 done: the desktop feeds pushed snapshots into Notifications, Messages and history, and the adb poller stands down for that phone. Task 3 done (unverified with a phone): dismiss and reply from the PC. Own chat lines are marked on the wire (`from_me`), so a PC reply merges only with them. A paired phone keeps one Messages store across link loss. A reply draft survives the chat becoming unanswerable. Task 4 done (unverified on device): the Companion pushes the active notifications to connected PCs. Task 5 done (unverified on device): the Companion carries out dismiss and reply requests.

Phase 2b plan: `docs/superpowers/plans/2026-12-22-spec35-phase2b-forwarding.md` (all of it done in code, unverified with a phone). Every app is forwarded until it is turned off; the choice is one list for all PCs. The desktop keeps the last list it was sent and applies it to both `adb` notification roads. Until Phase 3 an app that is off also gives Money on the PC no new transactions. Known limit: if the desktop's stored list cannot be read, the `adb` roads are unfiltered for that phone until it connects again.

- [x] Real-time push and Messages (code; on-device checks in the Phase 2a manual checklist)
- [x] Inline reply and two-way dismiss (code; on-device checks in the Phase 2a manual checklist)
- [x] DND toggle (code; on-device checks in the Phase 2b manual checklist). Do Not Disturb the user turned on is ended over `adb` when it is already connected, otherwise the phone shows a notification that opens the setting. Finding (Android 16 platform source, read 2026-12-23; not yet checked on the test phone's ROM): `setInterruptionFilter` from an app targeting SDK 35+ turns only that app's own rule on and off. Do Not Disturb the user turned on stays on. The only exemptions are a watch or automotive-projection companion association, which AnyLeap is not. An enabled notification listener already has policy access, so no extra grant is needed
- [x] Notification forwarding filter on the phone (code; on-device checks in the Phase 2b manual checklist)
- [x] "May manage settings" switch per PC (code; on-device checks in the Phase 2b manual checklist)

### Phase 3 — Money
- [x] Parser moved into `anyleap-proto` (code)
- [x] Encrypted full history on the phone (code, Task 4: capture before the forwarding filter, `money.bin` sealed under its own Keystore key `anyleap_money`, an unreadable file kept aside, a newer one left alone; `MoneyHub` in `platform/MoneyCapture.kt`; unverified on a phone)
- [x] Money dashboard (optional biometric lock) and Money sources on the phone (code, Task 5: `ui/money/`; Money opens without a PC from Home and from the pairing screen; lock = platform `BiometricPrompt` with `USE_BIOMETRIC` (a normal permission, without it `authenticate` throws), off by default, in-memory unlock, `FLAG_SECURE` while a Money screen is up with the lock on; walked on an API 36 emulator with made-up data (200 % text, rotation, force-stop, a broken `money.bin`, PIN lock); API 29 prompt branch and a real phone unverified)
- [x] `since_seq` / `ack_seq` sync into each PC's DPAPI store (PC end: money cursor and pending corrections live in the transactions file; batches taken only from a known place)
- [x] Corrections reach the phone every time (PC end, review fixes: a choice made again is sent again, a kept correction is retried once a minute, ones carried from a twin go out when the exchange ends, bill links follow their transaction's phone id, a cut batch keeps its cursor, money commands off the main thread, "N changes wait for the phone")
- [x] Managed Money sources from the PC (code, Task 6: card on Overview with add, name, on/off, remove and "Copy from this PC"; mixed-setup note; "Saving is off on this PC" wording; the settings page names the apps the phone reads)
- [x] Manage switch enforced for source edits from a PC (phone side done in code, Task 4: `onSetMoneySources` needs the right; the PC editor is the Money sources card)
- [x] Reading vault commands off the main thread (status, saved devices, saved packages, history, like the money commands). Known limit: the writing vault commands (`phone_set_notification_storage_config`, `phone_set_notification_hidden`, `phone_delete_app_notification_data`, `phone_delete_all_notification_data`) still take the vault lock on the main thread; a long phone batch can make them wait
- Known limit: on the PC's Money sources card, a third change for the same app made after two were taken but before the phone announced the second one builds on the first and undoes the second. The window is the time the phone needs to save and announce
- [x] If admitting a phone fails inside the PC (panic, shutdown), the PC closes the connection without an answer; the phone loses the connection and keeps its pairing (Phase 4 Task 3)

### Phase 4 — Media & sharing
Plan: `docs/superpowers/plans/2026-12-23-spec35-phase4-media-sharing.md`.

**Phase 4 spike** (2026-12-23, throwaway apps, stock Android 16 emulator, made-up files; not the test phone, not API 29/37):

- A `connectedDevice` foreground service listed, thumbnailed and opened photos and videos after 330 s in the background and after its process was killed, with full access, with "selected photos" and with Photo Picker uris. Selected photos and picker grants also survived a reboot. Android's documentation says selected-photo access ends eventually; that was not seen in this time.
- A shared uri cannot be opened once the receiving screen has finished (`SecurityException`); a descriptor opened before stays readable (500 MB, read 120 s later).
- A shared pipe has no size; it reads to a clean end.
- A Quick Settings tile can start a screen that reads the clipboard when it has focus, also when the app was not running. On a locked phone the screen comes after unlocking. Text marked sensitive is recognisable.
- `MediaStore.Downloads` takes files from the background service without a storage permission; a repeated name becomes `name (1)`; a write cut by process death stays hidden as pending, and the app can find and delete it.
- A detached file descriptor works in Rust for reading and writing.
- Plain UDP reaches the PC through `10.0.2.2`. **Not tested:** slow or dying sources, low disk, the Windows firewall.
- Stand-in PC for the emulator (`phone_link/dev_server.rs`, an ignored test: the real link on 127.0.0.1, a temporary folder and Money vault, nothing announced on the LAN, counts only; files `pair` and `correct` in its folder open a new pairing window and make the PC ignore its first phone row). Proof on the API 36 emulator over `10.0.2.2`, protocol 6, made-up rows: QUIC and pairing by PIN work (link up after 1 s, Overview 2 within 2 s); 2 rows on the phone and 2 on the PC; one PC-side correction went to the phone within 6 s (phone Out 57,000 to 12,000, PC ignored 1); a cut (airplane mode for about 18 s; the PC showed the link down from t=428 s to t=436 s and up again at t=437 s) with a third row posted during it: after reconnecting both sides hold 3 rows and the correction is kept (phone Out 19,000). The phone's row count is read from its Money screens (two rows, then three), the PC's from the vault. The pairing window closes after 2 minutes and the server stops listening with it.

- [x] Transfer streams in `anyleap-proto` (protocol 7, `transfer.rs`: one bidirectional stream per file, text, thumbnail or list; head frame limit, 8 open streams per connection, connection windows 16 MiB, low-priority streams, size and room checks, cancel from both sides; the phone's UniFFI calls `send_file`, `send_text`, `cancel_transfer`, `answer_*`, `accept_file`, `confirm_file`, `set_media_access`; `ForwardingAppWire.launcher`). The PC's end and the phone screens are later tasks.
- [x] Task 1 corrections (Task 2 worker): a file for a PC that is not connected, or without a usable descriptor, is `Failed` (like text; `NotAllowed` stays for a PC below protocol 7 and a wrong head); `PhoneLink.can_transfer(pc_id)` tells the app whether a connected PC speaks protocol 7; the PC accepts transfer streams of a version 7 phone through one hook (`phone_link/streams.rs`: `PhoneLink::set_stream_handler`, refused with `NotAllowed` while none is set; the eight slots live in the connection's `Peer`, so streams the PC opens later share them). The PC's handler is Task 3.
- [x] Share corrections (Task 4 worker): the 2 s countdown runs only while the screen is resumed and starts again after an interruption; a screen restored or opened from Recents never sends; Back leaves the screen and a running transfer goes on (only Cancel stops it); an authority with a user id is judged by the part after the last `@`; retrying a cancelled batch works; the hand-over of files is not cancellable and the batch is forgotten when finished with its screen gone; leftover ongoing notices of a killed process are removed at start.
- [x] Corrections to the PC side of sharing (Phase 4 Task 5, part A): an event that comes before the command's answer makes its own row; sends are kept in a store by device and written once to the Activity Timeline per batch; one notice per batch counts files still running; a system notification when the window is hidden; the clipboard skip reads only our private format (a password manager's public format no longer stops the sync) and the formats are set before the text, the clipboard emptied on any failure; the final move waits for a scanner holding the file; leftovers are removed at app start; the sharing commands now get past the `companion-` serial guard
- [x] Gallery and Apps on the PC over the Companion (Phase 4 Task 5, part B, unverified with a phone): the phone's mode (`MediaAccess`) is kept per connection and forgotten when it ends; the road is chosen per call (Companion at protocol 7 and photos not Off, else adb, else an empty state) and an open Gallery reloads when it changes; one list per phone in memory with a version (`Unchanged`, a cut list keeps the old one, one fetch shared, own time limit); thumbnails at most four at once, ids never used as file names, a thumbnail over 2 MB or of the wrong size refused; Off or a lost connection drops the list and the Companion cache; saving goes through a partial file with progress and Cancel; the Apps list and icons come from the Companion without adb (opening an app still needs adb).
- [x] Gallery with Photo Picker fallback (phone side, unit-tested, walked on emulators): Photos screen with Off / All photos and videos / Only ones I choose, permissions per Android version asked only when All is picked, list with a version token, thumbnails (4 at a time), originals through the store (Android removes the location), picker grants kept and compared with `persistedUriPermissions`; every request is judged against what is allowed when it runs.
- [x] Corrections to Gallery and Apps over the Companion (Phase 4 Task 5, review): Companion thumbnails are inside the asset scope (`$APPCACHE/phone_link_media/thumbs/**`; the originals are not), so a built app shows them; thumbnails and originals live in separate folders with their own caps, the thumbnail cache is checked every 32nd write; the newest cache entry is never evicted (an original larger than the cap survives until it is opened, also on the adb road); a missed app icon is asked for again when the Companion connects; the Gallery learns when the Companion connection ends; the banner counts the photos over all albums; a vanished album falls back to All albums.
- [x] Share to PC (phone side): the phone's share sheet takes files and text (`ShareActivity`, exported, content uris of other apps only, at most 100 files, text up to 1 MiB); one connected PC gets it after a 2 s countdown that names the PC and offers Cancel, several PCs are chosen from a list; transfers run in the process (`Transfers`, `TransferEngine`: two per PC, retry while the screen lives, cancel, notification without file names) and survive swiping the app away. Emulator walk with made-up files: 3 files and a 500 MB file with matching hashes, unknown size, link cut, cancel, retry, no PC then a PC; a uri without a grant and wrong extras send nothing. The PC side that stores the files is Task 3 (`dev_server.rs` has a test-only receiver).
- [x] Clipboard phone → PC (phone side): Quick Settings tile (`ClipboardTile`, `ClipboardActivity` not exported) reads the clipboard only when its screen has focus, passes on the sensitive flag, never shows the text; on a locked phone the unlock comes first. The API 34 `PendingIntent` branch is tested on the emulator (API 36); the older branch is not.
- [x] PC → phone into Download (phone side, walked on emulators): pending entry in `Download`, bytes through Rust, publish then confirm, leftovers of a killed process deleted once per start, one notice per batch with the count really saved.
- [x] Emulator walk (`companion-emulator`: one build job, then a fresh emulator per part × API 36/34/30; made-up data): found and fixed four real defects: ending Do Not Disturb from the PC failed on Android 14 and lower (no per-rule calls there; it now turns Do Not Disturb off, which snoozes the running rules), an app without photo access could hand the share screen a thumbnail address the system lets through (a media address must now name one item), the Bluetooth keep-alive crashed the link service below Android 12 (needs the `BLUETOOTH` permission the app does not declare), and the share caller check refused a gallery that holds the photo permission (judged now by a grant, the sender uid's photo permission, or the share sheet; a sender with neither stays refused on API 35+). Location: Android overwrites Exif GPS and the MP4 location atom with zeros, and leaves XMP location unchanged (known limit, not patched); HEIC not measured. On Android 11, photos picked one by one through the system file picker keep their Exif GPS (known limit, not patched). On Android 10 and 11 nothing shows whether the sharing app may read a photo, so an app without photo access can have one sent; only the countdown with Cancel guards there, and the photo only goes to the user's own PC (known limit). From Android 12 a media share needs a read grant, which the system checks against the sender; from 15 the caller's own access counts too. A release (shrunk) run adds `extras`: EndDnd through `app_process`, one notification and one Money batch reaching the PC, and the desktop's install test, and `install`. Results: release, all seven parts green on API 36, 34 and 30 (run 51422667692, on the final app code); debug, all five parts green on API 36, 34 and 30 (run 51415488411), and the share part again after its last change (run 51422689707). Not walked: Android 10, 12, 13 and 15; forged shares with picker, redacted or video addresses; a Do Not Disturb schedule of the system itself (a made-up app rule was used).
- [x] PC side of sharing (Phase 4 Task 3, unverified with a phone): the PC takes files and text from a phone over `phone_link/transfers.rs` (hidden partial file, no replacing, answer only after the file is in place, free-space check, crash leftovers removed at the first receive per folder, one notice and one Activity entry per batch with real counts); text goes to the clipboard without echo suppression, sensitive text is marked to stay out of clipboard history and the sync loop.
- [x] PC side of PC → phone (Phase 4 Task 3): `phone_link_send_files`, `phone_link_cancel_transfer`, event `phone-link-transfer`, two files at a time, slots shared with incoming streams, none to a phone below version 7; drop and "Send files" in the Phone view. The phone side (receiving into Download) is listed above.
- [x] PC side of Clipboard phone → PC (Phase 4 Task 3, see above).
- [x] Apps list (phone side, icons walked on emulators): icons only for packages the PCs were last sent with `launcher`.
- [x] Corrections after the review of Part B (Task 4b): a gallery share is checked against its caller from Android 15 (API 35), where Android 14 refused every one; a failed store query answers `Failed` and no longer looks like an empty gallery; the picked items are read by column name, retried with fewer columns, and one whose grant is held but cannot be described is still listed; batch tallies and notices are keyed by PC and batch and a file whose entry could not be made counts as failed; an entry is deleted whether the request ends before or after it is made, and Rust closes a descriptor given for a request that is gone; the request job is stored before it starts; the list version includes name, album and taken time; on resume the PCs are told only when the mode or the list differs from what they were told last (the list is read and hashed off the main thread only while a PC is connected and the mode is not Off). Emulator walk: see the CI workflow `companion-emulator`.

### Phase 5 — Cutover
- Maintainer decision (2026-12-24): the cutover does not wait for the open manual checks, the overnight run included. They are **skipped, not proven**, and stay unticked below and in the phase checklists. The release waits for SPEC-37 (saved screen layout, automatic link).
- [ ] Prove on the test phone (gates cutover): notification text parity with `dumpsys` for configured financial apps
- [ ] Prove on the test phone (gates cutover): notification access after a non-store install
- [ ] Prove on the test phone (gates cutover): the `ForegroundService` survives overnight
- [ ] Prove on the test phone: identity edge cases (never on `adb`; Companion reinstall) give no second entry or split history
- [x] Companion install from the PC, backend (Phase 5a Task 2, proven on emulators): `phone_link/install.rs` finds the bundled APK (`<resources>/companion/companion.apk` with its `output-metadata.json`), reads the phone's state again (never the UI's), refuses `newer`, `unsupported` and a build without an APK, installs with `install -r` only (3-minute limit that ends `adb`, one install per serial), checks `current` afterwards and opens the app after a first install; `scripts/stage-companion.mjs` refuses an unsigned APK; `src-tauri/companion.conf.json` is the optional bundle overlay (checked with one NSIS build: the installer carries `companion\companion.apk`, a build without the overlay has none; the debug APK made the installer 12.4 MiB bigger); `release.yml` bundles and signs only when all four signing secrets exist and otherwise warns. The emulator test is `#[ignore]` and refuses a serial that is not `emulator-`.
- [x] Companion install card (Phase 5a Task 3): `CompanionInstallCard` in Overview (above the Companion cards) and in "Pair a phone" (for phones ready over adb that need it; the pairing window is not touched); Install, Update, unsupported, one sentence per error class, no button and no removal for a different signature; read when shown, after an install and when the connection changes, never on a timer.
- [x] Companion install card follow-ups: after a timeout, a lost connection or another failure the card no longer says the version was not changed (it cannot know); a successful read clears every error except the signature one, which stays while the phone still shows `outdated`; the state read answers `installing` for a serial with an install under way, so leaving Overview and coming back shows the running card, and the backend event `phone-link-install` at the end of an install makes the card read again (no timer).
- [x] Companion release build (Phase 5a Task 1, release APK walked on emulators): `versionCode` = major*10000 + minor*100 + patch and `versionName` come from the root `package.json` (1.3.0 -> 10300; the build stops when minor or patch is above 99; a `-rc1` suffix is left out of the numbers), also in the debug APK; nothing in the app reads or compares them. The `release` build type uses R8 and resource shrinking and is signed only when `ANYLEAP_ANDROID_KEYSTORE`, `..._KEYSTORE_PASSWORD`, `..._KEY_ALIAS` and `..._KEY_PASSWORD` are all set (then `app-release.apk`, otherwise `app-release-unsigned.apk`). Keep rules (`proguard-rules.pro`), each from evidence: all of JNA plus `Library`, `Structure` and `Callback` implementors (JNA's AAR ships no rules; without them R8 renamed `Structure`/`Library` and the fields of `UniffiRustCallStatusBuffer`, and the native side looks them up by name), four `-dontwarn java.awt.*` lines that keeping JNA brings, `Screen` (saved with `rememberSaveable` as a Serializable enum, so its class name must stay the same in every release). Already shipped by libraries or the plugin: the manifest components, `zxingcpp.**`, enum `values()`/`valueOf()`. Stored on the phone by enum name: only `Choice` (`media` preferences, key `choice`: `Off`, `All`, `Chosen`; the names are string constants R8 does not change, and `android-ci.yml` now checks that they are in the release dex). `android-ci.yml` also builds the unsigned release APK and checks the version, `missing_rules.txt`, and those names. To try a release APK on the emulator, the emulator workflow makes a key in its job (`keytool -genkeypair ... -keystore $RUNNER_TEMP/t.jks`), exports the four variables and runs `./gradlew assembleRelease`; the result is `android-companion/app/build/outputs/apk/release/app-release.apk`.
- [ ] Companion install over `adb` from the desktop — plan `docs/superpowers/plans/2026-12-23-spec35-phase5a-companion-install.md`. Before the first build that keeps real Money history on the phone: the maintainer settles the signing key, because another key cannot replace the installed app without losing that history
- [x] Emulator proof of the install (Phase 5a Task 4, release build, API 36, 34 and 30, runs 51411786578 and 51412403749): an emulator without the app gets the bundled version from the PC code, the PC opens it, it pairs and the PC shows it connected; an APK with another key is refused and the installed app stays unchanged (path, install times, signature; the files inside could not be read in a release build). The walk granted the onboarding permissions with shell commands, not through the Settings screens; the install card itself was not clicked.
- [x] Guide for the signing key and the four secrets: `docs/RELEASING.md` (the release workflow with real secrets has not run)
- [x] (2026-12-24, automated tests only) Remove `adb` Phone Hub paths, Files tab and Wi-Fi/Bluetooth toggles; keep `phone_link/end_dnd.rs`, which the Do Not Disturb card uses to end what the user turned on or a running schedule (only while `adb` is already connected). Messages, Notifications, Gallery and Apps of a phone without a connected Companion show one shared line on how to connect it; saved history and Money stay readable
- [x] (2026-12-25) Remove the integration-branch CI push triggers (`ci`, `android-ci`, `companion-emulator`)
- [x] (2026-12-25) Two-PC check by the maintainer on build `6c7be38`: automatic link, kept layout, return height after a Main PC restart, cursor back when AnyLeap on the Linked PC is closed or ended, a copied file pastes after Unlink, Start with Windows
- [x] (2026-12-24) Docs sync (README, CONTEXT, PLAN/BACKLOG, privacy audit, manual checklist)
- [x] (2026-12-25) Security review of the whole branch, desktop and Android: nothing high. Two medium (a QR code paired without asking, a 48-bit code) and three low findings (declared ids on the phone link and between PCs, any file type through Gallery Save) are fixed in `2531f4d`, `4cdefb8`, `ac2e9ee`. Not reviewed: the Money modules, `phone_hub/messages.rs`, most of `vault.rs`, `secure_watch.rs`, KVM hooks, input, monitors and clipboard, parts of the link client and file transfer, several Android platform files, third-party dependencies
- [x] (2026-12-25) Money was missing on a PC that had never seen the phone over `adb` (found by the maintainer on the second PC): the Phone tab still hid it there, although the phone's Money is stored under the Companion's own id. The view no longer calls such a connected phone "Offline" either. Unit tests only so far
- [x] (2026-12-25) Audit of what a phone without `adb` was still refused, on a PC that never had it on `adb` and on one where `adb` is off. Fixed: app pins (they also follow the phone once it is linked), the Settings app picker, battery alerts (from the Companion, whichever tab is open), Do Not Disturb in the command palette, nicknames, the Activity list and an `adb` hint on the Devices tab, wording that still named `adb`. A test now fails when a new `phone_` command is not decided for such a phone
- [ ] (unverified) The same on a real PC that has never had the phone on `adb`: Money fills without any setup, a pin stays after a restart, the Settings app list fills, a battery alert appears at 20%, Do Not Disturb works from the command palette
- [x] (2026-12-25) Money of a paired phone needed the PC's switch for saving notifications, so a second PC asked for a setup that existed on the phone (found by the maintainer). The phone's Money is now kept and shown without it (`5b7e9f3`), and the phone's retention and large-income limits apply to its rows (`dfa8e2c`)
- [ ] Sharing per PC, tabs and the question after pairing (ADR-0012, [plan](../superpowers/plans/2026-12-25-spec35-per-pc-sharing.md))
  - [x] Protocol 8 and enforcement in the core (`fc4387a`)
  - [x] Companion: tabs, a page per PC, the question, notification history on PCs
  - [x] Desktop: `DataRules`, history rule, texts
  - [ ] (unverified) On the real phone: each switch on and off, a new pairing, history
- [ ] Older Money of a PC goes to the phone on a click (protocol 9, ADR-0010 item 6)
  - [x] (2026-12-25) Import in `anyleap-proto`, the message, the PC's card and send, the Companion's answer; automated tests only
  - [x] (2026-12-25) On the real phone and PC: all 21 older transactions of the first PC came back from the phone, and the second PC's stored Money changed in the same second
  - [ ] (unverified) The totals compared by eye on the phone and both PCs
- [x] Final PR to `main` (#154, v1.4.0)

### Phase 5 — Manual checklist (maintainer; no real phone was used for the cutover)
- [ ] With the Companion connected: Overview, Messages, Notifications, Gallery and Apps fill from the phone alone
- [ ] A phone on `adb` without a connected Companion: the Overview line and the empty state read correctly; saved history and Money are still there
- [ ] Mirror, Flex, Audio only, Camera Studio and file drop on a mirror window work as before, with and without the Companion
- [ ] Do Not Disturb: the card, the control bar and the command palette switch it through the Companion

### v2
- [x] `Camera2` / `MediaCodec` H.264 stream to the PC's virtual camera pipeline (SPEC-42, 2026-12-27, not yet released): protocol 11, the PC end, the Companion's camera. Walked on an Android 16 emulator against the stand-in PC, saved streams decoded by the Media Foundation decoder
  - [x] After the first test with a real phone (2026-12-27): the preview is pushed at up to 30 a second, a camera the phone takes for a moment is waited for, unlisted lenses are logged
  - [ ] (unverified) Real phone and both PCs: `docs/MANUAL-TEST-CHECKLIST.md`, section M
- [x] One PC at a time: the phone holds one camera session and answers another PC `Busy` (unit tests; two PCs not walked)
- [x] View-only `MediaProjection` mirror (SPEC-43, 2026-12-27, not yet released): protocol 12, the PC window, the Companion's screen session. Walked on an Android 16 emulator against the stand-in PC, saved streams decoded by the Media Foundation decoder
  - [ ] (unverified) Real phone and both PCs: `docs/MANUAL-TEST-CHECKLIST.md`, section N
- [x] Add a transaction by hand, on the phone or a PC (asked for by the maintainer, 2026-12-25), as SPEC-41 (2026-12-27, not yet released): add, edit and delete with a note, rows marked as added by hand, deletions reach the PCs. No warning about a similar row (SPEC-41 §7.3). The typed amount is grouped on both (2026-12-27)
- [x] The Devices page by what works now (asked for by the maintainer), as SPEC-44 (2026-12-27, not yet released): desktop UI only. Walked with made-up data in a browser; not tried with a real phone.
  - [ ] (unverified) Real phone and PC on a backed-up book; the PC page walked in the app; the screen reader on the phone's sheet
- [ ] Free the main window's WebView2 memory while AnyLeap sits in the tray (asked for by the maintainer, 2026-12-25). One idle measurement: the WebView2 processes held 215 MB private, the Rust process 35 MB
  - [x] Step 1: set the WebView2 memory target to low while the window is hidden and back to normal when it is shown. Scripts must keep running, so no suspend. Measured 2026-12-26 on one PC, one run each, WebView2 processes together:

    | In RAM (private working set) | Before | After |
    |---|---|---|
    | 25 s after closing to the tray | 142 MB | 89 MB |
    | Started in the tray, after 30 s | 120 MB | 102 MB |
    | About 1.5 to 2 min in the tray | not measured | 46–48 MB |

    Reserved (private) memory stays at about 230 MB, more than half of it the graphics process: only letting the window go (step 3) can free that. A second PC on the old version held 109 MB in RAM after 5 h in the tray. The automatic link and a copied file worked while the new version sat in the tray
  - [ ] Step 2, whatever step 1 saves (approved 2026-12-25): move the background work out of the main window's scripts into Rust. The window then only shows and configures. Needs its own spec
    - [ ] Automatic link and saved layout first: choosing the PC, retries, tie-break, applying the layout. The settings live in the WebView's `localStorage` today; carry them over once, so nobody sets them again
    - [ ] Companion notification toasts (muted and sensitive apps, no repeats) and received-file notices
    - [ ] The "administrator window" notice: a small window made only when needed, or a Windows notification
    - [ ] Session clean-up and the activity log
  - [ ] Step 3, if memory still matters after steps 1 and 2: destroy the main window in the tray and build it again on open. `WindowEvent::Destroyed` for `main` ends every session and stops the phone hub today, so that must change first

## Later (not scheduled)

- Companion re-enables wireless debugging itself after a one-time `WRITE_SECURE_SETTINGS` grant over `adb`. Rejected for now: the grant is not limited to debugging, widens the blast radius, and Play may object.

## Phase 1b-1 findings (2026-12-04)

Throwaway probe app (not committed) on the Android 16 test phone over wireless debugging, not on charger, not exempted from battery optimisation.

### Phone

| Proof | Answer | Evidence |
|---|---|---|
| Rust `.so` loads, bindings work, phone reaches UDP 4181 | yes | `refused: not_paired` from a test server binary (not the installed desktop app); UniFFI 0.29 build |
| Notification access after `adb install` | yes, direct | granted without a restricted-settings step |
| Notification access after a file install | yes, direct, for one path only | third-party file manager with existing install permission: no install prompt, no restricted-settings step |
| Same for an APK downloaded by a browser or messenger | inconclusive | untested; that install source is what the platform restricts |
| Notification text parity, money-source apps | yes | 8 of 8 compared, 8 exact (5 configured) |
| Parity, chat apps | yes | 5 of 5, exact |
| Parity, other apps | mostly | 48 of 52 pass, 47 exact; 4 shorter titles with equal bodies, cause not investigated |
| Parity, system | inconclusive | nothing to compare |
| Parity on notifications posted later (events log) | inconclusive | the app was frozen; 1 chat and 1 other compared (both exact), no money |
| Wireless adb system notification visible to the listener | yes | package `android`, channel `DEVELOPER_IMPORTANT`, id 62, ongoing, "Wireless debugging connected" |
| That notification disappears on disconnect | inconclusive | adb reconnected by itself within 6 s |
| USB debugging notification | inconclusive | untested, no cable |
| NSD self-discovery of the adb service | yes (wireless) | resolved to the phone's own address, port equal to the adb port |
| `Settings.Global` `adb_enabled` / `adb_wifi_enabled` | readable | both 1 |
| UDP broadcast reception with a `MulticastLock` | screen on yes, screen off no | of 179 sent: 49 received screen on, 3 screen off |
| Wi-Fi off/on | inconclusive | untested |
| Survival of a `connectedDevice` foreground service with a listener | short run only, superseded by the Companion overnight run | see below |

### Survival (short run only, superseded by the Companion overnight run)

- Probe running 18:51 to 20:58 (about 2 h). It recorded data only until 19:06:30: 3 heartbeats of about 26 expected.
- At 20:56 the process was alive (same pid, never restarted, service still reported foreground), but the kernel showed the **whole app UID frozen** (`cgroup.freeze=1` at UID level) while the activity manager reported `isFrozen=false`. Vendor power management is the inferred cause; the exact freeze time is unknown, and one heartbeat was already late during the session.
- While frozen, neither the heartbeat nor the notification listener ran, and an explicit adb broadcast to the app was not delivered.
- Before that: no service or listener disconnects, no doze entry recorded, LAN connect 3 of 3, battery 64 to 62 % in 15 minutes (whole phone 52 % at 20:56). Wireless adb stayed connected.

### Desk research (official pages read 2026-12-04)

- **Foreground service type:** `connectedDevice` (no time limit, may start from boot; needs `FOREGROUND_SERVICE_CONNECTED_DEVICE` and e.g. `CHANGE_WIFI_MULTICAST_STATE`; Play declaration with a video). Fallback `specialUse`. `dataSync` is limited to 6 h a day. [Types](https://developer.android.com/develop/background-work/services/fgs/service-types), [timeouts](https://developer.android.com/develop/background-work/services/fgs/timeout), [Android 15 changes](https://developer.android.com/about/versions/15/behavior-changes-15), [Play requirements](https://support.google.com/googleplay/android-developer/answer/13392821)
- **UniFFI:** move to 0.33 (done in 1b-2); no breaking change touches the crate. [Changelog](https://raw.githubusercontent.com/mozilla/uniffi-rs/main/CHANGELOG.md)
- **QR scanning without Google Play services:** the zxing-cpp Android wrapper, offline, about 2 MB for all ABIs. [Wrapper](https://raw.githubusercontent.com/zxing-cpp/zxing-cpp/master/wrappers/android/README.md)
- **Local network permission (doc-based, not testable on the Android 16 test phone):** targeting API 37 needs `ACCESS_LOCAL_NETWORK` for UDP send and receive, TCP and NSD. [Permission](https://developer.android.com/privacy-and-security/local-network-permission)
- **Restricted settings:** required for apps installed from a downloaded or local file; notification access is covered. `adb install` is not mentioned. [Android 15 CDD §9.8](https://source.android.com/docs/compatibility/15/android-15-cdd), [help](https://support.google.com/android/answer/12623953)

### Consequences for the design

- A foreground service and a notification listener are **not enough** on this phone. The Companion must be tested with the battery settings the user can change (exemption, vendor background or auto-start controls), and onboarding must treat them as needed rather than optional until that is proven. Without it, notification forwarding and the live link stop in the background.
- PC discovery by broadcast cannot be relied on with the screen off: use the last known address, and discover again at screen-on or network change.
- Foreign-`adb` detection by the system notification and reporting the wireless debugging port are both feasible (wireless).
- Money parsing can use the listener's text.

## Carry-over decisions for Phase 1b

- Decide the UniFFI 0.29 → 0.33 bump before any Kotlin consumer exists.
- Make `generate_identity` return a `Result` instead of panicking.
- Choose the PC announcement mechanism (new UDP beacon vs mDNS; design §8). KVM discovery on UDP 4179 stays separate.
- `Cargo.lock` is in the `android-ci` path filter, so desktop dependency bumps also run `android-ci` (intentional).
