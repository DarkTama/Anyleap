//! What a row from a PC must be for the phone's book to take it (SPEC-35). The PC picks what it
//! offers with the same check the phone enforces. Every field is input from a peer.

use super::manual::{check_manual, is_by_hand, new_row, ManualTx};
use super::matching::check_manual_class;
use super::parse::make_stable_record_id;
use super::retention::retention_cutoff_ms;
use super::types::{
    make_dedupe_id, LiabilityEvent, LiabilityEventStatus, StoredTransaction, TransactionRetention,
    TxClassification,
};
use super::wire::{
    MoneyRecord, MAX_CURRENCY_BYTES, MAX_PACKAGE_BYTES, MAX_SOURCE_FIELD_BYTES,
    MAX_SUB_ACCOUNT_BYTES,
};
use crate::notif::{MAX_KEY_BYTES, MAX_TITLE_CHARS};

/// The largest amount taken: a full book of them still adds up in an `i64`.
pub const MAX_IMPORT_MINOR: i64 = 100_000_000_000_000;
const MAX_IMPORT_SCALE: u8 = 4;
/// How far ahead of the phone's clock a row may be.
pub(crate) const MAX_AHEAD_SECS: i64 = 86_400;

/// The identity a dedupe id stands for: `serial::key::unix`, without a reuse number.
pub fn identity_of(dedupe: &str) -> &str {
    let mut parts = dedupe.rsplitn(2, "::");
    match (parts.next(), parts.next()) {
        (Some(last), Some(rest))
            if rest.matches("::").count() >= 2
                && last.len() <= 4
                && last.parse::<u32>().is_ok() =>
        {
            rest
        }
        _ => dedupe,
    }
}

/// What both kinds of record are identified and bounded by.
struct Common<'a> {
    dedupe_id: &'a str,
    package: &'a str,
    source_id: &'a str,
    app_label: &'a str,
    sub_account: Option<&'a str>,
    rule_id: &'a str,
    timestamp_ms: i64,
}

/// `(key, unix)` of the identity, if the record may go in.
fn check(
    c: &Common,
    device: &str,
    retention: TransactionRetention,
    now_unix: i64,
) -> Option<(String, i64)> {
    let chars = |s: &str| s.chars().count() <= MAX_TITLE_CHARS;
    let rest = identity_of(c.dedupe_id)
        .strip_prefix(device)?
        .strip_prefix("::")?;
    let (key, unix) = rest.rsplit_once("::")?;
    let unix: i64 = unix.parse().ok()?;
    let now_ms = now_unix.saturating_mul(1000);
    let latest = now_unix.saturating_add(MAX_AHEAD_SECS).saturating_mul(1000);
    let ok = !key.is_empty()
        && key.len() <= MAX_KEY_BYTES
        && unix > 0
        && !c.package.is_empty()
        && c.package.len() <= MAX_PACKAGE_BYTES
        && c.source_id.len() <= MAX_SOURCE_FIELD_BYTES
        && chars(c.app_label)
        && chars(c.rule_id)
        && c.sub_account
            .is_none_or(|s| !s.is_empty() && s.len() <= MAX_SUB_ACCOUNT_BYTES)
        && c.timestamp_ms > 0
        && c.timestamp_ms <= latest
        && retention_cutoff_ms(retention, now_ms).is_none_or(|cutoff| c.timestamp_ms >= cutoff);
    ok.then(|| (key.to_string(), unix))
}

fn amount(minor: i64) -> bool {
    (0..=MAX_IMPORT_MINOR).contains(&minor)
}

fn transaction(
    t: &StoredTransaction,
    device: &str,
    retention: TransactionRetention,
    now_unix: i64,
) -> Option<StoredTransaction> {
    let (key, unix) = check(
        &Common {
            dedupe_id: &t.dedupe_id,
            package: &t.package,
            source_id: &t.source_id,
            app_label: &t.app_label,
            sub_account: t.sub_account.as_deref(),
            rule_id: &t.rule_id,
            timestamp_ms: t.timestamp_ms,
        },
        device,
        retention,
        now_unix,
    )?;
    if is_by_hand(t) {
        return by_hand(t, device, unix, retention, now_unix);
    }
    let ok = amount(t.amount_minor)
        && t.statement_due_minor.is_none_or(amount)
        && t.statement_due_unix.is_none_or(|u| u >= 0)
        && t.scale <= MAX_IMPORT_SCALE
        && !t.currency.is_empty()
        && t.currency.len() <= MAX_CURRENCY_BYTES
        && t.category.chars().count() <= MAX_TITLE_CHARS
        && t.manual_category
            .as_ref()
            .is_none_or(|c| c.chars().count() <= MAX_TITLE_CHARS)
        && check_manual_class(t.manual_classification).is_ok();
    ok.then(|| StoredTransaction {
        id: make_stable_record_id("tx", device, &key, unix, &t.rule_id),
        dedupe_id: make_dedupe_id(device, &key, unix),
        hw_serial: device.to_string(),
        classification: t.manual_classification.unwrap_or(TxClassification::Normal),
        transfer_pair_id: None,
        linked_liability_event_id: None,
        linked_liability_source_id: None,
        linked_sub_account: None,
        similarity_hash: None,
        // Only rows added by hand have one.
        note: None,
        ..t.clone()
    })
}

/// A row added by hand keeps its id and note; what it says about itself is written anew.
fn by_hand(
    t: &StoredTransaction,
    device: &str,
    unix: i64,
    retention: TransactionRetention,
    now_unix: i64,
) -> Option<StoredTransaction> {
    let category = t.manual_category.as_ref().filter(|c| !c.is_empty());
    let tx = ManualTx {
        id: t.id.clone(),
        direction: t.direction,
        amount_minor: t.amount_minor,
        currency: t.currency.clone(),
        category: category.unwrap_or(&t.category).clone(),
        note: t.note.clone(),
        timestamp_ms: t.timestamp_ms,
    };
    let mut row = new_row(device, &tx, unix);
    let class = t.manual_classification.unwrap_or(TxClassification::Normal);
    let ok = t.scale == row.scale
        && check_manual(&tx, retention, now_unix)
        && check_manual_class(Some(class)).is_ok();
    row.manual_classification = Some(class);
    row.classification = class;
    ok.then_some(row)
}

/// A hand-made link names a row of the PC, so it cannot come along; the event stays locked and
/// unmatched, so that matching does not choose another payment before the PC sends the link
/// again as a correction. "Ignored by hand" names nothing and stays.
fn event(
    e: &LiabilityEvent,
    device: &str,
    retention: TransactionRetention,
    now_unix: i64,
) -> Option<LiabilityEvent> {
    let (key, unix) = check(
        &Common {
            dedupe_id: &e.dedupe_id,
            package: &e.package,
            source_id: &e.source_id,
            app_label: &e.app_label,
            sub_account: e.sub_account.as_deref(),
            rule_id: &e.rule_id,
            timestamp_ms: e.timestamp_ms,
        },
        device,
        retention,
        now_unix,
    )?;
    let ignored = e.manual_locked && e.status == LiabilityEventStatus::Ignored;
    Some(LiabilityEvent {
        id: make_stable_record_id("le", device, &key, unix, &e.rule_id),
        dedupe_id: make_dedupe_id(device, &key, unix),
        hw_serial: device.to_string(),
        status: if ignored {
            LiabilityEventStatus::Ignored
        } else {
            LiabilityEventStatus::UnmatchedNeedsReview
        },
        linked_tx_id: None,
        resolved_amount_minor: None,
        resolved_currency: None,
        scale: None,
        duplicate_of: None,
        ..e.clone()
    })
}

/// The record as the book of `device` would keep it, or `None` if it cannot go in. Whether the
/// book already has it is not asked here.
pub fn importable(
    record: &MoneyRecord,
    device: &str,
    retention: TransactionRetention,
    now_unix: i64,
) -> Option<MoneyRecord> {
    match record {
        MoneyRecord::Tx(t) => transaction(t, device, retention, now_unix).map(MoneyRecord::Tx),
        MoneyRecord::Event(e) => event(e, device, retention, now_unix).map(MoneyRecord::Event),
    }
}
