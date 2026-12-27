//! The merge rules, on made-up rows and without a disk.
use super::*;
use crate::phone_files::parse_dumpsys_notifications_rich;
use crate::phone_hub::feed::PhoneHubNotification;
use crate::phone_hub::money::{load_rules_for_dir, parse_notification_for_sources};
use anyleap_proto::money::book::MoneyBook;
use anyleap_proto::money::manual::{put_row, ManualTx};
use anyleap_proto::money::parse::ParsedMoneyOutcome;
use anyleap_proto::money::types::{
    AppNotificationPolicy, LiabilityEventType, MoneySourceConfig, MoneySourceType, RetentionPolicy,
    TxDirection,
};
use anyleap_proto::money::wire::{MoneyAppSources, MoneyItem, MoneyNoticeWire};

const FROM: &str = "companion-dev1";
const TO: &str = "HW1";
const BANK: &str = "com.example.bank";
const T0: i64 = 1_700_000_000;
const NOW_MS: i64 = (T0 + 600) * 1000;

fn names() -> Names<'static> {
    Names { from: FROM, to: TO }
}

fn tx(id: &str, dedupe: &str, amount: i64) -> StoredTransaction {
    StoredTransaction {
        id: id.into(),
        dedupe_id: dedupe.into(),
        hw_serial: TO.into(),
        package: BANK.into(),
        source_id: "bank_1".into(),
        app_label: "Example Bank".into(),
        source_type: MoneySourceType::Bank,
        sub_account: None,
        direction: TxDirection::Out,
        amount_minor: amount,
        scale: 2,
        currency: "IDR".into(),
        category: String::new(),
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
        timestamp_ms: (T0 + 5) * 1000,
        rule_id: "r1".into(),
        note: None,
    }
}

fn event(id: &str, dedupe: &str) -> LiabilityEvent {
    LiabilityEvent {
        id: id.into(),
        dedupe_id: dedupe.into(),
        hw_serial: TO.into(),
        package: BANK.into(),
        source_id: "card_1".into(),
        app_label: "Example Bank".into(),
        source_type: MoneySourceType::CreditCard,
        event_type: LiabilityEventType::BillPaid,
        sub_account: None,
        status: LiabilityEventStatus::UnmatchedNeedsReview,
        linked_tx_id: None,
        resolved_amount_minor: None,
        resolved_currency: None,
        scale: None,
        manual_locked: false,
        duplicate_of: None,
        timestamp_ms: (T0 + 5) * 1000,
        rule_id: "r2".into(),
    }
}

fn batch(epoch: &str, up_to: u64, more: bool, records: Vec<MoneyRecord>) -> MoneyBatch {
    MoneyBatch {
        epoch: epoch.into(),
        from: 0,
        items: records
            .into_iter()
            .enumerate()
            .map(|(i, record)| MoneyItem {
                seq: i as u64 + 1,
                record,
            })
            .collect(),
        up_to,
        more,
        removed: Vec::new(),
    }
}

fn built_from(from: u64, mut b: MoneyBatch) -> MoneyBatch {
    b.from = from;
    b
}

fn store(vault: &mut TransactionsVault, sync: &mut PhoneMoneySync, b: MoneyBatch) -> Option<Ask> {
    store_batch(vault, sync, b, &names(), NOW_MS).ask
}

#[test]
fn an_adb_row_and_its_phone_twin_are_one_row() {
    // The notification as adb's dump shows it. `key=` is what the Companion reads from the
    // system as the notification's key.
    let key = "0|com.example.bank|7|null|10100";
    let dumpsys = format!(
        r#"Current Notification Manager state:
  Notification List:
    NotificationRecord(0x0123abcd: pkg={BANK} user=UserHandle{{0}} id=7 tag=null importance=4 key={key}: Notification(channel=dm flags=AUTO_CANCEL category=msg vis=PRIVATE))
      key={key}
      notification=
            when={when}
            extras={{
                android.title=String (Financial Diary)
                android.text=String (You spent IDR 5000.00 at Groceries.)
            }}
      mCreationTimeMs={created}
"#,
        when = T0 * 1000,
        created = (T0 + 3) * 1000 + 999,
    );
    let adb = parse_dumpsys_notifications_rich(&dumpsys);
    assert_eq!(adb.len(), 1);
    assert_eq!(adb[0].base.key, key, "adb's key is the Companion's key");
    let item = PhoneHubNotification {
        key: adb[0].base.key.clone(),
        package: adb[0].base.package.clone(),
        app_label: "Example Bank".into(),
        title: adb[0].base.title.clone(),
        text: adb[0].base.text.clone(),
        posted_unix: adb[0].base.posted_unix,
        identity_unix: adb[0].base.posted_unix,
        dismissable: false,
    };
    let source = MoneySourceConfig {
        id: "bank_1".into(),
        source_type: MoneySourceType::Bank,
        rule_template: "generic_bank".into(),
        enabled: true,
        label: None,
    };
    let policy = AppNotificationPolicy {
        retention: RetentionPolicy::Transactions,
        retention_days: 30,
        money_sources: vec![source.clone()],
        sensitive: true,
    };
    let mut vault = TransactionsVault::default();
    let rules = load_rules_for_dir(None);
    let Some(ParsedMoneyOutcome::Transaction(own)) =
        parse_notification_for_sources(&rules, TO, &item, &policy, T0 + 10, &vault.rule_salt)
    else {
        panic!("the adb road parsed no transaction");
    };
    vault.transactions.push(own);

    // The phone read the same notification, posted in another second.
    let book = MoneyBook::open(None, FROM.into()).unwrap();
    book.set_config(MoneyConfigWire {
        apps: vec![MoneyAppSources {
            package: BANK.into(),
            sources: vec![source],
        }],
        ..Default::default()
    });
    book.ingest(
        vec![MoneyNoticeWire {
            key: key.into(),
            package: BANK.into(),
            app_label: "Example Bank".into(),
            title: "Financial Diary".into(),
            text: "You spent IDR 5000.00 at Groceries.".into(),
            posted_ms: (T0 + 100) * 1000,
            when_ms: T0 * 1000,
        }],
        T0 + 200,
    );
    let sent = book.since(None, 0);
    assert_eq!(sent.items.len(), 1);

    let mut sync = PhoneMoneySync::default();
    store(&mut vault, &mut sync, sent);
    assert_eq!(vault.transactions.len(), 1, "one notification, one row");
    let row = &vault.transactions[0];
    assert_eq!(row.hw_serial, TO);
    assert!(sync.from_phone.contains(&row.id));
    assert!(row.dedupe_id.starts_with("HW1::"));
}

#[test]
fn a_correction_on_the_old_row_becomes_pending() {
    let mut old = tx("old1", "HW1::k::1", 5000);
    old.manual_classification = Some(TxClassification::Transfer);
    old.classification = TxClassification::Transfer;
    let mut vault = TransactionsVault::default();
    vault.transactions.push(old);
    let mut sync = PhoneMoneySync::default();
    // The phone saw it as a plain spending.
    let new = tx("new1", "companion-dev1::k::1", 5000);
    store(
        &mut vault,
        &mut sync,
        batch("e", 1, false, vec![MoneyRecord::Tx(new)]),
    );
    assert_eq!(vault.transactions.len(), 1);
    assert_eq!(vault.transactions[0].id, "new1");
    assert_eq!(
        sync.pending,
        vec![MoneyOp::Classify {
            tx: "new1".into(),
            class: Some(TxClassification::Transfer)
        }]
    );
    // It applies on the PC at once.
    assert_eq!(
        vault.transactions[0].classification,
        TxClassification::Transfer
    );
}

#[test]
fn an_uncorrected_row_with_other_figures_is_still_the_twin() {
    // The phone read the figures from the system's own text: they win over what the PC parsed.
    let mut vault = TransactionsVault::default();
    vault.transactions.push(tx("old1", "HW1::k::1", 5000));
    let mut sync = PhoneMoneySync::default();
    let other = tx("new1", "companion-dev1::k::1", 7000);
    store(
        &mut vault,
        &mut sync,
        batch("e", 1, false, vec![MoneyRecord::Tx(other)]),
    );
    assert_eq!(vault.transactions.len(), 1);
    assert_eq!(vault.transactions[0].id, "new1");
}

#[test]
fn a_row_the_user_corrected_is_not_replaced_by_one_with_other_figures() {
    let mut vault = TransactionsVault::default();
    let mut old = tx("old1", "HW1::k::1", 5000);
    old.manual_classification = Some(TxClassification::Transfer);
    vault.transactions.push(old);
    let mut sync = PhoneMoneySync::default();
    let other = tx("new1", "companion-dev1::k::1", 7000);
    store(
        &mut vault,
        &mut sync,
        batch("e", 1, false, vec![MoneyRecord::Tx(other)]),
    );
    assert_eq!(vault.transactions.len(), 2);
    assert!(vault.transactions.iter().any(|t| t.id == "old1"));
}

#[test]
fn links_to_the_old_id_are_rewritten() {
    let mut old_tx = tx("old_tx", "HW1::k::1", 5000);
    old_tx.linked_liability_event_id = Some("old_ev".into());
    old_tx.transfer_pair_id = Some("pair_old".into());
    let mut partner = tx("partner", "HW1::p::1", 5000);
    partner.direction = TxDirection::In;
    partner.transfer_pair_id = Some("pair_old".into());
    let mut old_ev = event("old_ev", "HW1::e::1");
    old_ev.linked_tx_id = Some("old_tx".into());
    old_ev.status = LiabilityEventStatus::Linked;
    old_ev.manual_locked = true;
    let mut vault = TransactionsVault::default();
    vault.transactions.extend([old_tx, partner]);
    vault.liability_events.push(old_ev);

    let mut sync = PhoneMoneySync::default();
    let mut new_tx = tx("new_tx", "companion-dev1::k::1", 5000);
    new_tx.transfer_pair_id = Some("pair_new".into());
    let new_ev = event("new_ev", "companion-dev1::e::1");
    store(
        &mut vault,
        &mut sync,
        batch(
            "e",
            2,
            false,
            vec![MoneyRecord::Tx(new_tx), MoneyRecord::Event(new_ev)],
        ),
    );
    let dump = serde_json::to_string(&vault).unwrap();
    assert!(
        !dump.contains("old_tx") && !dump.contains("old_ev"),
        "{dump}"
    );
    let ev = &vault.liability_events[0];
    assert_eq!(ev.id, "new_ev");
    assert_eq!(
        sync.pending,
        vec![MoneyOp::Resolve {
            event: "new_ev".into(),
            tx: Some("new_tx".into()),
            ignore: false
        }]
    );
    // The partner follows the phone row's pairing.
    let partner = vault
        .transactions
        .iter()
        .find(|t| t.id == "partner")
        .unwrap();
    assert_eq!(partner.transfer_pair_id.as_deref(), Some("pair_new"));
}

#[test]
fn phone_rows_are_not_reclassified_on_the_pc() {
    let pair = |id: &str, dedupe: &str, direction| {
        let mut t = tx(id, dedupe, 5000);
        t.direction = direction;
        if direction == TxDirection::In {
            t.source_id = "bank_2".into();
        }
        t.timestamp_ms = (T0 + 5) * 1000;
        t
    };
    let mut vault = TransactionsVault::default();
    let mut sync = PhoneMoneySync::default();
    // Two of the phone's rows that the PC's matching would pair.
    let a = pair("pa", "companion-dev1::a::1", TxDirection::Out);
    let b = pair("pb", "companion-dev1::b::1", TxDirection::In);
    store(
        &mut vault,
        &mut sync,
        batch("e", 2, false, vec![MoneyRecord::Tx(a), MoneyRecord::Tx(b)]),
    );
    // And two the PC captured itself.
    vault
        .transactions
        .push(pair("xa", "HW1::a::2", TxDirection::Out));
    vault
        .transactions
        .push(pair("xb", "HW1::b::2", TxDirection::In));
    let syncs = PhoneSyncs::from([("dev1".to_string(), sync)]);
    recompute_own(&mut vault, &syncs, 15);
    let by = |id: &str| vault.transactions.iter().find(|t| t.id == id).unwrap();
    assert!(by("xa").transfer_pair_id.is_some(), "the PC pairs its own");
    assert_eq!(by("xa").transfer_pair_id, by("xb").transfer_pair_id);
    assert!(by("pa").transfer_pair_id.is_none());
    assert!(by("pb").transfer_pair_id.is_none());
    assert_eq!(by("pa").classification, TxClassification::Normal);
}

#[test]
fn old_pc_rows_survive_a_new_epoch() {
    let mut vault = TransactionsVault::default();
    vault.transactions.push(tx("mine", "HW1::own::1", 1000));
    let mut sync = PhoneMoneySync {
        epoch: Some("a".into()),
        seq: 40,
        ..Default::default()
    };
    store(
        &mut vault,
        &mut sync,
        batch(
            "b",
            1,
            false,
            vec![MoneyRecord::Tx(tx("n1", "companion-dev1::z::1", 2000))],
        ),
    );
    assert_eq!(vault.transactions.len(), 2);
    assert_eq!((sync.epoch.as_deref(), sync.seq), (Some("b"), 1));
}

#[test]
fn a_phone_behind_the_pc_resyncs_without_looping() {
    let mut vault = TransactionsVault::default();
    let mut sync = PhoneMoneySync {
        epoch: Some("e".into()),
        seq: 10,
        ..Default::default()
    };
    // The phone's book is at 4: its batch has rows and a lower cursor.
    let one = vec![MoneyRecord::Tx(tx("n1", "companion-dev1::z::1", 2000))];
    let ask = store(&mut vault, &mut sync, batch("e", 4, false, one));
    assert_eq!(ask, Some((Some("e".into()), 4)));
    // Asked at 4, it has nothing newer: the exchange ends.
    assert_eq!(
        store(
            &mut vault,
            &mut sync,
            built_from(4, batch("e", 4, false, vec![]))
        ),
        None
    );
    // A lower cursor alone, with no rows, asks once more as well.
    sync.seq = 9;
    assert_eq!(
        store(&mut vault, &mut sync, batch("e", 4, false, vec![])),
        Some((Some("e".into()), 4))
    );
    assert_eq!(
        store(
            &mut vault,
            &mut sync,
            built_from(4, batch("e", 4, false, vec![]))
        ),
        None
    );
    // `more` always asks again.
    assert!(store(
        &mut vault,
        &mut sync,
        built_from(4, batch("e", 4, true, vec![]))
    )
    .is_some());
}

#[test]
fn a_batch_from_before_a_reset_cannot_skip_rows() {
    let row = |n: &str| {
        vec![MoneyRecord::Tx(tx(
            n,
            &format!("companion-dev1::z::{n}"),
            2000,
        ))]
    };
    let mut vault = TransactionsVault::default();
    // The PC cleared its cursor (history was switched off): it has no epoch and no rows.
    let mut sync = PhoneMoneySync::default();
    // A batch the phone built from its seq 5 before that is dropped: taking it would move the
    // cursor to 9 over rows 1 to 5 this PC never got. The PC asks from nothing.
    let stale = built_from(5, batch("e", 9, false, row("n1")));
    assert_eq!(store(&mut vault, &mut sync, stale), Some((None, 0)));
    assert!(vault.transactions.is_empty());
    assert_eq!((sync.epoch.clone(), sync.seq), (None, 0));
    // The answer to that question starts at 0 and is taken.
    let whole = batch("e", 9, false, row("n1"));
    assert_eq!(
        store(&mut vault, &mut sync, whole),
        Some((Some("e".into()), 9))
    );
    assert_eq!((sync.epoch.clone(), sync.seq), (Some("e".into()), 9));
    assert_eq!(vault.transactions.len(), 1);
    // Same epoch, built above the cursor: dropped, asked again at the cursor.
    let gap = built_from(12, batch("e", 15, false, row("n2")));
    assert_eq!(
        store(&mut vault, &mut sync, gap),
        Some((Some("e".into()), 9))
    );
    assert_eq!(vault.transactions.len(), 1);
    // Another epoch is taken only from 0.
    let other = built_from(3, batch("f", 4, false, row("n3")));
    assert_eq!(
        store(&mut vault, &mut sync, other),
        Some((Some("e".into()), 9))
    );
    let restart = batch("f", 4, false, row("n3"));
    assert_eq!(
        store(&mut vault, &mut sync, restart),
        Some((Some("f".into()), 4))
    );
    assert_eq!((sync.epoch.clone(), sync.seq), (Some("f".into()), 4));
    // The question it was asked is answered at or below the cursor, which is always taken:
    // a dropped batch cannot start a loop.
    let again = built_from(4, batch("f", 4, false, vec![]));
    assert_eq!(store(&mut vault, &mut sync, again), None);
}

#[test]
fn a_pending_correction_survives_a_newer_version_from_the_phone() {
    let mut vault = TransactionsVault::default();
    let mut sync = PhoneMoneySync::default();
    store(
        &mut vault,
        &mut sync,
        batch(
            "e",
            1,
            false,
            vec![MoneyRecord::Tx(tx("n1", "companion-dev1::z::1", 2000))],
        ),
    );
    queue(
        &mut sync,
        MoneyOp::Classify {
            tx: "n1".into(),
            class: Some(TxClassification::Transfer),
        },
    );
    // A newer version of the row arrives before the phone has the correction.
    let mut newer = tx("n1", "companion-dev1::z::1", 2000);
    newer.category = "food".into();
    store(
        &mut vault,
        &mut sync,
        batch("e", 2, false, vec![MoneyRecord::Tx(newer)]),
    );
    let row = &vault.transactions[0];
    assert_eq!(row.category, "food", "the phone's version is taken");
    assert_eq!(row.classification, TxClassification::Transfer);
    assert_eq!(row.manual_classification, Some(TxClassification::Transfer));
    assert_eq!(sync.pending.len(), 1);
}

#[test]
fn gone_ends_a_pending_correction_and_failed_keeps_it() {
    let op = MoneyOp::Classify {
        tx: "n1".into(),
        class: None,
    };
    let mut sync = PhoneMoneySync::default();
    let mut vault = TransactionsVault::default();
    queue(&mut sync, op.clone());
    for kept in [
        ActionResult::Failed,
        ActionResult::NotAllowed,
        ActionResult::NeedsUser,
    ] {
        finish(&mut vault, &mut sync, &op, kept);
        assert_eq!(sync.pending.len(), 1, "{kept:?} keeps it");
    }
    // A newer correction of the same row is not ended by the answer to the old one.
    let newer = MoneyOp::Classify {
        tx: "n1".into(),
        class: Some(TxClassification::Ignored),
    };
    queue(&mut sync, newer.clone());
    finish(&mut vault, &mut sync, &op, ActionResult::Ok);
    assert_eq!(sync.pending, vec![newer.clone()]);
    finish(&mut vault, &mut sync, &newer, ActionResult::Gone);
    assert!(sync.pending.is_empty());
}

#[test]
fn rows_over_the_wire_limit_are_cut_and_the_cap_holds() {
    let mut vault = TransactionsVault::default();
    let mut sync = PhoneMoneySync::default();
    let records: Vec<MoneyRecord> = (0..600)
        .map(|i| {
            MoneyRecord::Tx(tx(
                &format!("n{i}"),
                &format!("companion-dev1::k::{i}"),
                100,
            ))
        })
        .collect();
    store(&mut vault, &mut sync, batch("e", 600, false, records));
    assert_eq!(
        vault.transactions.len(),
        anyleap_proto::money::wire::MAX_BATCH_ITEMS
    );
}

#[test]
fn a_reused_identity_keeps_both_rows_and_one_twin() {
    // The PC read the notification once; the phone has it twice (`::2` is the reuse).
    let mut vault = TransactionsVault::default();
    vault.transactions.push(tx("old1", "HW1::k::1", 5000));
    let mut sync = PhoneMoneySync::default();
    store(
        &mut vault,
        &mut sync,
        batch(
            "e",
            2,
            false,
            vec![
                MoneyRecord::Tx(tx("a1", "companion-dev1::k::1", 5000)),
                MoneyRecord::Tx(tx("a2", "companion-dev1::k::1::2", 5000)),
            ],
        ),
    );
    let ids: HashSet<_> = vault.transactions.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, HashSet::from(["a1", "a2"]));
}

#[test]
fn deleting_rows_keeps_the_cursor() {
    let mut syncs = PhoneSyncs::new();
    let mut sync = PhoneMoneySync {
        epoch: Some("e".into()),
        seq: 7,
        ..Default::default()
    };
    sync.from_phone.extend(["a".to_string(), "b".to_string()]);
    queue(
        &mut sync,
        MoneyOp::Classify {
            tx: "a".into(),
            class: None,
        },
    );
    syncs.insert("dev1".into(), sync);
    forget_rows(&mut syncs, |_| true);
    let sync = &syncs["dev1"];
    assert!(sync.from_phone.is_empty() && sync.pending.is_empty());
    assert_eq!((sync.epoch.as_deref(), sync.seq), (Some("e"), 7));
}

#[test]
fn the_phones_sources_decide_which_apps_it_covers() {
    let source = |enabled| MoneySourceConfig {
        id: "s".into(),
        source_type: MoneySourceType::Bank,
        rule_template: "generic_bank".into(),
        enabled,
        label: None,
    };
    let app = |package: &str, enabled| MoneyAppSources {
        package: package.into(),
        sources: vec![source(enabled)],
    };
    let cfg = MoneyConfigWire {
        apps: vec![app("a.on", true), app("a.off", false)],
        ..Default::default()
    };
    assert_eq!(covered_packages(&cfg), HashSet::from(["a.on".to_string()]));
    let off = MoneyConfigWire {
        capture_on: false,
        ..cfg
    };
    assert!(covered_packages(&off).is_empty());
}

// --- Rows added by hand (SPEC-41) ---

fn hand(n: u8, amount: i64, note: Option<&str>) -> ManualTx {
    ManualTx {
        id: format!("manual-{n:032x}"),
        direction: TxDirection::Out,
        amount_minor: amount,
        currency: "IDR".into(),
        category: "Food".into(),
        note: note.map(str::to_string),
        timestamp_ms: T0 * 1000,
    }
}

fn put_op(tx: ManualTx) -> MoneyOp {
    MoneyOp::Put { tx }
}

fn remove_op(n: u8) -> MoneyOp {
    MoneyOp::Remove {
        tx: hand(n, 1, None).id,
    }
}

/// A row added here, as `VaultStore::put_manual` leaves it.
fn add_here(vault: &mut TransactionsVault, sync: &mut PhoneMoneySync, tx: ManualTx) {
    sync.from_phone.insert(tx.id.clone());
    let op = put_op(tx);
    overlay(vault, TO, &op);
    queue(sync, op);
}

/// The row as the phone's book sends it back.
fn phone_copy(tx: &ManualTx) -> StoredTransaction {
    let mut v = TransactionsVault::default();
    assert!(put_row(&mut v, FROM, tx));
    v.transactions.remove(0)
}

fn classify(id: &str, class: TxClassification) -> MoneyOp {
    MoneyOp::Classify {
        tx: id.into(),
        class: Some(class),
    }
}

#[test]
fn rows_wait_apart_from_corrections_and_an_edit_keeps_one() {
    let mut vault = TransactionsVault::default();
    let mut sync = PhoneMoneySync::default();
    let id = hand(1, 1, None).id;
    add_here(&mut vault, &mut sync, hand(1, 500, Some("lunch")));
    add_here(&mut vault, &mut sync, hand(2, 600, None));
    // The note was not sent with the edit: the waiting one keeps it.
    add_here(&mut vault, &mut sync, hand(1, 700, None));
    assert_eq!(sync.pending_rows.len(), 2);
    assert_eq!(sync.pending_rows[0], put_op(hand(1, 700, Some("lunch"))));
    assert!(sync.pending.is_empty());
    let row = vault.transactions.iter().find(|t| t.id == id).unwrap();
    assert_eq!(
        (row.amount_minor, row.note.as_deref()),
        (700, Some("lunch"))
    );
}

#[test]
fn a_correction_of_a_row_waits_until_the_phone_has_answered_for_the_row() {
    let mut vault = TransactionsVault::default();
    let mut sync = PhoneMoneySync::default();
    let tx = hand(1, 500, None);
    add_here(&mut vault, &mut sync, tx.clone());
    queue(&mut sync, classify(&tx.id, TxClassification::Ignored));
    assert!(sendable(&sync).is_empty(), "the row goes first");
    assert!(!finish(
        &mut vault,
        &mut sync,
        &put_op(tx.clone()),
        ActionResult::Failed
    ));
    assert!(sendable(&sync).is_empty() && sync.pending_rows.len() == 1);
    finish(&mut vault, &mut sync, &put_op(tx), ActionResult::Ok);
    assert!(sync.pending_rows.is_empty());
    assert_eq!(sendable(&sync).len(), 1);
}

#[test]
fn removing_a_row_the_phone_never_got_leaves_nothing_waiting() {
    let mut vault = TransactionsVault::default();
    let mut sync = PhoneMoneySync::default();
    let tx = hand(1, 500, None);
    add_here(&mut vault, &mut sync, tx.clone());
    queue(&mut sync, classify(&tx.id, TxClassification::Ignored));
    remove_row(&mut vault, &mut sync, &tx.id, true);
    assert!(sync.pending_rows.is_empty() && sync.pending.is_empty());
    assert!(vault.transactions.is_empty() && sync.from_phone.is_empty());
}

#[test]
fn removing_a_row_the_phone_may_have_waits_for_it() {
    let mut vault = TransactionsVault::default();
    let mut sync = PhoneMoneySync::default();
    let tx = hand(1, 500, None);
    add_here(&mut vault, &mut sync, tx.clone());
    remove_row(&mut vault, &mut sync, &tx.id, false);
    assert_eq!(sync.pending_rows, vec![remove_op(1)]);
    assert!(vault.transactions.is_empty());
    // The answer to the `Put` that was on its way does not end the delete.
    assert!(!finish(
        &mut vault,
        &mut sync,
        &put_op(tx),
        ActionResult::Gone
    ));
    assert_eq!(sync.pending_rows, vec![remove_op(1)]);
    // A batch built before the phone deleted it brings it back; the delete is laid over.
    let copy = phone_copy(&hand(1, 500, None));
    store(
        &mut vault,
        &mut sync,
        batch("e", 1, false, vec![MoneyRecord::Tx(copy)]),
    );
    assert!(vault.transactions.is_empty());
    finish(&mut vault, &mut sync, &remove_op(1), ActionResult::Gone);
    assert!(sync.pending_rows.is_empty());
}

#[test]
fn gone_removes_the_row_it_refused_and_ok_does_not() {
    let mut vault = TransactionsVault::default();
    let mut sync = PhoneMoneySync::default();
    let (a, b) = (hand(1, 500, None), hand(2, 600, None));
    add_here(&mut vault, &mut sync, a.clone());
    add_here(&mut vault, &mut sync, b.clone());
    queue(&mut sync, classify(&a.id, TxClassification::Ignored));
    assert!(finish(
        &mut vault,
        &mut sync,
        &put_op(a.clone()),
        ActionResult::Gone
    ));
    assert!(!finish(&mut vault, &mut sync, &put_op(b), ActionResult::Ok));
    assert_eq!(vault.transactions.len(), 1);
    assert!(!sync.from_phone.contains(&a.id));
    assert!(sync.pending.is_empty() && sync.pending_rows.is_empty());
    // Said once: a second answer for it counts nothing.
    assert!(!finish(
        &mut vault,
        &mut sync,
        &put_op(a),
        ActionResult::Gone
    ));
}

#[test]
fn a_newer_edit_is_not_ended_by_the_answer_to_the_old_one() {
    let mut vault = TransactionsVault::default();
    let mut sync = PhoneMoneySync::default();
    add_here(&mut vault, &mut sync, hand(1, 500, None));
    add_here(&mut vault, &mut sync, hand(1, 900, None));
    for answer in [ActionResult::Ok, ActionResult::Gone] {
        assert!(!finish(
            &mut vault,
            &mut sync,
            &put_op(hand(1, 500, None)),
            answer
        ));
        assert_eq!(sync.pending_rows, vec![put_op(hand(1, 900, None))]);
        assert_eq!(vault.transactions.len(), 1);
    }
}

#[test]
fn the_rows_own_echo_is_one_row_with_its_note_and_no_correction() {
    let mut vault = TransactionsVault::default();
    let mut sync = PhoneMoneySync::default();
    let tx = hand(1, 500, Some("lunch"));
    add_here(&mut vault, &mut sync, tx.clone());
    finish(&mut vault, &mut sync, &put_op(tx.clone()), ActionResult::Ok);
    store(
        &mut vault,
        &mut sync,
        batch("e", 1, false, vec![MoneyRecord::Tx(phone_copy(&tx))]),
    );
    assert_eq!(vault.transactions.len(), 1);
    let row = &vault.transactions[0];
    assert_eq!(
        (row.note.as_deref(), row.hw_serial.as_str()),
        (Some("lunch"), TO)
    );
    assert!(sync.pending.is_empty() && sync.pending_rows.is_empty());
}

#[test]
fn a_batch_lays_what_waits_over_what_it_brought() {
    let mut vault = TransactionsVault::default();
    let mut sync = PhoneMoneySync::default();
    let old = hand(1, 500, Some("as the phone has it"));
    store(
        &mut vault,
        &mut sync,
        batch("e", 1, true, vec![MoneyRecord::Tx(phone_copy(&old))]),
    );
    add_here(&mut vault, &mut sync, hand(1, 800, None));
    remove_row(&mut vault, &mut sync, &hand(2, 1, None).id, false);
    // The exchange comes in several messages; each one is laid over again.
    for (up_to, more) in [(2, true), (3, false)] {
        let rows = vec![
            MoneyRecord::Tx(phone_copy(&old)),
            MoneyRecord::Tx(phone_copy(&hand(2, 100, None))),
        ];
        store(
            &mut vault,
            &mut sync,
            built_from(1, batch("e", up_to, more, rows)),
        );
        assert_eq!(vault.transactions.len(), 1);
        let row = &vault.transactions[0];
        assert_eq!(row.amount_minor, 800);
        assert_eq!(row.note.as_deref(), Some("as the phone has it"));
    }
}

#[test]
fn deleted_ids_drop_rows_and_what_waits_for_them() {
    let mut vault = TransactionsVault::default();
    let mut sync = PhoneMoneySync::default();
    let tx = hand(1, 500, None);
    store(
        &mut vault,
        &mut sync,
        batch("e", 1, false, vec![MoneyRecord::Tx(phone_copy(&tx))]),
    );
    // A row from a notification; a peer's list cannot take it.
    vault.transactions.push(self::tx("bank1", "HW1::k::9", 100));
    add_here(&mut vault, &mut sync, hand(1, 900, None));
    queue(&mut sync, classify(&tx.id, TxClassification::Ignored));
    let mut gone = batch("e", 1, false, Vec::new());
    gone.removed = vec![tx.id.clone(), "bank1".into()];
    let stored = store_batch(
        &mut vault,
        &mut sync,
        built_from(1, gone.clone()),
        &names(),
        NOW_MS,
    );
    assert!(stored.changed, "a list alone changes the vault");
    assert_eq!(stored.refused, 1, "a waiting edit was refused");
    let ids: Vec<&str> = vault.transactions.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, ["bank1"]);
    assert!(!sync.from_phone.contains(&tx.id));
    assert!(sync.pending.is_empty() && sync.pending_rows.is_empty());
    // The answer to the edit that was on its way says nothing a second time.
    assert!(!finish(
        &mut vault,
        &mut sync,
        &put_op(hand(1, 900, None)),
        ActionResult::Gone
    ));
    // The phone repeats the list with every sync.
    let again = store_batch(&mut vault, &mut sync, built_from(1, gone), &names(), NOW_MS);
    assert_eq!((again.refused, again.changed), (0, false));
}

#[test]
fn a_phones_list_takes_no_row_kept_for_another_phone() {
    let mut vault = TransactionsVault::default();
    let mut sync = PhoneMoneySync::default();
    let tx = hand(1, 500, None);
    assert!(put_row(&mut vault, "HW2", &tx));
    let mut gone = batch("e", 1, false, Vec::new());
    gone.removed = vec![tx.id];
    store(&mut vault, &mut sync, gone);
    assert_eq!(vault.transactions.len(), 1);
}

/// What the dialog sends, as it sends it.
#[test]
fn the_screens_values_are_read_as_a_row() {
    let read: ManualTx = serde_json::from_str(
        r#"{"id":"","direction":"in","amountMinor":3200000,"currency":"IDR",
            "category":"Food","note":null,"timestampMs":1700000000000}"#,
    )
    .unwrap();
    assert_eq!(
        (
            read.direction,
            read.amount_minor,
            read.note,
            read.timestamp_ms
        ),
        (TxDirection::In, 3_200_000, None, 1_700_000_000_000)
    );
}

#[test]
fn a_waiting_delete_that_the_phone_already_made_counts_nothing() {
    let mut vault = TransactionsVault::default();
    let mut sync = PhoneMoneySync::default();
    remove_row(&mut vault, &mut sync, &hand(1, 1, None).id, false);
    let mut gone = batch("e", 1, false, Vec::new());
    gone.removed = vec![hand(1, 1, None).id];
    let stored = store_batch(&mut vault, &mut sync, gone, &names(), NOW_MS);
    assert_eq!(stored.refused, 0);
    assert!(sync.pending_rows.is_empty());
}

#[test]
fn automatic_on_a_row_added_by_hand_is_normal_here_too() {
    let mut vault = TransactionsVault::default();
    let tx = hand(1, 500, None);
    overlay(&mut vault, TO, &put_op(tx.clone()));
    overlay(&mut vault, TO, &classify(&tx.id, TxClassification::Ignored));
    overlay(
        &mut vault,
        TO,
        &MoneyOp::Classify {
            tx: tx.id,
            class: None,
        },
    );
    let row = &vault.transactions[0];
    assert_eq!(row.classification, TxClassification::Normal);
    assert_eq!(row.manual_classification, Some(TxClassification::Normal));
}

#[test]
fn deleting_on_this_pc_keeps_a_delete_that_waits() {
    let mut syncs = PhoneSyncs::new();
    let mut sync = PhoneMoneySync::default();
    let mut vault = TransactionsVault::default();
    add_here(&mut vault, &mut sync, hand(1, 500, None));
    remove_row(&mut vault, &mut sync, &hand(2, 1, None).id, false);
    syncs.insert("dev1".into(), sync);
    forget_rows(&mut syncs, |_| true);
    assert_eq!(syncs["dev1"].pending_rows, vec![remove_op(2)]);
}

fn settings(retention: TransactionRetention) -> MoneyConfigWire {
    MoneyConfigWire {
        retention,
        ..Default::default()
    }
}

#[test]
fn older_rows_offer_hand_rows_with_their_ids_from_protocol_10() {
    // Added with an earlier pairing: this one knows nothing of it.
    let mut vault = TransactionsVault::default();
    assert!(put_row(&mut vault, TO, &hand(1, 500, Some("kept"))));
    // As 1.4.0 stored one: without the note.
    assert!(put_row(&mut vault, TO, &hand(2, 600, None)));
    let sync = PhoneMoneySync {
        config: Some(settings(TransactionRetention::Forever)),
        ..Default::default()
    };
    let older = older_rows(&vault, &sync, TO, FROM, T0 + 600, true);
    assert_eq!((older.rows.len(), older.refused), (2, 0));
    let notes: Vec<_> = older
        .rows
        .iter()
        .map(|r| match &r.record {
            MoneyRecord::Tx(t) => (t.id.clone(), t.note.clone()),
            _ => panic!("a transaction"),
        })
        .collect();
    assert_eq!(notes[0], (hand(1, 1, None).id, Some("kept".into())));
    assert_eq!(notes[1], (hand(2, 1, None).id, None));
    // To an older phone they are neither offered nor counted as refused.
    let older = older_rows(&vault, &sync, TO, FROM, T0 + 600, false);
    assert_eq!((older.rows.len(), older.refused), (0, 0));
}

#[test]
fn a_hand_row_added_to_a_new_phone_carries_no_normal_over() {
    let mut vault = TransactionsVault::default();
    let tx = hand(1, 500, None);
    assert!(put_row(&mut vault, TO, &tx));
    let mut sync = PhoneMoneySync::default();
    store(
        &mut vault,
        &mut sync,
        batch("e", 1, false, vec![MoneyRecord::Tx(phone_copy(&tx))]),
    );
    assert_eq!(vault.transactions.len(), 1);
    // It would undo a class chosen on the phone since.
    assert!(sync.pending.is_empty(), "{:?}", sync.pending);
}

/// What 1.4.0 knows of a phone's Money and of a waiting change (copied from tag v1.4.0).
mod v1_4_0 {
    use super::*;

    #[derive(Deserialize)]
    #[serde(tag = "op", rename_all = "snake_case")]
    #[allow(dead_code)]
    pub enum MoneyOp {
        Classify {
            tx: String,
            class: Option<TxClassification>,
        },
        Resolve {
            event: String,
            tx: Option<String>,
            ignore: bool,
        },
        Nickname {
            sub_account: String,
            name: Option<String>,
        },
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    #[allow(dead_code)]
    pub struct PhoneMoneySync {
        #[serde(default)]
        pub epoch: Option<String>,
        #[serde(default)]
        pub seq: u64,
        #[serde(default)]
        pub last_batch_ms: i64,
        #[serde(default)]
        pub config: Option<MoneyConfigWire>,
        #[serde(default)]
        pub pending: Vec<MoneyOp>,
        #[serde(default)]
        pub from_phone: BTreeSet<String>,
        #[serde(default)]
        pub sent: BTreeSet<String>,
        #[serde(default)]
        pub complete: bool,
    }
}

#[test]
fn a_store_with_rows_waiting_is_read_by_1_4_0() {
    let mut vault = TransactionsVault::default();
    let mut sync = PhoneMoneySync::default();
    add_here(&mut vault, &mut sync, hand(1, 500, Some("x")));
    remove_row(&mut vault, &mut sync, &hand(2, 1, None).id, false);
    queue(&mut sync, classify("bank1", TxClassification::Ignored));
    let text = serde_json::to_string(&sync).unwrap();
    let old: v1_4_0::PhoneMoneySync = serde_json::from_str(&text).unwrap();
    assert_eq!((old.pending.len(), old.from_phone.len()), (1, 1));
    // And nothing new is written while no row waits.
    let plain = serde_json::to_string(&PhoneMoneySync::default()).unwrap();
    assert!(!plain.contains("pendingRows"), "{plain}");
}

/// The vault file: encrypted with the user's key, so these run on Windows. A temporary folder
/// each; the app's own vault is never opened.
#[cfg(windows)]
mod on_disk {
    use super::*;
    use crate::phone_hub::money::{
        apply_transaction_correction_in_vault as correct, build_money_snapshot, MoneyVaultSnapshot,
    };
    use crate::phone_hub::vault::{
        NotificationStorageConfig, VaultStore, HISTORY_VAULT_FILENAME, TRANSACTIONS_VAULT_FILENAME,
    };
    use anyleap_proto::money::wire::{LargeIncomeLimit, MoneyAppSources, SubAccountNickname};
    use std::path::{Path, PathBuf};

    fn folder(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("anyleap_money_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn store_in(dir: &Path, history: bool) -> VaultStore {
        let mut store = VaultStore::new_with_dir(dir.to_path_buf());
        let config = NotificationStorageConfig {
            history_enabled: history,
            ..Default::default()
        };
        store.apply_config(config, T0).unwrap();
        store
    }

    fn one_row(id: &str, n: i64) -> MoneyBatch {
        batch(
            "e",
            n as u64,
            false,
            vec![MoneyRecord::Tx(tx(
                id,
                &format!("companion-dev1::k::{n}"),
                1000 + n,
            ))],
        )
    }

    fn put(store: &mut VaultStore, b: MoneyBatch) -> Option<Ask> {
        store
            .store_money_batch("dev1", &names(), b, NOW_MS)
            .unwrap()
    }

    #[test]
    fn rows_and_cursor_are_saved_together() {
        let dir = folder("together");
        let mut store = store_in(&dir, true);
        put(&mut store, one_row("n1", 1));
        // A new run reads the same file: both are there, or neither.
        let mut again = VaultStore::new_with_dir(dir.clone());
        again
            .apply_config(
                NotificationStorageConfig {
                    history_enabled: true,
                    ..Default::default()
                },
                T0,
            )
            .unwrap();
        let sync = again.money_sync_of("dev1").unwrap();
        assert_eq!((sync.epoch.as_deref(), sync.seq), (Some("e"), 1));
        assert_eq!(again.transactions_vault().transactions.len(), 1);
        assert!(sync.from_phone.contains("n1"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_write_keeps_the_cursor() {
        let dir = folder("failed");
        let mut store = store_in(&dir, true);
        put(&mut store, one_row("n1", 1));
        let file = dir.join(TRANSACTIONS_VAULT_FILENAME);
        let good = std::fs::read(&file).unwrap();
        // A folder where the file belongs: the write cannot finish.
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        let failed = store.store_money_batch("dev1", &names(), one_row("n2", 2), NOW_MS);
        assert!(failed.is_err());
        std::fs::remove_dir(&file).unwrap();
        std::fs::write(&file, good).unwrap();
        // Asked again where it was, and the second row is not half there.
        assert_eq!(
            store.money_cursor("dev1").unwrap(),
            Some((Some("e".into()), 1))
        );
        assert_eq!(store.transactions_vault().transactions.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_off_without_a_phone_creates_no_file() {
        let dir = folder("off");
        let mut store = store_in(&dir, false);
        store.apply_config(off(), T0).unwrap();
        store.delete_all().unwrap();
        assert!(!dir.join(TRANSACTIONS_VAULT_FILENAME).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn off() -> NotificationStorageConfig {
        NotificationStorageConfig {
            history_enabled: false,
            // The made-up rows are years old.
            transaction_retention: TransactionRetention::Forever,
            ..Default::default()
        }
    }

    fn off_store(dir: &Path) -> VaultStore {
        let mut store = VaultStore::new_with_dir(dir.to_path_buf());
        store.apply_config(off(), T0).unwrap();
        store
    }

    fn phone_settings() -> MoneyConfigWire {
        MoneyConfigWire {
            capture_on: true,
            apps: vec![MoneyAppSources {
                package: BANK.into(),
                sources: vec![MoneySourceConfig {
                    id: "bank_1".into(),
                    source_type: MoneySourceType::Bank,
                    rule_template: "generic_bank".into(),
                    enabled: true,
                    label: None,
                }],
            }],
            nicknames: vec![SubAccountNickname {
                sub_account: "1234".into(),
                name: "From the phone".into(),
            }],
            ..Default::default()
        }
    }

    fn shown(store: &mut VaultStore) -> MoneyVaultSnapshot {
        build_money_snapshot(store, None, None, None, None).unwrap()
    }

    #[test]
    fn history_off_still_keeps_a_phones_money() {
        let dir = folder("off_keeps");
        let mut store = off_store(&dir);
        store.store_money_config("dev1", phone_settings()).unwrap();
        put(&mut store, one_row("n1", 1));
        assert_eq!(shown(&mut store).transactions.len(), 1);
        // Saving a setting keeps the cursor: nothing is fetched again.
        store.apply_config(off(), T0).unwrap();
        assert_eq!(
            store.money_cursor("dev1").unwrap(),
            Some((Some("e".into()), 1))
        );
        // A new run reads it back.
        let mut again = off_store(&dir);
        assert_eq!(again.status().saved_hw_serials, vec![TO.to_string()]);
        assert_eq!(
            again.money_cursor("dev1").unwrap(),
            Some((Some("e".into()), 1))
        );
        assert!(again.money_config_of("dev1").is_some());
        let snapshot = shown(&mut again);
        assert_eq!(snapshot.transactions.len(), 1);
        assert_eq!(snapshot.currencies, vec!["IDR".to_string()]);
        assert_eq!(snapshot.sub_account_nicknames["1234"], "From the phone");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A vault with this PC's own transaction, bill, nickname and history next to a phone's.
    fn mixed_vault(dir: &Path) {
        let mut store = tracking_store(dir);
        put(&mut store, one_row("n1", 1));
        let mut own = tx("own", "HW2::k::9", 700);
        own.hw_serial = "HW2".into();
        own.currency = "USD".into();
        let mut bill = event("own_bill", "HW2::e::9");
        bill.hw_serial = "HW2".into();
        let vault = store.transactions_vault_mut();
        vault.transactions.push(own);
        vault.liability_events.push(bill);
        vault
            .sub_account_nicknames
            .insert("9999".into(), "Named on the PC".into());
        store.save_transactions_vault().unwrap();
        let keep = AppNotificationPolicy {
            retention: RetentionPolicy::History,
            retention_days: 30,
            money_sources: Vec::new(),
            sensitive: false,
        };
        store
            .apply_config(
                NotificationStorageConfig {
                    history_enabled: true,
                    per_app: [("com.example.chat".to_string(), keep)].into(),
                    ..off()
                },
                T0,
            )
            .unwrap();
        let mut seen = notification(T0);
        seen.package = "com.example.chat".into();
        store.ingest_notifications("HW3", &[seen], T0 + 10).unwrap();
    }

    #[test]
    fn history_off_hides_what_this_pc_parsed_itself() {
        use crate::phone_hub::money::resolve_liability_event_in_vault as resolve;
        let dir = folder("off_own");
        mixed_vault(&dir);
        let mut store = off_store(&dir);
        let snapshot = shown(&mut store);
        let ids: Vec<_> = snapshot.transactions.iter().map(|t| &t.id).collect();
        assert_eq!(ids, ["n1"]);
        assert!(snapshot.liability_events.is_empty());
        assert_eq!(snapshot.currencies, vec!["IDR".to_string()]);
        assert!(snapshot.sub_account_nicknames.is_empty());
        assert_eq!(store.status().saved_hw_serials, vec![TO.to_string()]);
        // Its own rows cannot be changed; the phone's can.
        let class = Some(TxClassification::Ignored);
        let err = correct(&mut store, "own", class, None, false).unwrap_err();
        assert!(err.contains("disabled"), "{err}");
        let err = resolve(&mut store, "own_bill", None, true).unwrap_err();
        assert!(err.contains("disabled"), "{err}");
        correct(&mut store, "n1", class, None, false).unwrap();
        assert_eq!(store.take_to_send(), vec!["dev1".to_string()]);
        // On again, everything is listed and shown as before.
        store
            .apply_config(
                NotificationStorageConfig {
                    history_enabled: true,
                    ..off()
                },
                T0,
            )
            .unwrap();
        assert_eq!(
            store.status().saved_hw_serials,
            ["HW1", "HW2", "HW3"].map(String::from)
        );
        assert_eq!(shown(&mut store).transactions.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_off_still_ages_out_a_phones_old_rows() {
        let dir = folder("off_ages");
        let mut store = off_store(&dir);
        put(&mut store, one_row("n1", 1));
        store.store_money_config("dev1", phone_settings()).unwrap();
        store
            .apply_config(
                NotificationStorageConfig {
                    history_enabled: false,
                    ..Default::default()
                },
                T0 + 400 * 86_400,
            )
            .unwrap();
        assert!(shown(&mut off_store(&dir)).transactions.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unreadable_history_file_does_not_fail_a_save_with_history_off() {
        let dir = folder("off_bad");
        put(&mut off_store(&dir), one_row("n1", 1));
        std::fs::write(dir.join(HISTORY_VAULT_FILENAME), b"not a vault").unwrap();
        let mut store = VaultStore::new_with_dir(dir.clone());
        store.apply_config(off(), T0).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleted_money_stays_deleted_after_a_restart_with_history_off() {
        let dir = folder("off_delete");
        let mut store = off_store(&dir);
        store.store_money_config("dev1", phone_settings()).unwrap();
        put(&mut store, one_row("n1", 1));
        // A new run that has not read the file yet.
        VaultStore::new_with_dir(dir.clone()).delete_all().unwrap();
        let mut again = off_store(&dir);
        assert!(shown(&mut again).transactions.is_empty());
        assert_eq!(
            again.money_cursor("dev1").unwrap(),
            Some((Some("e".into()), 1))
        );
        assert!(again.money_config_of("dev1").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn phone_keeps(retention: TransactionRetention) -> MoneyConfigWire {
        MoneyConfigWire {
            retention,
            ..phone_settings()
        }
    }

    fn pc(history_enabled: bool, retention: TransactionRetention) -> NotificationStorageConfig {
        NotificationStorageConfig {
            history_enabled,
            transaction_retention: retention,
            ..Default::default()
        }
    }

    /// A row of the phone's and one of this PC's, equally old.
    fn old_pair(dir: &Path, phone: Option<TransactionRetention>) -> VaultStore {
        let mut store = store_in(dir, true);
        if let Some(retention) = phone {
            store
                .store_money_config("dev1", phone_keeps(retention))
                .unwrap();
        }
        store
            .apply_config(pc(true, TransactionRetention::Forever), T0)
            .unwrap();
        put(&mut store, one_row("n1", 1));
        store
            .transactions_vault_mut()
            .transactions
            .push(tx("own", "HW1::k::9", 700));
        store.save_transactions_vault().unwrap();
        store
    }

    fn row_ids(store: &VaultStore) -> Vec<String> {
        let rows = &store.transactions_vault().transactions;
        let mut ids: Vec<_> = rows.iter().map(|t| t.id.clone()).collect();
        ids.sort();
        ids
    }

    const YEAR_LATER: i64 = T0 + 400 * 86_400;

    #[test]
    fn the_phones_retention_keeps_its_rows_on_a_pc_that_keeps_less() {
        for history_enabled in [true, false] {
            let dir = folder(&format!("phone_forever_{history_enabled}"));
            let mut store = old_pair(&dir, Some(TransactionRetention::Forever));
            let cfg = pc(history_enabled, TransactionRetention::OneYear);
            store.apply_config(cfg, YEAR_LATER).unwrap();
            assert_eq!(row_ids(&store), ["n1"]);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn the_phones_retention_removes_its_rows_on_a_pc_that_keeps_all() {
        for history_enabled in [true, false] {
            let dir = folder(&format!("phone_year_{history_enabled}"));
            let mut store = old_pair(&dir, Some(TransactionRetention::Forever));
            store
                .store_money_config("dev1", phone_keeps(TransactionRetention::OneYear))
                .unwrap();
            // The new setting is applied to the rows as it arrives.
            assert_eq!(row_ids(&store), ["own"]);
            assert!(store.money_sync_of("dev1").unwrap().from_phone.is_empty());
            // And to rows that are only now too old.
            let cfg = pc(history_enabled, TransactionRetention::Forever);
            store.apply_config(cfg, YEAR_LATER).unwrap();
            assert_eq!(row_ids(&store), ["own"]);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn a_phone_that_has_not_said_how_long_to_keep_loses_nothing_to_age() {
        let dir = folder("no_config");
        let mut store = old_pair(&dir, None);
        store
            .apply_config(pc(true, TransactionRetention::OneYear), YEAR_LATER)
            .unwrap();
        assert_eq!(row_ids(&store), ["n1"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_batch_and_a_notification_leave_the_phones_old_rows_to_the_phone() {
        let dir = folder("batch_keeps");
        let mut store = tracking_store(&dir);
        store
            .store_money_config("dev1", phone_keeps(TransactionRetention::Forever))
            .unwrap();
        put(&mut store, one_row("n1", 1));
        // Two more years: past the PC's one year.
        let later = T0 + 800 * 86_400;
        store
            .store_money_batch("dev1", &names(), one_row("n2", 2), later * 1000)
            .unwrap();
        store
            .ingest_notifications("HW1", &[notification(later)], later + 10)
            .unwrap();
        let ids = row_ids(&store);
        assert!(ids.contains(&"n1".to_string()) && ids.contains(&"n2".to_string()));
        assert_eq!(ids.len(), 3, "and the PC's new row");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_snapshot_says_the_phones_limit_for_each_of_its_rows() {
        let dir = folder("limits");
        let mut store = store_in(&dir, true);
        let mut settings = phone_keeps(TransactionRetention::Forever);
        // Minor units, unlike this PC's own setting.
        settings.large_income = vec![LargeIncomeLimit {
            currency: "IDR".into(),
            minor: 500_000,
        }];
        store.store_money_config("dev1", settings).unwrap();
        put(&mut store, one_row("n1", 1));
        store
            .transactions_vault_mut()
            .transactions
            .push(tx("own", "HW1::k::9", 700));
        store.save_transactions_vault().unwrap();
        let json = serde_json::to_value(shown(&mut store)).unwrap();
        assert_eq!(
            json["phoneLargeIncomeById"],
            serde_json::json!({ "n1": 500_000 })
        );
        // No limit on the phone: the row is listed with none, so this PC's is not used.
        store
            .store_money_config("dev1", phone_keeps(TransactionRetention::Forever))
            .unwrap();
        let json = serde_json::to_value(shown(&mut store)).unwrap();
        assert_eq!(json["phoneLargeIncomeById"], serde_json::json!({ "n1": 0 }));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nothing_is_asked_for_before_the_settings_arrive() {
        // The retention choice is not known yet: a row stored now could be aged out wrongly.
        let dir = folder("early");
        let mut store = VaultStore::new_with_dir(dir.clone());
        assert_eq!(store.money_cursor("dev1").unwrap(), None);
        assert_eq!(
            store
                .store_money_batch("dev1", &names(), one_row("n1", 1), NOW_MS)
                .unwrap(),
            None
        );
        assert!(!dir.join(TRANSACTIONS_VAULT_FILENAME).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn an_unpaired_device_stores_nothing() {
        let dir = folder("unpaired");
        let link =
            PhoneLink::new(&dir.join("link"), "127.0.0.1:0".parse().unwrap(), |_| {}).unwrap();
        let vault = std::sync::Arc::new(Mutex::new(off_store(&dir)));
        let access = vault.clone();
        link.set_money_vault(std::sync::Arc::new(move |f| {
            f(&mut access.lock().unwrap());
        }));
        link.money_config("ghost", phone_settings()).await;
        link.money_batch("ghost", one_row("n1", 1)).await;
        assert!(!dir.join(TRANSACTIONS_VAULT_FILENAME).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleted_rows_do_not_come_back_and_the_cursor_survives_the_switch() {
        let dir = folder("delete");
        let mut store = store_in(&dir, true);
        put(&mut store, one_row("n1", 1));
        put(&mut store, one_row("n2", 2));
        queue_pending(&mut store);
        store.delete_all().unwrap();
        assert!(store.transactions_vault().transactions.is_empty());
        let sync = store.money_sync_of("dev1").unwrap();
        assert!(sync.pending.is_empty() && sync.from_phone.is_empty());
        // The cursor stayed: only newer changes are asked for.
        assert_eq!(
            store.money_cursor("dev1").unwrap(),
            Some((Some("e".into()), 2))
        );
        // Off and on again: nothing was missed while off, so the cursor stays.
        for history_enabled in [false, true] {
            store
                .apply_config(
                    NotificationStorageConfig {
                        history_enabled,
                        ..Default::default()
                    },
                    T0,
                )
                .unwrap();
            assert_eq!(
                store.money_cursor("dev1").unwrap(),
                Some((Some("e".into()), 2))
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_bill_is_not_linked_to_another_phones_transaction() {
        use crate::phone_hub::money::resolve_liability_event_in_vault as resolve;
        let dir = folder("two_phones");
        let mut store = store_in(&dir, true);
        let bill = batch(
            "e",
            1,
            false,
            vec![
                MoneyRecord::Event(event("ev1", "companion-dev1::e::1")),
                MoneyRecord::Tx(tx("n1", "companion-dev1::k::1", 1001)),
            ],
        );
        put(&mut store, bill);
        let theirs = batch(
            "f",
            1,
            false,
            vec![MoneyRecord::Tx(tx("n2", "companion-dev2::k::2", 1002))],
        );
        let other = Names {
            from: "companion-dev2",
            to: "HW2",
        };
        store
            .store_money_batch("dev2", &other, theirs, NOW_MS)
            .unwrap();
        // Another phone's row: refused, and nothing is queued for either phone.
        let err = resolve(&mut store, "ev1", Some("n2"), false).unwrap_err();
        assert!(err.contains("same phone"), "{err}");
        assert!(store.take_to_send().is_empty());
        // The phone's own row works.
        resolve(&mut store, "ev1", Some("n1"), false).unwrap();
        assert_eq!(store.take_to_send(), vec!["dev1".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn queue_pending(store: &mut VaultStore) {
        let made = store
            .correct_phone_row("n1", |id| MoneyOp::Classify {
                tx: id.into(),
                class: Some(TxClassification::Ignored),
            })
            .unwrap();
        assert!(made.is_some());
        assert_eq!(store.take_to_send(), vec!["dev1".to_string()]);
        assert!(store.take_to_send().is_empty());
    }

    #[test]
    fn deleting_one_app_forgets_only_its_rows() {
        let dir = folder("app");
        let mut store = store_in(&dir, true);
        put(&mut store, one_row("n1", 1));
        let gone = store.delete_for_package(BANK, None, false).unwrap();
        assert_eq!(gone.deleted_transactions, 1);
        let sync = store.money_sync_of("dev1").unwrap();
        assert!(sync.from_phone.is_empty());
        assert_eq!(sync.seq, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn notification(posted: i64) -> PhoneHubNotification {
        PhoneHubNotification {
            key: "0|com.example.bank|7|null|10100".into(),
            package: BANK.into(),
            app_label: "Example Bank".into(),
            title: "Financial Diary".into(),
            text: "You spent IDR 5000.00 at Groceries.".into(),
            posted_unix: posted,
            identity_unix: posted,
            dismissable: false,
        }
    }

    fn tracking_store(dir: &Path) -> VaultStore {
        let mut per_app = std::collections::HashMap::new();
        per_app.insert(
            BANK.to_string(),
            AppNotificationPolicy {
                retention: RetentionPolicy::Transactions,
                retention_days: 30,
                money_sources: vec![MoneySourceConfig {
                    id: "bank_1".into(),
                    source_type: MoneySourceType::Bank,
                    rule_template: "generic_bank".into(),
                    enabled: true,
                    label: None,
                }],
                sensitive: true,
            },
        );
        let mut store = VaultStore::new_with_dir(dir.to_path_buf());
        store
            .apply_config(
                NotificationStorageConfig {
                    history_enabled: true,
                    per_app,
                    ..Default::default()
                },
                T0,
            )
            .unwrap();
        store
    }

    #[test]
    fn companion_money_is_not_parsed_twice() {
        let dir = folder("twice");
        let mut store = tracking_store(&dir);
        store.set_money_covered(TO, Some(HashSet::from([BANK.to_string()])));
        store
            .ingest_notifications(TO, &[notification(T0)], T0 + 10)
            .unwrap();
        assert!(store.transactions_vault().transactions.is_empty());
        // The link is gone: this PC reads the app itself again.
        store.set_money_covered(TO, None);
        store
            .ingest_notifications(TO, &[notification(T0 + 60)], T0 + 70)
            .unwrap();
        assert_eq!(store.transactions_vault().transactions.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_app_the_phone_does_not_track_is_still_parsed_here() {
        let dir = folder("untracked");
        let mut store = tracking_store(&dir);
        store.set_money_covered(TO, Some(HashSet::from(["com.example.other".to_string()])));
        store
            .ingest_notifications(TO, &[notification(T0)], T0 + 10)
            .unwrap();
        assert_eq!(store.transactions_vault().transactions.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn linking_a_phone_later_merges_its_twins() {
        let dir = folder("later");
        let mut store = tracking_store(&dir);
        // The PC read the notification over adb, under the phone's hardware serial.
        store
            .ingest_notifications(TO, &[notification(T0)], T0 + 10)
            .unwrap();
        let own = store.transactions_vault().transactions[0].clone();
        // The phone, not yet linked, sends it under its Companion name.
        let from = format!("{FROM}::{}::{}", "0|com.example.bank|7|null|10100", T0);
        let mut theirs = own.clone();
        theirs.id = "phone1".into();
        theirs.dedupe_id = from;
        theirs.hw_serial = FROM.into();
        let unlinked = Names {
            from: FROM,
            to: FROM,
        };
        store
            .store_money_batch(
                "dev1",
                &unlinked,
                batch("e", 1, false, vec![MoneyRecord::Tx(theirs)]),
                NOW_MS,
            )
            .unwrap();
        assert_eq!(store.transactions_vault().transactions.len(), 2);
        // Linked: the two are one, and it is the phone's row.
        store.rekey_device(FROM, TO).unwrap();
        let rows = &store.transactions_vault().transactions;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "phone1");
        assert_eq!(rows[0].hw_serial, TO);
        assert_eq!(rows[0].dedupe_id, own.dedupe_id);
        // The adb road meets it again: nothing new.
        store
            .ingest_notifications(TO, &[notification(T0)], T0 + 20)
            .unwrap();
        assert_eq!(store.transactions_vault().transactions.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_vault_without_sync_state_keeps_its_bytes() {
        // The shared pin fixture's file type is read and written back without a trace.
        let dir = folder("bytes");
        let mut store = store_in(&dir, true);
        store
            .transactions_vault_mut()
            .transactions
            .push(tx("a", "HW1::k::1", 100));
        store.save_transactions_vault().unwrap();
        let file = dir.join(TRANSACTIONS_VAULT_FILENAME);
        let first = std::fs::read(&file).unwrap();
        let mut again = store_in(&dir, true);
        again.ensure_loaded().unwrap();
        again.save_transactions_vault().unwrap();
        let json = |bytes: &[u8]| {
            let plain = crate::phone_hub::vault::dpapi_unprotect(bytes).unwrap();
            String::from_utf8(plain).unwrap()
        };
        let a = json(&first);
        let b = json(&std::fs::read(&file).unwrap());
        assert!(!a.contains("phoneSync"));
        assert_eq!(a, b);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A first sync of 3,000 rows into a vault that already has 3,000 rows, in batches of
    /// 500: once with all-new rows and once with the PC's own twins of every one. Run with
    /// `cargo test --release -- --ignored time_a_first_sync --nocapture`. Counts and
    /// milliseconds only.
    #[test]
    #[ignore]
    fn time_a_first_sync_of_3000_rows_into_3000_rows() {
        for twins in [false, true] {
            let dir = folder(if twins { "first_twins" } else { "first_new" });
            let mut store = VaultStore::new_with_dir(dir.clone());
            store
                .apply_config(
                    NotificationStorageConfig {
                        history_enabled: true,
                        transaction_retention: TransactionRetention::Forever,
                        ..Default::default()
                    },
                    T0,
                )
                .unwrap();
            for i in 0..3000i64 {
                let mut t = tx(&format!("own{i}"), &format!("HW1::k{i}::{i}"), 1000 + i);
                t.timestamp_ms = (T0 + i) * 1000;
                store.transactions_vault_mut().transactions.push(t);
            }
            store.save_transactions_vault().unwrap();
            let total = std::time::Instant::now();
            for round in 0..6i64 {
                let records: Vec<MoneyRecord> = (0..500i64)
                    .map(|i| {
                        let n = round * 500 + i;
                        let key = if twins { n } else { 10_000 + n };
                        MoneyRecord::Tx(tx(
                            &format!("ph{n}"),
                            &format!("companion-dev1::k{key}::{key}"),
                            1000 + n,
                        ))
                    })
                    .collect();
                let up_to = (round as u64 + 1) * 500;
                let b = built_from(round as u64 * 500, batch("e", up_to, round < 5, records));
                let started = std::time::Instant::now();
                store
                    .store_money_batch("dev1", &names(), b, NOW_MS)
                    .unwrap();
                eprintln!(
                    "twins={twins} batch {round}: {} rows in the vault, {} ms",
                    store.transactions_vault().transactions.len(),
                    started.elapsed().as_millis()
                );
            }
            eprintln!(
                "twins={twins}: 3000 rows in {} ms",
                total.elapsed().as_millis()
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// Run by hand in a release build: `cargo test --release --lib time_a_full_batch -- --ignored
    /// --nocapture`. Counts and milliseconds only.
    #[test]
    #[ignore]
    fn time_a_full_batch_against_a_full_vault() {
        let dir = folder("timing");
        let mut store = VaultStore::new_with_dir(dir.clone());
        store
            .apply_config(
                NotificationStorageConfig {
                    history_enabled: true,
                    transaction_retention: TransactionRetention::Forever,
                    ..Default::default()
                },
                T0,
            )
            .unwrap();
        // 50,000 rows the PC captured itself.
        for i in 0..50_000i64 {
            let mut t = tx(
                &format!("own{i}"),
                &format!("HW1::k{i}::{i}"),
                1000 + i % 977,
            );
            t.timestamp_ms = (T0 + i) * 1000;
            store.transactions_vault_mut().transactions.push(t);
        }
        store.save_transactions_vault().unwrap();
        // Where the time goes: the merge alone, and the save alone.
        {
            let mut vault = store.transactions_vault().clone();
            let mut sync = PhoneMoneySync::default();
            let new: Vec<MoneyRecord> = (0..500i64)
                .map(|i| {
                    MoneyRecord::Tx(tx(
                        &format!("ph{i}"),
                        &format!("companion-dev1::p{i}::{i}"),
                        5 + i,
                    ))
                })
                .collect();
            let started = std::time::Instant::now();
            merge_records(&mut vault, &mut sync, new, &names());
            eprintln!("merge only: {} ms", started.elapsed().as_millis());
            let started = std::time::Instant::now();
            trim(&mut vault, &mut sync);
            eprintln!("trim only: {} ms", started.elapsed().as_millis());
            let started = std::time::Instant::now();
            store.save_transactions_vault().unwrap();
            eprintln!("save only: {} ms", started.elapsed().as_millis());
        }
        let mut time = |label: &str, records: Vec<MoneyRecord>, up_to: u64| {
            let n = records.len();
            let started = std::time::Instant::now();
            store
                .store_money_batch("dev1", &names(), batch("e", up_to, true, records), NOW_MS)
                .unwrap();
            eprintln!(
                "{label}: {n} rows into {} rows in {} ms",
                store.transactions_vault().transactions.len(),
                started.elapsed().as_millis()
            );
        };
        // Rows the PC does not have yet.
        for round in 0..3u64 {
            let new: Vec<MoneyRecord> = (0..500i64)
                .map(|i| {
                    let n = round as i64 * 500 + i;
                    MoneyRecord::Tx(tx(
                        &format!("ph{n}"),
                        &format!("companion-dev1::p{n}::{n}"),
                        5 + n,
                    ))
                })
                .collect();
            time("new rows", new, (round + 1) * 500);
        }
        // Rows that are twins of the PC's own.
        let twins: Vec<MoneyRecord> = (0..500i64)
            .map(|i| {
                let mut t = tx(
                    &format!("tw{i}"),
                    &format!("companion-dev1::k{i}::{i}"),
                    1000 + i % 977,
                );
                t.timestamp_ms = (T0 + i) * 1000;
                MoneyRecord::Tx(t)
            })
            .collect();
        time("twins", twins, 2000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn hand_at(n: u8, note: Option<&str>) -> ManualTx {
        hand(n, 500, note)
    }

    fn edit(store: &mut VaultStore, tx: ManualTx) -> Result<(), String> {
        store.put_manual("dev1", TO, tx, T0 + 600)
    }

    #[test]
    fn a_new_row_is_there_at_once_belongs_to_its_phone_and_waits() {
        let dir = folder("hand_new");
        let mut store = off_store(&dir);
        let mut tx = hand_at(1, Some("lunch"));
        tx.id.clear();
        store.put_manual("dev1", TO, tx, T0 + 600).unwrap();
        let mut again = off_store(&dir);
        let sync = again.money_sync_of("dev1").unwrap();
        let rows = &again.transactions_vault().transactions;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].hw_serial, TO);
        assert!(rows[0].id.starts_with("manual-") && rows[0].id.len() == 39);
        assert!(sync.from_phone.contains(&rows[0].id));
        assert_eq!(sync.pending_rows.len(), 1);
        assert_eq!(again.money_overview_of("dev1").unwrap().2, 1);
        assert_eq!(shown(&mut again).transactions.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_row_of_another_phone_is_neither_changed_nor_removed() {
        let dir = folder("hand_other_phone");
        let mut store = off_store(&dir);
        let mut tx = hand_at(1, Some("lunch"));
        tx.id.clear();
        store.put_manual("dev1", TO, tx, T0 + 600).unwrap();
        let before = store.transactions_vault().transactions.clone();
        let mut edit = hand_at(2, None);
        edit.id = before[0].id.clone();

        assert!(store
            .put_manual("dev2", "OTHER", edit.clone(), T0 + 600)
            .is_err());
        assert!(store.remove_manual("dev2", "OTHER", &edit.id).is_err());
        assert_eq!(store.transactions_vault().transactions, before);
        assert!(store.money_rows_waiting("dev2").is_empty());

        // A new row of the second phone is added as before, and the first can still edit.
        let mut new = hand_at(3, None);
        new.id.clear();
        store.put_manual("dev2", "OTHER", new, T0 + 600).unwrap();
        assert_eq!(store.money_rows_waiting("dev2").len(), 1);
        store.put_manual("dev1", TO, edit, T0 + 600).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_row_that_cannot_be_taken_changes_nothing_and_says_no_values() {
        let dir = folder("hand_bad");
        let mut store = off_store(&dir);
        put(&mut store, one_row("n1", 1));
        let mut zero = hand_at(1, Some("secret"));
        zero.amount_minor = 0;
        zero.id.clear();
        let said = store.put_manual("dev1", TO, zero, T0 + 600).unwrap_err();
        assert!(!said.contains("secret") && !said.contains("Food"), "{said}");
        // An edit of a row that is not there, or that no one typed.
        assert!(edit(&mut store, hand_at(1, None)).is_err());
        let mut bank = hand_at(1, None);
        bank.id = "n1".into();
        assert!(edit(&mut store, bank).is_err());
        assert!(store.remove_manual("dev1", TO, "n1").is_err());
        assert_eq!(store.transactions_vault().transactions.len(), 1);
        assert!(store.money_rows_waiting("dev1").is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_save_adds_nothing() {
        let dir = folder("hand_failed");
        let mut store = off_store(&dir);
        put(&mut store, one_row("n1", 1));
        let file = dir.join(TRANSACTIONS_VAULT_FILENAME);
        let good = std::fs::read(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        let mut tx = hand_at(1, None);
        tx.id.clear();
        assert!(store.put_manual("dev1", TO, tx, T0 + 600).is_err());
        std::fs::remove_dir(&file).unwrap();
        std::fs::write(&file, good).unwrap();
        store.ensure_loaded().unwrap();
        assert_eq!(store.transactions_vault().transactions.len(), 1);
        assert!(store.money_rows_waiting("dev1").is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn new_row(store: &mut VaultStore) -> (String, MoneyOp) {
        let mut tx = hand_at(1, None);
        tx.id.clear();
        store.put_manual("dev1", TO, tx, T0 + 600).unwrap();
        let op = store.money_rows_waiting("dev1").pop().unwrap();
        let MoneyOp::Put { tx } = &op else {
            panic!("a put")
        };
        (tx.id.clone(), op)
    }

    #[test]
    fn a_row_removed_before_it_went_out_is_not_sent_at_all() {
        let dir = folder("hand_unsent");
        let mut store = off_store(&dir);
        let (id, op) = new_row(&mut store);
        store.remove_manual("dev1", TO, &id).unwrap();
        assert!(store.money_rows_waiting("dev1").is_empty());
        // A send that listed it before does not send it now.
        assert!(!store.money_row_goes("dev1", &op));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_row_removed_while_it_is_on_its_way_is_deleted_on_the_phone_too() {
        let dir = folder("hand_on_its_way");
        let mut store = off_store(&dir);
        let (id, op) = new_row(&mut store);
        assert!(store.money_row_goes("dev1", &op));
        store.remove_manual("dev1", TO, &id).unwrap();
        assert_eq!(
            store.money_rows_waiting("dev1"),
            vec![MoneyOp::Remove { tx: id }]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_refused_row_is_counted_once() {
        let dir = folder("hand_refused");
        let mut store = off_store(&dir);
        let (_, op) = new_row(&mut store);
        assert_eq!(store.money_refused("dev1"), 0);
        for _ in 0..2 {
            store
                .finish_money_correction("dev1", &op, ActionResult::Gone)
                .unwrap();
        }
        assert_eq!(store.money_refused("dev1"), 1);
        assert!(off_store(&dir)
            .money_sync_of("dev1")
            .unwrap()
            .pending_rows
            .is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_full_store_refuses_a_new_row_and_pushes_none_out() {
        use anyleap_proto::money::retention::TRANSACTIONS_CAPACITY;
        let dir = folder("hand_full");
        let mut store = off_store(&dir);
        store.ensure_loaded().unwrap();
        let rows = &mut store.transactions_vault_mut().transactions;
        rows.extend((0..TRANSACTIONS_CAPACITY).map(|i| super::tx(&format!("n{i}"), "d", 1)));
        let mut new = hand_at(1, None);
        new.id.clear();
        assert!(store.put_manual("dev1", TO, new, T0 + 600).is_err());
        let rows = &store.transactions_vault().transactions;
        assert_eq!(rows.len(), TRANSACTIONS_CAPACITY);
        assert!(rows.iter().all(|t| !t.id.starts_with("manual-")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A row as 1.4.0 wrote it: every field, and no `note`.
    fn row_of_1_4_0(id: &str, package: &str, source: &str) -> serde_json::Value {
        serde_json::json!({
            "id": id, "dedupeId": format!("HW1::{id}::1700000000"), "hwSerial": "HW1",
            "package": package, "sourceId": source, "appLabel": "Made up",
            "sourceType": "ewallet", "subAccount": null, "direction": "out",
            "amountMinor": 500, "scale": 2, "currency": "IDR", "category": "Food",
            "classification": "normal", "manualClassification": "normal",
            "manualCategory": null, "transferPairId": null, "linkedLiabilityEventId": null,
            "linkedLiabilitySourceId": null, "linkedSubAccount": null, "transferHint": null,
            "similarityHash": null, "statementDueMinor": null, "statementDueUnix": null,
            "timestampMs": 1_700_000_000_000_i64, "ruleId": "",
        })
    }

    #[test]
    fn a_store_as_1_4_0_wrote_it_keeps_every_row_and_knows_the_hand_row() {
        use crate::phone_hub::vault::{atomic_write_bytes, dpapi_protect, dpapi_unprotect};
        let dir = folder("hand_1_4_0");
        let file = dir.join(TRANSACTIONS_VAULT_FILENAME);
        let id = hand(1, 1, None).id;
        let rows = [
            row_of_1_4_0(&id, "anyleap.manual", "hand"),
            row_of_1_4_0("n1", BANK, "bank_1"),
        ];
        let mut old = serde_json::to_value(TransactionsVault::default()).unwrap();
        old["transactions"] = serde_json::json!(rows);
        old["phoneSync"] = serde_json::json!({ "dev1": {
            "epoch": "e", "seq": 1, "lastBatchMs": 1, "config": null,
            "pending": [{ "op": "classify", "tx": "n1", "class": "ignored" }],
            "fromPhone": [id, "n1"], "sent": [], "complete": true,
        }});
        let bytes = dpapi_protect(&serde_json::to_vec(&old).unwrap()).unwrap();
        atomic_write_bytes(&file, &bytes).unwrap();

        let mut store = off_store(&dir);
        store.ensure_loaded().unwrap();
        store.save_transactions_vault().unwrap();
        let plain = dpapi_unprotect(&std::fs::read(&file).unwrap()).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&plain).unwrap();
        assert_eq!(saved["transactions"], serde_json::json!(rows));
        assert_eq!(
            saved["phoneSync"]["dev1"]["pending"],
            old["phoneSync"]["dev1"]["pending"]
        );
        assert!(anyleap_proto::money::manual::is_by_hand(
            &store.transactions_vault().transactions[0]
        ));

        let mut gone = batch("e", 1, false, Vec::new());
        gone.removed = vec![id];
        put(&mut store, built_from(1, gone));
        let left = &store.transactions_vault().transactions;
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].id, "n1");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleting_another_apps_data_keeps_the_rows_and_deletes_that_wait() {
        let dir = folder("hand_delete_app");
        let mut store = store_in(&dir, true);
        put(&mut store, one_row("n1", 1));
        let (id, op) = new_row(&mut store);
        assert!(store.money_row_goes("dev1", &op));
        store.remove_manual("dev1", TO, &id).unwrap();
        store.delete_for_package(BANK, None, false).unwrap();
        assert_eq!(store.money_rows_waiting("dev1").len(), 1);
        // "Delete all" empties the queue with everything else.
        new_row(&mut store);
        store.delete_all().unwrap();
        assert!(store.money_rows_waiting("dev1").is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn a_bill_link_is_kept_on_the_pc_until_its_transaction_is_the_phones() {
    let (mut vault, mut sync) = linked_pair();
    // The bill comes first, the transaction it is linked to is still the PC's own row.
    let ev = event("new_ev", "companion-dev1::e::1");
    store(
        &mut vault,
        &mut sync,
        batch("e", 1, false, vec![MoneyRecord::Event(ev)]),
    );
    let link = |tx: &str| MoneyOp::Resolve {
        event: "new_ev".into(),
        tx: Some(tx.into()),
        ignore: false,
    };
    assert_eq!(sync.pending, vec![link("old_tx")]);
    // The exchange has ended and the phone does not know "old_tx": nothing is sent.
    assert!(sendable(&sync).is_empty());
    // The user's link stays on the PC and is laid over a newer version of the bill.
    let newer = event("new_ev", "companion-dev1::e::1");
    store(
        &mut vault,
        &mut sync,
        built_from(1, batch("e", 2, false, vec![MoneyRecord::Event(newer)])),
    );
    let linked = vault
        .liability_events
        .iter()
        .find(|e| e.id == "new_ev")
        .unwrap();
    assert_eq!(linked.linked_tx_id.as_deref(), Some("old_tx"));
    assert!(sendable(&sync).is_empty());
}

#[test]
fn a_bill_link_follows_its_transaction_when_the_bill_comes_first() {
    let (mut vault, mut sync) = linked_pair();
    let ev = event("new_ev", "companion-dev1::e::1");
    store(
        &mut vault,
        &mut sync,
        batch("e", 1, true, vec![MoneyRecord::Event(ev)]),
    );
    let t = tx("new_tx", "companion-dev1::k::1", 5000);
    store(
        &mut vault,
        &mut sync,
        built_from(1, batch("e", 2, false, vec![MoneyRecord::Tx(t)])),
    );
    let want = MoneyOp::Resolve {
        event: "new_ev".into(),
        tx: Some("new_tx".into()),
        ignore: false,
    };
    assert_eq!(sync.pending, vec![want.clone()]);
    assert_eq!(sendable(&sync), vec![want]);
    let linked = vault
        .liability_events
        .iter()
        .find(|e| e.id == "new_ev")
        .unwrap();
    assert_eq!(linked.linked_tx_id.as_deref(), Some("new_tx"));
}

#[test]
fn a_bill_link_follows_its_transaction_when_the_transaction_comes_first() {
    let (mut vault, mut sync) = linked_pair();
    let t = tx("new_tx", "companion-dev1::k::1", 5000);
    store(
        &mut vault,
        &mut sync,
        batch("e", 1, true, vec![MoneyRecord::Tx(t)]),
    );
    let ev = event("new_ev", "companion-dev1::e::1");
    store(
        &mut vault,
        &mut sync,
        built_from(1, batch("e", 2, false, vec![MoneyRecord::Event(ev)])),
    );
    let want = MoneyOp::Resolve {
        event: "new_ev".into(),
        tx: Some("new_tx".into()),
        ignore: false,
    };
    assert_eq!(sendable(&sync), vec![want]);
}

/// A PC with its own transaction and a bill the user linked to it by hand.
fn linked_pair() -> (TransactionsVault, PhoneMoneySync) {
    let mut old_ev = event("old_ev", "HW1::e::1");
    old_ev.linked_tx_id = Some("old_tx".into());
    old_ev.status = LiabilityEventStatus::Linked;
    old_ev.manual_locked = true;
    let mut vault = TransactionsVault::default();
    vault.transactions.push(tx("old_tx", "HW1::k::1", 5000));
    vault.liability_events.push(old_ev);
    (vault, PhoneMoneySync::default())
}

/// What this PC knows of the phone once its first sync is over.
fn synced(retention: TransactionRetention) -> PhoneMoneySync {
    PhoneMoneySync {
        epoch: Some("e1".into()),
        complete: true,
        config: Some(MoneyConfigWire {
            retention,
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn older(vault: &TransactionsVault, sync: &PhoneMoneySync) -> Older {
    older_rows(vault, sync, TO, FROM, T0 + 600, true)
}

fn ids(o: &Older) -> Vec<&str> {
    o.rows.iter().map(|r| r.id.as_str()).collect()
}

#[test]
fn only_rows_of_this_phone_it_does_not_have_are_offered_oldest_first() {
    let mut vault = TransactionsVault::default();
    let at = |mut t: StoredTransaction, s: i64| {
        t.timestamp_ms = s * 1000;
        t
    };
    let mut other = tx("other", "HW2::k::1700000000", 1);
    other.hw_serial = "HW2".into();
    vault.transactions.extend(vec![
        at(tx("late", "HW1::a::1700000009", 1), T0 + 9),
        at(tx("early", "HW1::b::1700000001::2", 2), T0 + 1),
        // Sent by an older pairing of this phone: the current one does not have it.
        at(tx("old_pairing", "HW1::c::1700000002", 3), T0 + 2),
        tx("phones", "HW1::d::1700000003", 4),
        tx("sent", "HW1::e::1700000004", 5),
        other,
    ]);
    vault.liability_events = vec![event("bill", "HW1::f::1700000005")];
    let mut sync = synced(TransactionRetention::Forever);
    sync.from_phone.insert("phones".into());
    sync.sent.insert("sent".into());
    let o = older(&vault, &sync);
    assert_eq!(ids(&o), ["early", "old_pairing", "bill", "late"]);
    assert_eq!(o.refused, 0);
    // The phone's name, no reuse number, and no id of this PC.
    let MoneyRecord::Tx(first) = &o.rows[0].record else {
        panic!("a transaction");
    };
    assert_eq!(first.dedupe_id, "companion-dev1::b::1700000001");
    assert_eq!(first.hw_serial, FROM);
    assert_ne!(first.id, "early");
}

#[test]
fn rows_the_phone_cannot_take_are_counted_and_not_sent() {
    let mut vault = TransactionsVault::default();
    let mut ancient = tx("ancient", "HW1::a::1600000000", 1);
    ancient.timestamp_ms = (T0 - 400 * 86_400) * 1000;
    vault.transactions.extend(vec![
        ancient,
        tx("odd", "no identity", 2),
        tx("ok", "HW1::b::1700000001", 3),
    ]);
    let o = older(&vault, &synced(TransactionRetention::OneYear));
    assert_eq!((ids(&o), o.refused), (vec!["ok"], 2));
    // Without the phone's settings nothing is judged.
    let mut unknown = synced(TransactionRetention::OneYear);
    unknown.config = None;
    assert_eq!(older(&vault, &unknown).rows.len(), 0);
}

#[test]
fn a_phone_row_takes_the_place_of_a_twin_with_a_reuse_number() {
    let mut vault = TransactionsVault::default();
    vault
        .transactions
        .extend(vec![tx("pc", "HW1::a::1700000001::2", 7)]);
    let mut sync = PhoneMoneySync::default();
    let phone = tx("tx_phone", "companion-dev1::a::1700000001", 7);
    store(
        &mut vault,
        &mut sync,
        batch("e1", 1, false, vec![MoneyRecord::Tx(phone)]),
    );
    assert_eq!(vault.transactions.len(), 1);
    assert_eq!(vault.transactions[0].id, "tx_phone");
}

#[test]
fn what_was_sent_is_forgotten_with_its_row_and_with_the_phones_book() {
    let mut vault = TransactionsVault::default();
    vault
        .transactions
        .extend(vec![tx("pc", "HW1::a::1700000001", 7)]);
    let mut sync = PhoneMoneySync::default();
    store(&mut vault, &mut sync, batch("e1", 0, true, Vec::new()));
    assert!(!sync.complete);
    store(&mut vault, &mut sync, batch("e1", 0, false, Vec::new()));
    assert!(sync.complete);
    sync.sent = ["pc".to_string(), "gone".to_string()].into();
    assert!(trim(&mut vault, &mut sync));
    assert_eq!(sync.sent.len(), 1);
    store(&mut vault, &mut sync, batch("e2", 0, true, Vec::new()));
    assert!(sync.sent.is_empty() && !sync.complete);
}

#[test]
fn a_sync_state_saved_before_these_fields_loads() {
    let old = r#"{"epoch":"e1","seq":3,"fromPhone":["a"]}"#;
    let sync: PhoneMoneySync = serde_json::from_str(old).unwrap();
    assert!(sync.sent.is_empty() && !sync.complete);
    assert_eq!(sync.from_phone.len(), 1);
}

/// What a click would do with a copy of a real transactions file: counts only, never a write.
/// `ANYLEAP_MONEY_DRYRUN=<copy> cargo test -p anyleap --lib --locked dry_run -- --ignored --nocapture`
#[test]
#[ignore]
fn dry_run_of_a_transactions_file_copy() {
    let Some(path) = std::env::var_os("ANYLEAP_MONEY_DRYRUN") else {
        return;
    };
    let read = crate::phone_hub::vault::read_transactions_file(path.as_ref());
    // No error text: it could quote the file.
    let Ok((vault, syncs)) = read else {
        panic!("the file cannot be read");
    };
    // The current pairing is the one heard from last.
    let (device, sync) = syncs
        .iter()
        .max_by_key(|(_, s)| s.last_batch_ms)
        .expect("no phone has sent Money to this file");
    let all: Vec<(&String, &String)> = vault
        .transactions
        .iter()
        .map(|t| (&t.id, &t.hw_serial))
        .chain(vault.liability_events.iter().map(|e| (&e.id, &e.hw_serial)))
        .collect();
    let serial = all
        .iter()
        .find(|(id, _)| sync.from_phone.contains(*id))
        .map(|(_, hw)| hw.as_str())
        .expect("no row came from the phone");
    let phone = crate::phone_link::linking::companion_serial(device);
    let now = now_ms() / 1000;
    let older = older_rows(&vault, sync, serial, &phone, now, true);
    let book = MoneyBook::open(None, phone.clone()).unwrap();
    let retention = sync.config.as_ref().map(|c| c.retention);
    book.set_config(MoneyConfigWire {
        retention: retention.unwrap_or_default(),
        ..Default::default()
    });
    let held = || {
        let (mut rows, mut epoch, mut seq) = (0, None, 0);
        loop {
            let b = book.since(epoch, seq);
            rows += b.items.len();
            (epoch, seq) = (Some(b.epoch), b.up_to);
            if !b.more {
                break rows;
            }
        }
    };
    println!("rows: {}", all.len());
    let from_phone = all.iter().filter(|(id, _)| sync.from_phone.contains(*id));
    println!("from the phone: {}", from_phone.count());
    println!("candidates: {}", older.rows.len() + older.refused);
    println!("accepted: {}", older.rows.len());
    println!("refused: {}", older.refused);
    for run in ["one run", "a second run"] {
        let mut at = 0;
        while at < older.rows.len() {
            let n = next_message(&older.rows[at..]).max(1);
            let message = older.rows[at..at + n].iter().map(|r| r.record.clone());
            assert!(
                book.add_older(message.collect(), now).is_ok(),
                "the book refused"
            );
            at += n;
        }
        println!("in the book after {run}: {}", held());
    }
}
