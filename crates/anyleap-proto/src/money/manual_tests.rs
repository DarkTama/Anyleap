//! Rows added by hand (SPEC-41): the checks, the book, the sync and what 1.4.0 makes of them.
//! Made-up rows only.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};

use super::book::MoneyBook;
use super::import::{importable, MAX_IMPORT_MINOR};
use super::manual::*;
use super::types::*;
use super::wire::*;

const DEVICE: &str = "companion-dev1";
const BANK: &str = "com.example.bank";
const T0: i64 = 1_700_000_000;
const NOW: i64 = T0 + 600;
const DAY: i64 = 86_400;

fn id(n: u32) -> String {
    format!("manual-{n:032x}")
}

fn put(n: u32) -> ManualTx {
    ManualTx {
        id: id(n),
        direction: TxDirection::Out,
        amount_minor: 1_234_500,
        currency: "IDR".into(),
        category: "Snacks".into(),
        note: Some("two of them".into()),
        timestamp_ms: T0 * 1000,
    }
}

fn config() -> MoneyConfigWire {
    MoneyConfigWire {
        apps: vec![MoneyAppSources {
            package: BANK.into(),
            sources: vec![
                MoneySourceConfig {
                    id: "bank_1".into(),
                    source_type: MoneySourceType::Bank,
                    rule_template: "generic_bank".into(),
                    enabled: true,
                    label: None,
                },
                MoneySourceConfig {
                    id: "later_1".into(),
                    source_type: MoneySourceType::Paylater,
                    rule_template: "generic_paylater".into(),
                    enabled: true,
                    label: None,
                },
            ],
        }],
        ..Default::default()
    }
}

fn book() -> std::sync::Arc<MoneyBook> {
    let b = MoneyBook::open(None, DEVICE.into()).unwrap();
    b.set_config(config());
    b
}

fn notice(key: &str, text: &str) -> MoneyNoticeWire {
    MoneyNoticeWire {
        key: key.into(),
        package: BANK.into(),
        app_label: "Example Bank".into(),
        title: "Financial Diary".into(),
        text: text.into(),
        posted_ms: T0 * 1000,
        when_ms: T0 * 1000,
    }
}

fn txs(b: &MoneyBook) -> Vec<StoredTransaction> {
    b.since(None, 0)
        .items
        .into_iter()
        .filter_map(|i| match i.record {
            MoneyRecord::Tx(t) => Some(t),
            MoneyRecord::Event(_) => None,
        })
        .collect()
}

fn events(b: &MoneyBook) -> Vec<LiabilityEvent> {
    b.since(None, 0)
        .items
        .into_iter()
        .filter_map(|i| match i.record {
            MoneyRecord::Event(e) => Some(e),
            MoneyRecord::Tx(_) => None,
        })
        .collect()
}

fn row(b: &MoneyBook, n: u32) -> StoredTransaction {
    txs(b).into_iter().find(|t| t.id == id(n)).expect("the row")
}

fn add(b: &MoneyBook, tx: ManualTx) -> bool {
    b.correct(MoneyOp::Put { tx }, NOW).expect("put")
}

fn remove(b: &MoneyBook, n: u32) -> Result<bool, MoneyError> {
    b.correct(MoneyOp::Remove { tx: id(n) }, NOW)
}

fn rejected(r: Result<bool, MoneyError>) -> bool {
    matches!(r, Err(MoneyError::Rejected { .. }))
}

fn classify(b: &MoneyBook, id: &str, class: Option<TxClassification>) {
    b.correct(
        MoneyOp::Classify {
            tx: id.into(),
            class,
        },
        NOW,
    )
    .unwrap();
}

fn list(b: &MoneyBook) -> Vec<MoneyRow> {
    b.rows(
        MoneyFilter {
            period: MoneyPeriod::Month,
            direction: MoneyDirectionFilter::All,
            currency: None,
            source: None,
            now_ms: NOW * 1000,
            utc_offset_min: 0,
        },
        0,
        100,
    )
}

// ---- the row and its checks ----

#[test]
fn a_new_id_has_the_form_the_check_takes() {
    let (a, b) = (new_manual_id(), new_manual_id());
    assert_ne!(a, b);
    let hex = a.strip_prefix("manual-").expect("prefix");
    assert_eq!(hex.len(), 32);
    assert!(hex.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')));
    let tx = ManualTx { id: a, ..put(1) };
    assert!(check_manual(&tx, TransactionRetention::Forever, NOW));
}

#[test]
fn each_limit_at_its_edge_and_one_past_it() {
    let keep = TransactionRetention::OneYear;
    let ok = |tx: ManualTx| check_manual(&tx, keep, NOW);
    let with = |f: &dyn Fn(&mut ManualTx)| {
        let mut tx = put(1);
        f(&mut tx);
        ok(tx)
    };
    assert!(with(&|_| {}));
    assert!(with(&|t| t.note = None));
    assert!(with(&|t| t.note = Some(String::new())));
    // The id.
    assert!(!with(&|t| t.id = "tx_1".into()));
    assert!(!with(&|t| t.id = format!("manual-{}", "A".repeat(32))));
    assert!(!with(&|t| t.id = format!("manual-{}", "a".repeat(31))));
    assert!(!with(&|t| t.id = format!("manual-{}", "a".repeat(33))));
    assert!(!with(&|t| t.id = format!("manual-{}g", "a".repeat(31))));
    // The amount.
    assert!(with(&|t| t.amount_minor = 1));
    assert!(with(&|t| t.amount_minor = MAX_IMPORT_MINOR));
    assert!(!with(&|t| t.amount_minor = 0));
    assert!(!with(&|t| t.amount_minor = -1));
    assert!(!with(&|t| t.amount_minor = MAX_IMPORT_MINOR + 1));
    // The currency.
    for bad in ["ID", "IDRR", "idr", "ID1", "", "ÄÄ"] {
        assert!(!with(&|t| t.currency = bad.into()), "{bad}");
    }
    // Category and note: characters, not bytes; no control characters.
    assert!(with(&|t| t.category = "é".repeat(64)));
    assert!(!with(&|t| t.category = "é".repeat(65)));
    assert!(!with(&|t| t.category = String::new()));
    assert!(!with(&|t| t.category = "a\nb".into()));
    assert!(with(&|t| t.note = Some("é".repeat(200))));
    assert!(!with(&|t| t.note = Some("é".repeat(201))));
    assert!(!with(&|t| t.note = Some("a\tb".into())));
    // The time: inside the retention, at most a day ahead.
    assert!(with(&|t| t.timestamp_ms = (NOW + DAY) * 1000));
    assert!(!with(&|t| t.timestamp_ms = (NOW + DAY) * 1000 + 1));
    assert!(with(&|t| t.timestamp_ms = (NOW - 365 * DAY) * 1000));
    assert!(!with(&|t| t.timestamp_ms = (NOW - 365 * DAY) * 1000 - 1));
    let old = ManualTx {
        timestamp_ms: 1000,
        ..put(1)
    };
    assert!(check_manual(&old, TransactionRetention::Forever, NOW));
    // A dedupe id needs a second after 1970.
    assert!(!check_manual(
        &ManualTx {
            timestamp_ms: 999,
            ..old
        },
        TransactionRetention::Forever,
        NOW
    ));
}

#[test]
fn put_adds_a_row_with_every_fixed_value_and_twice_changes_nothing() {
    let b = book();
    assert!(add(&b, put(1)));
    let expected = StoredTransaction {
        id: id(1),
        dedupe_id: format!("{DEVICE}::{}::{T0}", id(1)),
        hw_serial: DEVICE.into(),
        package: "anyleap.manual".into(),
        source_id: "hand".into(),
        app_label: "Added by hand".into(),
        source_type: MoneySourceType::Ewallet,
        sub_account: None,
        direction: TxDirection::Out,
        amount_minor: 1_234_500,
        scale: 2,
        currency: "IDR".into(),
        category: "Snacks".into(),
        classification: TxClassification::Normal,
        manual_classification: Some(TxClassification::Normal),
        manual_category: None,
        transfer_pair_id: None,
        linked_liability_event_id: None,
        linked_liability_source_id: None,
        linked_sub_account: None,
        transfer_hint: None,
        similarity_hash: None,
        statement_due_minor: None,
        statement_due_unix: None,
        timestamp_ms: T0 * 1000,
        rule_id: String::new(),
        note: Some("two of them".into()),
    };
    assert_eq!(row(&b, 1), expected);
    assert!(is_by_hand(&expected));
    let seq = b.since(None, 0).up_to;
    assert!(!add(&b, put(1)), "the same again");
    assert_eq!(b.since(None, 0).up_to, seq);

    // A new row without a note has an empty one: the phone always knows it.
    add(
        &b,
        ManualTx {
            note: None,
            ..put(2)
        },
    );
    assert_eq!(row(&b, 2).note.as_deref(), Some(""));
}

#[test]
fn an_edit_keeps_the_identity_the_class_and_an_unsent_note() {
    let b = book();
    add(&b, put(1));
    classify(&b, &id(1), Some(TxClassification::Ignored));
    let dedupe = row(&b, 1).dedupe_id;

    let edit = ManualTx {
        direction: TxDirection::In,
        amount_minor: 99,
        currency: "USD".into(),
        category: "Gift".into(),
        note: None,
        timestamp_ms: (T0 - 5 * DAY) * 1000,
        ..put(1)
    };
    assert!(add(&b, edit.clone()));
    let got = row(&b, 1);
    assert_eq!(got.dedupe_id, dedupe);
    assert_eq!(got.manual_classification, Some(TxClassification::Ignored));
    assert_eq!(got.classification, TxClassification::Ignored);
    assert_eq!(
        (got.direction, got.amount_minor, got.currency.as_str()),
        (TxDirection::In, 99, "USD")
    );
    assert_eq!(got.category, "Gift");
    assert_eq!(got.timestamp_ms, (T0 - 5 * DAY) * 1000);
    assert_eq!(got.note.as_deref(), Some("two of them"));
    assert!(add(
        &b,
        ManualTx {
            note: Some(String::new()),
            ..edit
        }
    ));
    assert_eq!(row(&b, 1).note.as_deref(), Some(""));
    assert_eq!(txs(&b).len(), 1);
}

#[test]
fn put_never_touches_a_row_from_a_notification_and_a_bad_put_changes_nothing() {
    let b = book();
    assert!(b.ingest(
        vec![notice("k1", "You spent IDR 100.00 at Groceries.")],
        NOW
    ));
    let before = b.to_bytes();
    let theirs = txs(&b)[0].id.clone();
    let tx = ManualTx {
        id: theirs,
        ..put(1)
    };
    assert!(rejected(b.correct(MoneyOp::Put { tx }, NOW)));
    let tx = ManualTx {
        amount_minor: 0,
        ..put(1)
    };
    assert!(rejected(b.correct(MoneyOp::Put { tx }, NOW)));
    assert_eq!(b.to_bytes(), before);
    assert!(add(&b, put(1)), "a good one is taken");

    // The same guard without the book: a row of that id from elsewhere is left alone.
    let mut vault = TransactionsVault::default();
    assert!(put_row(&mut vault, DEVICE, &put(1)));
    vault.transactions[0].package = BANK.into();
    let kept = vault.transactions.clone();
    assert!(!put_row(&mut vault, DEVICE, &put(1)));
    assert_eq!(vault.transactions, kept);
}

#[test]
fn a_full_book_refuses_a_new_row_and_takes_an_edit() {
    let b = book();
    add(&b, put(1));
    let full = |tx| b.correct_limited(MoneyOp::Put { tx }, NOW, 1);
    // The Companion tells the user this one apart, by these words.
    assert_eq!(
        full(put(2)),
        Err(MoneyError::Rejected {
            detail: "the book is full".into()
        })
    );
    assert_eq!(txs(&b).len(), 1);
    assert_eq!(
        full(ManualTx {
            amount_minor: 7,
            ..put(1)
        }),
        Ok(true)
    );
}

#[test]
fn the_categories_of_the_book_come_most_used_first_and_at_most_eight() {
    let b = book();
    assert!(b.categories().is_empty());
    let names = ["i", "h", "g", "f", "e", "d", "c", "b", "Food", "Food", "b"];
    for (n, category) in names.into_iter().enumerate() {
        add(
            &b,
            ManualTx {
                category: category.into(),
                ..put(n as u32 + 1)
            },
        );
    }
    assert_eq!(b.categories(), ["Food", "b", "c", "d", "e", "f", "g", "h"]);
}

// ---- deleting ----

#[test]
fn remove_deletes_only_a_row_added_by_hand_and_stays_deleted() {
    let b = book();
    b.ingest(
        vec![notice("k1", "You spent IDR 100.00 at Groceries.")],
        NOW,
    );
    let theirs = txs(&b)[0].id.clone();
    add(&b, put(1));
    let at = b.since(None, 0).up_to;
    let epoch = b.since(None, 0).epoch;

    assert!(rejected(b.correct(MoneyOp::Remove { tx: theirs }, NOW)));
    assert!(rejected(remove(&b, 9)), "unknown");
    assert_eq!(remove(&b, 1), Ok(true));
    assert_eq!(txs(&b).len(), 1);
    assert!(rejected(remove(&b, 1)), "twice");
    assert!(rejected(b.correct(MoneyOp::Put { tx: put(1) }, NOW)));
    assert_eq!(txs(&b).len(), 1);

    // A PC that had everything learns of it, though there is no row to send.
    let news = b.since(Some(epoch), at);
    assert!(news.items.is_empty());
    assert_eq!(news.up_to, at + 1);
    assert_eq!(news.removed, vec![id(1)]);

    // And it survives the file.
    let again = MoneyBook::open(Some(b.to_bytes()), DEVICE.into()).unwrap();
    assert_eq!(again.since(None, 0).removed, vec![id(1)]);
}

#[test]
fn the_list_of_deleted_ids_is_on_the_last_batch_only() {
    let b = book();
    add(&b, put(1));
    add(&b, put(2));
    add(&b, put(3));
    remove(&b, 1).unwrap();
    let first = b.since_limited(None, 0, 1, MAX_BATCH_BYTES);
    assert!(first.more && first.removed.is_empty());
    let last = b.since_limited(Some(first.epoch), first.up_to, 1, MAX_BATCH_BYTES);
    assert!(!last.more);
    assert_eq!(last.removed, vec![id(1)]);
}

#[test]
fn the_501st_deletion_drops_the_oldest_id() {
    let b = book();
    for n in 0..=MAX_REMOVED as u32 {
        add(&b, put(n));
        remove(&b, n).unwrap();
    }
    let removed = b.since(None, 0).removed;
    assert_eq!(removed.len(), 500);
    assert_eq!(removed.first(), Some(&id(1)));
    assert_eq!(removed.last(), Some(&id(500)));
}

/// A paid bill, and the hand row linked to it by hand.
fn linked(b: &MoneyBook) -> String {
    assert!(b.ingest(
        vec![MoneyNoticeWire {
            title: "Pembayaran tagihan berhasil".into(),
            ..notice(
                "bill",
                "Limit InstallmentService kamu juga udah keisi lagi, ya."
            )
        }],
        NOW
    ));
    add(b, put(1));
    let event = events(b)[0].id.clone();
    b.correct(
        MoneyOp::Resolve {
            event: event.clone(),
            tx: Some(id(1)),
            ignore: false,
        },
        NOW,
    )
    .unwrap();
    assert_eq!(events(b)[0].status, LiabilityEventStatus::Linked);
    event
}

fn assert_needs_review(ev: &LiabilityEvent) {
    assert_eq!(ev.status, LiabilityEventStatus::UnmatchedNeedsReview);
    assert!(!ev.manual_locked);
    assert_eq!((&ev.linked_tx_id, ev.resolved_amount_minor), (&None, None));
}

#[test]
fn a_deleted_row_leaves_the_bill_that_named_it() {
    let b = book();
    linked(&b);
    remove(&b, 1).unwrap();
    assert_needs_review(&events(&b)[0]);
}

#[test]
fn a_bill_follows_an_edit_of_its_row_and_lets_go_of_money_in() {
    let b = book();
    linked(&b);
    add(
        &b,
        ManualTx {
            amount_minor: 5,
            currency: "USD".into(),
            ..put(1)
        },
    );
    let ev = events(&b)[0].clone();
    assert_eq!(ev.status, LiabilityEventStatus::Linked);
    assert_eq!(
        (ev.resolved_amount_minor, ev.resolved_currency.as_deref()),
        (Some(5), Some("USD"))
    );
    assert_eq!(row(&b, 1).classification, TxClassification::DebtPayment);

    add(
        &b,
        ManualTx {
            direction: TxDirection::In,
            ..put(1)
        },
    );
    assert_needs_review(&events(&b)[0]);
    let got = row(&b, 1);
    assert_eq!(got.linked_liability_event_id, None);
    assert_eq!(got.manual_classification, Some(TxClassification::Normal));
    assert_eq!(got.classification, TxClassification::Normal);
}

// ---- automatic ----

#[test]
fn automatic_on_a_hand_row_is_normal_also_next_to_a_twin_amount() {
    let b = book();
    add(
        &b,
        ManualTx {
            direction: TxDirection::In,
            ..put(1)
        },
    );
    assert!(b.ingest(
        vec![notice("k1", "You spent IDR 12345.00 at Transfer.")],
        NOW,
    ));
    assert_eq!(txs(&b).len(), 2);
    classify(&b, &id(1), Some(TxClassification::Transfer));
    classify(&b, &id(1), None);
    assert!(txs(&b).iter().all(|t| t.transfer_pair_id.is_none()));
    let got = row(&b, 1);
    assert_eq!(got.classification, TxClassification::Normal);
    assert_eq!(got.manual_classification, Some(TxClassification::Normal));
}

#[test]
fn a_bill_taken_off_by_hand_leaves_the_hand_row_out_of_the_matching() {
    let b = book();
    let event = linked(&b);
    b.correct(
        MoneyOp::Resolve {
            event,
            tx: None,
            ignore: true,
        },
        NOW,
    )
    .unwrap();
    assert_eq!(
        row(&b, 1).manual_classification,
        Some(TxClassification::Normal)
    );
}

#[test]
fn the_screen_knows_a_hand_row_and_does_not_call_it_corrected() {
    let b = book();
    add(&b, put(1));
    b.ingest(
        vec![notice("k1", "You spent IDR 100.00 at Groceries.")],
        NOW,
    );
    let rows = list(&b);
    let mine = rows.iter().find(|r| r.id == id(1)).unwrap();
    assert!(mine.by_hand && !mine.corrected);
    assert_eq!(mine.note.as_deref(), Some("two of them"));
    assert_eq!(mine.app_label, "Added by hand");
    assert!(rows.iter().any(|r| !r.by_hand && r.note.is_none()));
    classify(&b, &id(1), Some(TxClassification::Ignored));
    let left_out = b.rows(
        MoneyFilter {
            period: MoneyPeriod::Month,
            direction: MoneyDirectionFilter::LeftOut,
            currency: None,
            source: None,
            now_ms: NOW * 1000,
            utc_offset_min: 0,
        },
        0,
        10,
    );
    assert!(left_out[0].corrected);
}

// ---- rows from a PC ----

/// The hand row as a PC holds it, after it was edited to a later time.
fn from_pc() -> StoredTransaction {
    let b = book();
    add(&b, put(1));
    add(
        &b,
        ManualTx {
            timestamp_ms: (T0 + 100) * 1000,
            ..put(1)
        },
    );
    row(&b, 1)
}

#[test]
fn importable_keeps_id_and_note_and_turns_no_class_into_normal() {
    let keep = TransactionRetention::OneYear;
    let take = |t: StoredTransaction| importable(&MoneyRecord::Tx(t), DEVICE, keep, NOW);
    let original = from_pc();
    assert_eq!(
        take(original.clone()),
        Some(MoneyRecord::Tx(original.clone()))
    );
    let loose = StoredTransaction {
        manual_classification: None,
        classification: TxClassification::PossibleTransfer,
        transfer_pair_id: Some("p".into()),
        // A peer cannot choose what such a row says about itself.
        source_id: "bank_1".into(),
        app_label: "Elsewhere".into(),
        source_type: MoneySourceType::Bank,
        sub_account: Some("sa".into()),
        ..original.clone()
    };
    assert_eq!(take(loose), Some(MoneyRecord::Tx(original.clone())));
    // A store of 1.4.0 has no note: it stays unknown.
    let unknown = StoredTransaction {
        note: None,
        ..original.clone()
    };
    assert_eq!(take(unknown.clone()), Some(MoneyRecord::Tx(unknown)));

    for bad in [
        StoredTransaction {
            id: "tx_1".into(),
            ..original.clone()
        },
        StoredTransaction {
            amount_minor: 0,
            ..original.clone()
        },
        StoredTransaction {
            scale: 0,
            ..original.clone()
        },
        StoredTransaction {
            note: Some("x".repeat(201)),
            ..original
        },
    ] {
        assert_eq!(take(bad), None);
    }
}

#[test]
fn a_phone_paired_again_gets_the_rows_back_once() {
    let record = MoneyRecord::Tx(from_pc());
    let b = book();
    assert_eq!(
        b.add_older(vec![record.clone(), record.clone()], NOW),
        Ok(true)
    );
    assert_eq!(txs(&b), vec![from_pc()]);
    assert_eq!(b.add_older(vec![record.clone()], NOW), Ok(false));
    // Other figures under an id the book has: skipped.
    let other = StoredTransaction {
        amount_minor: 1,
        ..from_pc()
    };
    assert_eq!(b.add_older(vec![MoneyRecord::Tx(other)], NOW), Ok(false));
    assert_eq!(txs(&b).len(), 1);
    remove(&b, 1).unwrap();
    assert_eq!(b.add_older(vec![record], NOW), Ok(false));
    assert!(txs(&b).is_empty());
}

// ---- 1.4.0 ----

/// `StoredTransaction` as v1.4.0 declares it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct OldTx {
    id: String,
    dedupe_id: String,
    hw_serial: String,
    package: String,
    #[serde(default)]
    source_id: String,
    app_label: String,
    source_type: MoneySourceType,
    #[serde(default)]
    sub_account: Option<String>,
    direction: TxDirection,
    amount_minor: i64,
    #[serde(default = "two")]
    scale: u8,
    currency: String,
    #[serde(default)]
    category: String,
    #[serde(default)]
    classification: TxClassification,
    #[serde(default)]
    manual_classification: Option<TxClassification>,
    #[serde(default)]
    manual_category: Option<String>,
    #[serde(default)]
    transfer_pair_id: Option<String>,
    #[serde(default)]
    linked_liability_event_id: Option<String>,
    #[serde(default)]
    linked_liability_source_id: Option<String>,
    #[serde(default)]
    linked_sub_account: Option<String>,
    #[serde(default)]
    transfer_hint: Option<TransferHint>,
    #[serde(default)]
    similarity_hash: Option<String>,
    #[serde(default)]
    statement_due_minor: Option<i64>,
    #[serde(default)]
    statement_due_unix: Option<i64>,
    timestamp_ms: i64,
    #[serde(default)]
    rule_id: String,
}

fn two() -> u8 {
    2
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OldVault {
    version: u32,
    rule_salt: [u8; 32],
    transactions: Vec<OldTx>,
    liability_events: Vec<LiabilityEvent>,
    sub_account_nicknames: HashMap<String, String>,
    correction_rules: Vec<CorrectionRule>,
}

/// `BookFile` as v1.4.0 declares it; its other parts have not changed since.
#[derive(Serialize, Deserialize)]
struct OldBook {
    format: u32,
    epoch: String,
    last_seq: u64,
    seqs: HashMap<String, u64>,
    dup_base: HashMap<String, String>,
    #[serde(default)]
    imported: BTreeSet<String>,
    config: MoneyConfigWire,
    vault: OldVault,
}

/// As 1.4.0 wrote it: a row from a notification, a row added by hand that it got from a PC
/// or kept after a downgrade, and a paid bill.
const BOOK_140: &str = r#"{"format":1,"epoch":"e1","last_seq":3,
"seqs":{"tx_a":1,"manual-00000000000000000000000000000001":2,"le_a":3},"dup_base":{},"imported":[],
"config":{"revision":1,"capture_on":true,"apps":[],"retention":"forever","transfer_window_minutes":15,"large_income":[],"nicknames":[]},
"vault":{"version":1,"ruleSalt":[0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0],
"transactions":[
{"id":"tx_a","dedupeId":"companion-dev1::k1::1700000000","hwSerial":"companion-dev1","package":"com.example.bank","sourceId":"bank_1","appLabel":"Example Bank","sourceType":"bank","subAccount":"sa_1","direction":"out","amountMinor":100,"scale":2,"currency":"IDR","category":"Groceries","classification":"normal","manualClassification":null,"manualCategory":null,"transferPairId":null,"linkedLiabilityEventId":null,"linkedLiabilitySourceId":null,"linkedSubAccount":null,"transferHint":null,"similarityHash":"sim_1","statementDueMinor":null,"statementDueUnix":null,"timestampMs":1700000000000,"ruleId":"bank-out"},
{"id":"manual-00000000000000000000000000000001","dedupeId":"companion-dev1::manual-00000000000000000000000000000001::1700000000","hwSerial":"companion-dev1","package":"anyleap.manual","sourceId":"hand","appLabel":"Added by hand","sourceType":"ewallet","subAccount":null,"direction":"out","amountMinor":1234500,"scale":2,"currency":"IDR","category":"Snacks","classification":"normal","manualClassification":"normal","manualCategory":null,"transferPairId":null,"linkedLiabilityEventId":null,"linkedLiabilitySourceId":null,"linkedSubAccount":null,"transferHint":null,"similarityHash":null,"statementDueMinor":null,"statementDueUnix":null,"timestampMs":1700000000000,"ruleId":""}],
"liabilityEvents":[{"id":"le_a","dedupeId":"companion-dev1::b1::1700000000","hwSerial":"companion-dev1","package":"com.example.bank","sourceId":"later_1","appLabel":"Example Bank","sourceType":"paylater","eventType":"bill_paid","subAccount":null,"status":"unmatched_needs_review","linkedTxId":null,"resolvedAmountMinor":null,"resolvedCurrency":null,"scale":null,"manualLocked":false,"duplicateOf":null,"timestampMs":1699000000000,"ruleId":"r"}],
"subAccountNicknames":{"sa_1":"Card"},"correctionRules":[]}}"#;

fn value(bytes: &[u8]) -> serde_json::Value {
    serde_json::from_slice(bytes).unwrap()
}

#[test]
fn a_book_of_1_4_0_opens_saves_and_keeps_every_row() {
    let b = MoneyBook::open(Some(BOOK_140.into()), DEVICE.into()).unwrap();
    // Nothing is added to a book that has no hand-made change: not a field.
    assert_eq!(value(&b.to_bytes()), value(BOOK_140.as_bytes()));
    assert!(row(&b, 1).note.is_none());
    // An edit without a note leaves it unknown, and touches no other row.
    add(
        &b,
        ManualTx {
            note: None,
            amount_minor: 2,
            ..put(1)
        },
    );
    assert_eq!(row(&b, 1).note, None);
    let (old, new) = (value(BOOK_140.as_bytes()), value(&b.to_bytes()));
    assert_eq!(
        new["vault"]["transactions"][0],
        old["vault"]["transactions"][0]
    );
    assert_eq!(
        new["vault"]["liabilityEvents"],
        old["vault"]["liabilityEvents"]
    );
    remove(&b, 1).unwrap();
    assert_eq!(txs(&b).len(), 1);
}

#[test]
fn a_book_of_this_version_is_read_and_written_back_by_1_4_0() {
    let b = MoneyBook::open(Some(BOOK_140.into()), DEVICE.into()).unwrap();
    add(&b, put(2));
    remove(&b, 1).unwrap();
    add(&b, put(3));
    let new = b.to_bytes();
    let old: OldBook = serde_json::from_slice(&new).expect("1.4.0 reads it");
    let back = serde_json::to_vec(&old).unwrap();

    // Only the note and the list of deleted ids are lost; every other field of every row stays.
    let mut expected = value(&new);
    expected.as_object_mut().unwrap().remove("removed");
    for tx in expected["vault"]["transactions"].as_array_mut().unwrap() {
        tx.as_object_mut().unwrap().remove("note");
    }
    assert_eq!(value(&back), expected);

    let again = MoneyBook::open(Some(back), DEVICE.into()).unwrap();
    assert_eq!(txs(&again).len(), 3);
    assert!(is_by_hand(&row(&again, 2)));
    let by_id: BTreeMap<_, _> = txs(&b).into_iter().map(|t| (t.id.clone(), t)).collect();
    for t in txs(&again) {
        let was = StoredTransaction {
            note: None,
            ..by_id[&t.id].clone()
        };
        assert_eq!(t, was);
    }
}

#[test]
fn a_row_of_this_version_is_read_by_the_1_4_0_type() {
    let tx = from_pc();
    let json = serde_json::to_string(&tx).unwrap();
    let old: OldTx = serde_json::from_str(&json).expect("1.4.0 reads it");
    assert_eq!(old.id, tx.id);
    assert_eq!(old.manual_classification, Some(TxClassification::Normal));
    // And a row without a note is the same bytes 1.4.0 writes.
    let plain = StoredTransaction { note: None, ..tx };
    let json = serde_json::to_value(&plain).unwrap();
    let old: OldTx = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(serde_json::to_value(old).unwrap(), json);
}
