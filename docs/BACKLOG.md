# Backlog — captured from usage

Items observed during M2 testing, to be sequenced into future milestones.

> **Auto-discover was fixed in M2** by forcing adb's working mDNS backend
> (`ADB_MDNS_OPENSCREEN=0`). The Openscreen default (platform-tools r37) discovers
> nothing on Windows; the legacy backend lists services correctly. Native mDNS is
> therefore *not* needed.

## Wireless / pairing

- **QR-code pairing** (escrcpy-style). Show a QR the phone scans
  (`WIFI:T:ADB;S:<name>;P:<password>;;`); the phone then advertises its pairing
  service and we discover → `adb pair` → `adb connect`. Uses the same mDNS
  discovery that now works, so it's feasible. **Target: M3.**

## UI redesign (target: M4)

- **Tabbed layout**: split the window into **Devices** and **Settings** tabs.
- **Devices tab**: Saved devices on top; newly discovered / undiscovered devices
  below. Remove the separate "Running sessions" section — show per-device status
  inline (e.g. "ACME_X1 — Connected" / "Mirroring").
- **Mirror control bar / Android nav overlay**: a sidebar on the mirror window with
  the standard Android navigation (Back / Home / Recents) plus extras — volume
  up/down, screenshot, power, notifications, rotate, etc. scrcpy supports these via
  key injection; expose them as buttons.

## Continuity / Shared Mouse & Keyboard (post-SPEC-25)

- **Cross-PC drag & drop reliability (Experimental → stable)**: investigate drops rejected with `DROPEFFECT_NONE` (`effect = 0`) and Linked→Main mouse capture/button ownership edge cases so drag & drop can graduate from Experimental.
- **Cursor smoothness on Linked PC during large outbound transfers**: pointer motion feels less smooth when the Linked PC sends large files to the Main PC than in the Main→Linked direction; profile QUIC pacing / datagram scheduling under load.
- **Windows 11 top-level Explorer context menu entry**: add a packaged shell extension / sparse package so **Open on Linked PC** appears directly in the Windows 11 top-level context menu instead of under *Show more options*.
- **Strict stream-to-offer binding**: bind incoming `DragFile` and `ClipFile` unidirectional QUIC streams strictly to active offer IDs and declared file sizes.
- **Intermittent receiver-side Cancel**: investigate rare cases where transfer **Cancel** only took effect from the sender (could not reproduce during SPEC-25 verification).

## Settings redesign (SPEC-28)

- ~~Per-mode mirroring defaults, migration and Phone mirroring section~~ (SPEC-28 phase 1, done).
- ~~Seven-section rail with filter, relabelled rows, Advanced section, Computers "Custom" chip~~ (SPEC-28 phase 2, done).
- ~~**Phase 3:** mirror window control bar redesign~~ (SPEC-28 phase 3, done; live Mirror/Flex/Camera visual check still pending).
- **Follow-ups:** remove `syncFileTransfer` from the type and the Rust `SYNC_FILES` gate; move KVM settings from `localStorage` to `settings.json`; optional per-phone mode defaults.

## Scroll feel (SPEC-30)

- ~~**Phase 0 & Phase 1:** SDL3 precise-scroll verification spike, density-independent scroll speed (`Auto` / `1x–5x`), per-mode Scrolling group, More popover **Paged scrolling** rename~~ (SPEC-30 phase 1, done).
- ~~**Phase 2:** optional smooth scrolling (eased step interpolation, touchpad bypass).~~ (SPEC-30 phase 2, code done; manual device feel/CPU check pending).
- ~~**Touchpad follow-up & Phase 3:**~~ separate touchpad classification (`LLMHF_INJECTED` or non-120 delta) with per-mode **Touchpad speed** (`0.5x–3x`, default `1x`) and 1:1 bypass done; Phase 3 synthetic inertia stays unbuilt because the driver already supplies flick momentum.

## Start with Windows

- ~~Start in the tray at sign-in~~ (v1.4.0; checked on a real PC 2026-12-25). Still to check: the switch in Windows Startup apps is shown; an update keeps the entry and an uninstall removes it.

## Android Companion (SPEC-35)

- ~~**Phase 0:** `anyleap-proto` crate and Android build pipeline~~ (done).
- ~~**Phase 1:** Companion core, pairing, discovery, notifications~~ (done). Open: rewire the KVM code in `src-tauri` onto `anyleap-proto` to remove the duplicated code (needs a two-PC KVM regression test).
- **Notice on the phone when debugging is turned off** (from Phase 1c): today only a row inside the Companion and a message on the PC say so.
- **Suggest a mirror quality from the measured latency** (from Phase 1c): latency is shown, nothing suggests a preset yet.
- **Old photo caches of the removed adb Gallery** (`photos/`, `phone_hub_thumbs/` in the app cache) are no longer used, capped or cleaned: delete them once after the update.
- **The install card asks over adb every 5 s** while a phone is connected both ways: it re-reads on every `phone-link-status`, which also carries the RTT samples. Re-read only when the connection changes.
- **Chats without an id from their app** (no shortcut or conversation title), limits left after 78c75c0: two live notifications under one name cannot be answered from the PC (it says so), also when both are the same person's; when an app removes and re-posts its notification after a reply, a second reply waits until the other person writes; a reply can still reach the wrong chat when an app reuses a notification key for another chat whose first notification holds only the user's line.
- ~~**Phases 2–4:** offline Money sync; Gallery and Share Sheet~~ (done). **v2:** ~~camera without `adb`~~ (SPEC-42, implemented), ~~view-only mirror without `adb`~~ (SPEC-43, implemented); ~~Money transactions added by hand~~ (SPEC-41, implemented). The `adb` Phone Hub paths and the Files tab are removed (cutover, 2026-12-24); old `photos/` and `phone_hub_thumbs/` caches stay on disk unused.

- **Camera over the Companion (SPEC-42), left out or open:** ~~no microphone~~ (the phone microphone is its own card over the Companion, SPEC-51); the encoder's bit rate is not lowered while pictures are dropped, so the delay grows on a link slower than about 40% of the bit rate (SPEC-42 §4.3); the silent "Camera in use" notification is not on the lock screen under Android's default, so Stop there needs an unlock; no run on Android 10 to 15 or a real phone.
- **View-only mirror (SPEC-43), left out or open:** ~~no sound~~ (with the phone helper, Show screen sends the phone's sound too, SPEC-50) and no input; with **one app** shared the PC gets black or no pictures while that app is not visible; no run on Android 10 to 15 or a real phone; the release build was built but not walked.
- **Devices page by what works now (SPEC-44, implemented), left out or open:** a stored last-seen time, so "Last seen" survives a restart of AnyLeap (needs Rust to store it); ~~the page cannot tell that the view-only screen window is open~~ (open helper Mirror and Flex windows now show as running, SPEC-45); no walk with a real phone.

## Notifications (SPEC-38)

- **An updated notification is not announced again**: an app that posts a chat's next message under the same key shows no new Windows notification; unchanged since 1.4.0.

## KVM (from the audit, SPEC-37)

- ~~**Mutual link: a copied file shows a cancelled transfer before it arrives**: the two clipboard loops on one PC share the previous-offer slot; give each peer its own.~~ (SPEC-38, done: the server's clipboard loop now stands down while this PC holds its own link; the single slot was not the cause).
- ~~**Clipboard content can bounce back once**: two incoming writes within 600 ms let the first timer clear the second's echo flag; count generations (`kvm/clipboard.rs`).~~ (SPEC-38, done: one echo window per write).
- ~~**UI stall on Unlink or Allow off with large staged transfers**: staged folders are removed and cursors reloaded while `state.kvm` is held; clean up after releasing it.~~ (SPEC-38, done: disk clean-up runs after the lock).
- ~~**Dialling while already linked is refused without a clear path**: only pairing is refused with a message, and only on the dialling PC, so a third PC can still pair into a linked one.~~ (SPEC-38, done: the accepting PC refuses a third PC with `busy`).
- ~~**Monitor changes on the Linked PC during a link are not seen**: its monitors are read only at the handshake; send them again when they change.~~ (SPEC-38, done: new `MonitorsChanged` packet).
- Flaky test: `allow_control_off_keeps_controller_hooks` shares the static `HOOK_ACTIVE` with other tests and can fail in a full `cargo test` run; it passes alone.

## KVM: reported by the user (verified 2026-12-26, nothing built yet)

**Audio bridge between PCs breaks up** (queue 16a). The real `JitterBuffer` was run in a stand-alone simulation:
- The buffer holds 40 ms (8 frames of 5 ms). The capturing PC sends nothing during silence and does not advance `seq`, while the player goes on counting. After a pause of 60–300 ms the resumed sound counts as late and is dropped until 64 misses reset the buffer: about 350 ms without sound in all.
- Nothing corrects the difference between the two sound clocks. With 100 ppm (30 ppm) the break-up starts after about 6 (19) minutes and returns. The real difference between two PCs is not measured.
- Wi-Fi: 45 s of pings between the two PCs gave a median of 4 ms and p99 of 13 ms, but one burst of about 2 s with delays up to 90 ms.
- The capture and playback threads ask for no audio priority (MMCSS). An effect is not proven.
- The user suspects typing into the Linked PC as a trigger. Not proven: nothing records a drop-out today.
- Built in SPEC-39 (the lines above describe the state before it). Open: the listening check on the two PCs with the debug log on (`AUDIO_STATS`, `AUDIO_PLAYBACK_SPEED`), which also settles the typing suspicion and whether the Main PC's sound card takes the speed control.

**The cursor comes out at another height than it went in** (queue 16b): built in SPEC-40. Open: the checks on two PCs.

- **A screen size typed in by hand**, for screens that report none (such as projectors). Until then they work in pixels (SPEC-40 §6.3).

## Money: teach a new app's format (idea 2026-12-24, own spec after SPEC-35)

Not decided yet; brainstorm and mock up first. The rule packs (generic rules plus the user's own rules file) already exist.

- **Semi-automatic learning**: mark a notification that has an amount but matches no rule ("New format"); suggest amount, direction and merchant; the user corrects or confirms. The new rule is tried on that app's other notifications before it is used. Never fully automatic: a promotion read as income is worse than an unread row.
- **Submit a format (opt-in, per submission)**: only the pattern is sent, never the notification. Sanitising works by allow-list: everything becomes a placeholder except known common words. The user sees exactly what is sent and sends it themselves.
- **Suggested road**: a prefilled GitHub issue, so no server is needed. It is public, needs an account and shows which app the user has; the screen must say so.
- Submissions are reviewed before they reach everyone. Limit and check submitted patterns.
- **Open**: the no-third-party-names rule against rules bound to one app; whether store policy allows it for notification data.

## Dependencies

Planned manual major upgrades (require two-PC testing and/or release verification):

- **`windows` / `windows-core` `0.61` → `0.62`**: touches unsafe Win32/COM code across audio loopback, input hooks, and OLE drag & drop; verify `PROPVARIANT` and drop semantics with two-PC testing.
- **`rcgen` `0.13` → `0.14`**: pairing certificate generation and TLS identity (`identity.rs`); verify pairing and fingerprint pinning across two PCs.
- **`sha2` `0.10` → `0.11`**: certificate fingerprint hashing; verify pairing and existing trusted peer compatibility across two PCs.
- **`rand` `0.8` → `0.10`** (#150 closed 2026-12-25): the random source behind the pairing PIN, link ids and money salts, in both `src-tauri` and `crates/anyleap-proto`; move both together, keep the operating system's generator, and verify pairing between two PCs and with a phone.
