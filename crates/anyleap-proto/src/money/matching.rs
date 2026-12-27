//! Transfer, repayment and bill matching over a transactions vault, and manual corrections.

use super::manual::is_by_hand;
use std::collections::{HashMap, HashSet};

use super::sha256_hex_parts;
use super::types::{
    CorrectionRule, LiabilityEvent, LiabilityEventStatus, LiabilityEventType, MoneySourceType,
    StoredTransaction, TransactionsVault, TransferHint, TxClassification, TxDirection,
};

pub fn apply_matching_correction_rule(tx: &mut StoredTransaction, rules: &[CorrectionRule]) {
    let Some(ref sim_hash) = tx.similarity_hash else {
        return;
    };
    if let Some(rule) = rules.iter().find(|r| {
        r.package == tx.package && r.direction == tx.direction && &r.similarity_hash == sim_hash
    }) {
        if let Some(cls) = rule.classification {
            tx.manual_classification = Some(cls);
            tx.classification = cls;
        }
        if let Some(ref cat) = rule.category {
            tx.manual_category = Some(cat.clone());
            tx.category = cat.clone();
        }
    }
}

pub(crate) fn deterministic_pair_id(out_id: &str, in_id: &str) -> String {
    let hash = sha256_hex_parts(&[out_id.as_bytes(), b"::", in_id.as_bytes()]);
    format!("pair_{}", &hash[..20])
}

pub(crate) fn is_asset_source(st: MoneySourceType) -> bool {
    matches!(st, MoneySourceType::Bank | MoneySourceType::Ewallet)
}

pub(crate) fn is_liability_source(st: MoneySourceType) -> bool {
    matches!(st, MoneySourceType::Paylater | MoneySourceType::CreditCard)
}

pub fn is_statement_due_record(tx: &StoredTransaction) -> bool {
    tx.amount_minor == 0 && tx.statement_due_minor.is_some()
}

pub(crate) fn pass2_hint_tier(tx: &StoredTransaction) -> u8 {
    if matches!(
        tx.transfer_hint,
        Some(
            TransferHint::Payment
                | TransferHint::VirtualAccount
                | TransferHint::Bill
                | TransferHint::Repayment
        )
    ) || matches!(tx.category.as_str(), "Payment" | "Bill" | "Debt payment")
    {
        0
    } else {
        1
    }
}

/// Runs deterministic bill-paid collapse + Pass 1/2/3 transfer/debt matching.
/// Returns `true` if any transaction or liability event changed.
pub fn recompute_matches(vault: &mut TransactionsVault, window_minutes: u32) -> bool {
    let before_txs = vault.transactions.clone();
    let before_evs = vault.liability_events.clone();

    let clamped_mins = window_minutes.clamp(1, 60) as i64;
    let window_ms = clamped_mins * 60 * 1000;

    // 1. Collect manually locked transaction IDs (manual classification, statement-due, or manually linked liability event).
    let mut locked_tx_ids: HashSet<String> = HashSet::new();
    let mut manual_linked_tx_meta: HashMap<String, (String, String, Option<String>)> =
        HashMap::new();
    let mut locked_event_ids: HashSet<String> = HashSet::new();

    for ev in &vault.liability_events {
        if ev.manual_locked {
            locked_event_ids.insert(ev.id.clone());
            if ev.status == LiabilityEventStatus::Linked {
                if let Some(ref tx_id) = ev.linked_tx_id {
                    locked_tx_ids.insert(tx_id.clone());
                    manual_linked_tx_meta.insert(
                        tx_id.clone(),
                        (ev.id.clone(), ev.source_id.clone(), ev.sub_account.clone()),
                    );
                }
            }
        }
    }

    for tx in &mut vault.transactions {
        // "Automatic" on a row added by hand means "normal": it is never paired (SPEC-41).
        if tx.manual_classification.is_none() && is_by_hand(tx) {
            tx.manual_classification = Some(TxClassification::Normal);
        }
        if is_statement_due_record(tx) {
            tx.classification = TxClassification::Ignored;
            locked_tx_ids.insert(tx.id.clone());
            continue;
        }
        if let Some(mc) = tx.manual_classification {
            tx.classification = mc;
            if let Some((ev_id, src_id, sa)) = manual_linked_tx_meta.get(&tx.id) {
                tx.linked_liability_event_id = Some(ev_id.clone());
                tx.linked_liability_source_id = Some(src_id.clone());
                tx.linked_sub_account = sa.clone();
                tx.transfer_pair_id = None;
            } else if mc != TxClassification::Transfer && mc != TxClassification::DebtPayment {
                tx.transfer_pair_id = None;
                tx.linked_liability_event_id = None;
                tx.linked_liability_source_id = None;
                tx.linked_sub_account = None;
            }
            locked_tx_ids.insert(tx.id.clone());
            continue;
        }
        if let Some((ev_id, src_id, sa)) = manual_linked_tx_meta.get(&tx.id) {
            tx.classification = TxClassification::DebtPayment;
            tx.transfer_pair_id = None;
            tx.linked_liability_event_id = Some(ev_id.clone());
            tx.linked_liability_source_id = Some(src_id.clone());
            tx.linked_sub_account = sa.clone();
            locked_tx_ids.insert(tx.id.clone());
            continue;
        }

        // Reset auto-matched fields
        tx.classification = TxClassification::Normal;
        tx.transfer_pair_id = None;
        tx.linked_liability_event_id = None;
        tx.linked_liability_source_id = None;
        tx.linked_sub_account = None;
    }

    // Reset unlocked liability events
    for ev in &mut vault.liability_events {
        if ev.manual_locked {
            continue;
        }
        ev.duplicate_of = None;
        ev.status = LiabilityEventStatus::UnmatchedNeedsReview;
        ev.linked_tx_id = None;
        ev.resolved_amount_minor = None;
        ev.resolved_currency = None;
        ev.scale = None;
    }

    // 2. Bill-paid collapse: same (package, source_id, sub_account) within +-W collapses to earliest.
    let mut ev_indices: Vec<usize> = (0..vault.liability_events.len()).collect();
    ev_indices.sort_by(|&a, &b| {
        let ea = &vault.liability_events[a];
        let eb = &vault.liability_events[b];
        ea.timestamp_ms
            .cmp(&eb.timestamp_ms)
            .then_with(|| ea.id.cmp(&eb.id))
    });

    let mut keepers: Vec<(String, String, Option<String>, i64, String)> = Vec::new();
    for idx in ev_indices {
        let ev = &mut vault.liability_events[idx];
        if ev.event_type != LiabilityEventType::BillPaid {
            continue;
        }
        if ev.manual_locked && ev.status == LiabilityEventStatus::Ignored {
            continue;
        }
        if !ev.manual_locked {
            if let Some((_, _, _, _, keeper_id)) = keepers.iter().find(|(pkg, src, sa, ts, _)| {
                pkg == &ev.package
                    && src == &ev.source_id
                    && sa == &ev.sub_account
                    && (ev.timestamp_ms - *ts).abs() <= window_ms
            }) {
                ev.duplicate_of = Some(keeper_id.clone());
                ev.status = LiabilityEventStatus::Ignored;
                locked_event_ids.insert(ev.id.clone());
                continue;
            }
        }
        keepers.push((
            ev.package.clone(),
            ev.source_id.clone(),
            ev.sub_account.clone(),
            ev.timestamp_ms,
            ev.id.clone(),
        ));
    }

    let mut matched_tx_ids: HashSet<String> = locked_tx_ids;
    let mut matched_event_ids: HashSet<String> = locked_event_ids;

    // 3. Pass 1: Exact-amount matching (asset OUT <-> asset IN or amounted liability IN)
    #[derive(Clone)]
    struct Pass1Cand {
        out_idx: usize,
        in_idx: usize,
        dt: i64,
        liability_tie: u8,
        lag_penalty: u8,
        out_ts: i64,
        out_id: String,
        in_id: String,
    }

    // Only money in of the same amount can pair, so look those up instead of comparing every
    // pair (a book of 50,000 rows took seconds per new notification).
    let mut ins_by_amount: HashMap<i64, Vec<usize>> = HashMap::new();
    for (in_idx, in_tx) in vault.transactions.iter().enumerate() {
        if in_tx.direction == TxDirection::In
            && in_tx.amount_minor > 0
            && (is_asset_source(in_tx.source_type) || is_liability_source(in_tx.source_type))
        {
            ins_by_amount
                .entry(in_tx.amount_minor)
                .or_default()
                .push(in_idx);
        }
    }

    let mut pass1_cands: Vec<Pass1Cand> = Vec::new();
    for (out_idx, out_tx) in vault.transactions.iter().enumerate() {
        if matched_tx_ids.contains(&out_tx.id)
            || out_tx.direction != TxDirection::Out
            || !is_asset_source(out_tx.source_type)
            || out_tx.amount_minor <= 0
        {
            continue;
        }
        for &in_idx in ins_by_amount
            .get(&out_tx.amount_minor)
            .into_iter()
            .flatten()
        {
            let in_tx = &vault.transactions[in_idx];
            if out_idx == in_idx || matched_tx_ids.contains(&in_tx.id) {
                continue;
            }
            if (out_tx.package.as_str(), out_tx.source_id.as_str())
                == (in_tx.package.as_str(), in_tx.source_id.as_str())
            {
                continue;
            }
            if out_tx.currency != in_tx.currency || out_tx.scale != in_tx.scale {
                continue;
            }
            let dt = (out_tx.timestamp_ms - in_tx.timestamp_ms).abs();
            if dt > window_ms {
                continue;
            }
            pass1_cands.push(Pass1Cand {
                out_idx,
                in_idx,
                dt,
                liability_tie: if is_liability_source(in_tx.source_type) {
                    0
                } else {
                    1
                },
                lag_penalty: if in_tx.timestamp_ms >= out_tx.timestamp_ms {
                    0
                } else {
                    1
                },
                out_ts: out_tx.timestamp_ms,
                out_id: out_tx.id.clone(),
                in_id: in_tx.id.clone(),
            });
        }
    }

    pass1_cands.sort_by(|a, b| {
        a.dt.cmp(&b.dt)
            .then_with(|| a.liability_tie.cmp(&b.liability_tie))
            .then_with(|| a.lag_penalty.cmp(&b.lag_penalty))
            .then_with(|| a.out_ts.cmp(&b.out_ts))
            .then_with(|| a.out_id.cmp(&b.out_id))
            .then_with(|| a.in_id.cmp(&b.in_id))
    });

    for cand in pass1_cands {
        if matched_tx_ids.contains(&cand.out_id) || matched_tx_ids.contains(&cand.in_id) {
            continue;
        }
        matched_tx_ids.insert(cand.out_id.clone());
        matched_tx_ids.insert(cand.in_id.clone());
        let pair_id = deterministic_pair_id(&cand.out_id, &cand.in_id);

        let in_source_type = vault.transactions[cand.in_idx].source_type;
        let in_source_id = vault.transactions[cand.in_idx].source_id.clone();
        let in_sub_account = vault.transactions[cand.in_idx].sub_account.clone();

        if is_liability_source(in_source_type) {
            let out_tx = &mut vault.transactions[cand.out_idx];
            out_tx.classification = TxClassification::DebtPayment;
            out_tx.transfer_pair_id = Some(pair_id.clone());
            out_tx.linked_liability_source_id = Some(in_source_id);
            out_tx.linked_sub_account = in_sub_account;

            let in_tx = &mut vault.transactions[cand.in_idx];
            in_tx.classification = TxClassification::RepaymentReceived;
            in_tx.transfer_pair_id = Some(pair_id);
        } else {
            vault.transactions[cand.out_idx].classification = TxClassification::Transfer;
            vault.transactions[cand.out_idx].transfer_pair_id = Some(pair_id.clone());
            vault.transactions[cand.in_idx].classification = TxClassification::Transfer;
            vault.transactions[cand.in_idx].transfer_pair_id = Some(pair_id);
        }
    }

    // 4. Pass 2: Amount-less bill_paid matching
    #[derive(Clone)]
    struct Pass2Cand {
        out_idx: usize,
        ev_idx: usize,
        hint_tier: u8,
        dt: i64,
        lag_penalty: u8,
        out_ts: i64,
        out_id: String,
        ev_id: String,
    }

    let mut pass2_cands: Vec<Pass2Cand> = Vec::new();
    for (out_idx, out_tx) in vault.transactions.iter().enumerate() {
        if matched_tx_ids.contains(&out_tx.id)
            || out_tx.direction != TxDirection::Out
            || !is_asset_source(out_tx.source_type)
            || out_tx.amount_minor <= 0
        {
            continue;
        }
        for (ev_idx, ev) in vault.liability_events.iter().enumerate() {
            if matched_event_ids.contains(&ev.id)
                || ev.event_type != LiabilityEventType::BillPaid
                || ev.duplicate_of.is_some()
            {
                continue;
            }
            if (out_tx.package.as_str(), out_tx.source_id.as_str())
                == (ev.package.as_str(), ev.source_id.as_str())
            {
                continue;
            }
            let dt = (out_tx.timestamp_ms - ev.timestamp_ms).abs();
            if dt > window_ms {
                continue;
            }
            pass2_cands.push(Pass2Cand {
                out_idx,
                ev_idx,
                hint_tier: pass2_hint_tier(out_tx),
                dt,
                lag_penalty: if ev.timestamp_ms >= out_tx.timestamp_ms {
                    0
                } else {
                    1
                },
                out_ts: out_tx.timestamp_ms,
                out_id: out_tx.id.clone(),
                ev_id: ev.id.clone(),
            });
        }
    }

    pass2_cands.sort_by(|a, b| {
        a.hint_tier
            .cmp(&b.hint_tier)
            .then_with(|| a.dt.cmp(&b.dt))
            .then_with(|| a.lag_penalty.cmp(&b.lag_penalty))
            .then_with(|| a.out_ts.cmp(&b.out_ts))
            .then_with(|| a.out_id.cmp(&b.out_id))
            .then_with(|| a.ev_id.cmp(&b.ev_id))
    });

    for cand in pass2_cands {
        if matched_tx_ids.contains(&cand.out_id) || matched_event_ids.contains(&cand.ev_id) {
            continue;
        }
        matched_tx_ids.insert(cand.out_id.clone());
        matched_event_ids.insert(cand.ev_id.clone());

        let ev_id = vault.liability_events[cand.ev_idx].id.clone();
        let ev_source_id = vault.liability_events[cand.ev_idx].source_id.clone();
        let ev_sub_account = vault.liability_events[cand.ev_idx].sub_account.clone();

        let out_amount = vault.transactions[cand.out_idx].amount_minor;
        let out_currency = vault.transactions[cand.out_idx].currency.clone();
        let out_scale = vault.transactions[cand.out_idx].scale;

        let out_tx = &mut vault.transactions[cand.out_idx];
        out_tx.classification = TxClassification::DebtPayment;
        out_tx.linked_liability_event_id = Some(ev_id);
        out_tx.linked_liability_source_id = Some(ev_source_id);
        out_tx.linked_sub_account = ev_sub_account;

        let ev = &mut vault.liability_events[cand.ev_idx];
        ev.status = LiabilityEventStatus::Linked;
        ev.linked_tx_id = Some(cand.out_id);
        ev.resolved_amount_minor = Some(out_amount);
        ev.resolved_currency = Some(out_currency);
        ev.scale = Some(out_scale);
    }

    // 5. Pass 3: Fallback review flags & unpaired repayment OUT preservation
    for tx in &mut vault.transactions {
        if matched_tx_ids.contains(&tx.id) {
            continue;
        }
        if tx.direction == TxDirection::Out {
            if tx.transfer_hint == Some(TransferHint::Repayment) {
                tx.classification = TxClassification::DebtPayment;
            } else if tx.source_type == MoneySourceType::Bank
                && matches!(
                    tx.transfer_hint,
                    Some(TransferHint::VirtualAccount | TransferHint::TopUp)
                )
            {
                tx.classification = TxClassification::PossibleTransfer;
            } else {
                tx.classification = TxClassification::Normal;
            }
        } else {
            tx.classification = TxClassification::Normal;
        }
    }

    for ev in &mut vault.liability_events {
        if matched_event_ids.contains(&ev.id) {
            continue;
        }
        ev.status = LiabilityEventStatus::UnmatchedNeedsReview;
    }

    vault.transactions != before_txs || vault.liability_events != before_evs
}

/// A manual classification a person may pick for a transaction.
pub fn check_manual_class(class: Option<TxClassification>) -> Result<(), String> {
    if let Some(cls) = class {
        if !matches!(
            cls,
            TxClassification::Transfer
                | TxClassification::DebtPayment
                | TxClassification::Normal
                | TxClassification::Ignored
        ) {
            return Err("Unsupported manual classification".to_string());
        }
    }
    Ok(())
}

/// Resolves a liability event by hand: link it to an outflow or ignore it.
pub fn resolve_liability(
    vault: &mut TransactionsVault,
    event_id: &str,
    linked_tx_id: Option<&str>,
    ignore: bool,
    window: u32,
) -> Result<LiabilityEvent, String> {
    let (linked_amount, linked_currency, linked_scale) = if !ignore {
        if let Some(tx_id) = linked_tx_id {
            let tx = vault
                .transactions
                .iter()
                .find(|t| t.id == tx_id)
                .ok_or_else(|| "Target transaction not found".to_string())?;
            if tx.direction != TxDirection::Out || !is_asset_source(tx.source_type) {
                return Err("Linked transaction must be a bank or e-wallet outflow".to_string());
            }
            (
                Some(tx.amount_minor),
                Some(tx.currency.clone()),
                Some(tx.scale),
            )
        } else {
            (None, None, None)
        }
    } else {
        (None, None, None)
    };

    let Some(ev_idx) = vault.liability_events.iter().position(|e| e.id == event_id) else {
        return Err("Liability event not found".to_string());
    };

    let prev_linked_tx = vault.liability_events[ev_idx].linked_tx_id.clone();

    if ignore {
        let ev = &mut vault.liability_events[ev_idx];
        ev.status = LiabilityEventStatus::Ignored;
        ev.manual_locked = true;
        ev.linked_tx_id = None;
        ev.resolved_amount_minor = None;
        ev.resolved_currency = None;
        ev.scale = None;

        if let Some(prev_id) = prev_linked_tx {
            if let Some(tx) = vault.transactions.iter_mut().find(|t| t.id == prev_id) {
                if tx.linked_liability_event_id.as_deref() == Some(event_id) {
                    tx.linked_liability_event_id = None;
                    tx.linked_liability_source_id = None;
                    tx.linked_sub_account = None;
                    if tx.manual_classification == Some(TxClassification::DebtPayment) {
                        tx.manual_classification = None;
                    }
                }
            }
        }
    } else if let Some(tx_id) = linked_tx_id {
        let ev_id = vault.liability_events[ev_idx].id.clone();
        let ev_src = vault.liability_events[ev_idx].source_id.clone();
        let ev_sa = vault.liability_events[ev_idx].sub_account.clone();
        {
            let ev = &mut vault.liability_events[ev_idx];
            ev.status = LiabilityEventStatus::Linked;
            ev.manual_locked = true;
            ev.linked_tx_id = Some(tx_id.to_string());
            ev.resolved_amount_minor = linked_amount;
            ev.resolved_currency = linked_currency;
            ev.scale = linked_scale;
        }
        if let Some(tx) = vault.transactions.iter_mut().find(|t| t.id == tx_id) {
            tx.manual_classification = Some(TxClassification::DebtPayment);
            tx.classification = TxClassification::DebtPayment;
            tx.linked_liability_event_id = Some(ev_id);
            tx.linked_liability_source_id = Some(ev_src);
            tx.linked_sub_account = ev_sa;
        }
    } else {
        return Err("Either ignore=true or linked_tx_id must be provided".to_string());
    }

    recompute_matches(vault, window);
    vault
        .liability_events
        .iter()
        .find(|e| e.id == event_id)
        .cloned()
        .ok_or_else(|| "Liability event not found".to_string())
}

/// Sets or clears the manual classification of a transaction and re-matches.
pub fn correct_transaction(
    vault: &mut TransactionsVault,
    tx_id: &str,
    classification: Option<TxClassification>,
    window: u32,
) -> Result<StoredTransaction, String> {
    check_manual_class(classification)?;

    let Some(tx_idx) = vault.transactions.iter().position(|t| t.id == tx_id) else {
        return Err("Transaction not found".to_string());
    };

    let prev_pair_id = vault.transactions[tx_idx].transfer_pair_id.clone();
    let prev_ev_id = vault.transactions[tx_idx].linked_liability_event_id.clone();

    vault.transactions[tx_idx].manual_classification = classification;
    if let Some(cls) = classification {
        vault.transactions[tx_idx].classification = cls;
    }

    // Clear auto-pair/link metadata on this tx and any partner if overridden away from paired states
    vault.transactions[tx_idx].transfer_pair_id = None;
    vault.transactions[tx_idx].linked_liability_event_id = None;
    vault.transactions[tx_idx].linked_liability_source_id = None;
    vault.transactions[tx_idx].linked_sub_account = None;

    if let Some(pair_id) = prev_pair_id {
        for other in &mut vault.transactions {
            if other.id != tx_id && other.transfer_pair_id.as_deref() == Some(&pair_id) {
                other.transfer_pair_id = None;
            }
        }
    }
    if let Some(ev_id) = prev_ev_id {
        if let Some(ev) = vault.liability_events.iter_mut().find(|e| e.id == ev_id) {
            if ev.linked_tx_id.as_deref() == Some(tx_id) {
                ev.manual_locked = false;
                ev.linked_tx_id = None;
                ev.resolved_amount_minor = None;
                ev.resolved_currency = None;
                ev.scale = None;
                ev.status = LiabilityEventStatus::UnmatchedNeedsReview;
            }
        }
    }

    recompute_matches(vault, window);
    vault
        .transactions
        .iter()
        .find(|t| t.id == tx_id)
        .cloned()
        .ok_or_else(|| "Transaction not found".to_string())
}
