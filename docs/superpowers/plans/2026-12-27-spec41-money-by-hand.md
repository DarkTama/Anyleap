# SPEC-41: Money Added by Hand, Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: executing-plans. Steps use checkbox (`- [ ]`) syntax. One commit per task.

**Goal:** The user adds, edits and deletes their own transactions on the phone and on a PC, also while the two are apart, and both show the same.

**Architecture:** A row added by hand is a `StoredTransaction` with the package `anyleap.manual`. Two new kinds of `MoneyOp` change it, through the path that corrections already use. Deleted ids travel with the last message of every sync.

**Tech Stack:** Rust (`anyleap-proto`, `src-tauri`), React, Kotlin with Compose. No new dependency.

**Spec:** `docs/specs/SPEC-41-money-by-hand.md`

## Global Constraints

- Stored formats only gain fields with `#[serde(default)]`; `VAULT_VERSION` and `BOOK_FORMAT` stay 1. No existing row is rewritten.
- `manual-` and 32 lower-case hex digits; package `anyleap.manual`, source `hand`, label `Added by hand`, type `Ewallet`, `scale` 2.
- Amount 1 to `MAX_IMPORT_MINOR`, currency `[A-Z]{3}`, category 1 to 64 characters, note up to 200, no control characters in either; time inside the retention and at most `MAX_AHEAD_SECS` ahead. One function checks this for phone and PC.
- `PHONE_PROTO_VERSION` 10, `MANUAL_MONEY_PROTO` 10. A PC sends neither new op to an older phone.
- Amounts, categories and notes never reach a log or an error text.
- Tests use made-up data and temporary folders. The real vault in the app's data folder is never opened, the running AnyLeap is not touched, no adb command is run.
- No third-party product names. CI uses clippy 1.101.

## Review Focus

- A 1.4.0 PC stored such rows and dropped their note; the updated PC edits one. The note on the phone must survive.
- An edit of a row still waiting on the PC, with a `Classify` of it waiting too: the row must reach the phone first.
- "Automatic" on a row added by hand while a notification of the same amount sits within the matching window: it must not become a transfer.
- The phone is paired again with an empty book: the PC offers its rows by hand through the existing card, with ids and notes kept, and offering twice adds nothing.
- A row is deleted on the phone while a PC that is away edits it: it stays deleted on both, and the PC says so once.

---

### Task 1: The book and the wire

**Files:** `crates/anyleap-proto/src/money/{types,wire,book,import,summary}.rs`, new `money/manual.rs`, `phone.rs`, `client.rs`, their test files.

**Produces:**
```rust
// types.rs, StoredTransaction: hand rows only; None on one of them means "not known here"
#[serde(default, skip_serializing_if = "Option::is_none")] pub note: Option<String>,
// manual.rs
pub const MANUAL_PACKAGE: &str = "anyleap.manual";
pub fn is_by_hand(tx: &StoredTransaction) -> bool;                    // by package
pub fn new_manual_id() -> String;                                    // exported to Kotlin
pub fn check_manual(tx: &ManualTx, retention: TransactionRetention, now_unix: i64) -> bool;
pub fn put_row(vault: &mut TransactionsVault, device: &str, tx: &ManualTx) -> bool; // used by book and PC; false: not a hand row
pub struct ManualTx { id, direction, amount_minor, currency, category, note: Option<String>, timestamp_ms }
// wire.rs
MoneyOp::Put { tx: ManualTx }, MoneyOp::Remove { tx: String }
MoneyBatch.removed: Vec<String>                                       // serde default, skipped when empty
// book.rs
BookFile.removed: Vec<String>                                         // serde default, oldest first, at most MAX_REMOVED = 500
pub fn correct(&self, op: MoneyOp, now_unix: i64) -> Result<bool, MoneyError>;
// MoneyRow: by_hand: bool, note: Option<String>
```

- [ ] **Step 1: Failing tests.** `Put` adds a row with every fixed value, twice changes nothing (`Ok(false)`, same `seq`); an edit keeps `dedupe_id` and the chosen class; `note: None` keeps the note and `Some("")` clears it; `Put` on the id of a notification row is `Rejected`; each limit at its edge and one past it; a full book refuses a new row and takes an edit; `Remove` of a hand row, of another row (`Rejected`), of an unknown id (`Rejected`); `Put` after `Remove` is `Rejected`; the 501st deletion drops the oldest id. `Remove` raises `last_seq`. `Classify { class: None }` on a hand row gives `Normal`, also with a twin amount inside the window. `since`: `removed` only on the message with `more == false`, also when nothing else is new. `MoneyRow.corrected` is false for a fresh hand row. `importable` keeps id and note of a hand row and turns no class into `Normal`; `add_older` skips an id the book has (even with other figures) or has deleted. A book as 1.4.0 wrote it (fixture text in the test) opens, saves and keeps every row field for field. A 1.4.0 `StoredTransaction` (copied into the test) reads a hand row.
- [ ] **Step 2:** Run them, see them fail.
- [ ] **Step 3:** Implement. The phone's `cap_op` lets the new ops through with their ids checked. A removed row also leaves the links of a bill that named it: the bill goes back to "needs review", as when it is unlinked by hand.
- [ ] **Step 4:** Raise the protocol, extend the `money_kinds` round trip. `cargo test -p anyleap-proto --features ffi --locked`, clippy for the workspace. Commit.

### Task 2: The PC

**Files:** `src-tauri/src/phone_link/money.rs`, `money_tests.rs`, `phone_hub/vault.rs`, `phone_hub/money.rs` (where `correct_phone_row` is called), `src/lib/tauri.ts`, `src/lib/moneySummary.ts`, `src/components/phone/MoneyView.tsx`, new `ManualMoneyDialog.tsx`, tests beside them.

**Produces:**
```rust
#[tauri::command] async fn phone_link_money_put(app, serial: String, tx: ManualTx) -> Result<(), String>;  // empty id: a new row
#[tauri::command] async fn phone_link_money_remove(app, serial: String, id: String) -> Result<(), String>;
// PhoneMoneySync: waiting Put and Remove, apart from `pending`, sent before it.
// 1.4.0 cannot read a store with an unknown op in `pending`; it ignores an unknown field.
#[serde(default, skip_serializing_if = "Vec::is_empty")] pending_rows: Vec<MoneyOp>,
PhoneMoneyStatus.can_add: bool, PhoneMoneyStatus.not_accepted: u32                 // the second: refused rows since the app started
```

- [ ] **Step 1: Failing tests** on `TransactionsVault` and `PhoneMoneySync`: a new row is in `from_phone` at once and in `pending_rows`; the same row edited leaves one waiting `Put`; `pending_rows` goes out before `pending`, so a waiting `Classify` follows its row; a store of this version with both kinds waiting is read by the 1.4.0 types; `AddMoney` offers rows by hand only from protocol 10, and to an older phone they stay offerable for later; `Remove` of a never sent row leaves nothing waiting; `Remove` of a sent one waits; a batch lays waiting `Put` and `Remove` over what it brought; `removed` drops rows, `from_phone` and everything waiting for them and reports `changed`; `Gone` for a `Put` removes the row and counts it, `Ok` does not; `Gone` for a `Remove` ends it; a row by hand with `note: None` is sent back with `None` unless the user typed one; `older_rows` offers hand rows of an earlier pairing with their ids; a store saved by 1.4.0 keeps every row. Through the real message loop (`phone_link/tests.rs`): add while away, connect, both have it; phone with protocol 9: `can_add` false and nothing sent; Money off for this PC: nothing sent, sent after it is on again.
- [ ] **Step 2:** Implement. `finish` gets the `ActionResult`. The row is laid over the vault by `put_row`, saved, then `send_later`, as `correct_phone_row` does. A rejected save changes nothing.
- [ ] **Step 3: Screen.** "Add" in the page head; disabled with a reason for an older Companion ("Update the Companion on the phone to add transactions here.") and for Money that is off for this PC. `<dialog>` with native `datetime-local` and a `<datalist>` for categories; amount as text, read with the function that reads the large-income limit if it fits; "Delete" asks by a second click. A row by hand shows the note and "Edit". The source filter lists "Added by hand" when there is such a row. Footer text from the spec. Tests: the values sent for `32.000` and for a decimal amount, direction, local time; keyboard and focus return; the two disabled states.
- [ ] **Step 4:** All five gates and `cargo test --workspace --locked`. Commit.

### Task 3: The phone and the documents

**Files:** `ui/money/MoneyScreen.kt`, `MoneyModels.kt`, new `ManualMoneySheet.kt`, `platform/MoneyCapture.kt`, tests beside them; `README.md`, `PRIVACY.md`, `CONTEXT.md`, `docs/PLAN.md`, `docs/BACKLOG.md`, `docs/QUEUE.md`, ADR-0010 (a paragraph on deleted ids), `android-ci.yml` (names of the exports).

- [ ] **Step 1: Failing tests** for the model: amount text to minor units and back for the phone's and an English locale, refusal of empty, zero and too large; `Put` from a new sheet, from an edited row; undo after delete is a new id with the same values, then `Classify` when the class was not `Normal`; category suggestions are the book's own, most used first, at most eight.
- [ ] **Step 2:** Implement. "Add" is there with no source chosen, and then the empty state names both ways. The sheet follows the mockup and SPEC-26. System back and a tap outside keep typed values from being lost by asking once. The sheet is behind the Money lock like the rest of the screen. After process death the sheet's values are restored (`rememberSaveable`).
- [ ] **Step 3:** Emulator, debug build, made-up rows: add, edit, delete, undo; font scale 2.0; labels for the screen reader; the keyboard does not cover "Save". Say in the report what was not possible there.
- [ ] **Step 4:** Documents: PRIVACY says that typed notes and amounts are stored as encrypted as the rest and go to the PCs that may have Money. SPEC-41 status. Gates of both sides. Commit.

## After the three tasks

Coordinator: read the whole diff, run the gates, squash to one commit, stacked PR. No test on the real book before the maintainer agrees and the backups exist.
