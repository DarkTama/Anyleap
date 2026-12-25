# SPEC-35 Phase 2a — Notifications over the phone link: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The Companion pushes the phone's active notifications to every connected paired PC in real time, feeding the existing Notifications, Messages and vault pipeline; a PC can dismiss a notification and send an inline reply.

**Architecture:** The phone sends the full filtered active set (`Notifications` snapshot) whenever it changes and on every new connection; the desktop keeps the latest set per phone, converts it to the existing `ParsedNotificationRecord` and reuses `MessageStore::ingest`, vault ingest and the `phone-notifications` / `phone-messages-updated` events unchanged. Dismiss and reply are PC→phone requests with an id, answered by `ActionResult`. The classification rules (what counts, body text, is-messaging) live in `anyleap-proto` so they match the adb dumpsys parser and are tested on the host.

**Tech Stack:** Rust (`anyleap-proto`, quinn, serde, UniFFI 0.33), Tauri 2 desktop, React/Vitest, Kotlin/Compose app (`androidx.core` `NotificationCompat`).

**Spec:** `docs/specs/SPEC-35-android-companion.md` (§6), design `docs/superpowers/specs/2026-12-04-spec35-companion-primary-design.md`, tracker `docs/progress/SPEC-35-progress.md` (Phase 2). Base commit: `f771824` on `feat/spec35-companion`.

**Not in 2a (Phase 2b, separate plan after its mockup and an on-phone DND proof):** DND toggle over the link, notification forwarding filter, "may manage settings" switch.

## Global Constraints

- Branch: commits pushed fast-forward to `feat/spec35-companion`. No PRs, never `main`.
- Commits: conventional, scope `(companion)`, suffix `(SPEC-35)`. No third-party product or package names in repo files, comments, docs or commits.
- Gates: `npm test`, `cargo fmt --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo check`, `npm run build`. Also run `cargo test -p anyleap-proto` and, for Android, `.\android-companion\gradlew.bat -p android-companion testDebugUnitTest assembleDebug`.
- Check free space on C: is at least 6 GB before cargo or Gradle builds; stop and report if lower.
- Privacy: notification titles, texts, message bodies and reply text are never logged, printed in test output, or put in fixtures from a real phone. Logs carry ids, counts, lengths and timestamps only. Test fixtures are synthetic.
- No phone use by workers in 2a. On-device checks go to the tracker's manual checklist.
- Protocol: `PHONE_PROTO_VERSION = 3`, `PHONE_PROTO_MIN` stays `1`. New kinds are additive; older peers skip them (`read_frame_skip_unknown`).
- Caps, enforced by `anyleap-proto` on the phone side AND re-checked by the desktop on receive: at most 200 notifications per snapshot (newest kept), 25 chat lines per notification (newest kept), title 512 chars, body 4096 chars, each chat line 4096 chars, reply text 4096 chars, key 512 bytes.

## Review Focus

1. **Reconnect or desktop restart must not cause a toast storm.** The same active keys arriving again (new connection, entry serial change when adb attaches) produce no new toasts. Pinned by the snapshot-identical test in Task 2 and the existing `seenNotifKeys` seeding in `App.tsx`, which must still see the same `key` strings.
2. **adb and Companion both connected: one source, no duplicates.** While the Companion provides notifications, the adb poller does not poll notifications for that phone; vault dedupe ids match because the listener key equals the dumpsys key (`0|pkg|id|tag|uid`). Test in Task 2.
3. **Reply or dismiss against a key that is gone** (user cleared it on the phone a second earlier) answers `Gone` and the PC shows a readable error, never a hang. 10 s timeout on the desktop gives `Failed`. Tests in Tasks 3 and 5.
4. **Link drops while a reply waits:** the pending request resolves to `Failed` at once, not after the timeout. Test in Task 3.
5. **Messages survive adb attach/detach.** Companion-fed conversations are stored under the stable key `companion-<device_id>`, so `disconnect_cleanup_state(<adb serial>)` and a changing entry serial do not wipe or split them. Test in Task 2.

---

### Task 1: Wire contract and classification in `anyleap-proto` (worker A)

**Files:**
- Create: `crates/anyleap-proto/src/notif.rs`
- Modify: `crates/anyleap-proto/src/phone.rs`, `crates/anyleap-proto/src/lib.rs`, `crates/anyleap-proto/src/client.rs`

**Interfaces — Produces:**

```rust
// notif.rs (all uniffi Records/Enums behind `ffi`, serde snake_case like phone.rs)
pub struct ChatLineWire { pub sender: String, pub text: String, pub ts_ms: i64 }
pub struct NotifWire {
    pub key: String, pub package: String, pub app_label: Option<String>,
    pub title: String, pub text: String, pub posted_ms: i64,
    pub shortcut: Option<String>, pub conversation_title: Option<String>,
    pub is_group: bool, pub is_messaging: bool, pub messages: Vec<ChatLineWire>,
    pub can_reply: bool, pub clearable: bool,
}
/// Raw fields the phone reads from one notification; the phone does no filtering itself.
pub struct NotifInput {
    pub key: String, pub package: String, pub app_label: Option<String>,
    pub ongoing: bool, pub group_summary: bool, pub clearable: bool, pub can_reply: bool,
    pub title: String, pub text: String, pub big_text: String, pub sub_text: String,
    pub template: Option<String>,      // EXTRA_TEMPLATE, e.g. "android.app.Notification$MessagingStyle"
    pub category: Option<String>, pub shortcut: Option<String>,
    pub conversation_title: Option<String>, pub is_group: bool,
    pub has_messaging_user: bool, pub messages: Vec<ChatLineWire>, pub posted_ms: i64,
}
#[uniffi::export] pub fn notif_from_input(input: NotifInput) -> Option<NotifWire>;
pub fn cap_snapshot(items: Vec<NotifWire>) -> Vec<NotifWire>;   // caps from Global Constraints
pub enum ActionResult { Ok, Gone, NotAllowed, Failed }

// phone.rs: new PhoneMsg variants
Notifications { items: Vec<NotifWire> },          // phone -> PC, full active set
Dismiss { id: u32, key: String },                 // PC -> phone
Reply { id: u32, key: String, text: String },     // PC -> phone
ActionResult { id: u32, result: ActionResult },   // phone -> PC

// client.rs
impl PhoneLink {
    pub fn set_notifications(&self, items: Vec<NotifWire>);          // caps, then a watch like `overview`
    pub fn send_action_result(&self, pc_id: String, id: u32, result: ActionResult);
}
trait LinkListener {
    fn on_dismiss(&self, pc_id: String, id: u32, key: String);
    fn on_reply(&self, pc_id: String, id: u32, key: String, text: String);
}
```

`notif_from_input` mirrors `flush` in `src-tauri/src/phone_files.rs:611-672` exactly:
- `None` if ongoing, group summary, empty key or package, or title, body and messages are all empty.
- The body is the first non-empty of `big_text`, `text` and `sub_text`.
- `is_messaging = template ends with "MessagingStyle" || !messages.is_empty() || has_messaging_user || conversation_title.is_some() || (category == "msg" && shortcut.is_some() && !non_messaging_template)`. Here `non_messaging_template` means the template is set and does not end with `MessagingStyle`.

- [ ] **Step 1: Failing tests in `notif.rs`**
  - `ongoing_and_summary_are_dropped`
  - `body_prefers_big_text_then_text_then_sub_text`
  - `messaging_by_template_messages_user_or_conversation_title`
  - `category_msg_with_shortcut_counts_only_without_other_template`: `"android.app.Notification$BigTextStyle"` → false; no template → true.
  - `snapshot_caps_keep_newest`: 250 items → 200, highest `posted_ms` kept; a 30-line notification keeps the newest 25 lines; a 5000-char body → 4096 chars, cut on a char boundary.
- [ ] **Step 1b: Failing tests in `phone.rs` tests.** Round-trip each new `PhoneMsg` variant through `write_frame`/`read_frame_skip_unknown`. Add `v2_reader_skips_notifications`: a frame of kind `notifications` read as a type without that variant is skipped, the next frame is read.
- [ ] **Step 2: Run `cargo test -p anyleap-proto`.** Expected: FAIL (types missing).
- [ ] **Step 3: Implement.**
  - Bump `PHONE_PROTO_VERSION` to 3.
  - In `client.rs` `feed`, add a `notifications: watch::Sender<Option<Vec<NotifWire>>>` to the outbox. Mark it changed on each new session, exactly like `overview`, so every new connection gets the current set.
  - In `keep_linked`'s read loop, route `Dismiss` and `Reply` to the listener.
  - `send_action_result` writes to that PC's current session if one exists; otherwise it drops the result.
- [ ] **Step 4: Run `cargo test -p anyleap-proto` and `cargo clippy -p anyleap-proto --all-targets --features ffi -- -D warnings`.** Expected: PASS.
- [ ] **Step 5: Commit** `feat(companion): add notification snapshot, dismiss and reply to the phone protocol (SPEC-35)` and push.

### Task 2: Desktop ingest of Companion notifications (worker A, after Task 1)

**Files:**
- Create: `src-tauri/src/phone_link/notifs.rs`
- Modify: `src-tauri/src/phone_link/server.rs` (new `ServerEvent` variants), `src-tauri/src/phone_link/mod.rs` (`PhoneLive.notifs`, `on_event`, disconnect), `src-tauri/src/phone_hub/poller.rs:446-458` (gate), `src-tauri/src/phone_hub/messages.rs` (key mapping), `src-tauri/src/phone_hub/vault.rs` (rekey), `src-tauri/src/phone_link/tests.rs`

**Interfaces:**
- Consumes: Task 1 `NotifWire`, `PhoneMsg::Notifications`, `cap_snapshot`.
- Produces:

```rust
// server.rs
ServerEvent::Notifications { device_id: String, items: Vec<NotifWire> }
ServerEvent::ActionResult { device_id: String, id: u32, result: ActionResult }
// notifs.rs
pub(crate) fn to_records(items: &[NotifWire]) -> Vec<ParsedNotificationRecord>; // posted_unix = posted_ms / 1000
// mod.rs (PhoneLink)
pub(crate) fn connected_device_for(&self, serial: &str) -> Option<String>; // extracted from companion_overview's lookup, reused by it
pub fn provides_notifications(&self, serial: &str) -> bool;                 // connected && a snapshot arrived
pub(crate) fn message_key_for(&self, serial: &str) -> Option<String>;      // Some("companion-<device_id>") when provided
// free fns for Tauri callers, like `companion_overview(app, serial)`
pub(crate) fn provides_notifications(app: &AppHandle, serial: &str) -> bool;
pub(crate) fn message_key_for(app: &AppHandle, serial: &str) -> Option<String>;
// vault.rs
impl VaultStore { pub fn rekey_device(&mut self, from: &str, to: &str) -> Result<usize, String>; }
```

Behaviour on `ServerEvent::Notifications`:
1. Store the items in `PhoneLive.notifs` (`Option<Vec<NotifWire>>`; `None` until the first snapshot).
2. Use the identity `record.hw_serial`, or `companion-<device_id>` when the phone is not linked yet.
3. Use the event serial `entry_serial(device_id)`.
4. Call `MessageStore::ingest` under the stable key `companion-<device_id>`.
5. Call `vault::ingest_notifications_into_vault(app, state, identity, items)`.
6. Emit `phone-notifications` with the event serial and the full list: `PhoneHubNotification`, `app_label` taken from the wire when set, otherwise from the desktop label cache `resolve_app_label_for_identity`.
7. Emit `phone-messages-updated` for each changed conversation.

The emit-and-ingest tail of `poll_notifications_once` (poller.rs ~370-400) moves into one shared function that both paths call. Do not copy it.

On link loss:
- set `PhoneLive.notifs = None`;
- emit `phone-notifications` with an empty list for that serial;
- keep the conversations, which are cleared only on unpair.

Vault rekey: when a phone's `hw_serial` is first recorded (auto-link or `answer_link`), call `rekey_device("companion-<device_id>", hw_serial)` so pre-link history joins the phone's history.

- [ ] **Step 1: Failing tests.**
  - In `notifs.rs`, `to_records_matches_dumpsys_shape`: a synthetic messaging `NotifWire` gives the same `ParsedNotificationRecord` that `parse_dumpsys_notifications_rich` gives for the equivalent synthetic dumpsys text. Build the dumpsys sample like the one in `probe_parity_rule_self_check`.
  - In `tests.rs` (loopback harness):
    - `snapshot_is_stored_and_replaced`
    - `same_snapshot_on_reconnect_keeps_keys` (identical key strings after reconnect)
    - `link_loss_clears_snapshot_and_provides_is_false`
    - `provides_notifications_resolves_adb_and_hw_serial_aliases`
  - In `messages.rs`, `companion_conversations_survive_adb_cleanup`: ingest under `companion-x`, run `disconnect_cleanup_state(state, "adb-serial")`, conversations still there.
  - In `vault.rs`, `rekey_device_moves_entries_and_dedupe_stays_unique`.
  - Cap re-check: a snapshot of 250 items from the wire is cut to 200 before ingest.
- [ ] **Step 2: Run** `cargo test --manifest-path src-tauri/Cargo.toml phone_link notifs messages vault`. Expected: FAIL.
- [ ] **Step 3: Implement.**
  - In `run_poller_loop`, set `watch_notif = watch_notif && !crate::phone_link::provides_notifications(&app, &serial)` next to the overview gate at poller.rs:446.
  - In `phone_get_conversations` and `phone_mark_conversation_read`, map the serial through `message_key_for` when it is `Some`.
- [ ] **Step 4: Run the same tests plus all five gates.** Expected: PASS.
- [ ] **Step 5: Commit** `feat(companion): feed Companion notifications into Notifications, Messages and history (SPEC-35)` and push.

### Task 3: Desktop dismiss and reply (worker A, after Task 2; UI only after the mockup is approved)

**Files:**
- Modify: `src-tauri/src/phone_link/notifs.rs`, `src-tauri/src/phone_link/mod.rs` (pending map), `src-tauri/src/lib.rs` (register commands), `src-tauri/src/phone_hub/poller.rs` (`PhoneHubNotification.dismissable`), `src-tauri/src/phone_hub/messages.rs` (`Conversation.can_reply`, local echo), `src/lib/tauri.ts`, `src/services/phoneHubService.ts` types, `src/components/phone/NotificationsView.tsx`, `src/components/phone/MessagesView.tsx`, and tests next to each.

**Interfaces:**
- Consumes: Task 1 `PhoneMsg::{Dismiss, Reply}`, `ActionResult`; Task 2 `connected_device_for`, `message_key_for`, `PhoneLive.notifs`.
- Produces:

```rust
#[tauri::command] pub async fn phone_link_dismiss(app: AppHandle, serial: String, key: String) -> Result<(), String>;
#[tauri::command] pub async fn phone_link_reply(app: AppHandle, serial: String, conversation_key: String, text: String) -> Result<(), String>;
pub(crate) fn conversation_key(rec: &ParsedNotificationRecord) -> String; // extracted from MessageStore::ingest, used by both
// PhoneHubNotification gains `dismissable: bool` (adb path: false). Conversation gains `can_reply: bool`.
```

```ts
export const phoneLinkDismiss = (serial: string, key: string) => invoke<void>("phone_link_dismiss", { serial, key });
export const phoneLinkReply = (serial: string, conversationKey: string, text: string) => invoke<void>("phone_link_reply", { serial, conversationKey, text });
```

Rules:
- Request ids come from a per-`PhoneLink` `AtomicU32`. Pending requests live in `HashMap<u32, oneshot::Sender<ActionResult>>`.
- When the phone's link drops, every pending request of that phone resolves to `Failed`. Otherwise the wait ends after 10 s with `Failed`.
- Error strings:
  - `Gone` → "This notification is no longer on the phone".
  - `NotAllowed` → "The phone did not allow this action".
  - `Failed` or timeout → "The phone did not answer".
  - Phone not connected → "The phone is not connected".
- Reply picks the newest notification in `PhoneLive.notifs` with `can_reply` whose `conversation_key` equals the argument.
  - None found → "This conversation cannot be answered from the PC right now".
  - The text is trimmed; reject an empty text; enforce the 4096-char cap before sending.
- On `Ok` for a reply:
  - Append `ChatMessage { sender: "You", text, timestamp_ms: now, local_echo: true }` and emit `phone-messages-updated`.
  - In `ingest`, drop an incoming line equal in text to a `local_echo` line within ±120 s, and turn that echo into a normal line. The app's own update of the notification then does not duplicate it.
  - `local_echo` is `#[serde(skip)]`.
- `can_reply` is computed in `phone_get_conversations` from `PhoneLive.notifs`. `dismissable` equals the wire `clearable` for Companion items.
- Copy for a Companion phone in `MessagesView`:
  - The "Read-only — replies need the phone." footer becomes the composer when `canReply`. Otherwise it reads "This chat cannot be answered from the PC right now."
  - The memory note reads "Kept in memory until AnyLeap closes or the phone is unpaired."
  - For adb-only phones the copy is unchanged.
- UI: build the controls exactly as in the approved mockup (https://claude.ai/artifact/1G6NqS5vf2fd2PCJNMbSN2, local `handoff-spec35-2026-12-04/phase2a-mockup.html`) (dismiss icon button on a Companion notification, reply composer at the bottom of a conversation). Errors use the existing toast pattern from `OverviewView.tsx`. The controls do not render when `dismissable`/`canReply` is false.

- [ ] **Step 1: Failing tests.**
  - Rust (loopback):
    - `dismiss_round_trip_ok`
    - `dismiss_unknown_key_is_gone` (phone side answers `Gone`)
    - `reply_times_out_as_failed`: use a paused tokio clock or an injectable timeout.
    - `pending_fails_at_once_on_link_loss`
    - `reply_without_replyable_notification_errors`
    - `reply_rejects_empty_and_caps_text`
  - Rust in `messages.rs`:
    - `local_echo_merges_with_app_update`
    - `echo_does_not_swallow_a_different_text`
  - Vitest:
    - `NotificationsView` shows the dismiss button only for `dismissable` items, and calls `phoneLinkDismiss` with serial and key.
    - `MessagesView` shows the composer only when `canReply`, calls `phoneLinkReply`, and shows the error toast on rejection.
- [ ] **Step 2: Run the tests.** Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run all five gates.** Expected: PASS.
- [ ] **Step 5: Commit** `feat(companion): dismiss notifications and reply to chats from the PC (SPEC-35)` and push.

### Task 4: Companion pushes notifications (worker B, after Task 1)

**Files:**
- Create: `android-companion/app/src/main/java/dev/anyleap/companion/platform/NotificationReader.kt`
- Modify: `platform/CompanionNotificationListener.kt`, `platform/LinkService.kt` or wherever `PhoneLink` is held (`platform/Link.kt`), `app/src/main/AndroidManifest.xml` (`<queries>`), and tests under `app/src/test/`.

**Interfaces:**
- Consumes: Task 1 `NotifInput`, `notifFromInput`, `PhoneLink.setNotifications`.
- Produces: `fun readNotification(sbn: StatusBarNotification, labelOf: (String) -> String?): NotifInput` and `CompanionNotificationListener.instance` (a `@Volatile` companion reference, set in `onListenerConnected`, cleared in `onListenerDisconnected`). Task 5 uses it.

Rules:
- Extraction:
  - `EXTRA_TITLE`, `EXTRA_TEXT`, `EXTRA_BIG_TEXT`, `EXTRA_SUB_TEXT` and `EXTRA_TEMPLATE` via `getCharSequence`/`getString`, then `.toString()`.
  - `category`, `shortcutId`, `FLAG_ONGOING_EVENT` and `FLAG_GROUP_SUMMARY`.
  - `isClearable`, `key`, `postTime`.
  - Messaging data via `NotificationCompat.MessagingStyle.extractMessagingStyleFromNotification`: messages with sender name (or the conversation title for a null person), `conversationTitle`, `isGroupConversation`, `has_messaging_user` = style found.
  - `can_reply`: there is an action with a `RemoteInput` that allows free-form input and is not `SEMANTIC_ACTION_CONTEXTUAL_SUGGESTION`.
- Labels: from `PackageManager.getApplicationLabel`, cached per package; `null` when the package is not visible. Add `<queries><intent><action android:name="android.intent.action.MAIN"/><category android:name="android.intent.category.LAUNCHER"/></intent></queries>` and no other visibility permission.
- The Companion's own package is never forwarded.
- Snapshot: in `onListenerConnected`, `onNotificationPosted` and `onNotificationRemoved`, rebuild the list from `activeNotifications`. Map it through `notifFromInput`, drop the `null`s, call `setNotifications`. When the listener disconnects, call `setNotifications(emptyList())`.
- Logging: keep the existing id/time-only lines; add only `snapshot count=<n>`.

- [ ] **Step 1: Failing unit test** `NotificationReaderTest`, with Robolectric if the module already has it. Otherwise test the pure pieces:
  - `replyActionIndex(actions)`: picks the free-form `RemoteInput` action and skips contextual suggestions.
  - `labelCache` returns a cached value without a second lookup.
- [ ] **Step 2: Run** `gradlew -p android-companion testDebugUnitTest`. Expected: FAIL.
- [ ] **Step 3: Implement.** Load `android-permissions-security` before editing the manifest.
- [ ] **Step 4: Run** `testDebugUnitTest assembleDebug`. Expected: PASS. Report the APK size.
- [ ] **Step 5: Commit** `feat(companion): push the phone's active notifications to paired PCs (SPEC-35)` and push.

### Task 5: Companion handles dismiss and reply (worker B, after Task 4)

**Files:**
- Create: `android-companion/app/src/main/java/dev/anyleap/companion/platform/NotificationActions.kt`
- Modify: the `LinkListener` implementation (`platform/Link.kt` / `LinkService.kt`), tests.

**Interfaces:**
- Consumes: Task 1 `LinkListener.onDismiss/onReply`, `PhoneLink.sendActionResult`, `ActionResult`; Task 4 `CompanionNotificationListener.instance`.
- Produces: `fun dismiss(key: String): ActionResult`, `fun reply(context: Context, key: String, text: String): ActionResult`.

Rules:
- Act only on a key present in `instance.activeNotifications`; otherwise answer `Gone`. With no listener bound, answer `Failed`.
- Dismiss only `isClearable` notifications; otherwise answer `NotAllowed`. Use `cancelNotification(key)`.
- Reply:
  1. Find the action as in Task 4.
  2. Put the text under every free-form `RemoteInput.resultKey` with `RemoteInput.addResultsToIntent`.
  3. Call `RemoteInput.setResultsSource(intent, RemoteInput.SOURCE_FREE_FORM_INPUT)`.
  4. Call `actionIntent.send(context, 0, intent)`.
  - `CanceledException` → `Failed`; no reply action → `NotAllowed`.
- Run the action off the binder/callback thread and answer with `sendActionResult(pcId, id, result)`.
- Never log the text or the key's tag part; log `action=<dismiss|reply> id=<n> result=<r>`.
- Load `android-intent-security`. The PendingIntent belongs to another app and is sent as-is with only the `RemoteInput` results added. No component or extras from the PC reach an Intent.

- [ ] **Step 1: Failing unit tests** for the pure decision `decide(active: Boolean, clearable: Boolean, hasReply: Boolean, kind): ActionResult?` covering Gone, NotAllowed and proceed.
- [ ] **Step 2: Run.** Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `testDebugUnitTest assembleDebug`. Expected: PASS.
- [ ] **Step 5: Commit** `feat(companion): dismiss and reply to notifications on request from a paired PC (SPEC-35)` and push.

### Task 6: Tracker and manual checklist (coordinator)

- Tick the Phase 2 items for push, Messages, inline reply and two-way dismiss in `docs/progress/SPEC-35-progress.md`.
- Add to the manual on-device checklist:
  - a new notification appears on the PC within 2 s with the screen on, and within 2 s with the screen off;
  - clearing on the phone removes it on the PC;
  - dismiss from the PC removes it on the phone;
  - a reply from the PC arrives in the chat app and the chat shows it once;
  - labels show for chat and money apps;
  - no adb notification polling while the Companion is connected;
  - history is not duplicated with adb also connected.

## Execution

- Worker A: Tasks 1, 2 and 3, in that order; Task 3's UI part only after Tama approves the mockup.
- Worker B: Tasks 4 and 5, after Task 1 is pushed.
- Both use model `claude-sonnet-5-5`.
- Required Skill calls (checked by the coordinator in transcripts):
  - all workers: `executing-plans`, `anyleap-android`, `test-driven-development`, `verification-before-completion`;
  - worker B also: `android-permissions-security` (Task 4) and `android-intent-security` (Task 5);
  - worker A also: `frontend-design` or `ui-ux-pro-max` for the Task 3 UI.
