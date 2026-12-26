//! The phone's Money book: seq, sync, identity, corrections and the dashboard. Made-up apps
//! and amounts only.

use std::collections::HashSet;

use super::book::MoneyBook;
use super::summary::{days_from_civil, list_rows, summarize};
use super::types::*;
use super::wire::*;

const DEVICE: &str = "companion-dev1";
const BANK: &str = "com.example.bank";
const BANK2: &str = "com.example.bank2";

fn bank_source(id: &str) -> MoneySourceConfig {
    MoneySourceConfig {
        id: id.into(),
        source_type: MoneySourceType::Bank,
        rule_template: "generic_bank".into(),
        enabled: true,
        label: None,
    }
}

fn config() -> MoneyConfigWire {
    MoneyConfigWire {
        apps: vec![
            MoneyAppSources {
                package: BANK.into(),
                sources: vec![bank_source("bank_1")],
            },
            MoneyAppSources {
                package: BANK2.into(),
                sources: vec![bank_source("bank_2")],
            },
        ],
        ..Default::default()
    }
}

fn book() -> std::sync::Arc<MoneyBook> {
    let b = MoneyBook::open(None, DEVICE.into()).unwrap();
    b.set_config(config());
    b
}

fn notice(package: &str, key: &str, text: &str, posted_ms: i64, when_ms: i64) -> MoneyNoticeWire {
    MoneyNoticeWire {
        key: key.into(),
        package: package.into(),
        app_label: "Example Bank".into(),
        title: "Financial Diary".into(),
        text: text.into(),
        posted_ms,
        when_ms,
    }
}

fn spent(key: &str, amount: i64, at_s: i64) -> MoneyNoticeWire {
    notice(
        BANK,
        key,
        &format!("You spent IDR {amount}.00 at Groceries."),
        at_s * 1000,
        at_s * 1000,
    )
}

const T0: i64 = 1_700_000_000;
const NOW: i64 = T0 + 600;

fn all(b: &MoneyBook) -> MoneyBatch {
    b.since(None, 0)
}

fn tx_of(item: &MoneyItem) -> &StoredTransaction {
    match &item.record {
        MoneyRecord::Tx(tx) => tx,
        MoneyRecord::Event(_) => panic!("expected a transaction"),
    }
}

#[test]
fn every_change_gets_a_newer_seq() {
    let b = book();
    assert!(b.ingest(vec![spent("k1", 100, T0)], NOW));
    let first = all(&b);
    assert_eq!(first.items.len(), 1);
    assert_eq!(first.items[0].seq, 1);
    assert!(b.ingest(vec![spent("k2", 200, T0 + 1)], NOW));
    let id1 = tx_of(&first.items[0]).id.clone();

    // A correction of the first row is a change of that row: it moves to the front of the queue.
    let epoch = first.epoch.clone();
    assert!(b
        .correct(
            MoneyOp::Classify {
                tx: id1.clone(),
                class: Some(TxClassification::Ignored)
            },
            NOW
        )
        .unwrap());
    let news = b.since(Some(epoch), 2);
    assert_eq!(news.items.len(), 1);
    assert_eq!(news.items[0].seq, 3);
    assert_eq!(tx_of(&news.items[0]).id, id1);
    assert_eq!(news.up_to, 3);
    assert!(!news.more);
}

#[test]
fn pairing_resends_both_sides() {
    let b = book();
    b.ingest(
        vec![notice(
            BANK,
            "out1",
            "You spent IDR 500000.00 at Transfer.",
            T0 * 1000,
            T0 * 1000,
        )],
        NOW,
    );
    let epoch = all(&b).epoch;
    assert_eq!(b.since(Some(epoch.clone()), 0).items.len(), 1);
    b.ingest(
        vec![notice(
            BANK2,
            "in1",
            "You received IDR 500000.00 from J*** D*** at Income.",
            (T0 + 20) * 1000,
            (T0 + 20) * 1000,
        )],
        NOW,
    );
    // The new row and the old one that was just paired with it.
    let news = b.since(Some(epoch), 1);
    assert_eq!(news.items.len(), 2);
    for item in &news.items {
        let tx = tx_of(item);
        assert_eq!(tx.classification, TxClassification::Transfer, "{}", tx.id);
        assert!(tx.transfer_pair_id.is_some());
    }
}

#[test]
fn since_zero_returns_all_in_order() {
    let b = book();
    for i in 0..5 {
        b.ingest(vec![spent(&format!("k{i}"), 100 + i, T0 + i)], NOW);
    }
    let batch = all(&b);
    assert_eq!(batch.items.len(), 5);
    assert!(batch.items.windows(2).all(|w| w[0].seq < w[1].seq));
    assert_eq!(batch.up_to, 5);
    assert!(!batch.more);
}

#[test]
fn an_interrupted_sync_resumes_without_gap_or_double() {
    let b = book();
    let notices: Vec<_> = (0..1200)
        .map(|i| spent(&format!("k{i}"), 100 + i, T0 + i))
        .collect();
    assert!(b.ingest(notices, NOW));

    // The PC stores the first batch, then the link drops.
    let first = b.since(None, 0);
    assert_eq!(first.items.len(), MAX_BATCH_ITEMS);
    assert!(first.more);
    let mut seen: Vec<String> = first.items.iter().map(|i| tx_of(i).id.clone()).collect();

    // While it was away one row it already has changed.
    b.correct(
        MoneyOp::Classify {
            tx: seen[0].clone(),
            class: Some(TxClassification::Ignored),
        },
        NOW,
    )
    .unwrap();

    let mut cursor = first.up_to;
    loop {
        let next = b.since(Some(first.epoch.clone()), cursor);
        seen.extend(next.items.iter().map(|i| tx_of(i).id.clone()));
        cursor = next.up_to;
        if !next.more {
            break;
        }
    }
    let unique: HashSet<&String> = seen.iter().collect();
    assert_eq!(unique.len(), 1200, "gap");
    // Only the row that really changed arrives twice.
    assert_eq!(seen.len(), 1201, "double");
    assert_eq!(cursor, 1201);
}

#[test]
fn a_batch_stops_at_its_byte_limit_but_always_makes_progress() {
    let b = book();
    b.ingest(
        (0..10)
            .map(|i| spent(&format!("k{i}"), 100 + i, T0 + i))
            .collect(),
        NOW,
    );
    let one = b.since_limited(None, 0, MAX_BATCH_ITEMS, 1);
    assert_eq!(one.items.len(), 1);
    assert!(one.more);
    assert_eq!(one.up_to, one.items[0].seq);
}

#[test]
fn another_epoch_starts_from_zero() {
    let b = book();
    b.ingest(vec![spent("k1", 100, T0), spent("k2", 200, T0 + 1)], NOW);
    let epoch = all(&b).epoch;
    for asked in [Some("some-other-book".to_string()), None] {
        let batch = b.since(asked, 2);
        assert_eq!(batch.items.len(), 2);
        assert_eq!(batch.epoch, epoch);
    }
    assert!(b.since(Some(epoch), 2).items.is_empty());
}

#[test]
fn a_broken_file_is_an_error_not_an_empty_book() {
    let b = book();
    b.ingest(vec![spent("k1", 100, T0)], NOW);
    let bytes = b.to_bytes();
    let reopened = MoneyBook::open(Some(bytes.clone()), DEVICE.into()).unwrap();
    assert_eq!(all(&reopened), all(&b));
    assert_eq!(reopened.to_bytes(), bytes);

    for broken in [
        Vec::new(),
        b"not a book".to_vec(),
        bytes[..bytes.len() / 2].to_vec(),
    ] {
        match MoneyBook::open(Some(broken), DEVICE.into()) {
            Err(MoneyError::Unreadable { .. }) => {}
            other => panic!("expected Unreadable, got {:?}", other.map(|_| ())),
        }
    }
}

#[test]
fn a_cursor_ahead_of_the_book_starts_from_zero() {
    let b = book();
    b.ingest(vec![spent("k1", 100, T0), spent("k2", 200, T0 + 1)], NOW);
    let epoch = all(&b).epoch;
    // A PC holds seq 9 of this book, but the phone lost its newest changes.
    let batch = b.since(Some(epoch), 9);
    assert_eq!(batch.items.len(), 2);
    assert_eq!(batch.up_to, 2);
}

#[tokio::test]
async fn a_full_batch_fits_a_frame() {
    use crate::framing::{read_frame_skip_unknown, write_frame, MAX_FRAME};
    use crate::phone::PhoneMsg;
    let b = book();
    // Long texts are cut before they become records.
    let long = "x".repeat(100_000);
    let mut notices: Vec<_> = (0..600)
        .map(|i| spent(&format!("k{i}"), 100 + i, T0 + i))
        .collect();
    notices.push(notice(
        BANK,
        "big",
        &format!("You spent IDR 5.00 at {long}."),
        T0 * 1000,
        0,
    ));
    b.ingest(notices, NOW);
    let batch = b.since(None, 0);
    assert_eq!(batch.items.len(), MAX_BATCH_ITEMS);
    let msg = PhoneMsg::MoneyBatch {
        epoch: batch.epoch,
        from: batch.from,
        items: batch.items,
        up_to: batch.up_to,
        more: batch.more,
        removed: batch.removed,
    };
    let mut buf = Vec::new();
    write_frame(&mut buf, &msg).await.unwrap();
    assert!(buf.len() <= MAX_FRAME / 2, "{} bytes", buf.len());
    let got = read_frame_skip_unknown::<_, PhoneMsg>(&mut buf.as_slice())
        .await
        .unwrap();
    assert_eq!(got, Some(msg));
}

#[test]
fn the_identity_uses_when_and_falls_back_to_the_post_time() {
    let b = book();
    let text = "You spent IDR 100.00 at Groceries.";
    // `when` and the post time lie in different seconds: the identity takes `when`, the
    // record keeps the post time for ordering.
    b.ingest(
        vec![notice(
            BANK,
            "k1",
            text,
            (T0 + 90) * 1000 + 250,
            T0 * 1000 + 999,
        )],
        NOW,
    );
    let tx = tx_of(&all(&b).items[0]).clone();
    assert_eq!(tx.dedupe_id, format!("{DEVICE}::k1::{T0}"));
    assert_eq!(tx.timestamp_ms, (T0 + 90) * 1000);

    // No `when`: the post time is the identity.
    b.ingest(vec![notice(BANK, "k2", text, (T0 + 5) * 1000, 0)], NOW);
    let second = all(&b).items[1].clone();
    assert_eq!(
        tx_of(&second).dedupe_id,
        format!("{DEVICE}::k2::{}", T0 + 5)
    );

    // The same notification posted again later keeps its `when`: still the same record.
    assert!(!b.ingest(
        vec![notice(BANK, "k1", text, (T0 + 300) * 1000, T0 * 1000 + 999)],
        NOW
    ));
    assert_eq!(all(&b).items.len(), 2);
}

#[test]
fn an_update_with_other_figures_is_a_second_record() {
    let b = book();
    let at = T0 * 1000;
    let n = |amount: i64| {
        notice(
            BANK,
            "k1",
            &format!("You spent IDR {amount}.00 at Groceries."),
            at,
            at,
        )
    };
    assert!(b.ingest(vec![n(100)], NOW));
    assert!(b.ingest(vec![n(250)], NOW));
    assert!(b.ingest(vec![n(900)], NOW));
    let items = all(&b).items;
    assert_eq!(items.len(), 3);
    let dedupes: Vec<String> = items.iter().map(|i| tx_of(i).dedupe_id.clone()).collect();
    let base = format!("{DEVICE}::k1::{T0}");
    assert_eq!(
        dedupes,
        vec![base.clone(), format!("{base}::2"), format!("{base}::3")]
    );
    let ids: HashSet<&str> = items.iter().map(|i| tx_of(i).id.as_str()).collect();
    assert_eq!(ids.len(), 3);
    // Seen again, in any order, nothing new.
    assert!(!b.ingest(vec![n(250), n(100), n(900)], NOW));
    assert_eq!(all(&b).items.len(), 3);
}

#[test]
fn the_default_matching_window_is_the_desktops() {
    assert_eq!(MoneyConfigWire::default().transfer_window_minutes, 15);
}

#[test]
fn a_reused_identity_never_gets_a_number_that_is_taken() {
    let b = book();
    let text = |amount: i64| format!("You spent IDR {amount}.00 at Groceries.");
    let day = 86_400;
    // Same key and `when`; the first is posted long before the second.
    assert!(b.ingest(
        vec![notice(BANK, "k1", &text(100), T0 * 1000, T0 * 1000)],
        NOW
    ));
    let late = (T0 + 300 * day) * 1000;
    assert!(b.ingest(vec![notice(BANK, "k1", &text(250), late, T0 * 1000)], NOW));
    // Retention removes the first one only.
    let later = T0 + 400 * day;
    assert!(b.ingest(vec![spent("other", 5, T0 + 300 * day)], later));
    assert_eq!(all(&b).items.len(), 2, "the first record is gone");
    assert!(b.ingest(vec![notice(BANK, "k1", &text(900), late, T0 * 1000)], later));
    let items = all(&b).items;
    let ids: HashSet<&str> = items.iter().map(|i| tx_of(i).id.as_str()).collect();
    let dedupes: HashSet<&str> = items.iter().map(|i| tx_of(i).dedupe_id.as_str()).collect();
    assert_eq!(items.len(), 3);
    assert_eq!(ids.len(), 3, "two records share an id");
    assert_eq!(dedupes.len(), 3, "two records share an identity");
}

#[test]
fn an_update_with_the_same_figures_is_one_record() {
    let b = book();
    let at = T0 * 1000;
    let n = notice(BANK, "k1", "You spent IDR 100.00 at Groceries.", at, at);
    assert!(b.ingest(vec![n.clone()], NOW));
    // The same notification twice in one call is one record too.
    let b2 = book();
    assert!(b2.ingest(vec![n.clone(), n.clone()], NOW));
    assert_eq!(all(&b2).items.len(), 1);
    let mut again = n;
    again.title = "Financial Diary, updated".into();
    assert!(!b.ingest(vec![again], NOW));
    assert_eq!(all(&b).items.len(), 1);
}

#[test]
fn ingest_of_the_same_notice_changes_nothing() {
    let b = book();
    let n = spent("k1", 100, T0);
    assert!(b.ingest(vec![n.clone()], NOW));
    let before = b.to_bytes();
    assert!(!b.ingest(vec![n], NOW + 5));
    assert_eq!(b.to_bytes(), before);
}

#[test]
fn non_transactions_leave_no_trace() {
    let b = book();
    let before = b.to_bytes();
    let chatter = notice(
        BANK,
        "c1",
        "Your OTP is 123456, do not share.",
        T0 * 1000,
        0,
    );
    // A real transaction text, but from an app nobody configured.
    let stranger = notice(
        "com.example.other",
        "s1",
        "You spent IDR 100.00 at Groceries.",
        T0 * 1000,
        0,
    );
    assert!(!b.ingest(vec![chatter, stranger], NOW));
    assert_eq!(b.to_bytes(), before);
    assert!(all(&b).items.is_empty());
    let text = String::from_utf8_lossy(&b.to_bytes()).into_owned();
    assert!(!text.contains("OTP"));
}

#[test]
fn nothing_is_captured_while_capture_is_off() {
    let b = book();
    let mut cfg = b.config();
    cfg.capture_on = false;
    b.set_config(cfg);
    assert!(!b.ingest(vec![spent("k1", 100, T0)], NOW));
    assert!(all(&b).items.is_empty());
}

#[test]
fn the_wire_record_has_no_similarity_hash_but_keeps_rule_and_dedupe_ids() {
    let b = book();
    b.ingest(
        vec![notice(
            BANK,
            "k1",
            "You received IDR 100.00 from J*** D*** at Income.",
            T0 * 1000,
            0,
        )],
        NOW,
    );
    let tx = tx_of(&all(&b).items[0]).clone();
    assert_eq!(tx.similarity_hash, None);
    assert!(!tx.rule_id.is_empty());
    assert!(tx.dedupe_id.starts_with(DEVICE));
    // The book itself still holds it for its own matching.
    assert!(b.holds_similarity_hash());
}

#[test]
fn the_phone_corrects_and_nicknames_what_a_pc_asks() {
    let b = book();
    b.ingest(vec![spent("k1", 100, T0)], NOW);
    let id = tx_of(&all(&b).items[0]).id.clone();
    assert!(b
        .correct(
            MoneyOp::Classify {
                tx: id.clone(),
                class: Some(TxClassification::DebtPayment)
            },
            NOW
        )
        .unwrap());
    let tx = tx_of(&all(&b).items[0]).clone();
    assert_eq!(
        tx.manual_classification,
        Some(TxClassification::DebtPayment)
    );
    // An unknown id is refused and changes nothing.
    let before = b.to_bytes();
    assert!(matches!(
        b.correct(
            MoneyOp::Classify {
                tx: "nope".into(),
                class: None
            },
            NOW
        ),
        Err(MoneyError::Rejected { .. })
    ));
    assert_eq!(b.to_bytes(), before);
    // A nickname for a sub-account the book does not have is refused too.
    assert!(matches!(
        b.correct(
            MoneyOp::Nickname {
                sub_account: "sa_missing".into(),
                name: Some("Daily".into())
            },
            NOW
        ),
        Err(MoneyError::Rejected { .. })
    ));
}

#[test]
fn a_changed_setting_bumps_the_revision_and_applies_the_caps() {
    let b = book();
    let rev = b.config().revision;
    assert!(rev > 0);
    b.set_config(b.config());
    assert_eq!(b.config().revision, rev, "same settings, same revision");
    let mut cfg = b.config();
    cfg.transfer_window_minutes = 1000;
    cfg.apps.extend((0..500).map(|i| MoneyAppSources {
        package: format!("p{i}"),
        sources: vec![],
    }));
    b.set_config(cfg);
    let got = b.config();
    assert_eq!(got.revision, rev + 1);
    assert_eq!(got.transfer_window_minutes, 60);
    assert_eq!(got.apps.len(), MAX_MONEY_APPS);
}

// ---- the shared summary cases ----

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Cases {
    cases: Vec<Case>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Case {
    name: String,
    now: String,
    utc_offset_min: i32,
    period: MoneyPeriod,
    currency: Option<String>,
    #[serde(default)]
    large_income: std::collections::HashMap<String, i64>,
    transactions: Vec<CaseTx>,
    #[serde(default)]
    events: Vec<CaseEvent>,
    expect: Expect,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct CaseTx {
    id: String,
    at: String,
    dir: TxDirection,
    amount: i64,
    currency: String,
    class: TxClassification,
    category: String,
    manual_category: Option<String>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct CaseEvent {
    id: String,
    at: String,
    status: LiabilityEventStatus,
    duplicate_of: Option<String>,
}

#[derive(serde::Deserialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Expect {
    currency: Option<String>,
    totals: Totals,
    review: u32,
    large_income_ids: Vec<String>,
    daily: Vec<(String, i64, i64)>,
    categories: Vec<(String, i64, u32, u32)>,
    rows: std::collections::BTreeMap<String, Vec<String>>,
}

#[derive(serde::Deserialize, Debug, PartialEq)]
struct Totals {
    #[serde(rename = "in")]
    in_: (i64, u32),
    out: (i64, u32),
    net: (i64, u32),
}

/// `YYYY-MM-DD HH:MM` on the wall clock of the case's offset.
fn at(wall: &str, offset_min: i32) -> i64 {
    let (d, t) = wall.split_once(' ').unwrap();
    let mut dp = d.split('-').map(|p| p.parse::<i64>().unwrap());
    let (y, m, day) = (dp.next().unwrap(), dp.next().unwrap(), dp.next().unwrap());
    let mut tp = t.split(':').map(|p| p.parse::<i64>().unwrap());
    let (h, mi) = (tp.next().unwrap(), tp.next().unwrap());
    days_from_civil(y, m as u32, day as u32) * 86_400_000 + (h * 60 + mi) * 60_000
        - offset_min as i64 * 60_000
}

fn stored(c: &CaseTx, off: i32) -> StoredTransaction {
    StoredTransaction {
        id: c.id.clone(),
        dedupe_id: format!("D::{}", c.id),
        hw_serial: "D".into(),
        package: BANK.into(),
        source_id: "bank_1".into(),
        app_label: "Example Bank".into(),
        source_type: MoneySourceType::Bank,
        sub_account: None,
        direction: c.dir,
        amount_minor: c.amount,
        scale: 2,
        currency: c.currency.clone(),
        category: c.category.clone(),
        classification: c.class,
        manual_classification: None,
        manual_category: c.manual_category.clone(),
        transfer_pair_id: None,
        linked_liability_event_id: None,
        linked_liability_source_id: None,
        linked_sub_account: None,
        transfer_hint: None,
        similarity_hash: None,
        statement_due_minor: None,
        statement_due_unix: None,
        timestamp_ms: at(&c.at, off),
        rule_id: "r".into(),
        note: None,
    }
}

fn stored_event(c: &CaseEvent, off: i32) -> LiabilityEvent {
    LiabilityEvent {
        id: c.id.clone(),
        dedupe_id: format!("D::{}", c.id),
        hw_serial: "D".into(),
        package: BANK.into(),
        source_id: "bank_1".into(),
        app_label: "Example Bank".into(),
        source_type: MoneySourceType::Paylater,
        event_type: LiabilityEventType::BillPaid,
        sub_account: None,
        status: c.status,
        linked_tx_id: None,
        resolved_amount_minor: None,
        resolved_currency: None,
        scale: None,
        manual_locked: false,
        duplicate_of: c.duplicate_of.clone(),
        timestamp_ms: at(&c.at, off),
        rule_id: "r".into(),
    }
}

#[test]
fn summary_matches_the_shared_cases() {
    let cases: Cases = serde_json::from_str(include_str!(
        "../../../../src/lib/testdata/money_summary_cases.json"
    ))
    .unwrap();
    assert!(!cases.cases.is_empty());
    for c in cases.cases {
        let off = c.utc_offset_min;
        let vault = TransactionsVault {
            transactions: c.transactions.iter().map(|t| stored(t, off)).collect(),
            liability_events: c.events.iter().map(|e| stored_event(e, off)).collect(),
            ..Default::default()
        };
        let cfg = MoneyConfigWire {
            large_income: c
                .large_income
                .iter()
                .map(|(k, v)| LargeIncomeLimit {
                    currency: k.clone(),
                    minor: *v,
                })
                .collect(),
            ..Default::default()
        };
        let now = at(&c.now, off);
        let s = summarize(&vault, &cfg, c.period, c.currency.as_deref(), now, off);
        let mut rows = std::collections::BTreeMap::new();
        for (name, direction) in [
            ("all", MoneyDirectionFilter::All),
            ("in", MoneyDirectionFilter::In),
            ("out", MoneyDirectionFilter::Out),
            ("transfers", MoneyDirectionFilter::Transfers),
            ("debt_payment", MoneyDirectionFilter::DebtPayment),
            ("needs_review", MoneyDirectionFilter::NeedsReview),
        ] {
            let filter = MoneyFilter {
                period: c.period,
                direction,
                currency: s.currency.clone(),
                source: None,
                now_ms: now,
                utc_offset_min: off,
            };
            rows.insert(
                name.to_string(),
                list_rows(&vault, &cfg, &filter, 0, 1000)
                    .into_iter()
                    .map(|r| r.id)
                    .collect::<Vec<_>>(),
            );
        }
        let got = Expect {
            currency: s.currency.clone(),
            totals: Totals {
                in_: (s.in_minor, s.in_count),
                out: (s.out_minor, s.out_count),
                net: (s.net_minor, s.net_count),
            },
            review: s.review_count,
            large_income_ids: s.large_incomes.iter().map(|r| r.id.clone()).collect(),
            daily: s
                .daily
                .iter()
                .map(|d| (d.date_key.clone(), d.in_minor, d.out_minor))
                .collect(),
            categories: s
                .categories
                .iter()
                .map(|x| (x.category.clone(), x.total_minor, x.count, x.share_pct))
                .collect(),
            rows,
        };
        assert_eq!(got, c.expect, "case {}", c.name);
    }
}

#[test]
fn a_batch_says_where_it_was_built_from() {
    let b = book();
    b.ingest(vec![spent("k1", 100, T0), spent("k2", 200, T0 + 1)], NOW);
    let first = b.since(None, 0);
    assert_eq!(first.from, 0, "a PC with nothing starts at 0");
    // Built for the cursor the PC holds.
    let up = b.since(Some(first.epoch.clone()), 1);
    assert_eq!(up.from, 1);
    // Another book, or a PC that is ahead of this one, starts over: 0.
    assert_eq!(b.since(Some("other".into()), 2).from, 0);
    assert_eq!(b.since(Some(first.epoch.clone()), 99).from, 0);
    // A limited batch is built from the same place as its first row.
    let limited = b.since_limited(Some(first.epoch.clone()), 0, 1, MAX_BATCH_BYTES);
    assert_eq!((limited.from, limited.more), (0, true));
    let rest = b.since_limited(Some(first.epoch), limited.up_to, 1, MAX_BATCH_BYTES);
    assert_eq!(rest.from, limited.up_to);
}

#[test]
fn left_out_rows_show_under_their_own_filter_and_no_other() {
    let b = book();
    b.ingest(vec![spent("k1", 100, T0), spent("k2", 200, T0 + 1)], NOW);
    let id = tx_of(&all(&b).items[0]).id.clone();
    assert!(b
        .correct(
            MoneyOp::Classify {
                tx: id.clone(),
                class: Some(TxClassification::Ignored)
            },
            NOW
        )
        .unwrap());
    let rows = |direction| {
        b.rows(
            MoneyFilter {
                period: MoneyPeriod::Month,
                direction,
                currency: None,
                source: None,
                now_ms: NOW * 1000,
                utc_offset_min: 0,
            },
            0,
            100,
        )
    };
    let ids = |direction| {
        rows(direction)
            .into_iter()
            .map(|r| r.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(MoneyDirectionFilter::LeftOut), vec![id.clone()]);
    for other in [
        MoneyDirectionFilter::All,
        MoneyDirectionFilter::In,
        MoneyDirectionFilter::Out,
        MoneyDirectionFilter::Transfers,
        MoneyDirectionFilter::DebtPayment,
        MoneyDirectionFilter::NeedsReview,
    ] {
        assert!(!ids(other).contains(&id), "{other:?}");
    }
    // Back to automatic: it leaves the filter and returns to the list.
    assert!(b
        .correct(
            MoneyOp::Classify {
                tx: id.clone(),
                class: None
            },
            NOW
        )
        .unwrap());
    assert!(ids(MoneyDirectionFilter::LeftOut).is_empty());
    assert!(ids(MoneyDirectionFilter::All).contains(&id));
}

#[test]
fn a_row_carries_its_sub_account_and_the_class_the_user_chose() {
    let b = book();
    b.ingest(vec![spent("k1", 100, T0)], NOW);
    let mut tx = tx_of(&all(&b).items[0]).clone();
    let filter = MoneyFilter {
        period: MoneyPeriod::Month,
        direction: MoneyDirectionFilter::All,
        currency: None,
        source: None,
        now_ms: NOW * 1000,
        utc_offset_min: 0,
    };
    let one = |tx: &StoredTransaction| {
        let vault = TransactionsVault {
            transactions: vec![tx.clone()],
            ..Default::default()
        };
        list_rows(&vault, &MoneyConfigWire::default(), &filter, 0, 10).remove(0)
    };
    let plain = one(&tx);
    assert_eq!(
        (plain.sub_account.as_deref(), plain.manual_class),
        (None, None)
    );
    assert!(!plain.corrected);
    tx.sub_account = Some("sa_1".into());
    tx.manual_classification = Some(TxClassification::Transfer);
    tx.classification = TxClassification::Transfer;
    let row = one(&tx);
    assert_eq!(row.sub_account.as_deref(), Some("sa_1"));
    assert_eq!(row.manual_class, Some(TxClassification::Transfer));
    assert!(row.corrected);
}

#[test]
fn a_batch_that_is_cut_short_stops_its_cursor_at_the_last_item_kept() {
    let b = book();
    b.ingest(
        (0..MAX_BATCH_ITEMS as i64 + 5)
            .map(|i| spent(&format!("k{i}"), 100 + i, T0 + i))
            .collect(),
        NOW,
    );
    // A sender that does not keep to the limit: the receiver cuts, and must not move its
    // cursor past what it kept.
    let long = b.since_limited(None, 0, MAX_BATCH_ITEMS + 5, usize::MAX);
    assert_eq!(long.items.len(), MAX_BATCH_ITEMS + 5);
    assert!(!long.more);
    let cut = cap_batch(long);
    assert_eq!(cut.items.len(), MAX_BATCH_ITEMS);
    assert_eq!(cut.up_to, cut.items.last().unwrap().seq);
    assert!(cut.more);
    // A batch within the limits is left alone.
    let fine = all(&book());
    assert_eq!(cap_batch(fine.clone()), fine);
}

#[test]
fn a_note_from_a_peer_is_cut_to_the_limit() {
    let b = book();
    b.ingest(vec![spent("k", 100, T0)], NOW);
    let mut batch = all(&b);
    for item in &mut batch.items {
        if let MoneyRecord::Tx(t) = &mut item.record {
            t.note = Some("é".repeat(201));
        }
    }
    let cut = cap_batch(batch);
    let MoneyRecord::Tx(t) = &cut.items[0].record else {
        panic!("a transaction");
    };
    assert_eq!(t.note, Some("é".repeat(200)));
}
