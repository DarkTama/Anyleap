#[cfg(test)]
use std::collections::BTreeMap;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use anyleap_proto::money::wire::MoneyOp;
#[cfg(test)]
use regex::Regex;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

#[cfg(test)]
use crate::phone_files::parse_dumpsys_notifications_rich;
use crate::phone_hub::feed::PhoneHubNotification;
use crate::phone_hub::vault::{
    ensure_vault_dir, AppNotificationPolicy, LiabilityEvent, RetentionPolicy, StoredTransaction,
    TxClassification, VaultStore,
};
#[cfg(test)]
use crate::phone_hub::vault::{
    LiabilityEventStatus, MoneySourceType, NotificationStorageConfig, TransactionsVault,
    TxDirection,
};
use crate::phone_hub::PhoneHubState;

// The engine lives in the shared crate; these names keep their old paths.
pub use anyleap_proto::money::matching::*;
pub use anyleap_proto::money::parse::*;
pub use anyleap_proto::money::rules::*;

pub const USER_RULES_FILENAME: &str = "transaction_rules.user.json";

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MoneyVaultSnapshot {
    pub transactions: Vec<StoredTransaction>,
    pub liability_events: Vec<LiabilityEvent>,
    pub sub_account_nicknames: HashMap<String, String>,
    pub currencies: Vec<String>,
    pub rule_warnings: Vec<String>,
    /// Transactions a phone sent, by id, with the phone's large-income limit in minor units
    /// (0: none). The rest follow this PC's setting.
    pub phone_large_income_by_id: HashMap<String, i64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LiabilityResolveResult {
    pub event: LiabilityEvent,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CorrectionResult {
    pub updated_count: usize,
    pub transaction: StoredTransaction,
}

/// The desktop's entry point: honours the app's retention switch, then parses with the shared
/// engine.
pub fn parse_notification_for_sources(
    loaded: &LoadedRules,
    hw_serial: &str,
    item: &PhoneHubNotification,
    policy: &AppNotificationPolicy,
    now_unix: i64,
    rule_salt: &[u8; 32],
) -> Option<ParsedMoneyOutcome> {
    if policy.retention == RetentionPolicy::None {
        return None;
    }
    let notice = MoneyNotice {
        key: &item.key,
        package: &item.package,
        app_label: &item.app_label,
        title: &item.title,
        text: &item.text,
        posted_unix: item.posted_unix,
        identity_unix: item.identity_unix,
    };
    parse_notice(
        loaded,
        hw_serial,
        &notice,
        &policy.money_sources,
        now_unix,
        rule_salt,
    )
}

pub fn load_rules_for_dir(base_dir: Option<&Path>) -> LoadedRules {
    let user_json = base_dir
        .map(|dir| dir.join(USER_RULES_FILENAME))
        .filter(|path| path.exists())
        .and_then(|path| fs::read_to_string(path).ok());
    load_rules_from_strings(DEFAULT_RULES_JSON, user_json.as_deref())
}

pub fn build_money_snapshot(
    store: &mut VaultStore,
    hw_serial: Option<&str>,
    currency: Option<&str>,
    from_ms: Option<i64>,
    to_ms: Option<i64>,
) -> Result<MoneyVaultSnapshot, String> {
    // With history off only what the phones sent is shown; what this PC parsed stays hidden.
    let history_on = store.config().history_enabled;
    if !history_on && !store.transactions_path().is_ok_and(|p| p.exists()) {
        return Ok(MoneyVaultSnapshot::default());
    }
    store.ensure_loaded()?;
    let phone_rows = (!history_on).then(|| store.phone_row_ids());
    let is_shown = |id: &String| phone_rows.as_ref().is_none_or(|ids| ids.contains(id));
    let loaded_rules = load_rules_for_dir(store.base_dir().map(|p| p.as_path()));
    let vault = store.transactions_vault();

    let matches_hw_and_range = |hw: &str, ts_ms: i64| -> bool {
        if let Some(target_hw) = hw_serial {
            if hw != target_hw {
                return false;
            }
        }
        if let Some(from) = from_ms {
            if ts_ms < from {
                return false;
            }
        }
        if let Some(to) = to_ms {
            if ts_ms > to {
                return false;
            }
        }
        true
    };

    let mut currency_set: HashSet<String> = HashSet::new();
    for tx in &vault.transactions {
        if !is_shown(&tx.id)
            || is_statement_due_record(tx)
            || tx.classification == TxClassification::Ignored
        {
            continue;
        }
        if matches_hw_and_range(&tx.hw_serial, tx.timestamp_ms) && !tx.currency.is_empty() {
            currency_set.insert(tx.currency.clone());
        }
    }
    let mut currencies: Vec<String> = currency_set.into_iter().collect();
    currencies.sort();

    let mut transactions: Vec<StoredTransaction> = vault
        .transactions
        .iter()
        .filter(|tx| {
            is_shown(&tx.id)
                && !is_statement_due_record(tx)
                && matches_hw_and_range(&tx.hw_serial, tx.timestamp_ms)
                && currency.is_none_or(|c| tx.currency == c)
        })
        .cloned()
        .collect();
    transactions.sort_by(|a, b| {
        b.timestamp_ms
            .cmp(&a.timestamp_ms)
            .then_with(|| a.id.cmp(&b.id))
    });

    let mut liability_events: Vec<LiabilityEvent> = vault
        .liability_events
        .iter()
        .filter(|ev| {
            is_shown(&ev.id)
                && ev.duplicate_of.is_none()
                && matches_hw_and_range(&ev.hw_serial, ev.timestamp_ms)
                && currency.is_none_or(|c| {
                    ev.resolved_currency
                        .as_deref()
                        .is_none_or(|ev_cur| ev_cur == c)
                })
        })
        .cloned()
        .collect();
    liability_events.sort_by(|a, b| {
        b.timestamp_ms
            .cmp(&a.timestamp_ms)
            .then_with(|| a.id.cmp(&b.id))
    });

    Ok(MoneyVaultSnapshot {
        transactions,
        liability_events,
        sub_account_nicknames: if history_on {
            vault.sub_account_nicknames.clone()
        } else {
            store.phone_nicknames()
        },
        currencies,
        rule_warnings: loaded_rules.warnings,
        phone_large_income_by_id: store.phone_large_income(),
    })
}

pub fn resolve_liability_event_in_vault(
    store: &mut VaultStore,
    event_id: &str,
    linked_tx_id: Option<&str>,
    ignore: bool,
) -> Result<LiabilityResolveResult, String> {
    // With history off a phone's rows stay the phone's to change; this PC's own are hidden.
    if !store.config().history_enabled && !store.is_phone_row(event_id) {
        return Err("Notification storage is disabled".to_string());
    }
    store.ensure_loaded()?;
    if let Some(tx) = linked_tx_id.filter(|_| !ignore) {
        if !store.same_owner(tx, event_id) {
            return Err("Link a bill to a transaction from the same phone".to_string());
        }
    }
    let routed = store.correct_phone_row(event_id, |id| MoneyOp::Resolve {
        event: id.to_string(),
        tx: if ignore {
            None
        } else {
            linked_tx_id.map(str::to_string)
        },
        ignore,
    })?;
    if routed.is_some() {
        let event = store
            .transactions_vault()
            .liability_events
            .iter()
            .find(|e| e.id == event_id)
            .cloned()
            .ok_or_else(|| "Liability event not found".to_string())?;
        return Ok(LiabilityResolveResult { event });
    }
    let window = store.config().transfer_match_window_minutes;
    let event = store
        .with_own_rows(|vault| resolve_liability(vault, event_id, linked_tx_id, ignore, window))?;
    store.save_transactions_vault()?;
    Ok(LiabilityResolveResult { event })
}

pub fn apply_transaction_correction_in_vault(
    store: &mut VaultStore,
    tx_id: &str,
    classification: Option<TxClassification>,
    _category: Option<&str>,
    _apply_to_similar: bool,
) -> Result<CorrectionResult, String> {
    if !store.config().history_enabled && !store.is_phone_row(tx_id) {
        return Err("Notification storage is disabled".to_string());
    }
    check_manual_class(classification)?;

    store.ensure_loaded()?;
    // A row the phone sent is the phone's to change: kept here at once, sent to the phone.
    let routed = store.correct_phone_row(tx_id, |id| MoneyOp::Classify {
        tx: id.to_string(),
        class: classification,
    })?;
    if routed.is_some() {
        let transaction = store
            .transactions_vault()
            .transactions
            .iter()
            .find(|t| t.id == tx_id)
            .cloned()
            .ok_or_else(|| "Transaction not found".to_string())?;
        return Ok(CorrectionResult {
            updated_count: 1,
            transaction,
        });
    }
    let window = store.config().transfer_match_window_minutes;
    let transaction =
        store.with_own_rows(|vault| correct_transaction(vault, tx_id, classification, window))?;
    store.save_transactions_vault()?;

    Ok(CorrectionResult {
        updated_count: 1,
        transaction,
    })
}

#[tauri::command]
pub async fn phone_get_transactions(
    app: AppHandle,
    hw_serial: Option<String>,
    currency: Option<String>,
    from_ms: Option<i64>,
    to_ms: Option<i64>,
) -> Result<MoneyVaultSnapshot, String> {
    // One batch from a phone can hold the vault for over a second: not on the main thread.
    run_blocking(move || {
        let state = app.state::<PhoneHubState>();
        let mut store = state
            .notification_vault
            .lock()
            .map_err(crate::state::poison_error)?;
        ensure_vault_dir(&app, &mut store)?;
        build_money_snapshot(
            &mut store,
            hw_serial.as_deref(),
            currency.as_deref(),
            from_ms,
            to_ms,
        )
    })
    .await
}

/// A command's vault work, off the main thread.
pub(crate) async fn run_blocking<R: Send + 'static>(
    work: impl FnOnce() -> Result<R, String> + Send + 'static,
) -> Result<R, String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn phone_resolve_liability_event(
    app: AppHandle,
    event_id: String,
    linked_tx_id: Option<String>,
    ignore: bool,
) -> Result<LiabilityResolveResult, String> {
    run_blocking(move || {
        let state = app.state::<PhoneHubState>();
        let mut store = state
            .notification_vault
            .lock()
            .map_err(crate::state::poison_error)?;
        ensure_vault_dir(&app, &mut store)?;
        let result = resolve_liability_event_in_vault(
            &mut store,
            &event_id,
            linked_tx_id.as_deref(),
            ignore,
        )?;
        send_to_phones(&app, &mut store);
        Ok(result)
    })
    .await
}

#[tauri::command]
pub async fn phone_apply_transaction_correction(
    app: AppHandle,
    tx_id: String,
    classification: Option<TxClassification>,
    category: Option<String>,
    apply_to_similar: Option<bool>,
) -> Result<CorrectionResult, String> {
    run_blocking(move || {
        let state = app.state::<PhoneHubState>();
        let mut store = state
            .notification_vault
            .lock()
            .map_err(crate::state::poison_error)?;
        ensure_vault_dir(&app, &mut store)?;
        let result = apply_transaction_correction_in_vault(
            &mut store,
            &tx_id,
            classification,
            category.as_deref(),
            apply_to_similar.unwrap_or(false),
        )?;
        send_to_phones(&app, &mut store);
        Ok(result)
    })
    .await
}

/// Hand the corrections waiting for a phone to the link. The vault stays locked only to
/// read who is waiting; sending is for the link's own task.
fn send_to_phones(app: &AppHandle, store: &mut VaultStore) {
    let devices = store.take_to_send();
    if devices.is_empty() {
        return;
    }
    let Some(link) = app.try_state::<std::sync::Arc<crate::phone_link::PhoneLink>>() else {
        return;
    };
    let link = link.inner().clone();
    tauri::async_runtime::spawn(async move {
        for device in devices {
            link.send_corrections(&device).await;
        }
    });
}

// ============================================================================
// Local Real-Data Validation Harness (Aggregate Counts Only, Zero Leaks)
// ============================================================================

#[cfg(test)]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SourceTypeHarnessCounts {
    pub parsed_in: usize,
    pub parsed_out: usize,
    pub bill_paid_emitted: usize,
    pub bill_paid_collapsed: usize,
    pub bill_paid_linked: usize,
    pub transfers_matched: usize,
    pub debt_payments: usize,
    pub possible_transfers: usize,
    pub amount_lines_unmatched: usize,
}

#[cfg(test)]
#[derive(Clone, Debug, Default)]
pub struct HarnessReport {
    pub total_records_deduped: usize,
    pub by_source_type: BTreeMap<String, SourceTypeHarnessCounts>,
    pub by_rule_id: BTreeMap<String, usize>,
}

#[cfg(test)]
fn source_type_key(st: MoneySourceType) -> &'static str {
    match st {
        MoneySourceType::Bank => "bank",
        MoneySourceType::Ewallet => "ewallet",
        MoneySourceType::Paylater => "paylater",
        MoneySourceType::CreditCard => "credit_card",
    }
}

#[cfg(test)]
pub fn parse_harness_sources_json(raw: &str) -> Result<NotificationStorageConfig, String> {
    let mut cfg: NotificationStorageConfig =
        serde_json::from_str(raw).map_err(|_| "Invalid sources JSON".to_string())?;
    cfg.history_enabled = true;
    cfg.transfer_match_window_minutes = cfg.transfer_match_window_minutes.clamp(1, 60);

    if cfg.per_app.is_empty() {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) {
            if let Some(map) = val.get("apps").and_then(|v| v.as_object()) {
                for (pkg, pol_val) in map {
                    if let Ok(pol) =
                        serde_json::from_value::<AppNotificationPolicy>(pol_val.clone())
                    {
                        cfg.per_app.insert(pkg.clone(), pol);
                    }
                }
            }
        }
    }

    Ok(cfg)
}

#[cfg(test)]
pub fn run_capture_harness_from_dumpsys(
    captures: &[&str],
    sources_cfg: &NotificationStorageConfig,
    user_rules_json: Option<&str>,
) -> HarnessReport {
    let loaded_rules = load_rules_from_strings(DEFAULT_RULES_JSON, user_rules_json);
    let amount_token_re = Regex::new(
        r"(?i)(?:Rp\.?|IDR|USD|SGD|MYR|EUR|GBP|AUD|JPY|CNY|KRW|THB|VND|PHP|HKD|TWD|CHF|CAD|NZD|INR|\$)\s*[0-9][0-9.,]*",
    )
    .expect("valid amount detector regex");

    let mut seen_keys: HashSet<(String, i64)> = HashSet::new();
    let mut vault = TransactionsVault::default();
    let mut report = HarnessReport::default();

    for raw in captures {
        let records = parse_dumpsys_notifications_rich(raw);
        for rec in records {
            if !seen_keys.insert((rec.base.key.clone(), rec.base.posted_unix)) {
                continue;
            }
            report.total_records_deduped += 1;

            let Some(policy) = sources_cfg.per_app.get(&rec.base.package) else {
                continue;
            };
            if policy.retention == RetentionPolicy::None {
                continue;
            }
            let enabled_types: Vec<MoneySourceType> = policy
                .money_sources
                .iter()
                .filter(|s| s.enabled)
                .map(|s| s.source_type)
                .collect();
            if enabled_types.is_empty() {
                continue;
            }

            let notif = PhoneHubNotification {
                key: rec.base.key,
                package: rec.base.package,
                app_label: rec.base.app_label.unwrap_or_default(),
                title: rec.base.title,
                text: rec.base.text,
                posted_unix: rec.base.posted_unix,
                identity_unix: rec.base.posted_unix,
                dismissable: false,
            };

            match parse_notification_for_sources(
                &loaded_rules,
                "HARNESS",
                &notif,
                policy,
                rec.base.posted_unix,
                &vault.rule_salt,
            ) {
                Some(ParsedMoneyOutcome::Transaction(tx)) => {
                    *report.by_rule_id.entry(tx.rule_id.clone()).or_insert(0) += 1;
                    if !is_statement_due_record(&tx) {
                        let counts = report
                            .by_source_type
                            .entry(source_type_key(tx.source_type).to_string())
                            .or_default();
                        match tx.direction {
                            TxDirection::In => counts.parsed_in += 1,
                            TxDirection::Out => counts.parsed_out += 1,
                        }
                    }
                    vault.transactions.push(tx);
                }
                Some(ParsedMoneyOutcome::LiabilityEvent(ev)) => {
                    *report.by_rule_id.entry(ev.rule_id.clone()).or_insert(0) += 1;
                    let counts = report
                        .by_source_type
                        .entry(source_type_key(ev.source_type).to_string())
                        .or_default();
                    counts.bill_paid_emitted += 1;
                    vault.liability_events.push(ev);
                }
                None => {
                    let combined = format!("{}\n{}", notif.title, notif.text);
                    if amount_token_re.is_match(&combined) {
                        let mut counted = HashSet::new();
                        for st in enabled_types {
                            if counted.insert(source_type_key(st)) {
                                report
                                    .by_source_type
                                    .entry(source_type_key(st).to_string())
                                    .or_default()
                                    .amount_lines_unmatched += 1;
                            }
                        }
                    }
                }
            }
        }
    }

    recompute_matches(&mut vault, sources_cfg.transfer_match_window_minutes);

    for tx in &vault.transactions {
        if is_statement_due_record(tx) {
            continue;
        }
        let counts = report
            .by_source_type
            .entry(source_type_key(tx.source_type).to_string())
            .or_default();
        match tx.classification {
            TxClassification::Transfer => counts.transfers_matched += 1,
            TxClassification::DebtPayment => counts.debt_payments += 1,
            TxClassification::PossibleTransfer => counts.possible_transfers += 1,
            TxClassification::Normal
            | TxClassification::RepaymentReceived
            | TxClassification::Ignored => {}
        }
    }

    for ev in &vault.liability_events {
        let counts = report
            .by_source_type
            .entry(source_type_key(ev.source_type).to_string())
            .or_default();
        if ev.duplicate_of.is_some() {
            counts.bill_paid_collapsed += 1;
        } else if ev.status == LiabilityEventStatus::Linked {
            counts.bill_paid_linked += 1;
        }
    }

    report
}

#[cfg(test)]
pub fn print_harness_report(report: &HarnessReport) {
    println!("total_records_deduped={}", report.total_records_deduped);
    for (st, c) in &report.by_source_type {
        println!(
            "source_type={} parsed_in={} parsed_out={} bill_paid_emitted={} bill_paid_collapsed={} bill_paid_linked={} transfers_matched={} debt_payments={} possible_transfers={} amount_lines_unmatched={}",
            st,
            c.parsed_in,
            c.parsed_out,
            c.bill_paid_emitted,
            c.bill_paid_collapsed,
            c.bill_paid_linked,
            c.transfers_matched,
            c.debt_payments,
            c.possible_transfers,
            c.amount_lines_unmatched
        );
    }
    for (rule_id, count) in &report.by_rule_id {
        println!("rule_id={} count={}", rule_id, count);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::phone_hub::vault::MoneySourceConfig;
    use crate::phone_hub::vault::{
        dpapi_protect_with_entropy, dpapi_unprotect_with_entropy, HISTORY_VAULT_FILENAME,
        TRANSACTIONS_VAULT_FILENAME,
    };
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(1);

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "anyleap_money_test_{tag}_{}_{}",
            std::process::id(),
            TEST_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_notif(
        pkg: &str,
        key: &str,
        title: &str,
        text: &str,
        posted_unix: i64,
    ) -> PhoneHubNotification {
        PhoneHubNotification {
            key: key.to_string(),
            package: pkg.to_string(),
            app_label: "Example App".to_string(),
            title: title.to_string(),
            text: text.to_string(),
            posted_unix,
            identity_unix: posted_unix,
            dismissable: false,
        }
    }

    fn policy_with_sources(
        retention: RetentionPolicy,
        sources: Vec<MoneySourceConfig>,
    ) -> AppNotificationPolicy {
        AppNotificationPolicy {
            retention,
            retention_days: 30,
            money_sources: sources,
            sensitive: true,
        }
    }

    fn src(id: &str, source_type: MoneySourceType, rule_template: &str) -> MoneySourceConfig {
        MoneySourceConfig {
            id: id.to_string(),
            source_type,
            rule_template: rule_template.to_string(),
            enabled: true,
            label: None,
        }
    }

    fn strip_hash_and_salt_fields(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Object(map) => {
                for key in [
                    "ruleSalt",
                    "subAccount",
                    "linkedSubAccount",
                    "similarityHash",
                    "rule_salt",
                    "sub_account",
                    "linked_sub_account",
                    "similarity_hash",
                ] {
                    map.remove(key);
                }
                for v in map.values_mut() {
                    strip_hash_and_salt_fields(v);
                }
            }
            serde_json::Value::Array(arr) => {
                for v in arr {
                    strip_hash_and_salt_fields(v);
                }
            }
            _ => {}
        }
    }

    fn serialize_without_hashes<T: serde::Serialize>(value: &T) -> String {
        let mut json = serde_json::to_value(value).unwrap();
        strip_hash_and_salt_fields(&mut json);
        serde_json::to_string(&json).unwrap()
    }

    #[cfg(windows)]
    #[test]
    fn end_to_end_dumpsys_ingest_idempotent_vault_and_privacy() {
        let dumpsys_raw = r#"
NotificationRecord(0x1111: pkg=com.example.bank user=UserHandle{0} id=1 tag=null key=0|com.example.bank|1|null|10001: Notification(channel=tx))
  postTime=1700000100000
  extras={
    android.title=String (Financial Diary)
    android.text=String (You received IDR 5,000,000.00 from Secret Employer at Salary.)
  }
NotificationRecord(0x2222: pkg=com.example.shop user=UserHandle{0} id=2 tag=null key=0|com.example.shop|2|null|10002: Notification(channel=cc))
  postTime=1700000200000
  extras={
    android.title=String (Transaksi Pembayaran Tagihan Kartu Kredit Anda Berhasil)
    android.text=String (Pembayaran tagihan kartu kredit Sample Card untuk Alex: 4111-22**-****-0042 Anda BERHASIL pada tanggal 25 Nov)
  }
NotificationRecord(0x3333: pkg=com.example.bank user=UserHandle{0} id=3 tag=null key=0|com.example.bank|3|null|10003: Notification(channel=tx))
  postTime=1700000150000
  extras={
    android.title=String (Payment)
    android.text=String (Payment OUT Rp 250.000,00 — Card Bill)
  }
"#;

        let parsed = parse_dumpsys_notifications_rich(dumpsys_raw);
        let items: Vec<PhoneHubNotification> = parsed
            .into_iter()
            .map(|r| PhoneHubNotification {
                key: r.base.key,
                package: r.base.package,
                app_label: r.base.app_label.unwrap_or_else(|| "Example".to_string()),
                title: r.base.title,
                text: r.base.text,
                posted_unix: r.base.posted_unix,
                identity_unix: r.base.posted_unix,
                dismissable: false,
            })
            .collect();
        assert_eq!(items.len(), 3);

        let dir = temp_dir("e2e");
        let mut store = VaultStore::new_with_dir(dir.clone());
        let mut per_app = HashMap::new();
        per_app.insert(
            "com.example.bank".to_string(),
            policy_with_sources(
                RetentionPolicy::Transactions,
                vec![src("b1", MoneySourceType::Bank, "generic_bank")],
            ),
        );
        per_app.insert(
            "com.example.shop".to_string(),
            policy_with_sources(
                RetentionPolicy::Transactions,
                vec![src(
                    "cc1",
                    MoneySourceType::CreditCard,
                    "generic_credit_card",
                )],
            ),
        );
        let cfg = NotificationStorageConfig {
            history_enabled: true,
            per_app,
            ..Default::default()
        };
        store.apply_config(cfg.clone(), 1_700_000_500).unwrap();

        let wrote_first = store
            .ingest_notifications("HW1", &items, 1_700_000_500)
            .unwrap();
        assert!(wrote_first);
        assert_eq!(store.transactions_vault().transactions.len(), 2);
        assert_eq!(store.transactions_vault().liability_events.len(), 1);
        assert!(!dir.join(HISTORY_VAULT_FILENAME).exists());
        assert!(dir.join(TRANSACTIONS_VAULT_FILENAME).exists());

        // Second identical ingest must add 0 records and perform 0 writes
        let wrote_second = store
            .ingest_notifications("HW1", &items, 1_700_000_510)
            .unwrap();
        assert!(!wrote_second);
        assert_eq!(store.transactions_vault().transactions.len(), 2);
        assert_eq!(store.transactions_vault().liability_events.len(), 1);

        // Reload from encrypted DPAPI vault and check snapshot + zero leaks
        let mut reloaded = VaultStore::new_with_dir(dir.clone());
        reloaded.apply_config(cfg, 1_700_000_520).unwrap();
        let snap = build_money_snapshot(&mut reloaded, Some("HW1"), None, None, None).unwrap();
        assert_eq!(snap.transactions.len(), 2);
        assert_eq!(snap.liability_events.len(), 1);
        assert_eq!(
            snap.liability_events[0].status,
            LiabilityEventStatus::Linked
        );
        assert_eq!(
            snap.liability_events[0].resolved_amount_minor,
            Some(25_000_000)
        );

        let serialized = serialize_without_hashes(reloaded.transactions_vault());
        assert!(!serialized.contains("0042"));
        assert!(!serialized.contains("4111"));
        assert!(!serialized.contains("Secret Employer"));
        assert!(!serialized.contains("Card Bill"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn fictional_encrypted_dumpsys_exercises_harness_pipeline() {
        let dumpsys_1 = r#"
NotificationRecord(0x1: pkg=com.example.wallet user=UserHandle{0} id=1 tag=null key=0|com.example.wallet|1|null|10001: Notification(channel=ew))
  postTime=1700001000000
  extras={
    android.title=String (Uang terkirim!)
    android.text=String (Kamu berhasil bayar sebesar Rp 150.000 buat InstallmentService)
  }
NotificationRecord(0x2: pkg=com.example.wallet user=UserHandle{0} id=2 tag=null key=0|com.example.wallet|2|null|10002: Notification(channel=pl))
  postTime=1700001005000
  extras={
    android.title=String (Yey! Pembayaran InstallmentService berhasil)
    android.text=String (Limit InstallmentService kamu juga udah keisi lagi, ya.)
  }
"#;

        let dumpsys_2 = r#"
NotificationRecord(0x2: pkg=com.example.wallet user=UserHandle{0} id=2 tag=null key=0|com.example.wallet|2|null|10002: Notification(channel=pl))
  postTime=1700001005000
  extras={
    android.title=String (Yey! Pembayaran InstallmentService berhasil)
    android.text=String (Limit InstallmentService kamu juga udah keisi lagi, ya.)
  }
NotificationRecord(0x3: pkg=com.example.wallet user=UserHandle{0} id=3 tag=null key=0|com.example.wallet|3|null|10003: Notification(channel=pl))
  postTime=1700001010000
  extras={
    android.title=String (Pembayaran tagihan berhasil)
    android.text=String (Limit InstallmentService kamu juga udah keisi lagi, ya.)
  }
NotificationRecord(0x4: pkg=com.example.wallet user=UserHandle{0} id=4 tag=null key=0|com.example.wallet|4|null|10004: Notification(channel=promo))
  postTime=1700001020000
  extras={
    android.title=String (Promo)
    android.text=String (Voucher diskon Rp 20.000 hari ini saja)
  }
"#;

        let enc1 = dpapi_protect_with_entropy(dumpsys_1.as_bytes(), &[]).unwrap();
        let enc2 = dpapi_protect_with_entropy(dumpsys_2.as_bytes(), &[]).unwrap();
        let dec1 = String::from_utf8_lossy(&dpapi_unprotect_with_entropy(&enc1, &[]).unwrap())
            .into_owned();
        let dec2 = String::from_utf8_lossy(&dpapi_unprotect_with_entropy(&enc2, &[]).unwrap())
            .into_owned();

        let sources_json = r#"{
            "version": 2,
            "historyEnabled": true,
            "transactionRetention": "1y",
            "transferMatchWindowMinutes": 15,
            "largeIncomeThresholdByCurrency": {},
            "perApp": {
                "com.example.wallet": {
                    "retention": "transactions",
                    "retentionDays": 30,
                    "sensitive": true,
                    "moneySources": [
                        { "id": "ew1", "type": "ewallet", "ruleTemplate": "generic_ewallet", "enabled": true },
                        { "id": "pl1", "type": "paylater", "ruleTemplate": "generic_paylater", "enabled": true }
                    ]
                }
            }
        }"#;
        let cfg = parse_harness_sources_json(sources_json).unwrap();
        let report = run_capture_harness_from_dumpsys(&[&dec1, &dec2], &cfg, None);

        assert_eq!(report.total_records_deduped, 4);
        assert_eq!(report.by_source_type["ewallet"].parsed_out, 1);
        assert_eq!(report.by_source_type["ewallet"].debt_payments, 1);
        assert_eq!(report.by_source_type["paylater"].bill_paid_emitted, 2);
        assert_eq!(report.by_source_type["paylater"].bill_paid_collapsed, 1);
        assert_eq!(report.by_source_type["paylater"].bill_paid_linked, 1);
        assert_eq!(report.by_source_type["ewallet"].amount_lines_unmatched, 1);
    }

    #[cfg(windows)]
    #[test]
    fn review_actions_update_classifications_and_persist_to_vault() {
        let dir = temp_dir("review_actions");
        let mut store = VaultStore::new_with_dir(dir.clone());
        let mut per_app = HashMap::new();
        per_app.insert(
            "com.example.bank".to_string(),
            policy_with_sources(
                RetentionPolicy::Transactions,
                vec![src("b1", MoneySourceType::Bank, "generic_bank")],
            ),
        );
        per_app.insert(
            "com.example.shop".to_string(),
            policy_with_sources(
                RetentionPolicy::Transactions,
                vec![src(
                    "cc1",
                    MoneySourceType::CreditCard,
                    "generic_credit_card",
                )],
            ),
        );
        let cfg = NotificationStorageConfig {
            history_enabled: true,
            per_app,
            ..Default::default()
        };
        store.apply_config(cfg.clone(), 1_700_000_000).unwrap();

        let n_va = make_notif(
            "com.example.bank",
            "k_va",
            "Transfer",
            "Transfer ke Virtual Account Rp 200.000",
            1_700_000_010,
        );
        let n_bill = make_notif(
            "com.example.shop",
            "k_bill",
            "Tagihan",
            "Credit card bill payment for card 4111-22**-****-0042 succeeded on 25 Nov",
            1_700_005_000,
        );
        store
            .ingest_notifications("HW1", &[n_va, n_bill], 1_700_005_010)
            .unwrap();

        let snap0 = build_money_snapshot(&mut store, Some("HW1"), None, None, None).unwrap();
        assert_eq!(snap0.transactions.len(), 1);
        assert_eq!(
            snap0.transactions[0].classification,
            TxClassification::PossibleTransfer
        );
        assert_eq!(snap0.liability_events.len(), 1);
        assert_eq!(
            snap0.liability_events[0].status,
            LiabilityEventStatus::UnmatchedNeedsReview
        );

        let tx_id = snap0.transactions[0].id.clone();
        let ev_id = snap0.liability_events[0].id.clone();

        let res_tx = apply_transaction_correction_in_vault(
            &mut store,
            &tx_id,
            Some(TxClassification::Normal),
            None,
            false,
        )
        .unwrap();
        assert_eq!(res_tx.transaction.classification, TxClassification::Normal);
        assert_eq!(
            res_tx.transaction.manual_classification,
            Some(TxClassification::Normal)
        );

        let res_ev = resolve_liability_event_in_vault(&mut store, &ev_id, None, true).unwrap();
        assert_eq!(res_ev.event.status, LiabilityEventStatus::Ignored);
        assert!(res_ev.event.manual_locked);

        let mut reloaded = VaultStore::new_with_dir(dir.clone());
        reloaded.apply_config(cfg, 1_700_005_020).unwrap();
        let snap1 = build_money_snapshot(&mut reloaded, Some("HW1"), None, None, None).unwrap();
        assert_eq!(
            snap1.transactions[0].classification,
            TxClassification::Normal
        );
        assert_eq!(
            snap1.liability_events[0].status,
            LiabilityEventStatus::Ignored
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[ignore]
    #[test]
    fn real_capture_harness() {
        let Ok(capture_paths_raw) = std::env::var("ANYLEAP_REAL_CAPTURE_PATH") else {
            println!("skipped");
            return;
        };
        let Ok(sources_path) = std::env::var("ANYLEAP_REAL_SOURCES_PATH") else {
            println!("skipped");
            return;
        };
        if capture_paths_raw.trim().is_empty() || sources_path.trim().is_empty() {
            println!("skipped");
            return;
        }

        let sources_raw = fs::read_to_string(&sources_path).expect("failed to read sources config");
        let sources_cfg = parse_harness_sources_json(&sources_raw).expect("invalid sources config");

        let user_rules = std::env::var("ANYLEAP_REAL_RULES_PATH")
            .ok()
            .filter(|p| !p.trim().is_empty())
            .map(|p| fs::read_to_string(p).expect("failed to read user rules"));

        let mut decrypted_captures: Vec<String> = Vec::new();
        for path in capture_paths_raw
            .split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let cipher = fs::read(path).expect("failed to read encrypted capture file");
            let plain = dpapi_unprotect_with_entropy(&cipher, &[])
                .expect("failed to decrypt DPAPI capture file");
            decrypted_captures.push(String::from_utf8_lossy(&plain).into_owned());
        }

        let refs: Vec<&str> = decrypted_captures.iter().map(String::as_str).collect();
        let report = run_capture_harness_from_dumpsys(&refs, &sources_cfg, user_rules.as_deref());
        print_harness_report(&report);
    }
}
