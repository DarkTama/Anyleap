//! Money on the phone link (protocol v6): what the phone sends a PC, what a PC may ask, and
//! the shapes the phone's screen reads. Every list from a peer goes through a `cap_*` function:
//! a list from the other side is never trusted for size.

use serde::{Deserialize, Serialize};

use super::manual::{ManualTx, MAX_NOTE_CHARS};
use super::types::{
    LiabilityEvent, MoneySourceConfig, MoneySourceType, StoredTransaction, TransactionRetention,
    TxClassification, TxDirection,
};
use crate::notif::{truncate_chars, MAX_KEY_BYTES, MAX_TITLE_CHARS};

/// A batch holds at most this many items ...
pub const MAX_BATCH_ITEMS: usize = 500;
/// ... and at most this many bytes of JSON (at most half of a frame).
pub const MAX_BATCH_BYTES: usize = 4 * 1024 * 1024;
// A batch and the rest of its frame must fit the frame limit with room to spare.
const _: () = assert!(MAX_BATCH_BYTES * 2 <= crate::framing::MAX_FRAME);
pub const MAX_MONEY_APPS: usize = 200;
pub const MAX_SOURCES_PER_APP: usize = 20;
pub const MAX_SOURCE_FIELD_BYTES: usize = 64;
pub const MAX_NICKNAMES: usize = 500;
pub const MAX_NICKNAME_CHARS: usize = 64;
pub const MAX_SUB_ACCOUNT_BYTES: usize = 128;
pub const MAX_LARGE_INCOME_LIMITS: usize = 20;
pub const MAX_CURRENCY_BYTES: usize = 8;
pub const MAX_PACKAGE_BYTES: usize = crate::settings::MAX_PACKAGE_BYTES;
/// How many ids of deleted rows a book keeps and sends (SPEC-41).
pub const MAX_REMOVED: usize = 500;

/// One record on the wire. Stored types as they are, except that `similarity_hash` is never
/// sent: it is salted per book and means nothing on another device.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum MoneyRecord {
    Tx(StoredTransaction),
    Event(LiabilityEvent),
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct MoneyItem {
    pub seq: u64,
    pub record: MoneyRecord,
}

/// Phone -> PC, the answer to `MoneySince`. Storing it durably makes `up_to` the PC's new
/// cursor; `more` says to ask again at once. `from` is the seq the batch was built from: 0 when
/// the book starts over (another epoch, or a PC that is ahead), so a PC can tell a batch built
/// before it cleared its cursor from one built for the cursor it holds.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct MoneyBatch {
    pub epoch: String,
    pub from: u64,
    pub items: Vec<MoneyItem>,
    pub up_to: u64,
    pub more: bool,
    /// Ids of rows added by hand that were deleted, oldest first. Only on a batch with
    /// `more == false`, then always the whole list.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ffi", uniffi(default = []))]
    pub removed: Vec<String>,
}

/// A change a PC asks the phone to make. Ids are the phone's own.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "op", rename_all = "snake_case")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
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
    /// Adds a row by hand, or replaces the one with this id (SPEC-41, protocol 10).
    Put { tx: ManualTx },
    /// Deletes a row added by hand.
    Remove { tx: String },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct MoneyAppSources {
    pub package: String,
    pub sources: Vec<MoneySourceConfig>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct LargeIncomeLimit {
    pub currency: String,
    pub minor: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct SubAccountNickname {
    pub sub_account: String,
    pub name: String,
}

/// The phone's Money settings, sent to every PC after `Welcome` and after each change.
/// `revision` grows with every change of the settings or of a nickname.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct MoneyConfigWire {
    pub revision: u64,
    pub capture_on: bool,
    pub apps: Vec<MoneyAppSources>,
    pub retention: TransactionRetention,
    pub transfer_window_minutes: u32,
    pub large_income: Vec<LargeIncomeLimit>,
    pub nicknames: Vec<SubAccountNickname>,
}

/// The same default the desktop's storage settings use (SPEC-33).
pub const DEFAULT_TRANSFER_WINDOW_MINUTES: u32 = 15;

impl Default for MoneyConfigWire {
    fn default() -> Self {
        Self {
            revision: 0,
            capture_on: true,
            apps: Vec::new(),
            retention: TransactionRetention::OneYear,
            transfer_window_minutes: DEFAULT_TRANSFER_WINDOW_MINUTES,
            large_income: Vec::new(),
            nicknames: Vec::new(),
        }
    }
}

/// One notification as the phone reads it, before the forwarding filter.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct MoneyNoticeWire {
    pub key: String,
    pub package: String,
    pub app_label: String,
    pub title: String,
    pub text: String,
    pub posted_ms: i64,
    /// `Notification.when`, 0 if it has none.
    pub when_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Error))]
pub enum MoneyError {
    /// The stored book cannot be read. The caller keeps the file aside and tells the user.
    Unreadable { detail: String },
    /// The stored book was written by a newer app.
    TooNew,
    /// A change that names something the book does not have, or is not allowed.
    Rejected { detail: String },
}

impl std::fmt::Display for MoneyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MoneyError::Unreadable { detail } => write!(f, "money book unreadable: {detail}"),
            MoneyError::TooNew => write!(f, "money book is from a newer version"),
            MoneyError::Rejected { detail } => write!(f, "rejected: {detail}"),
        }
    }
}

impl std::error::Error for MoneyError {}

// ---- what the screen reads ----

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum MoneyPeriod {
    Today,
    Week,
    Month,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum MoneyDirectionFilter {
    All,
    In,
    Out,
    Transfers,
    DebtPayment,
    NeedsReview,
    /// Transactions the user left out (class `Ignored`); no other filter shows them.
    LeftOut,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct MoneyFilter {
    pub period: MoneyPeriod,
    pub direction: MoneyDirectionFilter,
    /// `None`: every currency.
    pub currency: Option<String>,
    /// `<package>::<source id>`; `None`: every source.
    pub source: Option<String>,
    pub now_ms: i64,
    pub utc_offset_min: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum MoneyRowKind {
    Transaction,
    /// A paid bill of a paylater or credit card that no transaction explains yet.
    BillEvent,
}

/// One line of the list. Amounts are minor units: the phone does the formatting.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct MoneyRow {
    pub id: String,
    pub kind: MoneyRowKind,
    pub timestamp_ms: i64,
    pub package: String,
    pub app_label: String,
    /// The label the user gave the source, if any.
    pub source_label: Option<String>,
    pub source_type: MoneySourceType,
    /// The user's nickname of the card or account, if any.
    pub sub_account_nickname: Option<String>,
    /// 1-based position among the book's sub-accounts, for "Card #n" when there is no nickname.
    pub sub_account_number: Option<u32>,
    /// The key of the card or account, the one `MoneyOp::Nickname` names.
    pub sub_account: Option<String>,
    /// Plus for money in, minus for money out; the paid amount of a bill event, if known.
    pub signed_minor: i64,
    pub scale: u8,
    pub currency: String,
    pub category: String,
    pub classification: TxClassification,
    pub needs_review: bool,
    /// The user (or a rule of theirs) changed the class or the category.
    pub corrected: bool,
    /// The class the user chose; `None` for an automatic one.
    pub manual_class: Option<TxClassification>,
    /// Set on a statement-due record, which has no amount of its own.
    pub statement_due_minor: Option<i64>,
    /// The user added this row themselves: it can be edited and deleted.
    #[cfg_attr(feature = "ffi", uniffi(default = false))]
    pub by_hand: bool,
    #[cfg_attr(feature = "ffi", uniffi(default = None))]
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct DayTotals {
    /// `YYYY-MM-DD`, in the caller's time zone.
    pub date_key: String,
    pub in_minor: i64,
    pub out_minor: i64,
    pub net_minor: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct CategoryShare {
    pub category: String,
    pub total_minor: i64,
    pub count: u32,
    pub share_pct: u32,
}

/// The dashboard of one currency. Currencies are never summed together.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct MoneySummary {
    /// The currency the figures are for; `None` when the book has no transaction.
    pub currency: Option<String>,
    /// Every currency the book has, sorted.
    pub currencies: Vec<String>,
    pub in_minor: i64,
    pub in_count: u32,
    pub out_minor: i64,
    pub out_count: u32,
    pub net_minor: i64,
    pub net_count: u32,
    pub large_incomes: Vec<MoneyRow>,
    pub review_count: u32,
    /// The last seven days, oldest first, whatever the period.
    pub daily: Vec<DayTotals>,
    pub categories: Vec<CategoryShare>,
}

// ---- limits ----

/// Applies the wire limits to sources from the other side.
pub fn cap_sources(sources: Vec<MoneySourceConfig>) -> Vec<MoneySourceConfig> {
    let mut out: Vec<MoneySourceConfig> = sources
        .into_iter()
        .filter(|s| {
            !s.id.is_empty()
                && s.id.len() <= MAX_SOURCE_FIELD_BYTES
                && s.rule_template.len() <= MAX_SOURCE_FIELD_BYTES
        })
        .take(MAX_SOURCES_PER_APP)
        .collect();
    for s in &mut out {
        if let Some(label) = &mut s.label {
            truncate_chars(label, MAX_NICKNAME_CHARS);
        }
    }
    out
}

/// `None` for an op whose ids are too long to be real.
pub fn cap_op(mut op: MoneyOp) -> Option<MoneyOp> {
    let ok = |s: &str| !s.is_empty() && s.len() <= MAX_KEY_BYTES;
    match &mut op {
        MoneyOp::Classify { tx, .. } => ok(tx),
        MoneyOp::Resolve { event, tx, .. } => ok(event) && tx.as_deref().is_none_or(ok),
        MoneyOp::Nickname { sub_account, name } => {
            if let Some(n) = name {
                truncate_chars(n, MAX_NICKNAME_CHARS);
            }
            !sub_account.is_empty() && sub_account.len() <= MAX_SUB_ACCOUNT_BYTES
        }
        // Their text is not cut: the book refuses what is too long, so nothing changes unseen.
        MoneyOp::Put { tx } => ok(&tx.id),
        MoneyOp::Remove { tx } => ok(tx),
    }
    .then_some(op)
}

/// Applies the wire limits to a configuration from the other side.
pub fn cap_money_config(mut cfg: MoneyConfigWire) -> MoneyConfigWire {
    cfg.apps
        .retain(|a| !a.package.is_empty() && a.package.len() <= MAX_PACKAGE_BYTES);
    cfg.apps.truncate(MAX_MONEY_APPS);
    for app in &mut cfg.apps {
        app.sources = cap_sources(std::mem::take(&mut app.sources));
    }
    cfg.large_income
        .retain(|l| !l.currency.is_empty() && l.currency.len() <= MAX_CURRENCY_BYTES);
    cfg.large_income.truncate(MAX_LARGE_INCOME_LIMITS);
    cfg.nicknames
        .retain(|n| !n.sub_account.is_empty() && n.sub_account.len() <= MAX_SUB_ACCOUNT_BYTES);
    cfg.nicknames.truncate(MAX_NICKNAMES);
    for n in &mut cfg.nicknames {
        truncate_chars(&mut n.name, MAX_NICKNAME_CHARS);
    }
    cfg.transfer_window_minutes = cfg.transfer_window_minutes.clamp(1, 60);
    cfg
}

/// Whether rows a PC sends fit one message. They are taken whole or not at all: the PC splits.
pub fn within_batch_limits(records: &[MoneyRecord]) -> bool {
    records.len() <= MAX_BATCH_ITEMS
        && serde_json::to_vec(records).is_ok_and(|v| v.len() <= MAX_BATCH_BYTES)
}

/// Applies the limits to a batch from the other side (a PC never sends one, but a receiver
/// does not trust the sender): too many items, or text over the usual limits, are cut.
pub fn cap_batch(mut batch: MoneyBatch) -> MoneyBatch {
    // Cut items must not be skipped by the cursor: it stops at the last one kept, and the
    // receiver asks again.
    if batch.items.len() > MAX_BATCH_ITEMS {
        batch.items.truncate(MAX_BATCH_ITEMS);
        if let Some(last) = batch.items.last() {
            batch.up_to = last.seq;
            batch.more = true;
        }
    }
    for item in &mut batch.items {
        if let MoneyRecord::Tx(StoredTransaction { note: Some(n), .. }) = &mut item.record {
            truncate_chars(n, MAX_NOTE_CHARS);
        }
    }
    truncate_chars(&mut batch.epoch, MAX_TITLE_CHARS);
    batch
        .removed
        .retain(|id| !id.is_empty() && id.len() <= MAX_KEY_BYTES);
    let extra = batch.removed.len().saturating_sub(MAX_REMOVED);
    batch.removed.drain(..extra);
    batch
}

pub fn direction_sign(d: TxDirection) -> i64 {
    match d {
        TxDirection::In => 1,
        TxDirection::Out => -1,
    }
}
