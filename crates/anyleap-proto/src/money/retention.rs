//! How long transactions are kept and how many (SPEC-33 §8.3), for the desktop vault and the
//! phone's book alike.

use super::types::{TransactionRetention, TransactionsVault};

pub const TRANSACTIONS_CAPACITY: usize = 50_000;
const MS_PER_DAY: i64 = 86_400_000;

/// The oldest time `retention` keeps; `None` keeps everything.
pub fn retention_cutoff_ms(retention: TransactionRetention, now_ms: i64) -> Option<i64> {
    let days = match retention {
        TransactionRetention::OneYear => 365_i64,
        TransactionRetention::TwoYears => 730_i64,
        TransactionRetention::Forever => return None,
    };
    Some(now_ms.saturating_sub(days.saturating_mul(MS_PER_DAY)))
}

pub fn prune_expired_transactions(
    vault: &mut TransactionsVault,
    retention: TransactionRetention,
    now_ms: i64,
) -> bool {
    let Some(cutoff_ms) = retention_cutoff_ms(retention, now_ms) else {
        return false;
    };
    let tx_before = vault.transactions.len();
    let ev_before = vault.liability_events.len();

    vault.transactions.retain(|tx| tx.timestamp_ms >= cutoff_ms);
    vault
        .liability_events
        .retain(|ev| ev.timestamp_ms >= cutoff_ms);

    vault.transactions.len() != tx_before || vault.liability_events.len() != ev_before
}

pub fn enforce_transactions_capacity(vault: &mut TransactionsVault) -> bool {
    if vault.transactions.len() <= TRANSACTIONS_CAPACITY {
        return false;
    }
    // Keep newest transactions; if over cap, prefer evicting non-manually-locked oldest rows.
    vault.transactions.sort_by(|a, b| {
        let a_locked = a.manual_classification.is_some() || a.manual_category.is_some();
        let b_locked = b.manual_classification.is_some() || b.manual_category.is_some();
        b_locked
            .cmp(&a_locked)
            .then_with(|| b.timestamp_ms.cmp(&a.timestamp_ms))
            .then_with(|| a.id.cmp(&b.id))
    });
    // Sorting by locked first keeps an ancient locked row over a recent unlocked one, only
    // strictly above the capacity (SPEC-33 §8.3: the oldest unprotected row is evicted first).
    vault.transactions.truncate(TRANSACTIONS_CAPACITY);
    true
}
