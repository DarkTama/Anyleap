# Per-PC sharing and Companion tabs: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans. Load `anyleap-android` and `test-driven-development` first. Steps use checkbox syntax.

**Goal:** What leaves the phone, which PC gets it, and how long PCs keep notification history are set once, on the phone; each PC follows.

**Architecture:** The phone stores per-PC choices with each paired PC and enforces them in the Rust core, at the moment of sending. It tells a v8 PC the result in one message, `DataRules`, so the PC can explain an empty page and apply the history rule. The Companion gets three tabs and a page per PC.

**Tech stack:** `crates/anyleap-proto` (Rust, UniFFI), Kotlin/Compose, Tauri 2 / React.

**Decided by the maintainer (2026-12-25):** settings live on the phone and pass to the PCs; photos also per PC; settings separate from the device list; a new pairing asks for these choices.

## Global constraints

- Protocol version 8. `DataRules` goes only to peers with proto >= 8. Older peers keep working: an older PC simply receives nothing for what is off; with an older phone the PC behaves as before.
- Per PC: **Notifications** (Messages come from them), **Money**, **Photos**, and the existing **May manage settings**. Not split per PC: Overview, Do Not Disturb, files sent by the user, the app list.
- Which apps, which sources and which photos stay ONE list for all PCs.
- Defaults. PCs already stored (fields missing in `pcs.json`): all three on, nothing asked. New pairing: everything off and `chosen = false` until the user answers; the form is pre-set to Notifications on, Money on, Photos off, May manage off. Pairing a known PC again asks again, pre-set to its earlier choices for the first three; **May manage is always pre-set off**, whatever it was before.
- Turning something off stops sending at once. It never deletes what a PC already stored.
- Notification history on PCs, one phone setting for all PCs: `Each PC decides` (default) / `Off` / `7` / `30` / `90 days`. A choice made on the phone affects only notifications saved because of that choice; what a PC saved under its own settings is never pruned, pushed out or hidden by it.
- UI copy in English, sentence case, no phase names. Nothing personal or third-party in code, tests or logs. No adb, no real phone.

## Review focus

1. App closed or process killed on the question after pairing: nothing may be sent, and the PC's card says that a choice is missing.
2. A switch turned off while the PC is connected, or while a request is under way: no later frame carries that data; requests are refused with `NotAllowed`, not silently dropped.
3. Money off then on again: the PC asks from its cursor and nothing is lost or doubled; pending corrections do not retry every minute while it is off.
4. Notifications on, Money off: the PC must not build Money itself from that phone's notifications.
5. History rule kept on the PC while the phone is away and when the phone's serial is rekeyed to its hardware serial.

## Task 1: protocol and core (`crates/anyleap-proto`)

**Produces:**
- `PhoneMsg::DataRules(DataRulesWire)`, phone -> PC (v8); `PHONE_PROTO_VERSION = 8`; `pub const DATA_RULES_PROTO: u32 = 8`.
- `DataRulesWire { notifications: bool, money: bool, photos: bool, history_days: Option<u16> }` (`None`: this PC decides; `Some(0)`: off). The PC accepts only 0, 7, 30, 90; any other value counts as `None`.
- UniFFI: `PcSharing { pc_id: String, notifications: bool, money: bool, photos: bool }`, `set_sharing(Vec<PcSharing>)`, `set_history_days(Option<u16>)`.

- [ ] Failing tests, then code, in `client.rs`:
  - Before the first `set_sharing`, and for a PC not in it, everything counts as off (fail closed).
  - Notifications off: the PC gets an empty `Notifications` set, no later ones; `Dismiss` and `Reply` answer `NotAllowed`. On again: the current set is sent.
  - Money off: no `MoneyConfig`; `MoneySince` is not passed on; `send_money_batch` sends nothing; `SetMoneySources` and `CorrectMoney` answer `NotAllowed`. On again: config is sent.
  - Photos off: `MediaAccess { Off }` whatever the global mode; every list, thumbnail and photo request stream from that PC is refused. On again: the global mode is sent.
  - One PC's change sends nothing to another PC.
  - `DataRules` is sent after `Welcome` and on change, before the data it allows, and never to proto 7.
- [ ] Add new exports to the name check in `.github/workflows/android-ci.yml`.
- [ ] Commit `feat(companion): choose per PC what the phone sends (SPEC-35)` and push, so Task 3 can start.

## Task 2: Companion (`android-companion/`)

- [ ] `PairedPc` gains `sendNotifications`, `sendMoney`, `sendPhotos`, `chosen`, all default `true` when missing in the file. `Link.pair` stores a new PC with the three off and `chosen = false`; the earlier choices of a known PC are kept for the form only. `Link.setSharing(pcId, ...)` stores, sets `chosen`, and calls the core. `setPcs()` hands sharing to the core before the PCs, like `setManagers`.
- [ ] History setting in its own small file store, handed to the core at start and on change. Shortening asks first: "PCs delete saved notifications older than N days from this phone. This cannot be undone."
- [ ] After pairing, `PairedScreen` becomes "What may <PC> receive?" with four switches (Notifications, Money, Photos, May manage settings) and one button "Save". Back or leaving keeps everything off. It must survive rotation and process death (keyed by `pcId`).
- [ ] Bottom navigation with three tabs, 48 dp targets, state kept per tab, Back from Money or Settings goes to PCs:
  - **PCs**: the present list, banners and "Pair another PC"; a card opens the PC's page. A PC with `chosen = false` shows "Choose what this PC receives". Without a PC this tab shows pairing and the tab bar stays.
  - **Money**: as now, behind the same lock; the secure window rule still covers it.
  - **Settings**: Notifications sent to PCs, Notification history on PCs, Photos PCs may see, Money sources (behind the Money lock), Clipboard to PC tile.
- [ ] **PC page**: status, the three switches under "Sent to this PC", "May manage settings" under "Allowed", Unpair with today's confirmation. A switch whose content is missing says so and links there: Photos while the photo choice is Off; Money without sources.
- [ ] Change the text "Every paired PC can see what you allow here." and similar ones that are no longer true.
- [ ] Unit tests for the store defaults, the pairing state, `settle`, the form's pre-sets, and history shortening.
- [ ] Required: update the emulator walk used by `companion-emulator.yml` to the tabs, the PC page and the question after pairing (both answering and leaving it). It is the only UI check without the phone.
- [ ] Commit `feat(companion): tabs, a page per PC and a question after pairing (SPEC-35)`.

## Task 3: desktop

- [ ] `server.rs`/`mod.rs`: `ServerEvent::DataRules`; keep the live rules per phone; expose them with the phone's status.
- [ ] Money: rules `money = false` -> state `notSent`, no asking, no correction rounds (they stay pending), and no parsing of that phone's notifications for Money. `false -> true`: ask from the cursor and send pending corrections.
- [ ] History: the days per phone are stored in `HistoryVault` (new optional field, old files load) under the phone's serial, and follow a rekey. With 7, 30 or 90 every notification that phone sends is saved, whatever `history_enabled` or the per-app choice on this PC says.
  - Such entries carry a mark (`by_phone`, optional field, false in old files). Only marked entries are pruned by the phone's days; unmarked ones keep this PC's rules exactly as today, the `Transactions` policy included.
  - Marked entries have their own cap of 5,000 per phone, so they can never push out unmarked ones. The cap of the unmarked entries is unchanged.
  - `0`: nothing new is saved for that phone, stored entries stay. `None`: this PC's own settings for new entries, exactly as now; marked entries stay and go on expiring after the last chosen days.
  - The per-app `sensitive` masking and local Hide apply to marked entries like to any other. Delete per app and Delete all remove them.
  - No stored entry is removed when the update first runs.
  - Saved history of such a phone is readable, also offline, with `history_enabled` off.
- [ ] Wording of `N-01` and other text that says a paired phone's Money is always kept: the gate is pairing plus the PC's Money switch on the phone.
- [ ] UI: Money, Notifications, Messages and Gallery say "<Phone> does not send ... to this PC. Turn it on in the Companion: PCs, then this PC." when the rule is off. Settings: where the phone decides history, N-01 and N-04 say "Set on the phone: N days" for it. No control is removed.
- [ ] Tests for every line above, including both kinds of phone (`hw_serial` null, and adb off), an old phone (no `DataRules`), and old vault files.
- [ ] Commit `feat(companion): follow the phone's sharing rules on the PC (SPEC-35)`.

## Task 4: documents (coordinator)

- [ ] ADR-0012 (settings on the phone, sharing per PC; replaces design decisions 7a and 7b on history and per-PC access), SPEC-35 §4 lines on settings ownership, ADR-0010 item 7, PRIVACY-AUDIT, CONTEXT, README, tracker, PR body.

## Order

Task 1, then Task 2, in one worktree. Task 3 starts after the Money fix and its addendum are verified, and after Task 1 is pushed.

## Verification

All gates of AGENTS.md §2, `cargo test --workspace`, Android unit tests, `assembleDebug`, the emulator walk on Android 11, 14 and 16. Then one signed build and one session with the maintainer: update the Companion, pair again, each switch on and off, history.
