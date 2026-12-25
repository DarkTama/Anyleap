//! Money a Companion sends, merged into this PC's transactions vault (SPEC-35 Phase 3).
//!
//! The functions here work on a `TransactionsVault` and one phone's `PhoneMoneySync`, so the
//! rules can be tested without a disk. `VaultStore` saves both in one file; the link side
//! (`PhoneLink`) asks the phone and sends corrections.
//!
//! Amounts, counterparties and card numbers never reach a log from here.
use super::linking::companion_serial;
use super::notifs::ACTION_TIMEOUT;
use super::server::ServerEvent;
use super::store::now_ms;
use super::{PhoneLink, PhoneStatus};
use crate::phone_hub::vault::VaultStore;
use anyleap_proto::money::matching::recompute_matches;
use anyleap_proto::money::retention::{enforce_transactions_capacity, prune_expired_transactions};
use anyleap_proto::money::types::{
    LiabilityEvent, LiabilityEventStatus, StoredTransaction, TransactionRetention,
    TransactionsVault, TxClassification,
};
use anyleap_proto::money::wire::{
    cap_batch, cap_money_config, MoneyBatch, MoneyConfigWire, MoneyOp, MoneyRecord,
};
use anyleap_proto::notif::ActionResult;
use anyleap_proto::phone::{DataRulesWire, PhoneMsg, DATA_RULES_PROTO};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

/// What this PC knows about one phone's Money, kept in the transactions vault file so it can
/// never part from the rows it describes.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PhoneMoneySync {
    /// The phone's book and the last of its changes this PC has stored. `None`: nothing yet.
    #[serde(default)]
    pub epoch: Option<String>,
    #[serde(default)]
    pub seq: u64,
    /// When the last batch was stored (ms).
    #[serde(default)]
    pub last_batch_ms: i64,
    /// What the phone last said about its Money settings.
    #[serde(default)]
    pub config: Option<MoneyConfigWire>,
    /// Corrections the phone has not confirmed yet, oldest first, one per record.
    #[serde(default)]
    pub pending: Vec<MoneyOp>,
    /// Ids of the rows that came from the phone (transactions and events).
    #[serde(default)]
    pub from_phone: BTreeSet<String>,
}

/// Per phone (by device id), as saved next to the rows.
pub type PhoneSyncs = BTreeMap<String, PhoneMoneySync>;

/// The phone names its rows `companion-<device id>`; here they carry what history is kept
/// under for that phone.
pub struct Names<'a> {
    pub from: &'a str,
    pub to: &'a str,
}

impl Names<'_> {
    fn dedupe(&self, id: &str) -> String {
        match id.strip_prefix(self.from) {
            Some(rest) if rest.starts_with("::") => format!("{}{rest}", self.to),
            _ => id.to_string(),
        }
    }
}

/// The question to ask the phone next: its epoch and the last change stored.
pub type Ask = (Option<String>, u64);

/// The identity a dedupe id stands for: `serial::key::unix`, without a reuse number.
fn identity_of(dedupe: &str) -> &str {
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

/// The PC row a phone row replaces: one of its identity with the same figures, else one nobody
/// corrected by hand. A corrected row with other figures stays as it is.
fn take_twin(
    list: &mut Vec<usize>,
    same_figures: impl Fn(usize) -> bool,
    corrected: impl Fn(usize) -> bool,
) -> Option<usize> {
    let at = list
        .iter()
        .position(|&i| same_figures(i))
        .or_else(|| list.iter().position(|&i| !corrected(i)))?;
    Some(list.remove(at))
}

fn same_tx_figures(a: &StoredTransaction, b: &StoredTransaction) -> bool {
    a.amount_minor == b.amount_minor && a.direction == b.direction && a.currency == b.currency
}

fn same_event_figures(a: &LiabilityEvent, b: &LiabilityEvent) -> bool {
    a.event_type == b.event_type
        && (a.resolved_amount_minor.is_none()
            || b.resolved_amount_minor.is_none()
            || (a.resolved_amount_minor == b.resolved_amount_minor
                && a.resolved_currency == b.resolved_currency))
}

/// The next correction for `op`'s record replaces an earlier one for the same record.
fn same_target(a: &MoneyOp, b: &MoneyOp) -> bool {
    match (a, b) {
        (MoneyOp::Classify { tx: x, .. }, MoneyOp::Classify { tx: y, .. }) => x == y,
        (MoneyOp::Resolve { event: x, .. }, MoneyOp::Resolve { event: y, .. }) => x == y,
        (MoneyOp::Nickname { sub_account: x, .. }, MoneyOp::Nickname { sub_account: y, .. }) => {
            x == y
        }
        _ => false,
    }
}

/// `Ok` and `Gone` end a correction; the rest keep it for the next connection.
pub fn ends(result: ActionResult) -> bool {
    matches!(result, ActionResult::Ok | ActionResult::Gone)
}

/// The corrections the phone can be told about: every id in them is one it knows. A bill
/// linked to a transaction that is still only this PC's stays here, laid over the phone's
/// versions of the bill, until that transaction has come from the phone too.
pub fn sendable(sync: &PhoneMoneySync) -> Vec<MoneyOp> {
    let known = |id: &String| sync.from_phone.contains(id);
    sync.pending
        .iter()
        .filter(|op| match op {
            MoneyOp::Classify { tx, .. } => known(tx),
            MoneyOp::Resolve { event, tx, ignore } => {
                known(event) && (*ignore || tx.as_ref().is_none_or(known))
            }
            MoneyOp::Nickname { .. } => true,
        })
        .cloned()
        .collect()
}

pub fn queue(sync: &mut PhoneMoneySync, op: MoneyOp) {
    sync.pending.retain(|p| !same_target(p, &op));
    sync.pending.push(op);
}

/// The phone answered a correction: `Ok` and `Gone` end it, anything else keeps it. A newer
/// correction of the same record is not ended by the answer to an older one.
pub fn finish(sync: &mut PhoneMoneySync, op: &MoneyOp, ended: bool) {
    if ended {
        sync.pending.retain(|p| p != op);
    }
}

/// Lay one correction over the rows, as the phone will once it has applied it. No matching
/// runs: the phone sends its own version of everything the change touches.
pub fn overlay(vault: &mut TransactionsVault, op: &MoneyOp) {
    match op {
        MoneyOp::Classify { tx, class } => {
            if let Some(row) = vault.transactions.iter_mut().find(|t| &t.id == tx) {
                row.manual_classification = *class;
                if let Some(c) = class {
                    row.classification = *c;
                }
            }
        }
        MoneyOp::Resolve { event, tx, ignore } => {
            let target = tx.as_ref().and_then(|id| {
                vault
                    .transactions
                    .iter()
                    .find(|t| &t.id == id)
                    .map(|t| (t.amount_minor, t.currency.clone(), t.scale))
            });
            let Some(ev) = vault.liability_events.iter_mut().find(|e| &e.id == event) else {
                return;
            };
            let previous = ev.linked_tx_id.take();
            ev.manual_locked = true;
            ev.resolved_amount_minor = None;
            ev.resolved_currency = None;
            ev.scale = None;
            let (ev_id, source, sub) =
                (ev.id.clone(), ev.source_id.clone(), ev.sub_account.clone());
            if *ignore {
                ev.status = LiabilityEventStatus::Ignored;
            } else if let (Some(id), Some((amount, currency, scale))) = (tx, target) {
                ev.status = LiabilityEventStatus::Linked;
                ev.linked_tx_id = Some(id.clone());
                ev.resolved_amount_minor = Some(amount);
                ev.resolved_currency = Some(currency);
                ev.scale = Some(scale);
            } else {
                return;
            }
            if let Some(prev) = previous {
                if let Some(row) = vault.transactions.iter_mut().find(|t| t.id == prev) {
                    if row.linked_liability_event_id.as_deref() == Some(&ev_id) {
                        row.linked_liability_event_id = None;
                        row.linked_liability_source_id = None;
                        row.linked_sub_account = None;
                        if row.manual_classification == Some(TxClassification::DebtPayment) {
                            row.manual_classification = None;
                        }
                    }
                }
            }
            if let (false, Some(id)) = (*ignore, tx) {
                if let Some(row) = vault.transactions.iter_mut().find(|t| &t.id == id) {
                    row.manual_classification = Some(TxClassification::DebtPayment);
                    row.classification = TxClassification::DebtPayment;
                    row.linked_liability_event_id = Some(ev_id);
                    row.linked_liability_source_id = Some(source);
                    row.linked_sub_account = sub;
                }
            }
        }
        MoneyOp::Nickname { sub_account, name } => match name {
            Some(n) => {
                vault
                    .sub_account_nicknames
                    .insert(sub_account.clone(), n.clone());
            }
            None => {
                vault.sub_account_nicknames.remove(sub_account);
            }
        },
    }
}

/// The correction a hand edit on an old PC row becomes for the phone's twin of that row.
fn carried_tx(old: &StoredTransaction, new_id: &str) -> Option<MoneyOp> {
    // A bill link makes its transaction a debt payment by itself; the link is what is carried.
    // Classifying it on the phone as well would take the link off again.
    let by_a_link = old.manual_classification == Some(TxClassification::DebtPayment)
        && old.linked_liability_event_id.is_some();
    (old.manual_classification.is_some() && !by_a_link).then(|| MoneyOp::Classify {
        tx: new_id.to_string(),
        class: old.manual_classification,
    })
}

fn carried_event(
    old: &LiabilityEvent,
    new_id: &str,
    tx_ids: &HashMap<String, String>,
) -> Option<MoneyOp> {
    if !old.manual_locked {
        return None;
    }
    let ignore = old.status == LiabilityEventStatus::Ignored;
    let tx = old
        .linked_tx_id
        .as_ref()
        .map(|id| tx_ids.get(id).cloned().unwrap_or_else(|| id.clone()));
    (ignore || tx.is_some()).then(|| MoneyOp::Resolve {
        event: new_id.to_string(),
        tx,
        ignore,
    })
}

/// Merge the phone's records into the vault. A record the vault already has (same id) is
/// replaced; the PC's own twin of a record (same notification, read over adb) gives way to
/// the phone's, and a hand edit on the twin becomes a correction for the phone.
pub fn merge_records(
    vault: &mut TransactionsVault,
    sync: &mut PhoneMoneySync,
    records: Vec<MoneyRecord>,
    names: &Names,
) {
    let mut tx_by_id: HashMap<String, usize> = vault
        .transactions
        .iter()
        .enumerate()
        .map(|(i, t)| (t.id.clone(), i))
        .collect();
    let mut ev_by_id: HashMap<String, usize> = vault
        .liability_events
        .iter()
        .enumerate()
        .map(|(i, e)| (e.id.clone(), i))
        .collect();
    // The PC's own rows by identity; a row leaves once a phone row has taken its place.
    let mut tx_twins: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, t) in vault.transactions.iter().enumerate() {
        if !sync.from_phone.contains(&t.id) {
            tx_twins.entry(t.dedupe_id.clone()).or_default().push(i);
        }
    }
    let mut ev_twins: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, e) in vault.liability_events.iter().enumerate() {
        if !sync.from_phone.contains(&e.id) {
            ev_twins.entry(e.dedupe_id.clone()).or_default().push(i);
        }
    }
    let mut tx_renamed: HashMap<String, String> = HashMap::new();
    let mut ev_renamed: HashMap<String, String> = HashMap::new();
    let mut pair_renamed: HashMap<String, Option<String>> = HashMap::new();
    let mut carried: Vec<MoneyOp> = Vec::new();
    let mut late_events: Vec<(usize, LiabilityEvent)> = Vec::new();

    for record in records {
        match record {
            MoneyRecord::Tx(mut t) => {
                t.hw_serial = names.to.to_string();
                t.dedupe_id = names.dedupe(&t.dedupe_id);
                t.similarity_hash = None;
                let was_phone_row = sync.from_phone.contains(&t.id);
                sync.from_phone.insert(t.id.clone());
                let by_id = tx_by_id.get(&t.id).copied();
                let twin = by_id.or_else(|| {
                    let list = tx_twins.get_mut(identity_of(&t.dedupe_id))?;
                    take_twin(
                        list,
                        |i| same_tx_figures(&vault.transactions[i], &t),
                        |i| {
                            let old = &vault.transactions[i];
                            old.manual_classification.is_some() || old.manual_category.is_some()
                        },
                    )
                });
                match twin {
                    Some(i) => {
                        let old = std::mem::replace(&mut vault.transactions[i], t.clone());
                        // Rows already from the phone are only newer versions of themselves.
                        if !(by_id.is_some() && was_phone_row) {
                            if same_tx_figures(&old, &t) {
                                carried.extend(carried_tx(&old, &t.id));
                            }
                            move_nickname(
                                vault,
                                old.sub_account.as_deref(),
                                t.sub_account.as_deref(),
                            );
                            if old.id != t.id {
                                tx_renamed.insert(old.id.clone(), t.id.clone());
                                tx_by_id.remove(&old.id);
                            }
                            if let Some(p) = old.transfer_pair_id {
                                pair_renamed.insert(p, t.transfer_pair_id.clone());
                            }
                        }
                        tx_by_id.insert(t.id.clone(), i);
                    }
                    None => {
                        tx_by_id.insert(t.id.clone(), vault.transactions.len());
                        vault.transactions.push(t);
                    }
                }
            }
            MoneyRecord::Event(mut e) => {
                e.hw_serial = names.to.to_string();
                e.dedupe_id = names.dedupe(&e.dedupe_id);
                let was_phone_row = sync.from_phone.contains(&e.id);
                sync.from_phone.insert(e.id.clone());
                let by_id = ev_by_id.get(&e.id).copied();
                let twin = by_id.or_else(|| {
                    let list = ev_twins.get_mut(identity_of(&e.dedupe_id))?;
                    take_twin(
                        list,
                        |i| same_event_figures(&vault.liability_events[i], &e),
                        |i| vault.liability_events[i].manual_locked,
                    )
                });
                match twin {
                    Some(i) => {
                        let old = std::mem::replace(&mut vault.liability_events[i], e.clone());
                        if !(by_id.is_some() && was_phone_row) {
                            // Its link is turned into the phone's id once all rows are in.
                            if same_event_figures(&old, &e) {
                                late_events.push((i, old.clone()));
                            }
                            if old.id != e.id {
                                ev_renamed.insert(old.id.clone(), e.id.clone());
                                ev_by_id.remove(&old.id);
                            }
                        }
                        ev_by_id.insert(e.id.clone(), i);
                    }
                    None => {
                        ev_by_id.insert(e.id.clone(), vault.liability_events.len());
                        vault.liability_events.push(e);
                    }
                }
            }
        }
    }

    for (i, old) in late_events {
        let id = vault.liability_events[i].id.clone();
        carried.extend(carried_event(&old, &id, &tx_renamed));
    }
    rewrite_links(vault, sync, &tx_renamed, &ev_renamed, &pair_renamed);
    // A link made earlier names the PC's row; the phone knows it by the id it sent.
    for op in &mut sync.pending {
        if let MoneyOp::Resolve { tx: Some(tx), .. } = op {
            if let Some(new) = tx_renamed.get(tx.as_str()) {
                *tx = new.clone();
            }
        }
    }
    for op in carried {
        queue(sync, op);
    }
}

/// Keep a nickname the PC's maintainer chose for the old row's sub-account.
fn move_nickname(vault: &mut TransactionsVault, old: Option<&str>, new: Option<&str>) {
    let (Some(old), Some(new)) = (old, new) else {
        return;
    };
    if old == new || vault.sub_account_nicknames.contains_key(new) {
        return;
    }
    if let Some(name) = vault.sub_account_nicknames.get(old).cloned() {
        vault.sub_account_nicknames.insert(new.to_string(), name);
    }
}

/// Everything that pointed at a row the phone's version replaced points at the new one.
fn rewrite_links(
    vault: &mut TransactionsVault,
    sync: &PhoneMoneySync,
    tx_ids: &HashMap<String, String>,
    ev_ids: &HashMap<String, String>,
    pairs: &HashMap<String, Option<String>>,
) {
    if tx_ids.is_empty() && ev_ids.is_empty() && pairs.is_empty() {
        return;
    }
    for ev in &mut vault.liability_events {
        if let Some(new) = ev.linked_tx_id.as_ref().and_then(|id| tx_ids.get(id)) {
            ev.linked_tx_id = Some(new.clone());
        }
        if let Some(new) = ev.duplicate_of.as_ref().and_then(|id| ev_ids.get(id)) {
            ev.duplicate_of = Some(new.clone());
        }
    }
    for tx in &mut vault.transactions {
        if let Some(new) = tx
            .linked_liability_event_id
            .as_ref()
            .and_then(|id| ev_ids.get(id))
        {
            tx.linked_liability_event_id = Some(new.clone());
        }
        // The phone's own rows already carry its pairs; the PC's follow them.
        if !sync.from_phone.contains(&tx.id) {
            if let Some(new) = tx.transfer_pair_id.as_ref().and_then(|p| pairs.get(p)) {
                tx.transfer_pair_id = new.clone();
            }
        }
    }
}

/// The cap after rows came in; forgets phone ids that went with them.
pub fn trim(vault: &mut TransactionsVault, sync: &mut PhoneMoneySync) -> bool {
    let changed = enforce_transactions_capacity(vault);
    forget_dead_ids(vault, sync) || changed
}

fn forget_dead_ids(vault: &TransactionsVault, sync: &mut PhoneMoneySync) -> bool {
    let alive: HashSet<&str> = vault
        .transactions
        .iter()
        .map(|t| t.id.as_str())
        .chain(vault.liability_events.iter().map(|e| e.id.as_str()))
        .collect();
    let known = sync.from_phone.len();
    sync.from_phone.retain(|id| alive.contains(id.as_str()));
    sync.from_phone.len() != known
}

/// Age the rows out, each by the retention of whoever owns it: a phone's rows by what that
/// phone last said (nothing is removed until it has), this PC's own by `pc`.
pub fn prune_by_owner(
    vault: &mut TransactionsVault,
    syncs: &mut PhoneSyncs,
    pc: TransactionRetention,
    now_ms: i64,
) -> bool {
    let mut changed =
        without_phone_rows(vault, syncs, |v| prune_expired_transactions(v, pc, now_ms));
    for sync in syncs.values_mut() {
        let Some(keep) = sync.config.as_ref().map(|c| c.retention) else {
            continue;
        };
        if keep == TransactionRetention::Forever {
            continue;
        }
        changed |= with_rows(
            vault,
            |id| sync.from_phone.contains(id),
            |v| prune_expired_transactions(v, keep, now_ms),
        );
        forget_dead_ids(vault, sync);
    }
    changed
}

/// What storing a batch came to.
#[derive(Debug, PartialEq, Eq)]
pub struct Stored {
    /// What to ask next, `None` when the exchange is over.
    pub ask: Option<Ask>,
    /// Rows or the cursor changed: the vault must be saved.
    pub changed: bool,
}

/// A batch is taken only if it was built from a place this PC has: another epoch starts at 0,
/// the same epoch starts at or below the cursor, and with no cursor only 0 does. One built
/// before this PC cleared its cursor would otherwise carry the cursor past rows it lacks.
fn takes(sync: &PhoneMoneySync, batch: &MoneyBatch) -> bool {
    match sync.epoch.as_deref() {
        Some(epoch) if epoch == batch.epoch => batch.from <= sync.seq,
        _ => batch.from == 0,
    }
}

/// Store one batch and say what to ask next (decisions 10 and 15 of the plan): the cursor is
/// set to `up_to` also when that is lower, and the phone is asked again when more is waiting,
/// when the batch had rows, or when the cursor went down. A batch that does not start at a
/// place this PC has is dropped and the phone is asked at the cursor; that answer always
/// starts at or below it, so the exchange cannot go round.
pub fn store_batch(
    vault: &mut TransactionsVault,
    sync: &mut PhoneMoneySync,
    batch: MoneyBatch,
    names: &Names,
    now_ms: i64,
) -> Stored {
    let batch = cap_batch(batch);
    if !takes(sync, &batch) {
        return Stored {
            ask: Some((sync.epoch.clone(), sync.seq)),
            changed: false,
        };
    }
    let went_down = sync.epoch.as_deref() == Some(batch.epoch.as_str()) && batch.up_to < sync.seq;
    let had_rows = !batch.items.is_empty();
    let moved = sync.epoch.as_deref() != Some(batch.epoch.as_str()) || sync.seq != batch.up_to;
    let records = batch.items.into_iter().map(|i| i.record).collect();
    merge_records(vault, sync, records, names);
    sync.epoch = Some(batch.epoch);
    sync.seq = batch.up_to;
    sync.last_batch_ms = now_ms;
    for op in sync.pending.clone() {
        overlay(vault, &op);
    }
    let trimmed = trim(vault, sync);
    Stored {
        ask: (batch.more || had_rows || went_down).then(|| (sync.epoch.clone(), sync.seq)),
        changed: had_rows || moved || trimmed,
    }
}

/// The phone's Money settings: kept, and its nicknames laid over this vault's. `false` when
/// they are what this PC already has, so nothing needs saving.
pub fn store_config(
    vault: &mut TransactionsVault,
    sync: &mut PhoneMoneySync,
    cfg: MoneyConfigWire,
) -> bool {
    let cfg = cap_money_config(cfg);
    if sync.config.as_ref() == Some(&cfg) {
        return false;
    }
    if let Some(old) = &sync.config {
        for n in &old.nicknames {
            if !cfg.nicknames.iter().any(|m| m.sub_account == n.sub_account) {
                vault.sub_account_nicknames.remove(&n.sub_account);
            }
        }
    }
    for n in &cfg.nicknames {
        vault
            .sub_account_nicknames
            .insert(n.sub_account.clone(), n.name.clone());
    }
    for op in &sync.pending {
        if matches!(op, MoneyOp::Nickname { .. }) {
            overlay(vault, op);
        }
    }
    sync.config = Some(cfg);
    true
}

/// The apps this phone's Companion reads for Money: capture on and a source enabled.
pub fn covered_packages(cfg: &MoneyConfigWire) -> HashSet<String> {
    if !cfg.capture_on {
        return HashSet::new();
    }
    cfg.apps
        .iter()
        .filter(|a| a.sources.iter().any(|s| s.enabled))
        .map(|a| a.package.clone())
        .collect()
}

/// Run `f` on the PC's own rows only: the phone classified its rows, and this PC's matching
/// must not touch them. They are put back afterwards.
pub fn without_phone_rows<R>(
    vault: &mut TransactionsVault,
    syncs: &PhoneSyncs,
    f: impl FnOnce(&mut TransactionsVault) -> R,
) -> R {
    let phone: HashSet<&str> = syncs
        .values()
        .flat_map(|s| s.from_phone.iter().map(String::as_str))
        .collect();
    if phone.is_empty() {
        return f(vault);
    }
    with_rows(vault, |id| !phone.contains(id), f)
}

/// Run `f` on the rows `mine` picks, and only those. The others are put back afterwards.
fn with_rows<R>(
    vault: &mut TransactionsVault,
    mine: impl Fn(&str) -> bool,
    f: impl FnOnce(&mut TransactionsVault) -> R,
) -> R {
    let (tx_mine, tx_rest): (Vec<_>, Vec<_>) = std::mem::take(&mut vault.transactions)
        .into_iter()
        .partition(|t| mine(&t.id));
    let (ev_mine, ev_rest): (Vec<_>, Vec<_>) = std::mem::take(&mut vault.liability_events)
        .into_iter()
        .partition(|e| mine(&e.id));
    vault.transactions = tx_mine;
    vault.liability_events = ev_mine;
    let out = f(vault);
    vault.transactions.extend(tx_rest);
    vault.liability_events.extend(ev_rest);
    out
}

/// `recompute_matches` over the PC's own rows.
pub fn recompute_own(vault: &mut TransactionsVault, syncs: &PhoneSyncs, window: u32) -> bool {
    without_phone_rows(vault, syncs, |v| recompute_matches(v, window))
}

/// Which phone a row came from.
pub fn owner_of<'a>(syncs: &'a PhoneSyncs, id: &str) -> Option<&'a str> {
    syncs
        .iter()
        .find(|(_, s)| s.from_phone.contains(id))
        .map(|(device, _)| device.as_str())
}

/// Forget a phone's rows and corrections after the PC deleted them; the cursor stays, so
/// the rows do not come back.
pub fn forget_rows(syncs: &mut PhoneSyncs, gone: impl Fn(&str) -> bool) {
    for sync in syncs.values_mut() {
        sync.from_phone.retain(|id| !gone(id));
        sync.pending.retain(|op| match op {
            MoneyOp::Classify { tx, .. } => !gone(tx),
            MoneyOp::Resolve { event, .. } => !gone(event),
            MoneyOp::Nickname { .. } => true,
        });
    }
}

// ---------------------------------------------------------------------------------------
// The link side: asking the phone, storing what it answers, and sending corrections.
// ---------------------------------------------------------------------------------------

/// The first protocol version that has Money.
const MONEY_PROTO: u32 = 6;

/// How long a correction the phone did not take waits before the next try.
const MONEY_RETRY: std::time::Duration = std::time::Duration::from_secs(60);

/// Runs a closure on this PC's vault. The app locks `PhoneHubState`'s vault; a test brings
/// its own.
pub type VaultAccess = Arc<dyn Fn(&mut dyn FnMut(&mut VaultStore)) + Send + Sync>;

/// Work for the Money worker. One task does it in order, so a slow save never holds up the
/// link's other events.
enum Job {
    Event(ServerEvent),
    Connected(String),
    AskAll,
    Relink(String),
    /// The phone lets this PC have its Money now, and did not before on this link.
    Opened(String),
}

#[derive(Default)]
pub(super) struct MoneyLink {
    vault: Mutex<Option<VaultAccess>>,
    jobs: Mutex<Option<mpsc::UnboundedSender<Job>>>,
    /// One send of pending corrections at a time: a correction goes out once per connection.
    corrections: tokio::sync::Mutex<()>,
    /// The name each connected phone's covered apps were set under.
    keys: Mutex<HashMap<String, String>>,
    /// How long a kept correction waits before the next try; tests shorten it.
    retry_after: Mutex<Option<std::time::Duration>>,
    /// The phones a retry timer runs for.
    retrying: Mutex<HashSet<String>>,
    /// What went out on each phone's current connection: it is not sent again on it.
    sent: Mutex<HashMap<String, Vec<MoneyOp>>>,
}

/// What `MoneyView` says about the phone behind a serial.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PhoneMoneyStatus {
    /// `none` (no phone sends Money here), `tooOld`, `notSent` (turned off on the phone),
    /// `waiting`, `synced`, `offline` or `noSources`.
    pub state: &'static str,
    pub phone_name: Option<String>,
    pub last_batch_ms: Option<i64>,
    /// The phone has Money sources set up.
    pub phone_has_sources: bool,
    /// Apps the phone reads for Money; `None` until its settings are known.
    pub source_apps: Option<usize>,
    /// Corrections made here that the phone has not taken yet.
    pub pending: usize,
}

impl PhoneMoneyStatus {
    fn none() -> Self {
        PhoneMoneyStatus {
            state: "none",
            phone_name: None,
            last_batch_ms: None,
            phone_has_sources: false,
            source_apps: None,
            pending: 0,
        }
    }
}

impl PhoneLink {
    /// Where the phones' Money is kept.
    pub fn set_money_vault(&self, access: VaultAccess) {
        *self.money.vault.lock().unwrap() = Some(access);
    }

    pub(super) fn with_vault<R>(&self, f: impl FnOnce(&mut VaultStore) -> R) -> Option<R> {
        let access = self.money.vault.lock().unwrap().clone()?;
        let (mut f, mut out) = (Some(f), None);
        access(&mut |vault| {
            if let Some(f) = f.take() {
                out = Some(f(vault));
            }
        });
        out
    }

    /// `with_vault` off the async threads: the file is encrypted and written.
    async fn vault_blocking<R: Send + 'static>(
        self: &Arc<Self>,
        f: impl FnOnce(&mut VaultStore) -> R + Send + 'static,
    ) -> Option<R> {
        let link = Arc::clone(self);
        tokio::task::spawn_blocking(move || link.with_vault(f))
            .await
            .ok()
            .flatten()
    }

    #[cfg(test)]
    pub(crate) fn set_money_retry(&self, after: std::time::Duration) {
        *self.money.retry_after.lock().unwrap() = Some(after);
    }

    #[cfg(test)]
    pub(crate) fn money_retrying(&self, device_id: &str) -> bool {
        self.money.retrying.lock().unwrap().contains(device_id)
    }

    pub(super) fn start_money_worker(self: &Arc<Self>) {
        let mut jobs = self.money.jobs.lock().unwrap();
        if jobs.is_some() {
            return;
        }
        let (tx, mut rx) = mpsc::unbounded_channel();
        *jobs = Some(tx);
        let link = Arc::downgrade(self);
        tokio::spawn(async move {
            while let Some(job) = rx.recv().await {
                let Some(link) = link.upgrade() else { break };
                link.run_job(job).await;
            }
        });
    }

    fn push_job(&self, job: Job) {
        if let Some(jobs) = self.money.jobs.lock().unwrap().as_ref() {
            let _ = jobs.send(job);
        }
    }

    /// Hand Money events to the worker.
    pub(super) fn forward_money(&self, event: &ServerEvent) {
        match event {
            ServerEvent::MoneyBatch { .. } | ServerEvent::MoneyConfig { .. } => {
                self.push_job(Job::Event(event.clone()))
            }
            _ => {}
        }
    }

    /// A paired phone was matched to an adb phone: its covered apps may have changed.
    pub(super) fn forward_money_linked(&self, device_id: &str) {
        self.push_job(Job::Relink(device_id.to_string()));
    }

    pub(super) fn forward_money_connected(&self, device_id: &str) {
        self.push_job(Job::Connected(device_id.to_string()));
    }

    pub(super) fn forward_money_opened(&self, device_id: &str) {
        self.push_job(Job::Opened(device_id.to_string()));
    }

    pub(super) fn forward_money_lagged(&self) {
        self.push_job(Job::AskAll);
    }

    async fn run_job(self: &Arc<Self>, job: Job) {
        match job {
            Job::Event(ServerEvent::MoneyBatch { device_id, batch }) => {
                self.money_batch(&device_id, *batch).await
            }
            Job::Event(ServerEvent::MoneyConfig { device_id, cfg }) => {
                self.money_config(&device_id, *cfg).await
            }
            Job::Event(_) => {}
            // A phone with rules is asked once it says this PC may have its Money.
            Job::Connected(device_id) if self.has_rules(&device_id) => {}
            Job::Connected(device_id) | Job::Opened(device_id) => {
                self.money.sent.lock().unwrap().remove(&device_id);
                self.ask_money(&device_id).await;
                self.send_later(&device_id);
            }
            Job::AskAll => {
                for device_id in self
                    .server()
                    .map(|s| s.connected_device_ids())
                    .unwrap_or_default()
                {
                    self.ask_money(&device_id).await;
                }
            }
            Job::Relink(device_id) => {
                self.refresh_money_cover(&device_id).await;
                self.send_later(&device_id);
            }
        }
    }

    fn is_paired(&self, device_id: &str) -> bool {
        self.store.list().iter().any(|p| p.device_id == device_id)
    }

    /// The phone speaks a version that has Money.
    pub(super) fn has_money(&self, device_id: &str) -> bool {
        self.server()
            .and_then(|s| s.peer_proto(device_id))
            .is_some_and(|v| v >= MONEY_PROTO)
    }

    /// The phone speaks a version that says what this PC may have.
    fn has_rules(&self, device_id: &str) -> bool {
        self.server()
            .and_then(|s| s.peer_proto(device_id))
            .is_some_and(|v| v >= DATA_RULES_PROTO)
    }

    /// A version 8 phone is left alone until it says this PC may have its Money; what was
    /// to be asked or sent waits.
    fn money_held(&self, device_id: &str) -> bool {
        self.has_rules(device_id) && !self.data_rules(device_id).is_some_and(|r| r.money)
    }

    /// Keep what the phone said where this PC reads it: its history days, and whether its
    /// notifications may still be read for Money here.
    pub(super) fn apply_rules(&self, device_id: &str, rules: DataRulesWire) {
        let key = self.identity_for(device_id);
        self.money
            .keys
            .lock()
            .unwrap()
            .insert(device_id.to_string(), key.clone());
        let saved = self.with_vault(|v| {
            v.set_money_blocked(&key, !rules.money);
            v.set_phone_history(&key, rules.history_days, now_ms() / 1000)
        });
        if matches!(saved, Some(Err(_))) {
            eprintln!("[phone-link] history rule of {device_id} was not stored");
        }
    }

    async fn send_since(&self, device_id: &str, (epoch, seq): Ask) {
        if let Some(server) = self.server() {
            server
                .send(device_id, &PhoneMsg::MoneySince { epoch, seq })
                .await;
        }
    }

    /// Ask a connected phone for what changed since the last batch stored here.
    pub(super) async fn ask_money(self: &Arc<Self>, device_id: &str) {
        if !self.has_money(device_id) || self.money_held(device_id) {
            return;
        }
        let d = device_id.to_string();
        if let Some(Ok(Some(ask))) = self.vault_blocking(move |v| v.money_cursor(&d)).await {
            self.send_since(device_id, ask).await;
        }
    }

    async fn money_batch(self: &Arc<Self>, device_id: &str, batch: MoneyBatch) {
        // A phone this PC no longer has paired gets nothing stored.
        if !self.is_paired(device_id) {
            return;
        }
        let (d, from, to) = (
            device_id.to_string(),
            companion_serial(device_id),
            self.identity_for(device_id),
        );
        let stored = self
            .vault_blocking(move |v| {
                v.store_money_batch(
                    &d,
                    &Names {
                        from: &from,
                        to: &to,
                    },
                    batch,
                    now_ms(),
                )
            })
            .await;
        match stored {
            Some(Ok(ask)) => {
                (self.notify)(ServerEvent::MoneyStored {
                    device_id: device_id.to_string(),
                });
                match ask {
                    Some(ask) => self.send_since(device_id, ask).await,
                    // The exchange is over: what the rows brought with them can go now.
                    None => self.send_later(device_id),
                }
            }
            // The cursor stayed where it was: asked again on the next connection.
            Some(Err(_)) => eprintln!("[phone-link] money of {device_id} was not stored"),
            None => {}
        }
    }

    async fn money_config(self: &Arc<Self>, device_id: &str, cfg: MoneyConfigWire) {
        if !self.is_paired(device_id) {
            return;
        }
        let (d, key) = (device_id.to_string(), self.identity_for(device_id));
        let covered = covered_packages(&cfg);
        let k = key.clone();
        let saved = self
            .vault_blocking(move |v| {
                let saved = v.store_money_config(&d, cfg);
                v.set_money_covered(&k, Some(covered));
                saved
            })
            .await;
        self.money
            .keys
            .lock()
            .unwrap()
            .insert(device_id.to_string(), key);
        if matches!(saved, Some(Ok(()))) {
            (self.notify)(ServerEvent::MoneyStored {
                device_id: device_id.to_string(),
            });
        }
    }

    /// The phone was linked to its adb entry: its covered apps are named by that now.
    async fn refresh_money_cover(self: &Arc<Self>, device_id: &str) {
        let (d, key) = (device_id.to_string(), self.identity_for(device_id));
        let old = self
            .money
            .keys
            .lock()
            .unwrap()
            .insert(device_id.to_string(), key.clone());
        // The phone's block moves with the name, Money synced or not.
        let blocked = self.data_rules(device_id).is_some_and(|r| !r.money);
        let (from, to) = (old.clone(), key.clone());
        self.vault_blocking(move |v| {
            if let Some(from) = from {
                v.set_money_blocked(&from, false);
            }
            v.set_money_blocked(&to, blocked);
        })
        .await;
        let Some(Some(sync)) = self.vault_blocking(move |v| v.money_sync_of(&d)).await else {
            return;
        };
        let covered = sync
            .config
            .as_ref()
            .map(covered_packages)
            .unwrap_or_default();
        self.vault_blocking(move |v| {
            if let Some(old) = old {
                v.set_money_covered(&old, None);
            }
            v.set_money_covered(&key, Some(covered));
        })
        .await;
    }

    /// The link is gone: this PC reads those apps itself again.
    pub(super) fn money_lost(&self, device_id: &str) {
        let key = self.money.keys.lock().unwrap().remove(device_id);
        if let Some(key) = key {
            self.with_vault(|v| {
                v.set_money_covered(&key, None);
                v.set_money_blocked(&key, false);
            });
        }
    }

    /// Send the pending corrections on the link's own task, so the worker is not held up by
    /// the phone's answers.
    fn send_later(self: &Arc<Self>, device_id: &str) {
        let (link, device_id) = (Arc::clone(self), device_id.to_string());
        tokio::spawn(async move { link.send_corrections(&device_id).await });
    }

    /// Send the corrections the phone has not confirmed, and keep trying while it does not
    /// take them. `Ok` and `Gone` end a correction.
    pub(crate) async fn send_corrections(self: &Arc<Self>, device_id: &str) {
        self.send_round(device_id).await;
        self.keep_trying(device_id);
    }

    /// Try again, at most once a minute, while corrections wait and the phone is connected.
    /// Nothing runs while nothing waits.
    fn keep_trying(self: &Arc<Self>, device_id: &str) {
        if !self
            .money
            .retrying
            .lock()
            .unwrap()
            .insert(device_id.to_string())
        {
            return;
        }
        let (link, device_id) = (Arc::downgrade(self), device_id.to_string());
        tokio::spawn(async move {
            loop {
                let Some(me) = link.upgrade() else { return };
                let d = device_id.clone();
                let waiting = me
                    .vault_blocking(move |v| v.money_pending(&d))
                    .await
                    .is_some_and(|p| !p.is_empty());
                let wait = me.money.retry_after.lock().unwrap().unwrap_or(MONEY_RETRY);
                if !waiting || !me.has_money(&device_id) || me.money_held(&device_id) {
                    me.money.retrying.lock().unwrap().remove(&device_id);
                    return;
                }
                drop(me);
                tokio::time::sleep(wait).await;
                let Some(me) = link.upgrade() else { return };
                // Everything still waiting may be tried again.
                me.money.sent.lock().unwrap().remove(&device_id);
                me.send_round(&device_id).await;
            }
        });
    }

    async fn send_round(self: &Arc<Self>, device_id: &str) {
        let _one_at_a_time = self.money.corrections.lock().await;
        if !self.has_money(device_id) || self.money_held(device_id) {
            return;
        }
        let d = device_id.to_string();
        let pending = self
            .vault_blocking(move |v| v.money_pending(&d))
            .await
            .unwrap_or_default();
        for op in pending {
            {
                let mut sent = self.money.sent.lock().unwrap();
                let mine = sent.entry(device_id.to_string()).or_default();
                if mine.contains(&op) {
                    continue;
                }
                mine.push(op.clone());
            }
            let sent = op.clone();
            let answer = self
                .ask_answered(
                    device_id,
                    |id| PhoneMsg::CorrectMoney { id, op: sent },
                    ACTION_TIMEOUT,
                )
                .await;
            match answer {
                Ok(Some(result)) => {
                    if ends(result) {
                        // Done: the same choice made again later is a new correction.
                        let mut sent = self.money.sent.lock().unwrap();
                        if let Some(mine) = sent.get_mut(device_id) {
                            mine.retain(|o| o != &op);
                        }
                    }
                    let d = device_id.to_string();
                    self.vault_blocking(move |v| {
                        v.finish_money_correction(&d, &op, ends(result)).ok()
                    })
                    .await;
                    (self.notify)(ServerEvent::MoneyStored {
                        device_id: device_id.to_string(),
                    });
                }
                // No answer: the phone is busy or gone. The ones behind it wait for the next
                // connection, in their order.
                Ok(None) | Err(_) => break,
            }
        }
    }

    /// What `MoneyView` says about the phone whose rows carry `serial`.
    pub(crate) fn money_status(&self, serial: &str) -> PhoneMoneyStatus {
        let none = PhoneMoneyStatus::none();
        let connected = self.phones();
        let Some(PhoneStatus { phone, connected }) = connected.into_iter().find(|p| {
            self.identity_for(&p.phone.device_id) == serial
                || companion_serial(&p.phone.device_id) == serial
                || p.phone.hw_serial.as_deref() == Some(serial)
        }) else {
            return none;
        };
        let (last_batch, source_apps, pending) = self
            .with_vault(|v| v.money_overview_of(&phone.device_id))
            .flatten()
            .unwrap_or((0, None, 0));
        let has_sources = source_apps.is_some_and(|n| n > 0);
        let synced_at = Some(last_batch).filter(|&t| t > 0);
        let state = if connected && !self.has_money(&phone.device_id) {
            "tooOld"
        } else if self.data_rules(&phone.device_id).is_some_and(|r| !r.money) {
            "notSent"
        } else if synced_at.is_some() {
            if connected {
                "synced"
            } else {
                "offline"
            }
        } else if source_apps == Some(0) {
            "noSources"
        } else if connected {
            "waiting"
        } else {
            "none"
        };
        PhoneMoneyStatus {
            state,
            phone_name: Some(phone.name),
            last_batch_ms: synced_at,
            phone_has_sources: has_sources,
            source_apps,
            pending,
        }
    }

    /// Ask every connected phone again, e.g. once the app's settings are in.
    pub(crate) fn money_resync(&self) {
        self.push_job(Job::AskAll);
    }
}

#[tauri::command]
pub async fn phone_link_money_status(app: tauri::AppHandle, serial: String) -> PhoneMoneyStatus {
    // It takes the vault lock, which one batch can hold for over a second.
    tauri::async_runtime::spawn_blocking(move || {
        super::state(&app).map_or(PhoneMoneyStatus::none(), |l| l.money_status(&serial))
    })
    .await
    .unwrap_or_else(|_| PhoneMoneyStatus::none())
}

#[cfg(test)]
#[path = "money_tests.rs"]
mod tests;
