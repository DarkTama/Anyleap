# SPEC-35 Phase 2b — Do Not Disturb over the phone link: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Every paired PC sees whether the phone is in Do Not Disturb (DND) and can turn it on and off, through the Companion.

**Architecture:** The phone reports `Dnd{on, can_set}` when it changes and on every new session. A PC sends `SetDnd`; the phone calls `setInterruptionFilter`, waits for the effect and answers with what happened. It never guesses who turned DND on: if DND is still on after the app ended its own part, the answer is `NeedsUser`. The desktop then turns it off over adb when adb is connected to that phone, and otherwise asks again with `ask_user`, which makes the phone post a notification that opens the DND settings.

**Tech Stack:** Rust (`anyleap-proto`, UniFFI 0.33), Tauri 2, React/Vitest, Kotlin.

**Spec:** `docs/specs/SPEC-35-android-companion.md` §4, design 7b, tracker Phase 2 (the DND finding). Base commit: `3e06380`. Mockup: `phase2b-mockup.html` in the handoff folder named in the brief. Approved by the maintainer on 2026-12-23, including adb as the way to end DND the user turned on, only while adb is already connected.

## Global Constraints

- All Global Constraints of `2026-12-22-spec35-phase2b-forwarding.md` apply (branch, commits, gates, D: build junction, logs, no phone or adb use), with these changes: `PHONE_PROTO_VERSION = 5`; `PHONE_PROTO_MIN` stays `1`.
- DND is an action, not a managed setting: it does not need "May manage settings".
- On means `INTERRUPTION_FILTER_PRIORITY`, the same as `cmd notification set_dnd on`. DND counts as on for any filter except `ALL`; `UNKNOWN` is not reported.
- Never create, edit or delete `AutomaticZenRule`s, never call `setNotificationPolicy`, never request a companion-device association. No new manifest permission: the platform source grants policy access to an app whose notification listener is enabled and never checks `ACCESS_NOTIFICATION_POLICY`. If a build tool insists on it, ask.
- Never offer to turn debugging on for this.
- Copy, exact:
  - Desktop card "Do Not Disturb": "On" / "Off" / "Phone is offline" / "Allow notification access in AnyLeap on the phone first."
  - After the phone was asked: "Android only lets you turn this off on the phone. We sent it a notification that opens the setting."
  - Turning on had no effect: "The phone did not turn Do Not Disturb on. Check its Do Not Disturb settings."
  - Phone notification: title "<PC name> asks to turn off Do Not Disturb", text "Android only lets you turn this one off yourself.", action "Open settings".

## Review Focus

1. **DND turned on by the user or another mode:** turning it off from the PC must not claim success while the phone is still silent. Tests in Tasks 2 and 3.
2. **adb connected but its command does not end DND:** the desktop waits for the phone's own report, then falls back to asking the user. Test in Task 2.
3. **The wrong phone:** with two phones on adb, the command goes only to the adb serial linked to this Companion. Test in Task 2.
4. **The user turns DND off by hand, or it ends on a schedule:** the PC card follows, and the request notification goes away. Test in Task 3 for the decision.
5. **The link drops during a request:** it fails at once, and nothing is retried on reconnect. Test in Task 2.

---

### Task 1: Wire contract (worker A)

**Files:** Create `crates/anyleap-proto/src/dnd.rs`. Modify `phone.rs`, `client.rs`, `notif.rs`, `lib.rs`, the export name check in `.github/workflows/android-ci.yml`; compile-only stubs in `platform/Link.kt` and exhaustive matches elsewhere.

**Interfaces — Produces:**

```rust
pub struct DndWire { pub on: bool, pub can_set: bool }            // dnd.rs, uniffi Record, Copy
// notif.rs: ActionResult gains NeedsUser (only ever sent as the answer to SetDnd)
// PhoneMsg
Dnd(DndWire),                                   // phone -> PC, encoded like DebugState
SetDnd { id: u32, on: bool, ask_user: bool },   // PC -> phone, answered by ActionResult
// PhoneLink
pub fn set_dnd_state(&self, state: DndWire);    // like set_forwarding_apps: unchanged is not resent
// LinkListener
fn on_set_dnd(&self, pc_id: String, id: u32, on: bool, ask_user: bool);
```

- [ ] **Step 1: Failing tests.** Round trip of both kinds and of `needs_user`; `v4_reader_skips_dnd_kinds`; loopback `dnd_is_sent_on_connect_and_change_only`, `set_dnd_reaches_listener`.
- [ ] **Step 2: Run** `cargo test -p anyleap-proto --features ffi --locked`. Expected: FAIL.
- [ ] **Step 3: Implement.** The stub in `Link.kt` answers `FAILED`; the desktop maps `NeedsUser` for dismiss and reply to the `Failed` text.
- [ ] **Step 4: Run** the tests, clippy and the Android gate. Expected: PASS.
- [ ] **Step 5: Commit** `feat(companion): add Do Not Disturb to the phone protocol (SPEC-35)` and push. Then report; Tasks 2 and 3 are started from there.

### Task 2: Desktop (worker A, after Task 1)

**Files:** Create `src-tauri/src/phone_link/dnd.rs`, `src/components/phone/CompanionDndCard.tsx` and its test. Modify `phone_link/{server,mod,linking,tests}.rs`, `src-tauri/src/lib.rs`, `src-tauri/src/commands.rs` (extract the adb DND call into a function used by both), `src/lib/tauri.ts`, `OverviewView.tsx`.

**Interfaces — Produces:**

```rust
#[serde(rename_all = "camelCase")]
pub struct CompanionDnd { pub on: bool, pub can_set: bool, pub connected: bool }
pub enum DndOutcome { Done, AskedOnPhone }  // serde snake_case
#[tauri::command] pub fn phone_link_dnd(app: AppHandle, serial: String) -> Option<CompanionDnd>;
#[tauri::command] pub async fn phone_link_set_dnd(app: AppHandle, serial: String, on: bool) -> Result<DndOutcome, String>;
fn adb_serial_of(&self, device_id: &str) -> Option<String>; // PhoneLink: the adb entry in state "device" linked by hw_serial, never by position
// event "phone-link-dnd", payload { deviceId }
```

Flow of `phone_link_set_dnd(on)`, written against an injected async `adb_off(serial) -> Result<(), String>` so it is testable:
1. Send `SetDnd{on, ask_user: !on && adb_serial_of(..).is_none()}`.
2. `Ok` → `Done`. `NotAllowed` → "Allow notification access in AnyLeap on the phone first." For on, `Failed` → the "did not turn on" text; for off, `Failed` → "The phone did not answer". No answer within 10 s or a lost link → the texts of 2a, so a missing answer must stay distinguishable from an answered `Failed`.
3. `NeedsUser` and adb was available → `adb_off`, then wait up to 3 s for `Dnd{on: false}` from the phone → `Done`.
4. Still on, or adb failed → `SetDnd{on: false, ask_user: true}`; `Ok` → `Done`, `NeedsUser` → `AskedOnPhone`.
5. Without adb the first request already asked: `NeedsUser` → `AskedOnPhone`.

Rules:
- The last known state stays in memory after link loss with `connected: false`; it is gone after unpair and restart, and then there is no card.
- Both commands join `SERVES_COMPANION`.
- The card sits directly above "Companion settings". The switch shows the reported state only, is disabled while offline, without `can_set`, or during a request. The "asked" line goes away when DND is reported off or after 60 s. Guard against late answers after a phone switch, as in `CompanionSettingsCard`.
- When the card is shown and connected, the adb DND switch in Quick actions is hidden, so there is one DND control. The mirror window's control bar is unchanged.

- [ ] **Step 1: Failing tests.** Loopback: `own_dnd_off_is_done`, `user_dnd_without_adb_asks_on_phone`, `user_dnd_with_adb_uses_the_linked_serial` (two adb phones), `adb_without_effect_falls_back_to_asking`, `adb_is_never_used_when_the_phone_ended_it`, `link_loss_fails_at_once`, `turning_on_without_effect_says_so`, `state_is_kept_offline_and_dropped_on_unpair`. Vitest: every state's text, the disabled rules, the asked line and its removal, late answer ignored, the Quick actions switch hidden only while the card is connected.
- [ ] **Step 2: Run.** Expected: FAIL.
- [ ] **Step 3: Implement.** Load `ui-ux-pro-max` before the card.
- [ ] **Step 4: Run all gates.** Expected: PASS.
- [ ] **Step 5: Commit** `feat(companion): show and switch the phone's Do Not Disturb from the desktop (SPEC-35)` and push.

### Task 3: Phone (worker B, after Task 1 is pushed)

**Files:** Create `platform/DoNotDisturb.kt`. Modify `platform/Link.kt`, `platform/CompanionNotificationListener.kt`, `CompanionApp.kt`, `platform/AccessGrants.kt`, `MainActivity.kt`; tests.

**Interfaces — Produces:**

```kotlin
fun dndWire(filter: Int, access: Boolean): DndWire?   // null for UNKNOWN
class DoNotDisturb(read: () -> Int, access: () -> Boolean, set: (Int) -> Unit, askUser: (pcName: String) -> Unit, settle: suspend (wantOn: Boolean) -> Boolean) {
    suspend fun request(pcName: String, on: Boolean, askUser: Boolean): ActionResult
}
```

Rules:
- `request`: no access → `NOT_ALLOWED`. Already in the wanted state → `OK` without calling `set`. Set `PRIORITY` or `ALL`, then `settle` waits up to 1500 ms for the filter to match. Matches → `OK`. On without effect → `FAILED`. Off without effect → call `askUser` only if asked to, answer `NEEDS_USER`. Any exception → `FAILED`.
- One request at a time, in its own coroutine: the link's serial queue must not wait 1500 ms.
- The state is read from `NotificationManager.currentInterruptionFilter` and sent on: listener connect and disconnect, `onInterruptionFilterChanged`, a PC coming online, and after each request. `access` is `isNotificationPolicyAccessGranted`.
- The notification: channel "Requests from your PCs", one id for all PCs (a new request replaces it), auto-cancel, times out after 30 minutes, cancelled when DND is off. The action and the tap go to `MainActivity` with an extra (`FLAG_IMMUTABLE`, explicit), which opens `android.settings.ZEN_MODE_SETTINGS` through a new `AccessGrants.openDndSettings`: on `ActivityNotFoundException` the sound settings, then the main settings. The extra is handled once, not again after a rotation, and also when the activity is already open.
- The PC name comes from the phone's own store, not from the wire.

- [ ] **Step 1: Failing tests.** `DoNotDisturbTest`: each branch of `request`, `user_dnd_is_never_reported_as_ended`, `nothing_is_posted_unless_asked`, `dndWire` for every filter constant.
- [ ] **Step 2: Run** `testDebugUnitTest`. Expected: FAIL.
- [ ] **Step 3: Implement.** Load `android-permissions-security` and `android-intent-security` first.
- [ ] **Step 4: Run** `testDebugUnitTest assembleDebug`. Expected: PASS.
- [ ] **Step 5: Commit** `feat(companion): report and switch Do Not Disturb for a paired PC (SPEC-35)` and push.

### Task 4: Tracker (coordinator)

- Tick DND as code. Add to the Phase 2b manual checklist: on and off from the PC; DND the user turned on, with and without adb; the card follows a change made on the phone; the request notification is visible while DND is on, and its tap opens a DND page on this ROM; no extra access is asked for; how DND started from the PC shows in the phone's settings, and that it can be turned off there.
- `CONTEXT.md`, SPEC-35 line 16, ADR-0009 item 1, and the tracker's Phase 5 line about removing the `adb` paths: adb may also end DND the user turned on, only while it is already connected.

## Execution

Worker A: Tasks 1 and 2. Worker B: Task 3. Model `claude-sonnet-5-5`. Skills as in the forwarding plan, plus those named in the tasks. The coordinator clears each worker's build output after review.
