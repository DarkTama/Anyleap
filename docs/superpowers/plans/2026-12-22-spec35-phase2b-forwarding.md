# SPEC-35 Phase 2b — Forwarding filter and manage switch: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The phone's user chooses which apps' notifications reach their PCs, and a PC the user allows ("May manage settings") can change that list.

**Architecture:** The phone owns one blocked-packages set and one manage flag per PC. It filters before `set_notifications`, and sends each PC the app list (`ForwardingApps`) and that PC's own right (`Access`). A PC asks for a change with `SetForwarding`, answered by the existing `ActionResult`; the phone checks the right when it carries the request out. The desktop shows a "Companion settings" card and applies the last known list to the adb notification path too.

**Tech Stack:** Rust (`anyleap-proto`, quinn, serde, UniFFI 0.33), Tauri 2, React/Vitest, Kotlin/Compose.

**Spec:** `docs/specs/SPEC-35-android-companion.md` §4.2, design `docs/superpowers/specs/2026-12-04-spec35-companion-primary-design.md` (7a, 7b), tracker Phase 2. Base commit: `cfb7ccf`. Mockup: `phase2b-mockup.html` in the handoff folder named in the brief.

**Not in this plan:** the DND toggle. It waits for an on-phone proof: Android documents that apps targeting SDK 35+ only control their own rule. Do not add DND code, permission or UI, even though the mockup draws it.

## Global Constraints

- Push fast-forward to `feat/spec35-companion`. No PRs, never `main`. Conventional commits, scope `(companion)`, suffix `(SPEC-35)`. No third-party product or package names in repo files or commits.
- Gates: `npm test`, `cargo fmt --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo check`, `npm run build`, `cargo test -p anyleap-proto`; Android: `.\android-companion\gradlew.bat -p android-companion testDebugUnitTest assembleDebug`.
- Build output lives on D:. `target` in the worktree is a junction. Before the first build check `(Get-Item target).LinkType` is `Junction`; stop and report if not. Never run `cargo clean` or delete `target` itself. Do not set `CARGO_TARGET_DIR`. Stop if C: is under 3 GB or D: under 15 GB free.
- Logs carry ids, counts and results only: no titles, texts, package names or app names. Fixtures are synthetic.
- No phone use by workers.
- Protocol: `PHONE_PROTO_VERSION = 4`, `PHONE_PROTO_MIN` stays `1`; new kinds are additive.
- Caps, applied by the sender and re-checked by the receiver: 1000 apps, package 256 bytes (longer: entry dropped), label 128 chars.
- Default: every app is forwarded until it is turned off. New apps are forwarded. "May manage settings" is off by default, and off again after unpair and re-pair.
- Copy, exact:
  - Phone Home: "May manage settings" / "Lets this PC change AnyLeap settings on this phone."; card "Notifications sent to PCs" with "All apps" or "All apps except N".
  - Phone app screen: title "Sent to PCs"; "Apps you turn off stay on this phone. This applies to all your PCs."; "Money on your PCs only records apps that are sent."; search "Search apps"; empty "No app matches."
  - Desktop card: title "Companion settings"; subtitle "Managed on the phone", or "Changes apply on the phone, for all PCs.", or offline "Phone is offline. Showing the last known settings."; row "Notifications sent to PCs"; button "View apps" / "Change" / "Hide apps"; read-only values "Sent to PCs" / "Stays on phone".
  - Desktop, under an app that is off and has an enabled Money source on this PC: "Money does not record new transactions from this app while it is off."

## Review Focus

1. **The right is revoked while a request is in flight:** the phone checks the stored flag when it runs the request and answers `NotAllowed`. Test in Task 3.
2. **A blocked app must not leak by another road:** dismiss or reply with its key answers `Gone` (Task 3), and adb notification polling after a Companion link loss or a desktop restart drops it (Task 2).
3. **A blocked list that cannot be read must not silently forward everything:** nothing is sent and the phone says so. Test in Task 3.
4. **One PC's right must not reach another PC:** `Access` is per session. Test in Task 1.
5. **Turning an app off clears it from the PC now,** including when it leaves an empty set; saved history stays. Tests in Tasks 2 and 3.

---

### Task 1: Wire contract (worker A)

**Files:** Create `crates/anyleap-proto/src/settings.rs`. Modify `phone.rs`, `client.rs`, `lib.rs` in the same crate, and the export name check in `.github/workflows/android-ci.yml`.

**Interfaces — Produces:**

```rust
// settings.rs (uniffi Record behind `ffi`)
pub struct ForwardingAppWire { pub package: String, pub label: String, pub forwarded: bool }
pub fn cap_apps(apps: Vec<ForwardingAppWire>) -> Vec<ForwardingAppWire>; // when over the cap, entries with forwarded == false are kept first
// phone.rs, PhoneMsg
ForwardingApps { apps: Vec<ForwardingAppWire> },              // phone -> PC, full list
Access { can_manage: bool },                                  // phone -> PC, this PC's own right
SetForwarding { id: u32, package: String, forwarded: bool },  // PC -> phone, answered by ActionResult
// client.rs, PhoneLink
pub fn set_forwarding_apps(&self, apps: Vec<ForwardingAppWire>); // like set_notifications: capped, unchanged is not resent
pub fn set_managers(&self, pc_ids: Vec<String>);                 // the PCs that may manage
// LinkListener
fn on_set_forwarding(&self, pc_id: String, id: u32, package: String, forwarded: bool);
```

Both setters use outbox watches sent on every new session. `feed` turns the managers watch into `Access { can_manage: managers.contains(&pc_id) }` and skips it when this session was already told the same value. Before the first `set_managers` call nothing is sent. A `SetForwarding` whose package is over 256 bytes is answered `NotAllowed` without calling the listener.

- [ ] **Step 1: Failing tests.** `settings.rs`: `cap_keeps_blocked_apps_first` (1200 apps, 5 blocked at the end → 1000 with all 5), `long_package_is_dropped`, `label_is_cut_on_a_char_boundary`. `phone.rs`: round trip of the three kinds; `v3_reader_skips_settings_kinds`. `client.rs` loopback: `access_is_per_pc` (two PCs, one manager → true and false), `access_change_reaches_only_the_changed_pc`, `apps_and_access_are_resent_on_reconnect`, `set_forwarding_reaches_listener`.
- [ ] **Step 2: Run** `cargo test -p anyleap-proto --features ffi --locked`. Expected: FAIL.
- [ ] **Step 3: Implement.** For compilation only, add a no-op `onSetForwarding` override in `platform/Link.kt` that answers `NOT_ALLOWED`; Task 3 replaces it.
- [ ] **Step 4: Run** the same tests, clippy, and the Android gate. Expected: PASS.
- [ ] **Step 5: Commit** `feat(companion): add the forwarding list and manage right to the phone protocol (SPEC-35)` and push.

### Task 2: Desktop card and adb-path filter (worker A, after Task 1)

**Files:** Modify `src-tauri/src/phone_files.rs` (the direct notification listing, ~line 1141). Create `src-tauri/src/phone_link/settings.rs`, `src/components/phone/CompanionSettingsCard.tsx` and its test. Modify `phone_link/server.rs`, `mod.rs`, `store.rs`, `notifs.rs`, `tests.rs`, `phone_hub/poller.rs`, `src-tauri/src/lib.rs`, `src/lib/tauri.ts`, `src/components/phone/OverviewView.tsx`.

**Interfaces — Consumes:** Task 1. **Produces:**

```rust
// store.rs: the last known list per device_id, in its own file `phone_link/forwarding.json`
// (not in PairedPhone, which is also sent to the UI). Survives link loss and restart; deleted on unpair.
// settings.rs
#[serde(rename_all = "camelCase")]
pub struct CompanionSettings { pub apps: Vec<ForwardingAppWire>, pub can_manage: bool, pub connected: bool }
#[tauri::command] pub fn phone_link_settings(app: AppHandle, serial: String) -> Option<CompanionSettings>; // None: not a paired phone, or no list yet
#[tauri::command] pub async fn phone_link_set_forwarding(app: AppHandle, serial: String, package: String, forwarded: bool) -> Result<(), String>;
pub(crate) fn blocked_packages(app: &AppHandle, serial: &str) -> HashSet<String>;
// event "phone-link-settings", payload { deviceId }
```

Rules:
- `can_manage` lives in `PhoneLive` and is false until told and after link loss.
- `phone_link_set_forwarding` goes through `ask`. Nothing is stored optimistically: the phone's new `ForwardingApps` updates the list.
- Error text for this command: `NotAllowed` → "Turn on May manage settings for this PC on the phone first"; `Gone` → "This app is no longer on the phone"; the others as in 2a.
- `phone_link_settings` and `blocked_packages` must resolve every alias of the phone (Companion serial, adb serial, `hw_serial`) also while the Companion is offline; `connected_device_for` alone is not enough.
- Two adb roads read notifications: `poll_notifications_once` (before `publish_notifications`) and the direct listing in `phone_files.rs` (~line 1141, after `parse_dumpsys_notifications`). Both drop blocked packages through the one helper `drop_blocked`. A phone that is not paired is unaffected.
- Conversations already in Messages stay until AnyLeap closes, like saved history; they can no longer be answered.
- When an app is turned on again, notifications that were posted while it was off count as new and may raise a toast once. Those the PC had already shown must not: the seen keys in `App.tsx` stay as they are.
- Card: in `OverviewView` below the status cards, for any serial where `phone_link_settings` is not `None`. Read-only shows text, not disabled switches. Disable a switch while its request runs; show failures as the inline alert `OverviewView` already uses. Reload on `phone-link-settings` and on link status changes. Money line: from `notificationStorage` per-app `moneySources`. With more than 8 apps show a search box.

- [ ] **Step 1: Failing tests.** Loopback: `settings_arrive_and_survive_link_loss` (list stays, `can_manage` false), `settings_survive_restart`, `unpair_deletes_the_stored_list`, `conversations_of_a_blocked_app_stay_but_cannot_be_answered`, `set_forwarding_ok_and_not_allowed`, `blocked_packages_resolves_adb_alias_while_offline`, `empty_snapshot_clears_notifications`. Poller: `adb_records_of_blocked_apps_are_dropped` on the pure helper `drop_blocked`, and the same for the direct listing. Vitest: read-only text without switches; editable switches call the command with serial, package and value; offline state; alert on rejection; Money line only for an app that is off with an enabled source; no card when the command returns null.
- [ ] **Step 2: Run them.** Expected: FAIL.
- [ ] **Step 3: Implement.** Load `ui-ux-pro-max` before the card.
- [ ] **Step 4: Run all gates.** Expected: PASS.
- [ ] **Step 5: Commit** `feat(companion): show and change the phone's forwarding list on the desktop (SPEC-35)` and push.

### Task 3: Filter, right and requests on the phone (worker B, after Task 1)

**Files:** Create `data/ForwardingStore.kt`, `platform/InstalledApps.kt`. Modify `data/PairedPcStore.kt`, `platform/Link.kt`, `platform/CompanionNotificationListener.kt`, `platform/NotificationActions.kt`, `CompanionApp.kt`; tests.

**Interfaces — Consumes:** Task 1. **Produces:**

```kotlin
data class PairedPc(/* existing */ val mayManage: Boolean = false) // JSON key "mayManage", optBoolean
class ForwardingStore(file: File) {                    // blocked.json, AtomicFile
    val blocked: StateFlow<Set<String>?>               // null: the file exists but cannot be read
    fun isForwarded(packageName: String): Boolean      // false for everything while null
    fun set(packageName: String, forwarded: Boolean)   // no-op while null
    fun reset()                                        // back to forwarding everything
}
fun appList(launcher: List<Pair<String, String>>, seen: Map<String, String?>, blocked: Set<String>, self: String): List<ForwardingAppWire>
fun decideForwarding(mayManage: Boolean, known: Boolean, readable: Boolean): ActionResult? // null: go ahead
suspend fun Link.setMayManage(pcId: String, on: Boolean) // under pcSet, then set_managers
```

Rules:
- `appList` is launcher apps, apps with an active notification, and blocked packages, without this app; sorted by label ignoring case; a missing label falls back to the package name.
- Refresh and send the list when a PC comes online, when the app screen opens, when `blocked` changes, and when a notification arrives from a package that is not in the last list. Not on every notification.
- `forwardable()` drops blocked packages. A change of `blocked` triggers a new snapshot at once.
- `act()` treats a blocked package's key like an unknown key (`GONE`).
- `onSetForwarding`: read `mayManage` from the store when the request runs, inside the serial queue. Not allowed → `NOT_ALLOWED`; a package not in the last list → `GONE`; unreadable store → `FAILED`; otherwise store, then `OK`.
- While the store cannot be read, the ongoing service notification says "Nothing is sent. Open AnyLeap to fix it."
- `set_managers` is called on every change of the PC store, and before `set_pcs` at start, so a new session never misses its right.

- [ ] **Step 1: Failing tests.** `ForwardingStoreTest`: default forwards all; persists; `corrupt_file_forwards_nothing_and_says_so`; reset. `PairedPcStoreTest`: old JSON without the key reads false; round trip; re-pair resets to false. `InstalledAppsTest`: union, self excluded, label fallback, sort. `NotificationActionsTest`: `decideForwarding` for each outcome; blocked key is `GONE`.
- [ ] **Step 2: Run** `testDebugUnitTest`. Expected: FAIL.
- [ ] **Step 3: Implement.** Load `android-permissions-security` first. No new permission is needed; the existing `<queries>` covers launcher apps.
- [ ] **Step 4: Run** `testDebugUnitTest assembleDebug`. Expected: PASS.
- [ ] **Step 5: Commit** `feat(companion): filter forwarded apps on the phone and honour the manage right (SPEC-35)` and push.

### Task 4: Phone screens (worker B, after Task 3)

**Files:** Create `ui/apps/ForwardedAppsScreen.kt`, `ui/apps/ForwardedAppsModel.kt`. Modify `ui/Screen.kt`, `ui/home/HomeScreen.kt`, `MainActivity.kt`; tests.

**Interfaces — Consumes:** Task 3. **Produces:** `Screen.Apps`; `fun forwardingSummary(blocked: Set<String>?, listed: List<ForwardingAppWire>): String`; `fun matching(apps: List<ForwardingAppWire>, query: String): List<ForwardingAppWire>`.

Rules:
- Manage switch in every `PcCard`, usable while the PC is offline. The "Notifications sent to PCs" card is below the PCs and opens `Screen.Apps`; system Back returns Home. Layout as in the mockup, without its DND parts.
- Unreadable store: the summary reads "Nothing is sent. Your choices could not be read." and the app screen shows that text with a "Send all apps again" button calling `reset()`.
- Whole rows are toggleable, with the app label as the switch's accessible name. Insets as on the other screens.

- [ ] **Step 1: Failing tests.** `forwardingSummary`: "All apps", "All apps except 2", unreadable; `matching`: ignores case, trims, matches label only; `ScreenTest`: `settle(Screen.Apps, false)` returns `Screen.Pair`.
- [ ] **Step 2: Run.** Expected: FAIL.
- [ ] **Step 3: Implement.** Load `edge-to-edge` and `ui-ux-pro-max`.
- [ ] **Step 4: Run** `testDebugUnitTest assembleDebug`. Expected: PASS.
- [ ] **Step 5: Commit** `feat(companion): choose forwarded apps and which PC may manage settings (SPEC-35)` and push.

### Task 5: Tracker (coordinator)

- Tick the filter and the manage switch as "code", and add a Phase 2b manual checklist: app off clears it from the PC and stays off after both restart; adb attached with the Companion stopped shows no blocked app; switch off makes the desktop card read-only at once; a change from an allowed PC shows on the phone and on a second PC.
- Update `CONTEXT.md` with "Forwarding filter".

## Execution

- Worker A: Tasks 1 and 2. Worker B: Tasks 3 and 4, after Task 1 is pushed. Model `claude-sonnet-5-5`.
- Skill calls checked in transcripts: `executing-plans`, `anyleap-android`, `test-driven-development`, `verification-before-completion`, plus those named in the tasks.
- The coordinator clears each worker's build output once its work is reviewed.
