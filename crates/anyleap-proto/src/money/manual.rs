//! Rows the user adds by hand (SPEC-41). The one place that says what such a row holds, for
//! the phone's book and a PC's store alike.

use rand::RngCore;
use serde::{Deserialize, Serialize};

use super::hex_encode;
use super::import::{MAX_AHEAD_SECS, MAX_IMPORT_MINOR};
use super::retention::retention_cutoff_ms;
use super::types::{
    make_dedupe_id, LiabilityEventStatus, MoneySourceType, StoredTransaction, TransactionRetention,
    TransactionsVault, TxClassification, TxDirection,
};

pub const MANUAL_PACKAGE: &str = "anyleap.manual";
const SOURCE_ID: &str = "hand";
const APP_LABEL: &str = "Added by hand";
const ID_PREFIX: &str = "manual-";
const SCALE: u8 = 2;
const MAX_CATEGORY_CHARS: usize = 64;
pub(crate) const MAX_NOTE_CHARS: usize = 200;

/// A row as the user typed it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct ManualTx {
    pub id: String,
    pub direction: TxDirection,
    pub amount_minor: i64,
    pub currency: String,
    pub category: String,
    /// `None` leaves the stored note as it is; empty clears it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub timestamp_ms: i64,
}

/// By the package, not by a flag: a 1.4.0 PC would drop a new field from its store.
pub fn is_by_hand(tx: &StoredTransaction) -> bool {
    tx.package == MANUAL_PACKAGE
}

#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn new_manual_id() -> String {
    let mut b = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut b);
    format!("{ID_PREFIX}{}", hex_encode(&b))
}

/// What the phone and a PC both ask before they take a row.
pub fn check_manual(tx: &ManualTx, retention: TransactionRetention, now_unix: i64) -> bool {
    let id = tx.id.strip_prefix(ID_PREFIX).is_some_and(|hex| {
        hex.len() == 32 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    });
    let text = |s: &str, max: usize| s.chars().count() <= max && !s.chars().any(char::is_control);
    let now_ms = now_unix.saturating_mul(1000);
    let latest = now_unix.saturating_add(MAX_AHEAD_SECS).saturating_mul(1000);
    id && (1..=MAX_IMPORT_MINOR).contains(&tx.amount_minor)
        && tx.currency.len() == 3
        && tx.currency.bytes().all(|b| b.is_ascii_uppercase())
        && !tx.category.is_empty()
        && text(&tx.category, MAX_CATEGORY_CHARS)
        && tx.note.as_deref().is_none_or(|n| text(n, MAX_NOTE_CHARS))
        // The dedupe id holds the second, which must be after 1970.
        && (1000..=latest).contains(&tx.timestamp_ms)
        && retention_cutoff_ms(retention, now_ms).is_none_or(|cutoff| tx.timestamp_ms >= cutoff)
}

/// The row as it is new; `unix` is the second of its first `Put`, which stays its identity.
pub(crate) fn new_row(device: &str, tx: &ManualTx, unix: i64) -> StoredTransaction {
    StoredTransaction {
        id: tx.id.clone(),
        dedupe_id: make_dedupe_id(device, &tx.id, unix),
        hw_serial: device.to_string(),
        package: MANUAL_PACKAGE.into(),
        source_id: SOURCE_ID.into(),
        app_label: APP_LABEL.into(),
        source_type: MoneySourceType::Ewallet,
        sub_account: None,
        direction: tx.direction,
        amount_minor: tx.amount_minor,
        scale: SCALE,
        currency: tx.currency.clone(),
        category: tx.category.clone(),
        classification: TxClassification::Normal,
        // Keeps the row out of the automatic pairing of transfers and bills.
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
        timestamp_ms: tx.timestamp_ms,
        rule_id: String::new(),
        note: tx.note.clone(),
    }
}

/// Adds the row, or writes it over the one with this id. The class the user chose stays, and
/// so does the note when `tx` has none. Does not check `tx` (`check_manual`) or run the
/// matching. `false`, with nothing changed: the id is of a row that was not added by hand.
pub fn put_row(vault: &mut TransactionsVault, device: &str, tx: &ManualTx) -> bool {
    let Some(i) = vault.transactions.iter().position(|t| t.id == tx.id) else {
        vault
            .transactions
            .push(new_row(device, tx, tx.timestamp_ms / 1000));
        return true;
    };
    let row = &mut vault.transactions[i];
    if !is_by_hand(row) {
        return false;
    }
    row.direction = tx.direction;
    row.amount_minor = tx.amount_minor;
    row.currency = tx.currency.clone();
    row.category = tx.category.clone();
    row.manual_category = None;
    row.timestamp_ms = tx.timestamp_ms;
    if tx.note.is_some() {
        row.note = tx.note.clone();
    }
    // A bill is paid by money going out, and says how much of it.
    if tx.direction == TxDirection::In {
        unlink_bills(vault, &tx.id);
        return true;
    }
    for ev in &mut vault.liability_events {
        if ev.linked_tx_id.as_deref() == Some(tx.id.as_str()) {
            ev.resolved_amount_minor = Some(tx.amount_minor);
            ev.resolved_currency = Some(tx.currency.clone());
        }
    }
    true
}

/// Takes a row off the bills that name it, as unlinking by hand does: they need review again.
pub fn unlink_bills(vault: &mut TransactionsVault, tx_id: &str) {
    let mut unlinked = false;
    for ev in &mut vault.liability_events {
        if ev.linked_tx_id.as_deref() == Some(tx_id) {
            unlinked = true;
            ev.manual_locked = false;
            ev.status = LiabilityEventStatus::UnmatchedNeedsReview;
            ev.linked_tx_id = None;
            ev.resolved_amount_minor = None;
            ev.resolved_currency = None;
            ev.scale = None;
        }
    }
    if let Some(row) = vault.transactions.iter_mut().find(|t| t.id == tx_id) {
        if unlinked {
            row.manual_classification = Some(TxClassification::Normal);
            row.classification = TxClassification::Normal;
            row.linked_liability_event_id = None;
            row.linked_liability_source_id = None;
            row.linked_sub_account = None;
        }
    }
}
