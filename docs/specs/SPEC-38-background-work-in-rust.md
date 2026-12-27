# SPEC-38: Background work in Rust

Status: Approved (2026-12-26). Part A implemented, two-PC check passed 2026-12-26; audit items implemented (two-PC check open), Part B implemented (check with the real phone open), Part C implemented (walk through the running app open)

## 1. Problem

AnyLeap spends most of its life in the tray, yet part of its background work runs in the scripts of the hidden main window. That window's WebView can therefore never be let go, its timers are slowed while it is hidden (SPEC-37 already needed a tick from Rust), and the settings that this work needs live in the WebView's `localStorage`, where Rust cannot read them.

## 2. Goal

The Rust process does all background work. The main window shows state and changes settings; nothing stops working when it is hidden, frozen or, later, gone. No setting has to be made again, and nothing looks or behaves differently except where §6 says so.

Not a goal: destroying the main window in the tray. That is a later step (tracker "v2", step 3) which this spec makes possible.

## 3. What runs in the window today

| # | Work | Where | Part |
|---|---|---|---|
| 1 | Automatic link: choice of the PC, retries, tie-break | `kvmStore.autoLinkTick`, `kvmAutoLink.ts` | A |
| 2 | The link itself: connect, choose the layout, start the edges | `kvmStore.linkPeer` | A |
| 3 | Saved layouts, preset after a monitor change | `kvmLayouts.ts`, `reconcileTopologyOnStatus` | A |
| 4 | Pushing the KVM settings and "Allow control" at start | `App.tsx`, `kvmStore` | A |
| 5 | Phone notification toasts | `App.tsx` (`onPhoneNotifications`) | B |
| 6 | Notices for received files and links | `App.tsx`, `companionSend.ts` | B |
| 7 | "Administrator window" notice, cursor HUD, transfer bar | `App.tsx` | C |
| 8 | Activity log, for sessions, links and received files | `activityStore.ts`, called from many places | C |
| 9 | Reconnecting wireless `adb` phones (health check) | `deviceHealth.ts` | C |
| 10 | Windows for mirror and controls, session clean-up | `App.tsx` | C |
| 11 | Low and full battery alerts (the window's poll stays, only to draw the levels) | `useBatteryPolling.ts`, now `battery_alert.rs` | C |

Rows 9 and 10 and the HUD and transfer bar in row 7 were missing from the tracker's list.

"Where" names the place before this spec. Measured 2026-12-27: the hidden window's timers go on in the tray. Open: whether `document.hidden` is ever true there. The window's health check (row 9) did nothing while it was, and the Rust check has no such rule.

## 4. Design

### Part A: link and layout

**Settings file.** `kvm_prefs.json` in the app's data directory, written with `safe_file::write_atomic`, version 1: the KVM settings, "Allow control", the preferred side, automatic link per PC, saved layouts per PC. Rust is the only writer. Each save keeps the previous good copy beside it. An unreadable file is renamed aside, the copy is used, and the window says so.

**Carry-over, once.** At start the window sends its five `localStorage` values when Rust reports that no file exists. Rust validates each value on its own, keeps the good ones, writes the file and only then starts the link engine. `localStorage` is left alone for one release, so going back to v1.4.0 finds the old settings. Without a window answer nothing is linked and nothing is written.

**Link engine** (`kvm/link_engine.rs`). One Rust function links, for the button and for automatic tries; the rules of SPEC-37 stay word for word: enabled, paired and discovered PCs, most recently linked first, 5 s to 60 s retry, 5 s tie-break, an Unlink holds until Link is pressed, a link by hand wins. State is in memory behind one lock that is never held across a network call.

**Layout** (`kvm/layouts.rs`). Saving, matching by geometry, falling back to the preset. `input_logic.rs` already has overlap and seams, but its presets differ from what the window computes today; the window's result is the one users know, so Rust takes it over; the TypeScript versions stay only for the drawing. One shared fixture file is read by a Rust and a Vitest test, so both give the same origin for the same monitors.

**Window.** Reads one `kvm-state` event and one command for the first read, and sends intentions (`link`, `unlink`, `set_auto_link`, `set_layout`, `update_settings`). It no longer calls `kvm_update_topology` by itself.

**Taken along, same code** (backlog, KVM audit): the slow Unlink while a lock is held; pairing a third PC into a linked one; the shared slot for the previous clipboard offer; the clipboard echo timer; monitor changes on the Linked PC during a link. The last one needs a new message on the PC link; an older peer ignores it.

### Part B: notifications

Rust shows the toast when a Companion pushes notifications: toasts on or off, muted apps, sensitive apps without content, no repeat for one already seen, the first list of a phone after the app starts is silent (what arrived while its link was lost is announced when the link is back, as in 1.4.0). The lists are read from the store file they are in today. Received files and links work the same way; the notice inside the window stays when the window is in front.

### Part C: windows, log, reconnect

- HUD, administrator notice and transfer bar are opened from Rust. They stay small windows made on demand: a Windows notification can be held back by Do Not Disturb.
- The activity log gets one Rust writer with the same store file and limit (200). The window sends its own entries there. A mirror and the camera of one phone are logged each when it ends, and a saved recording is always logged; a session replaced or restarted on the same phone is logged once.
- Battery alerts are shown from Rust, with the same switch and thresholds.
- Phone reconnect and session clean-up move as they are; mirror and control windows are opened from Rust when a session starts. Closing a mirror window ends the sessions shown in it; an app in its own window goes on.

## 5. Order

| PR | Content | Proof |
|---|---|---|
| 1 | Part A without the audit items | Rust tests for every SPEC-37 rule, carry-over tests with real v1.4.0 value shapes, then a two-PC check |
| 2 | Audit items | One failing test each first; the old and new version linked with each other |
| 3 | Part B | Rust tests; one check with the real phone |
| 4 | Part C | Rust tests; a walk through mirror, Flex, camera, HUD, transfer bar |

All of them ship in one release. Each is complete by itself, so `main` stays usable in between.

## 6. Decisions (approved 2026-12-26)

1. **Going back to v1.4.0** after the update keeps the old settings, but changes made after the update are not in them. Proposed: accept.
2. **Administrator notice** stays a small window (§4 C). Proposed: yes.
3. **Destroying the window in the tray** is decided after PR 4, with a new measurement. Proposed: yes.

### 6.3 What still needs the main window after Part C

Found by searching the window code for listeners, timers and store writes. Step 3 has to answer each of these before the window can be destroyed.

| Need | Where |
|---|---|
| Closing the main window hides it instead (the "minimize to tray" switch) | `App.tsx`, `onCloseRequested` |
| At start, hands Rust the transfer folders and the notification storage settings (and repairs invalid per-app entries) | `App.tsx` |
| At start, runs the carry-overs and migrations: old settings, file copy-paste switch, PC link values (Part A) | `settingsStore.ts`, `App.tsx`, `kvmStore` |
| At start, lists, migrates and reconnects the saved phones once, and checks for updates | `App.tsx` |
| Writes `savedDevices` and `nicknames`: migration on each relist (`phone-link-changed`), and the new address after a reconnect (`phone-reconnect`) | `deviceSync.ts`, `companionEvents.ts` |
| At each session start, sets the scroll feel, the swipe and screen-off toggles, and the name the log uses (without it the serial) | `App.tsx` |
| Notices drawn inside the window: administrator window, mirror notice, received files, a session's last error | `App.tsx` |
| The first-Flex warning: after a start the user made, the window marks it as shown and sends the notice to the Transfer Bar | `lib/tauri.ts`, `flexWarning.ts` |
| Keeps what views show: sessions, phone notifications, transfer progress, the log, KVM state, and whether the Overview is visible | stores, `companionEvents.ts` |

Without the window a reconnect still happens; its new address is saved after a later reconnect or relist, and until then the phone is found by its hardware serial.

## 7. Risks

| Risk | Answer |
|---|---|
| Settings lost at the carry-over | Values validated one by one, file written before use, `localStorage` untouched, back-up of both PCs before the first test build |
| Two dialers during the change | The script's dialer is removed in the same commit in which the Rust engine starts |
| A lock held across a network call freezes the hooks | Engine state has its own lock; `state.kvm` rules stay as audited |
| Notification content in logs | Counts and ids only |
