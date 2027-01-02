//! The Money data types and their stored shape (SPEC-35). Serde names are part of the stored
//! format and of the wire: do not change them. The types the phone and the wire exchange also
//! cross UniFFI (feature `ffi`), so Kotlin and the stored file share one definition.

use std::collections::HashMap;

use rand::RngCore;
use serde::{Deserialize, Serialize};

pub const VAULT_VERSION: u32 = 1;

fn default_true() -> bool {
    true
}

fn default_vault_version() -> u32 {
    VAULT_VERSION
}

fn default_retention_days() -> u32 {
    30
}

fn default_scale() -> u8 {
    2
}

pub fn random_rule_salt() -> [u8; 32] {
    let mut salt = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut salt);
    salt
}

pub fn make_dedupe_id(hw_serial: &str, key: &str, posted_unix: i64) -> String {
    format!("{hw_serial}::{key}::{posted_unix}")
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum RetentionPolicy {
    #[default]
    None,
    History,
    Transactions,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum TransactionRetention {
    #[default]
    #[serde(rename = "1y")]
    OneYear,
    #[serde(rename = "2y")]
    TwoYears,
    Forever,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum MoneySourceType {
    Bank,
    Ewallet,
    Paylater,
    CreditCard,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum TxDirection {
    In,
    Out,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum TxClassification {
    #[default]
    Normal,
    Transfer,
    PossibleTransfer,
    DebtPayment,
    RepaymentReceived,
    Ignored,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum TransferHint {
    VirtualAccount,
    TopUp,
    Payment,
    Bill,
    Repayment,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum LiabilityEventType {
    BillPaid,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum LiabilityEventStatus {
    Linked,
    UnmatchedNeedsReview,
    Ignored,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct MoneySourceConfig {
    pub id: String,
    #[serde(rename = "type")]
    pub source_type: MoneySourceType,
    pub rule_template: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AppNotificationPolicy {
    #[serde(default)]
    pub retention: RetentionPolicy,
    #[serde(default = "default_retention_days")]
    pub retention_days: u32,
    #[serde(default)]
    pub money_sources: Vec<MoneySourceConfig>,
    #[serde(default)]
    pub sensitive: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct StoredTransaction {
    pub id: String,
    pub dedupe_id: String,
    pub hw_serial: String,
    pub package: String,
    #[serde(default)]
    pub source_id: String,
    pub app_label: String,
    pub source_type: MoneySourceType,
    #[serde(default)]
    pub sub_account: Option<String>,
    pub direction: TxDirection,
    pub amount_minor: i64,
    #[serde(default = "default_scale")]
    pub scale: u8,
    pub currency: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub classification: TxClassification,
    #[serde(default)]
    pub manual_classification: Option<TxClassification>,
    #[serde(default)]
    pub manual_category: Option<String>,
    #[serde(default)]
    pub transfer_pair_id: Option<String>,
    #[serde(default)]
    pub linked_liability_event_id: Option<String>,
    #[serde(default)]
    pub linked_liability_source_id: Option<String>,
    #[serde(default)]
    pub linked_sub_account: Option<String>,
    #[serde(default)]
    pub transfer_hint: Option<TransferHint>,
    #[serde(default)]
    pub similarity_hash: Option<String>,
    #[serde(default)]
    pub statement_due_minor: Option<i64>,
    #[serde(default)]
    pub statement_due_unix: Option<i64>,
    pub timestamp_ms: i64,
    #[serde(default)]
    pub rule_id: String,
    /// Rows added by hand only (SPEC-41). `None` on one of them means "not known here": a
    /// store written by 1.4.0 has dropped it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default = None))]
    pub note: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct LiabilityEvent {
    pub id: String,
    pub dedupe_id: String,
    pub hw_serial: String,
    pub package: String,
    pub source_id: String,
    pub app_label: String,
    pub source_type: MoneySourceType,
    pub event_type: LiabilityEventType,
    #[serde(default)]
    pub sub_account: Option<String>,
    pub status: LiabilityEventStatus,
    #[serde(default)]
    pub linked_tx_id: Option<String>,
    #[serde(default)]
    pub resolved_amount_minor: Option<i64>,
    #[serde(default)]
    pub resolved_currency: Option<String>,
    #[serde(default)]
    pub scale: Option<u8>,
    #[serde(default)]
    pub manual_locked: bool,
    #[serde(default)]
    pub duplicate_of: Option<String>,
    pub timestamp_ms: i64,
    #[serde(default)]
    pub rule_id: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CorrectionRule {
    pub id: String,
    pub package: String,
    pub direction: TxDirection,
    pub similarity_hash: String,
    #[serde(default)]
    pub classification: Option<TxClassification>,
    #[serde(default)]
    pub category: Option<String>,
    pub created_unix: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TransactionsVault {
    #[serde(default = "default_vault_version")]
    pub version: u32,
    #[serde(default = "random_rule_salt")]
    pub rule_salt: [u8; 32],
    #[serde(default)]
    pub transactions: Vec<StoredTransaction>,
    #[serde(default)]
    pub liability_events: Vec<LiabilityEvent>,
    #[serde(default)]
    pub sub_account_nicknames: HashMap<String, String>,
    #[serde(default)]
    pub correction_rules: Vec<CorrectionRule>,
}

impl Default for AppNotificationPolicy {
    fn default() -> Self {
        Self {
            retention: RetentionPolicy::None,
            retention_days: default_retention_days(),
            money_sources: Vec::new(),
            sensitive: false,
        }
    }
}

impl Default for TransactionsVault {
    fn default() -> Self {
        Self {
            version: VAULT_VERSION,
            rule_salt: random_rule_salt(),
            transactions: Vec::new(),
            liability_events: Vec::new(),
            sub_account_nicknames: HashMap::new(),
            correction_rules: Vec::new(),
        }
    }
}
