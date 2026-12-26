//! Rows a PC sends to the phone's book (`add_older`). Made-up apps and amounts only.

use super::book::MoneyBook;
use super::import::importable;
use super::types::*;
use super::wire::*;

const DEVICE: &str = "companion-dev1";
const BANK: &str = "com.example.bank";
const T0: i64 = 1_700_000_000;
const NOW: i64 = T0 + 600;

fn source() -> MoneySourceConfig {
    MoneySourceConfig {
        id: "bank_1".into(),
        source_type: MoneySourceType::Bank,
        rule_template: "generic_bank".into(),
        enabled: true,
        label: None,
    }
}

fn book() -> std::sync::Arc<MoneyBook> {
    let b = MoneyBook::open(None, DEVICE.into()).unwrap();
    b.set_config(MoneyConfigWire {
        apps: vec![MoneyAppSources {
            package: BANK.into(),
            sources: vec![source()],
        }],
        retention: TransactionRetention::Forever,
        ..Default::default()
    });
    b
}

fn spent(key: &str, amount: i64, at_s: i64) -> MoneyNoticeWire {
    MoneyNoticeWire {
        key: key.into(),
        package: BANK.into(),
        app_label: "Example Bank".into(),
        title: "Financial Diary".into(),
        text: format!("You spent IDR {amount}.00 at Groceries."),
        posted_ms: at_s * 1000,
        when_ms: at_s * 1000,
    }
}

/// A row as a PC sends it: its own id, the phone's name for itself.
fn tx(key: &str, amount_minor: i64, at_s: i64) -> StoredTransaction {
    StoredTransaction {
        id: format!("tx_pc_{key}"),
        dedupe_id: make_dedupe_id(DEVICE, key, at_s),
        hw_serial: DEVICE.into(),
        package: BANK.into(),
        source_id: "bank_1".into(),
        app_label: "Example Bank".into(),
        source_type: MoneySourceType::Bank,
        sub_account: None,
        direction: TxDirection::Out,
        amount_minor,
        scale: 2,
        currency: "IDR".into(),
        category: "Groceries".into(),
        classification: TxClassification::Normal,
        manual_classification: None,
        manual_category: None,
        transfer_pair_id: None,
        linked_liability_event_id: None,
        linked_liability_source_id: None,
        linked_sub_account: None,
        transfer_hint: None,
        similarity_hash: None,
        statement_due_minor: None,
        statement_due_unix: None,
        timestamp_ms: at_s * 1000,
        rule_id: "bank-out".into(),
        note: None,
    }
}

fn bill(key: &str, at_s: i64) -> LiabilityEvent {
    LiabilityEvent {
        id: format!("le_pc_{key}"),
        dedupe_id: make_dedupe_id(DEVICE, key, at_s),
        hw_serial: DEVICE.into(),
        package: "com.example.later".into(),
        source_id: "later_1".into(),
        app_label: "Example Later".into(),
        source_type: MoneySourceType::Paylater,
        event_type: LiabilityEventType::BillPaid,
        sub_account: None,
        status: LiabilityEventStatus::UnmatchedNeedsReview,
        linked_tx_id: None,
        resolved_amount_minor: None,
        resolved_currency: None,
        scale: None,
        manual_locked: false,
        duplicate_of: None,
        timestamp_ms: at_s * 1000,
        rule_id: "later-paid".into(),
    }
}

fn add(b: &MoneyBook, records: Vec<MoneyRecord>) -> bool {
    b.add_older(records, NOW).unwrap()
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

#[test]
fn new_rows_are_added_under_the_id_a_later_read_would_give() {
    let read = book();
    read.ingest(vec![spent("k1", 100, T0)], NOW);
    let parsed = txs(&read).remove(0);
    let mut sent = tx("k1", parsed.amount_minor, T0);
    sent.rule_id = parsed.rule_id.clone();

    let b = book();
    assert!(add(&b, vec![MoneyRecord::Tx(sent)]));
    let got = txs(&b).remove(0);
    assert_eq!(got.id, parsed.id);
    assert_eq!(got.hw_serial, DEVICE);
    assert!(!b.ingest(vec![spent("k1", 100, T0)], NOW));
    assert_eq!(txs(&b).len(), 1);
}

#[test]
fn only_a_row_added_by_hand_brings_a_note() {
    let b = book();
    let mut sent = tx("k1", 100, T0);
    sent.note = Some("x".repeat(5000));
    assert!(add(&b, vec![MoneyRecord::Tx(sent)]));
    assert_eq!(txs(&b).remove(0).note, None);
}

#[test]
fn the_same_message_again_changes_nothing() {
    let b = book();
    let one = vec![
        MoneyRecord::Tx(tx("k1", 100, T0)),
        MoneyRecord::Tx(tx("k1", 100, T0)),
        MoneyRecord::Event(bill("b1", T0 + 5)),
    ];
    assert!(add(&b, one.clone()));
    let before = b.since(None, 0);
    assert_eq!(before.items.len(), 2);
    assert!(!add(&b, one));
    assert_eq!(b.since(None, 0), before);
}

#[test]
fn other_figures_under_one_identity_are_a_second_row() {
    let b = book();
    add(&b, vec![MoneyRecord::Tx(tx("k1", 100, T0))]);
    assert!(add(&b, vec![MoneyRecord::Tx(tx("k1", 200, T0))]));
    let mut ids: Vec<String> = txs(&b).into_iter().map(|t| t.dedupe_id).collect();
    ids.sort();
    let base = make_dedupe_id(DEVICE, "k1", T0);
    assert_eq!(ids, [base.clone(), format!("{base}::2")]);
    // A reuse number of the PC's own is not part of the identity.
    let mut again = tx("k1", 200, T0);
    again.dedupe_id = format!("{base}::7");
    assert!(!add(&b, vec![MoneyRecord::Tx(again)]));
}

#[test]
fn records_that_fail_the_check_are_skipped_and_the_rest_goes_on() {
    let change = |f: &dyn Fn(&mut StoredTransaction)| {
        let mut t = tx("bad", 100, T0);
        f(&mut t);
        MoneyRecord::Tx(t)
    };
    let long = "x".repeat(5000);
    let bad = vec![
        change(&|t| t.dedupe_id = make_dedupe_id("companion-other", "bad", T0)),
        change(&|t| t.dedupe_id = make_dedupe_id(DEVICE, &long, T0)),
        change(&|t| t.dedupe_id = format!("{DEVICE}::bad")),
        change(&|t| t.package = String::new()),
        change(&|t| t.package = long.clone()),
        change(&|t| t.source_id = long.clone()),
        change(&|t| t.app_label = long.clone()),
        change(&|t| t.currency = long.clone()),
        change(&|t| t.category = long.clone()),
        change(&|t| t.manual_category = Some(long.clone())),
        change(&|t| t.rule_id = long.clone()),
        change(&|t| t.sub_account = Some(long.clone())),
        change(&|t| t.amount_minor = -1),
        change(&|t| t.amount_minor = i64::MAX),
        change(&|t| t.statement_due_minor = Some(i64::MAX)),
        change(&|t| t.scale = 30),
        change(&|t| t.timestamp_ms = 0),
        change(&|t| t.timestamp_ms = (NOW + 90_000) * 1000),
        change(&|t| t.manual_classification = Some(TxClassification::PossibleTransfer)),
    ];
    for r in &bad {
        assert!(
            importable(r, DEVICE, TransactionRetention::Forever, NOW).is_none(),
            "{r:?}"
        );
    }
    // Too old for the phone's retention.
    let old = MoneyRecord::Tx(tx("old", 100, NOW - 400 * 86_400));
    assert!(importable(&old, DEVICE, TransactionRetention::OneYear, NOW).is_none());
    assert!(importable(&old, DEVICE, TransactionRetention::TwoYears, NOW).is_some());
    let b = book();
    let mut mixed = bad;
    mixed.push(MoneyRecord::Tx(tx("good", 100, T0)));
    assert!(add(&b, mixed));
    assert_eq!(txs(&b).len(), 1);
}

#[test]
fn a_full_book_refuses_the_whole_message() {
    let b = book();
    add(&b, vec![MoneyRecord::Tx(tx("k1", 100, T0))]);
    let before = b.to_bytes();
    let two = vec![
        MoneyRecord::Tx(tx("k2", 200, T0 + 1)),
        MoneyRecord::Tx(tx("k3", 300, T0 + 2)),
    ];
    assert!(b.add_older_limited(two.clone(), NOW, 2).is_err());
    assert_eq!(b.to_bytes(), before);
    let bills = vec![
        MoneyRecord::Event(bill("b1", T0)),
        MoneyRecord::Event(bill("b2", T0 + 5000)),
        MoneyRecord::Event(bill("b3", T0 + 10_000)),
    ];
    assert!(b.add_older_limited(bills, NOW + 20_000, 2).is_err());
    assert_eq!(b.to_bytes(), before);
    // Rows it already has take no room.
    assert!(!b
        .add_older_limited(vec![MoneyRecord::Tx(tx("k1", 100, T0))], NOW, 1)
        .unwrap());
    assert!(b.add_older_limited(two, NOW, 3).unwrap());
}

#[test]
fn rows_the_phone_had_keep_their_figures_and_choices() {
    let b = book();
    b.ingest(vec![spent("k1", 100, T0)], NOW);
    let id = txs(&b).remove(0).id;
    b.correct(
        MoneyOp::Classify {
            tx: id.clone(),
            class: Some(TxClassification::Ignored),
        },
        NOW,
    )
    .unwrap();
    let had = txs(&b).remove(0);
    let mut sent = tx("k2", 500, T0 + 10);
    sent.manual_classification = Some(TxClassification::Transfer);
    sent.manual_category = Some("Mine".into());
    sent.similarity_hash = Some("sim_pc".into());
    assert!(add(&b, vec![MoneyRecord::Tx(sent)]));
    let rows = txs(&b);
    assert_eq!(rows.iter().find(|t| t.id == id), Some(&had));
    let added = rows.iter().find(|t| t.id != id).unwrap();
    assert_eq!(
        added.manual_classification,
        Some(TxClassification::Transfer)
    );
    assert_eq!(added.classification, TxClassification::Transfer);
    assert_eq!(added.manual_category.as_deref(), Some("Mine"));
    assert_eq!(added.similarity_hash, None);
    assert!(!b.holds_similarity_hash());
}

#[test]
fn no_id_or_link_of_the_pc_survives_and_a_hand_link_waits() {
    let mut paid = tx("pay", 900, T0);
    paid.manual_classification = Some(TxClassification::DebtPayment);
    paid.linked_liability_event_id = Some("le_pc_b1".into());
    paid.linked_liability_source_id = Some("later_1".into());
    paid.linked_sub_account = Some("sa_pc".into());
    paid.transfer_pair_id = Some("pair_pc".into());
    let mut b1 = bill("b1", T0 + 3600 * 5);
    b1.manual_locked = true;
    b1.status = LiabilityEventStatus::Linked;
    b1.linked_tx_id = Some(paid.id.clone());
    b1.resolved_amount_minor = Some(900);
    b1.resolved_currency = Some("IDR".into());
    b1.scale = Some(2);
    b1.duplicate_of = Some("le_pc_b0".into());
    // Another payment close to the bill: matching must not take it for the hand link.
    let near = tx("near", 700, T0 + 3600 * 5 - 30);

    let b = MoneyBook::open(None, DEVICE.into()).unwrap();
    assert!(b
        .add_older(
            vec![
                MoneyRecord::Tx(paid),
                MoneyRecord::Tx(near),
                MoneyRecord::Event(b1),
            ],
            NOW + 86_000,
        )
        .unwrap());
    let ev = events(&b).remove(0);
    assert!(ev.manual_locked);
    assert_eq!(ev.status, LiabilityEventStatus::UnmatchedNeedsReview);
    assert_eq!(
        (ev.linked_tx_id, ev.duplicate_of, ev.resolved_amount_minor),
        (None, None, None)
    );
    for t in txs(&b) {
        assert_eq!(t.linked_liability_event_id, None);
        assert_eq!(t.linked_liability_source_id, None);
        assert_eq!(t.linked_sub_account, None);
        assert_eq!(t.transfer_pair_id, None);
        assert!(!t.id.contains("_pc_"));
    }
}

#[test]
fn totals_are_right_after_importing_a_pair_and_a_paid_bill() {
    let out = tx("out", 50_000, T0);
    let mut into = tx("in", 50_000, T0 + 20);
    into.package = "com.example.wallet".into();
    into.source_id = "wallet_1".into();
    into.source_type = MoneySourceType::Ewallet;
    into.direction = TxDirection::In;
    let payment = tx("pay", 900, T0 + 4000);
    let b = book();
    assert!(b
        .add_older(
            vec![
                MoneyRecord::Tx(out),
                MoneyRecord::Tx(into),
                MoneyRecord::Tx(payment),
                MoneyRecord::Event(bill("b1", T0 + 4010)),
                MoneyRecord::Tx(tx("shop", 700, T0 + 9000)),
            ],
            NOW + 9000,
        )
        .unwrap());
    let rows = txs(&b);
    let class = |key: &str| {
        rows.iter()
            .find(|t| t.dedupe_id == make_dedupe_id(DEVICE, key, t.timestamp_ms / 1000))
            .unwrap()
            .classification
    };
    assert_eq!(class("out"), TxClassification::Transfer);
    assert_eq!(class("in"), TxClassification::Transfer);
    assert_eq!(class("pay"), TxClassification::DebtPayment);
    assert_eq!(events(&b)[0].status, LiabilityEventStatus::Linked);
    let s = b.summary(MoneyPeriod::Month, None, (NOW + 9000) * 1000, 0);
    // Neither side of the transfer and not the bill payment: only the shop.
    assert_eq!((s.in_minor, s.out_minor), (0, 700));
}

#[test]
fn added_rows_are_marked_and_the_mark_survives_a_reload() {
    let b = book();
    b.ingest(vec![spent("k1", 100, T0)], NOW);
    // A file written before the field existed.
    let mut old: serde_json::Value = serde_json::from_slice(&b.to_bytes()).unwrap();
    old.as_object_mut().unwrap().remove("imported");
    let b = MoneyBook::open(Some(serde_json::to_vec(&old).unwrap()), DEVICE.into()).unwrap();
    assert!(add(&b, vec![MoneyRecord::Tx(tx("k2", 200, T0 + 1))]));
    let again = MoneyBook::open(Some(b.to_bytes()), DEVICE.into()).unwrap();
    let file: serde_json::Value = serde_json::from_slice(&again.to_bytes()).unwrap();
    let marked = file["imported"].as_array().unwrap();
    assert_eq!(marked.len(), 1);
    let added = txs(&again)
        .into_iter()
        .find(|t| t.dedupe_id == make_dedupe_id(DEVICE, "k2", T0 + 1))
        .unwrap();
    assert_eq!(marked[0], added.id.as_str());
}
