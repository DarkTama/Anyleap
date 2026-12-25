# SPEC-35 Phase 3: Money on the phone — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: `executing-plans`. Load `anyleap-android` first. Steps use checkbox (`- [ ]`) syntax.

**Goal:** The phone captures Money 24/7, keeps the full encrypted history, shows the dashboard, and brings every paired PC up to date whenever it connects.

**Architecture:** The Money engine moves out of `src-tauri` into `crates/anyleap-proto`, so phone and PC run the same code. On the phone a Rust `MoneyBook` owns records, rules and the change counter; Kotlin feeds it notifications and stores its bytes sealed with a Keystore key. A PC asks for everything after its last stored `seq`, and that request is also its acknowledgement.

**Tech Stack:** Rust (`serde_json`, `regex`, `sha2`, UniFFI 0.33), Kotlin/Compose, Tauri 2, React.

**Spec:** `docs/specs/SPEC-35-android-companion.md` §4.1–4.3, `docs/specs/SPEC-33-notifications-and-money.md`, design `docs/superpowers/specs/2026-12-04-spec35-companion-primary-design.md` items 7–7d.

## Global Constraints

- Only configured financial apps are captured. A notification that is not a transaction is never stored on the phone.
- The phone holds the full history and is the source of truth. The PC's existing history is kept, never deleted by a sync, and never doubled.
- No notification text, counterparty, card number or amount in logs, test output or reports. Tests use made-up apps and amounts.
- At rest on the phone: AES-GCM with an Android Keystore key. No backup (already off). At rest on the PC: DPAPI.
- Source edits from a PC need "may manage settings". Reading and correcting do not.
- Never sum different currencies.
- `PHONE_PROTO_VERSION` becomes 6; `PHONE_PROTO_MIN` stays 1; an older peer keeps working without Money sync.
- Retention stays 1 year / 2 years / forever, default 1 year, set on the phone; a PC keeps its own setting for its copy.

## Decisions (taken by the coordinator, open to the maintainer's change)

1. **One request does both cursors.** `MoneySince { epoch, seq }` means "I have durably stored everything up to `seq`". There is no separate ack message, so the two can never disagree.
2. **Every change gets a new `seq`,** also when pairing or a correction changes an old record. A PC therefore only needs the newest version of each record.
3. **`epoch`** is a random id made with the phone's book. After a reinstall it differs; the PC then asks from 0 and keeps its old rows.
4. **One row per notification.** `id` hashes the device serial (`make_stable_record_id`), so the phone's row and an older PC row of the same notification have different ids. They are twins when, after renaming the phone's `companion-<device id>` prefix to the hardware serial, their `dedupe_id` is equal. On a twin the PC:
   - adopts the phone's row and `id`, and rewrites every `transfer_pair_id`, `linked_tx_id` and `linked_liability_event_id` that pointed to the old id;
   - turns a manual correction on the old row (`manual_classification`, `manual_category`, `manual_locked` with its link) into a pending correction for the phone. **A maintainer's edit is never dropped without a trace;**
   - moves the nickname of the old `sub_account` to the new one.
   `CorrectMoney` always carries phone ids.
   **Time in the identity.** The two roads read different times today: `adb` takes the notification's own `when=` (falling back to `mCreationTimeMs`), the Companion sends `sbn.postTime`. The identity therefore uses `when`, or the post time if `when` is 0, on both roads. The post time stays for ordering and display. The same change goes into notification history (`NotifWire.when_ms`, v6), which has the same twin problem.
   **Reused identity.** An app may update one notification with the same key and `when` but another transaction. If the parsed amount, direction or currency differs from the stored record, the phone's book keeps both, the later one with a `::2` (`::3`, …) suffix; an update with the same figures is the same record.
4a. **Each book keeps its own salt.** `sub_account` and `similarity_hash` values are therefore only comparable inside one book. Nicknames for phone rows belong to the phone and travel in `MoneyConfig`; setting one from a PC is a `MoneyOp`.
4b. **The phone classifies its rows; the PC stores them as they are.** The PC's `recompute_matches` runs only over rows it captured itself, never over phone rows, else the two dashboards would differ.
5. **Rows removed by retention are not sent as deletions.** The PC applies its own retention.
6. **Old PC history is not uploaded to the phone in this phase.** It stays visible on that PC. Moving it is a change to real data and waits for the maintainer.
7. **Corrections made on a PC while the phone is away** apply on the PC at once and are kept as pending until the phone has confirmed them.
8. **Copying the PC's Money sources to the phone** is one button on the PC, shown only with "may manage settings" and only while the phone has no sources.
9. **Biometric lock** uses the platform `BiometricPrompt` with device credential fallback; no new dependency. It guards the screen, not capture or sync.
10. **Live updates.** The phone keeps, in memory, the last `(epoch, seq)` each connected PC asked with, and after every saved change sends that PC `since(...)` unasked. The PC treats every `MoneyBatch` alike: it stores the items, sets the cursor to `up_to` **also when that is lower**, and asks again if `more` is set, the batch had items, or the cursor went down. An empty batch at the cursor ends the exchange. A doubled or late batch is therefore harmless.
11. **The phone saves before it tells.** Ingest, corrections, settings, saving and answering run in one serial queue. A PC never gets a `seq` that is not on the phone's disk; after a failed save nothing is sent.
12. **Who parses, per app.** The PC leaves the apps in the phone's last `MoneyConfig` to the phone while the Companion link is up, and keeps parsing apps the phone has no sources for. Setting up the phone app by app never leaves a gap.
13. **Answers to `CorrectMoney`:** `Ok` and `Gone` (the phone does not have that record) end the pending correction, `Failed` keeps it for the next connection. While one is pending it is laid over whatever version the phone sends.
14. **Deleting on the PC** removes the rows and the pending corrections but keeps the cursor, so they do not return with the next batch. Turning history off on the PC clears the cursor; turning it on again fetches everything from the phone.
15. **A batch says where it starts.** `MoneyBatch.from` is the `seq` it was built from (0 after another epoch or when the PC is ahead). The PC takes a batch only if `from` is at or below its own cursor; otherwise it drops it and asks again. So a batch built before the PC cleared its cursor can never carry the cursor past rows the PC no longer has.
16. **"Leave out" can be undone.** The phone's list has a filter for left-out transactions, and a row can be set back to automatic.
17. **Money stands on its own.** Its screens open without a paired PC, because the phone captures without one.

## Review Focus

1. The same transaction seen by the phone and earlier by the PC over `adb`: one row, and a correction made on the old row survives.
2. The link drops halfway through a long first sync: it continues, with no gap and no double.
3. The phone's file cannot be decrypted or parsed: it is set aside and the user is told; it is never overwritten with an empty book.
4. The phone's clock or time zone changes: ordering uses `seq`, never time.
5. An app is turned off in the forwarding filter: Money on the phone still captures it.

---

### Task 1: Move the Money engine into `anyleap-proto`

**Files:** Create `crates/anyleap-proto/src/money/{mod,types,rules,parse,matching}.rs` and `crates/anyleap-proto/resources/transaction_rules.default.json` (moved). Modify `src-tauri/src/phone_hub/{money,vault}.rs`, `crates/anyleap-proto/Cargo.toml` (`regex`).

**Interfaces — Produces:**
```rust
pub struct MoneyNotice<'a> { pub key: &'a str, pub package: &'a str, pub app_label: &'a str,
                             pub title: &'a str, pub text: &'a str, pub posted_unix: i64 }
pub fn parse_notice(rules: &LoadedRules, device: &str, notice: &MoneyNotice, sources: &[MoneySourceConfig],
                    now_unix: i64, salt: &[u8; 32]) -> Option<ParsedMoneyOutcome>;
pub fn recompute_matches(vault: &mut TransactionsVault, window_minutes: u32) -> bool;
pub fn correct_transaction(vault: &mut TransactionsVault, tx_id: &str, class: Option<TxClassification>, window: u32) -> Result<StoredTransaction, String>;
pub fn resolve_liability(vault: &mut TransactionsVault, event_id: &str, tx_id: Option<&str>, ignore: bool, window: u32) -> Result<LiabilityEvent, String>;
```
`StoredTransaction`, `LiabilityEvent`, `CorrectionRule`, `TransactionsVault`, `MoneySourceConfig` and their enums move unchanged, including their serde names.

- [ ] **Step 1: Pin the present behaviour.** Before moving: a test in `vault.rs` that reads a committed made-up vault JSON and writes it back byte for byte.
- [ ] **Step 2: Move** the pure functions with their unit tests. `src-tauri` re-exports the names it uses; Tauri commands, DPAPI, history and the capture harness stay there.
- [ ] **Step 3: Run** the proto tests and all `src-tauri` tests. Expected: the same Money tests pass, none dropped (compare the test count before and after), and the pin test passes.
- [ ] **Step 4: Commit** `refactor(companion): share the money engine with the phone (SPEC-35)`.

### Task 2: `MoneyBook` and the wire (protocol v6)

**Files:** Create `crates/anyleap-proto/src/money/{book,wire}.rs`. Modify `phone.rs`, `client.rs`, `lib.rs`, `.github/workflows/android-ci.yml` (export name check).

**Interfaces — Produces:**
```rust
pub enum MoneyRecord { Tx(StoredTransaction), Event(LiabilityEvent) }          // serde-tagged
pub struct MoneyItem { pub seq: u64, pub record: MoneyRecord }
// PhoneMsg, v6
MoneySince { epoch: Option<String>, seq: u64 }                                  // PC -> phone
MoneyBatch { epoch: String, items: Vec<MoneyItem>, up_to: u64, more: bool }     // phone -> PC
MoneyConfig(MoneyConfigWire)                                                    // phone -> PC
SetMoneySources { id: u32, package: String, sources: Vec<MoneySourceConfig> }   // PC -> phone, needs manage
CorrectMoney { id: u32, op: MoneyOp }                                           // PC -> phone
pub enum MoneyOp { Classify { tx: String, class: Option<TxClassification> }, Resolve { event: String, tx: Option<String>, ignore: bool },
                   Nickname { sub_account: String, name: Option<String> } }
// uniffi Object
MoneyBook::open(bytes: Option<Vec<u8>>, device: String) -> Result<Arc<MoneyBook>, MoneyError>;
MoneyBook::ingest(&self, notices: Vec<MoneyNoticeWire>, now_unix: i64) -> bool;  // true: save now
MoneyBook::to_bytes(&self) -> Vec<u8>;
MoneyBook::since(&self, epoch: Option<String>, seq: u64) -> MoneyBatch;
MoneyBook::summary(&self, period: MoneyPeriod, currency: Option<String>, now_ms: i64, utc_offset_min: i32) -> MoneySummary;
MoneyBook::rows(&self, filter: MoneyFilter, offset: u32, limit: u32) -> Vec<MoneyRow>;
```
- A batch holds at most 500 items and 4 MiB. `seq` starts at 1 and never goes back.
- `summary` gives the same figures as `src/lib/moneySummary.ts`; the shared cases live in one JSON file used by both test suites.

- [ ] **Step 1: Failing tests.** `every_change_gets_a_newer_seq`, `pairing_resends_both_sides`, `since_zero_returns_all_in_order`, `an_interrupted_sync_resumes_without_gap_or_double`, `another_epoch_starts_from_zero`, `a_broken_file_is_an_error_not_an_empty_book`, `the_identity_uses_when_and_falls_back_to_the_post_time`, `an_update_with_other_figures_is_a_second_record`, `an_update_with_the_same_figures_is_one_record`, `ingest_of_the_same_notice_changes_nothing`, `non_transactions_leave_no_trace`, `v5_peer_ignores_money_messages`, `summary_matches_the_shared_cases`.
- [ ] **Step 2: Implement, run, commit** `feat(companion): add the money book and its sync to the phone protocol (SPEC-35)`.

### Task 3: The PC receives and corrects

**Files:** Create `src-tauri/src/phone_link/money.rs`. Modify `phone_link/{mod,server,linking}.rs`, `phone_hub/{vault,money}.rs`, `src/components/phone/MoneyView.tsx`, `src/lib/tauri.ts`.

- After `Welcome` the PC sends `MoneySince`; after each stored batch it sends the next one. The cursor `(epoch, seq)` is written in the same vault file as the rows, so they cannot part.
- While a phone's Companion link delivers Money, the PC does not parse that phone's notifications for Money itself. Over `adb` alone it still does.
- Corrections go to the phone; pending ones are kept in the vault and replayed on connect (decision 7).
- `MoneyView` shows "Synced from the phone" with the time of the last batch, or "Phone is offline, last synced …".

- The setup screen of `MoneyView` depends on this PC's own sources. A PC with synced rows must never show "Set up Money tracking"; it asks for the phone's configuration instead.
- All tests use temporary folders. The build is not installed on the maintainer's laptop: it would rewrite the real vault. That waits for the maintainer.

- [ ] **Step 0: Check the twin key.** Decision 4 fixes the time; confirm in both parsers that `key` is formed the same way too. If not, stop and report.
- [ ] **Step 1: Failing tests.** `rows_and_cursor_are_saved_together`, `an_adb_row_and_its_phone_twin_are_one_row` (built through both real parsers), `a_correction_on_the_old_row_becomes_pending`, `links_to_the_old_id_are_rewritten`, `phone_rows_are_not_reclassified_on_the_pc`, `old_pc_rows_survive_a_new_epoch`, `history_off_on_the_pc_stores_nothing`, `pending_corrections_replay_once`, `companion_money_is_not_parsed_twice`, plus Vitest for the three status lines.
- [ ] **Step 2: Implement, run all gates, commit** `feat(companion): sync money from the phone to the PC (SPEC-35)`.

### Task 4: The phone captures and stores

**Files:** Create `data/MoneyStore.kt`, `platform/MoneyCapture.kt`, `MoneyStoreTest.kt`, `MoneyCaptureTest.kt`. Modify `CompanionNotificationListener.kt`, `Link.kt`, `KeystoreKeyWrapper.kt` (alias as a parameter).

- Capture reads the raw notification before the forwarding filter (Review Focus 5) and also the active ones when the listener connects.
- `onMoneySince`, `onCorrectMoney` and `onSetMoneySources` are answered from the book (decisions 10, 11, 13); only the last one needs "may manage settings".
- Save with `writeAtomically`, sealed under its own alias `anyleap_money`. An unreadable file is renamed to `money.bin.bad-<time>`; Money then says so and starts a new book.
- `ponytail:` the whole book is rewritten per change, as on the PC; move to an append log if a save takes over 200 ms on the phone.

- [ ] **Step 1: Failing tests** for each bullet, with a fake wrapper and a fake book. **Step 2:** implement, run, commit `feat(companion): capture money on the phone (SPEC-35)`.

### Task 5: Money on the phone's screen

**Files:** Create `ui/money/{MoneyScreen,MoneySourcesScreen,MoneyLock}.kt` and their models with tests. Modify `ui/Screen.kt`, `ui/home/*`.

- Mockup: `phase3-money-mockup.html` in the handoff folder; the coordinator hands it over with the brief.
- Same content as the PC: period, currency, in/out/net, large income, items to review, daily bars, categories, filters, list, corrections, the estimate disclaimer.
- Money sources: pick an app from the installed list, add a source (type, template, name), turn it on or off, retention.
- Lock: off by default. When on, the screen asks after the app was in the background, and `FLAG_SECURE` hides it from Recents and screenshots.
- Large text (200 %), TalkBack labels on bars and amounts, tokens from `InkGold.kt`.

- [ ] Models test-first, screens, run, commit `feat(companion): show money and its sources on the phone (SPEC-35)`.

### Task 6: Managed sources on the PC

**Files:** Modify `CompanionSettingsCard.tsx` or a new `CompanionMoneySourcesCard.tsx`, `phone_link/settings.rs`.

- With "may manage settings" the PC edits the phone's sources; without it they are read-only, "Managed on the phone". "Copy from this PC" as in decision 8.
- [ ] Tests first, all gates, commit `feat(companion): manage the phone's money sources from the PC (SPEC-35)`.

### Task 7: Tracker and docs (coordinator)

Tick as code, write the Phase 3 manual checklist (including notification text parity for the configured apps, which gates cutover), update `CONTEXT.md` and an ADR for the sync, clear build output.

## Execution

Worker A: Tasks 1, 2, 3, 6. Worker B: Tasks 4 and 5 after Task 2. Model `claude-sonnet-5-5`. No phone use; Android parts are tried on the emulator. The coordinator reviews and reruns the tests after each task.
