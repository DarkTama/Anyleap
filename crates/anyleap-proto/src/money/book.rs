//! The phone's Money book (SPEC-35 Phase 3): the records, the rules, the settings and the
//! change counter, in one module. Kotlin feeds it notifications and keeps its bytes; a PC asks
//! it for everything after the last `seq` it stored.
//!
//! * Every change of a record (new, paired, corrected) gets the next `seq`, so a PC only needs
//!   the newest version of each record and ordering never depends on a clock.
//! * `epoch` is random per book: a PC that knows another one starts again from 0.
//! * Rows removed by retention are simply gone; they are not sent as deletions. A row added by
//!   hand that the user deletes is: its id stays in `removed`, sent with the last batch.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};

use rand::RngCore;
use serde::{Deserialize, Serialize};

use super::hex_encode;
use super::import::importable;
use super::manual::{check_manual, is_by_hand, put_row, unlink_bills};
use super::matching::{
    apply_matching_correction_rule, correct_transaction, recompute_matches, resolve_liability,
};
use super::parse::{make_stable_record_id, parse_notice, MoneyNotice, ParsedMoneyOutcome};
use super::retention::{
    enforce_transactions_capacity, prune_expired_transactions, TRANSACTIONS_CAPACITY,
};
use super::rules::{load_rules_from_strings, LoadedRules, DEFAULT_RULES_JSON};
use super::summary::{list_rows, summarize};
use super::types::{LiabilityEvent, MoneySourceConfig, StoredTransaction, TransactionsVault};
use super::wire::{
    cap_money_config, cap_op, cap_sources, MoneyAppSources, MoneyBatch, MoneyConfigWire,
    MoneyError, MoneyFilter, MoneyItem, MoneyNoticeWire, MoneyOp, MoneyPeriod, MoneyRecord,
    MoneyRow, MoneySummary, SubAccountNickname, MAX_BATCH_BYTES, MAX_BATCH_ITEMS, MAX_REMOVED,
};
use crate::notif::{MAX_BODY_CHARS, MAX_KEY_BYTES, MAX_TITLE_CHARS};

const BOOK_FORMAT: u32 = 1;

/// What goes to disk. Nicknames live in `vault`; `config.nicknames` is empty here.
#[derive(Serialize, Deserialize)]
struct BookFile {
    format: u32,
    epoch: String,
    /// The newest `seq` handed out. Never goes back.
    last_seq: u64,
    /// The `seq` of the newest version of every record, by record id.
    seqs: HashMap<String, u64>,
    /// Records that reused another's identity: their id, and the identity they share.
    dup_base: HashMap<String, String>,
    /// Rows a PC sent (`add_older`), so they can be told apart later.
    #[serde(default)]
    imported: BTreeSet<String>,
    /// Ids of deleted rows added by hand, oldest first, at most `MAX_REMOVED`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    removed: Vec<String>,
    config: MoneyConfigWire,
    vault: TransactionsVault,
}

#[derive(Clone, Copy)]
enum Loc {
    Tx(usize),
    Ev(usize),
}

struct State {
    file: BookFile,
    device: String,
    rules: LoadedRules,
    // Derived from `file`, rebuilt by `reindex`.
    loc: HashMap<String, Loc>,
    by_seq: BTreeMap<u64, String>,
    by_identity: HashMap<String, Vec<String>>,
}

/// Records as they were before a change, to find what the change touched.
struct Before {
    txs: Vec<StoredTransaction>,
    evs: Vec<LiabilityEvent>,
}

impl State {
    fn before(&self) -> Before {
        Before {
            txs: self.file.vault.transactions.clone(),
            evs: self.file.vault.liability_events.clone(),
        }
    }

    fn reindex(&mut self) {
        let f = &self.file;
        self.loc.clear();
        self.by_seq.clear();
        self.by_identity.clear();
        let ids = f
            .vault
            .transactions
            .iter()
            .enumerate()
            .map(|(i, t)| (&t.id, &t.dedupe_id, Loc::Tx(i)))
            .chain(
                f.vault
                    .liability_events
                    .iter()
                    .enumerate()
                    .map(|(i, e)| (&e.id, &e.dedupe_id, Loc::Ev(i))),
            );
        for (id, dedupe, loc) in ids {
            self.loc.insert(id.clone(), loc);
            if let Some(seq) = f.seqs.get(id) {
                self.by_seq.insert(*seq, id.clone());
            }
            let base = f.dup_base.get(id).unwrap_or(dedupe);
            self.by_identity
                .entry(base.clone())
                .or_default()
                .push(id.clone());
        }
    }

    fn record(&self, id: &str) -> Option<MoneyRecord> {
        Some(match self.loc.get(id)? {
            Loc::Tx(i) => {
                let mut tx = self.file.vault.transactions[*i].clone();
                // Salted per book: meaningless anywhere else.
                tx.similarity_hash = None;
                MoneyRecord::Tx(tx)
            }
            Loc::Ev(i) => MoneyRecord::Event(self.file.vault.liability_events[*i].clone()),
        })
    }

    /// Gives every record that differs from `before` the next `seq`, forgets the `seq` of
    /// removed ones. `true` if anything changed.
    fn commit(&mut self, before: Before) -> bool {
        let old_tx: HashMap<&str, &StoredTransaction> =
            before.txs.iter().map(|t| (t.id.as_str(), t)).collect();
        let old_ev: HashMap<&str, &LiabilityEvent> =
            before.evs.iter().map(|e| (e.id.as_str(), e)).collect();
        let f = &mut self.file;
        let mut next = f.last_seq;
        let mut dirty = false;
        for tx in &f.vault.transactions {
            if old_tx.get(tx.id.as_str()) != Some(&tx) {
                next += 1;
                f.seqs.insert(tx.id.clone(), next);
                dirty = true;
            }
        }
        for ev in &f.vault.liability_events {
            if old_ev.get(ev.id.as_str()) != Some(&ev) {
                next += 1;
                f.seqs.insert(ev.id.clone(), next);
                dirty = true;
            }
        }
        f.last_seq = next;
        let alive: HashSet<&str> = f
            .vault
            .transactions
            .iter()
            .map(|t| t.id.as_str())
            .chain(f.vault.liability_events.iter().map(|e| e.id.as_str()))
            .collect();
        let held = f.seqs.len();
        f.seqs.retain(|id, _| alive.contains(id.as_str()));
        f.dup_base.retain(|id, _| alive.contains(id.as_str()));
        f.imported.retain(|id| alive.contains(id.as_str()));
        dirty |= f.seqs.len() != held;
        self.reindex();
        dirty
    }

    fn sources_of(&self, package: &str) -> Option<&[MoneySourceConfig]> {
        self.file
            .config
            .apps
            .iter()
            .find(|a| a.package == package)
            .map(|a| a.sources.as_slice())
    }

    /// The identity the outcome would have, the records the book already holds under it, and
    /// whether one of them is the same record (same figures).
    fn known(&self, outcome: &ParsedMoneyOutcome) -> (String, Vec<String>, bool) {
        let base = match outcome {
            ParsedMoneyOutcome::Transaction(t) => t.dedupe_id.clone(),
            ParsedMoneyOutcome::LiabilityEvent(e) => e.dedupe_id.clone(),
        };
        let held: Vec<String> = self.by_identity.get(&base).cloned().unwrap_or_default();
        let same = |id: &String| match (outcome, self.record_raw(id)) {
            (ParsedMoneyOutcome::Transaction(n), Some(MoneyRecord::Tx(o))) => {
                (
                    n.amount_minor,
                    n.direction,
                    &n.currency,
                    n.statement_due_minor,
                ) == (
                    o.amount_minor,
                    o.direction,
                    &o.currency,
                    o.statement_due_minor,
                )
            }
            (ParsedMoneyOutcome::LiabilityEvent(_), Some(MoneyRecord::Event(_))) => true,
            _ => false,
        };
        let is_same = held.iter().any(same);
        (base, held, is_same)
    }

    /// Adds one parsed record, unless the book has it. The identity may be reused by an
    /// update of the notification: other figures make a second record, the same figures
    /// are the record it already is.
    fn add(&mut self, outcome: ParsedMoneyOutcome) {
        let (base, held, is_same) = self.known(&outcome);
        if is_same {
            return;
        }
        // The first number no record of this identity has: the base itself, then `::2`, ...
        let taken: HashSet<String> = held
            .iter()
            .filter_map(|id| match self.record_raw(id)? {
                MoneyRecord::Tx(t) => Some(t.dedupe_id),
                MoneyRecord::Event(e) => Some(e.dedupe_id),
            })
            .collect();
        let n = (1..)
            .find(|n| {
                let candidate = if *n == 1 {
                    base.clone()
                } else {
                    format!("{base}::{n}")
                };
                !taken.contains(&candidate)
            })
            .unwrap_or(1);
        let rule_id = match &outcome {
            ParsedMoneyOutcome::Transaction(t) => t.rule_id.clone(),
            ParsedMoneyOutcome::LiabilityEvent(e) => e.rule_id.clone(),
        };
        let suffixed = |dedupe: &str| format!("{dedupe}::{n}");
        match outcome {
            ParsedMoneyOutcome::Transaction(mut tx) => {
                if n > 1 {
                    tx.id = make_stable_record_id(
                        "tx",
                        &tx.hw_serial,
                        &suffixed(&tx.dedupe_id),
                        0,
                        &rule_id,
                    );
                    tx.dedupe_id = suffixed(&tx.dedupe_id);
                    self.file.dup_base.insert(tx.id.clone(), base.clone());
                }
                apply_matching_correction_rule(&mut tx, &self.file.vault.correction_rules);
                let (id, at) = (tx.id.clone(), self.file.vault.transactions.len());
                self.file.vault.transactions.push(tx);
                self.loc.insert(id.clone(), Loc::Tx(at));
                self.by_identity.entry(base).or_default().push(id);
            }
            ParsedMoneyOutcome::LiabilityEvent(mut ev) => {
                if n > 1 {
                    ev.id = make_stable_record_id(
                        "le",
                        &ev.hw_serial,
                        &suffixed(&ev.dedupe_id),
                        0,
                        &rule_id,
                    );
                    ev.dedupe_id = suffixed(&ev.dedupe_id);
                    self.file.dup_base.insert(ev.id.clone(), base.clone());
                }
                let (id, at) = (ev.id.clone(), self.file.vault.liability_events.len());
                self.file.vault.liability_events.push(ev);
                self.loc.insert(id.clone(), Loc::Ev(at));
                self.by_identity.entry(base).or_default().push(id);
            }
        }
    }

    fn record_raw(&self, id: &str) -> Option<MoneyRecord> {
        Some(match self.loc.get(id)? {
            Loc::Tx(i) => MoneyRecord::Tx(self.file.vault.transactions[*i].clone()),
            Loc::Ev(i) => MoneyRecord::Event(self.file.vault.liability_events[*i].clone()),
        })
    }

    fn window(&self) -> u32 {
        self.file.config.transfer_window_minutes
    }

    /// Re-run the matching over the whole book and give what moved a `seq`.
    fn settle(&mut self, before: Before) -> bool {
        let window = self.window();
        recompute_matches(&mut self.file.vault, window);
        self.commit(before)
    }

    fn config_view(&self) -> MoneyConfigWire {
        let mut cfg = self.file.config.clone();
        let mut nicks: Vec<SubAccountNickname> = self
            .file
            .vault
            .sub_account_nicknames
            .iter()
            .map(|(k, v)| SubAccountNickname {
                sub_account: k.clone(),
                name: v.clone(),
            })
            .collect();
        nicks.sort_by(|a, b| a.sub_account.cmp(&b.sub_account));
        cfg.nicknames = nicks;
        cfg
    }

    fn sub_account_known(&self, sub: &str) -> bool {
        self.file
            .vault
            .transactions
            .iter()
            .any(|t| t.sub_account.as_deref() == Some(sub))
            || self
                .file
                .vault
                .liability_events
                .iter()
                .any(|e| e.sub_account.as_deref() == Some(sub))
    }
}

fn cut(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

fn new_epoch() -> String {
    let mut b = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut b);
    hex_encode(&b)
}

fn rules() -> LoadedRules {
    load_rules_from_strings(DEFAULT_RULES_JSON, None)
}

#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MoneyBook {
    state: Mutex<State>,
}

impl MoneyBook {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `since` with the limits as parameters, so the byte limit can be tested.
    pub(crate) fn since_limited(
        &self,
        epoch: Option<String>,
        seq: u64,
        max_items: usize,
        max_bytes: usize,
    ) -> MoneyBatch {
        let st = self.lock();
        let from = match epoch {
            // A PC ahead of the book (the phone lost an unsaved change) starts again too: the
            // seqs it holds may since mean other records.
            Some(e) if e == st.file.epoch && seq <= st.file.last_seq => seq,
            _ => 0,
        };
        let mut items: Vec<MoneyItem> = Vec::new();
        let mut bytes = 0usize;
        let mut more = false;
        for (&seq, id) in st.by_seq.range(from.saturating_add(1)..) {
            let Some(record) = st.record(id) else {
                continue;
            };
            let item = MoneyItem { seq, record };
            let size = serde_json::to_vec(&item).map_or(0, |v| v.len());
            if !items.is_empty() && (items.len() >= max_items || bytes + size > max_bytes) {
                more = true;
                break;
            }
            bytes += size;
            items.push(item);
        }
        // Complete: the PC is up to date with everything, also with changes that left no
        // record behind (retention).
        let up_to = if more {
            items.last().map_or(st.file.last_seq, |i| i.seq)
        } else {
            st.file.last_seq
        };
        // Always the whole list: repeating it does no harm, so it needs no cursor of its own.
        let removed = if more {
            Vec::new()
        } else {
            st.file.removed.clone()
        };
        MoneyBatch {
            epoch: st.file.epoch.clone(),
            from,
            items,
            up_to,
            more,
            removed,
        }
    }

    /// `correct` with the capacity as a parameter, so the limit can be tested.
    pub(crate) fn correct_limited(
        &self,
        op: MoneyOp,
        now_unix: i64,
        capacity: usize,
    ) -> Result<bool, MoneyError> {
        let rejected = |detail: &str| MoneyError::Rejected {
            detail: detail.into(),
        };
        let op = cap_op(op).ok_or_else(|| rejected("invalid change"))?;
        let mut st = self.lock();
        let window = st.window();
        match op {
            MoneyOp::Classify { tx, class } => {
                let before = st.before();
                correct_transaction(&mut st.file.vault, &tx, class, window)
                    .map_err(|_| rejected("cannot classify"))?;
                Ok(st.commit(before))
            }
            MoneyOp::Resolve { event, tx, ignore } => {
                let before = st.before();
                resolve_liability(&mut st.file.vault, &event, tx.as_deref(), ignore, window)
                    .map_err(|_| rejected("cannot resolve"))?;
                Ok(st.commit(before))
            }
            MoneyOp::Nickname { sub_account, name } => {
                if !st.sub_account_known(&sub_account) {
                    return Err(rejected("unknown sub-account"));
                }
                let name = name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
                let nicks = &mut st.file.vault.sub_account_nicknames;
                let changed = match name {
                    Some(n) => nicks.insert(sub_account, n.clone()).as_deref() != Some(&n),
                    None => nicks.remove(&sub_account).is_some(),
                };
                if changed {
                    st.file.config.revision += 1;
                }
                Ok(changed)
            }
            MoneyOp::Put { tx } => {
                if !check_manual(&tx, st.file.config.retention, now_unix)
                    || st.file.removed.contains(&tx.id)
                {
                    return Err(rejected("invalid row"));
                }
                let new = !st.loc.contains_key(&tx.id);
                // A new row never pushes an old one out.
                if new && st.file.vault.transactions.len() >= capacity {
                    return Err(rejected("the book is full"));
                }
                let before = st.before();
                let device = st.device.clone();
                if !put_row(&mut st.file.vault, &device, &tx) {
                    return Err(rejected("not a row added by hand"));
                }
                if new {
                    // The phone always knows the note of such a row: empty when there is none.
                    if let Some(row) = st.file.vault.transactions.last_mut() {
                        row.note.get_or_insert_default();
                    }
                }
                Ok(st.settle(before))
            }
            MoneyOp::Remove { tx } => {
                let by_hand = |t: &StoredTransaction| t.id == tx && is_by_hand(t);
                if !st.file.vault.transactions.iter().any(by_hand) {
                    return Err(rejected("not a row added by hand"));
                }
                let before = st.before();
                unlink_bills(&mut st.file.vault, &tx);
                st.file.vault.transactions.retain(|t| t.id != tx);
                st.file.removed.push(tx);
                let extra = st.file.removed.len().saturating_sub(MAX_REMOVED);
                st.file.removed.drain(..extra);
                // A PC that has everything must still see that something happened.
                st.file.last_seq += 1;
                st.settle(before);
                Ok(true)
            }
        }
    }

    /// `add_older` with the capacity as a parameter, so the limit can be tested.
    pub(crate) fn add_older_limited(
        &self,
        records: Vec<MoneyRecord>,
        now_unix: i64,
        capacity: usize,
    ) -> Result<bool, MoneyError> {
        let mut st = self.lock();
        let retention = st.file.config.retention;
        let outcomes: Vec<ParsedMoneyOutcome> = records
            .iter()
            .filter_map(|r| importable(r, &st.device, retention, now_unix))
            .map(|r| match r {
                MoneyRecord::Tx(t) => ParsedMoneyOutcome::Transaction(t),
                MoneyRecord::Event(e) => ParsedMoneyOutcome::LiabilityEvent(e),
            })
            .filter(|o| !st.known(o).2)
            .collect();
        if outcomes.is_empty() {
            return Ok(false);
        }
        let before = st.before();
        let dup_base = st.file.dup_base.clone();
        for outcome in outcomes {
            // A row added by hand is its id, whatever figures the PC holds for it.
            if let ParsedMoneyOutcome::Transaction(t) = &outcome {
                if is_by_hand(t) && (st.loc.contains_key(&t.id) || st.file.removed.contains(&t.id))
                {
                    continue;
                }
            }
            st.add(outcome);
        }
        // An import never pushes out a row the phone has: all of the message, or none of it.
        let over = |now: usize, had: usize| now > capacity && now > had;
        if over(st.file.vault.transactions.len(), before.txs.len())
            || over(st.file.vault.liability_events.len(), before.evs.len())
        {
            st.file.vault.transactions = before.txs;
            st.file.vault.liability_events = before.evs;
            st.file.dup_base = dup_base;
            st.reindex();
            return Err(MoneyError::Rejected {
                detail: "the book is full".into(),
            });
        }
        let added: Vec<String> = st.file.vault.transactions[before.txs.len()..]
            .iter()
            .map(|t| t.id.clone())
            .chain(
                st.file.vault.liability_events[before.evs.len()..]
                    .iter()
                    .map(|e| e.id.clone()),
            )
            .collect();
        st.file.imported.extend(added);
        Ok(st.settle(before))
    }

    #[cfg(test)]
    pub(crate) fn holds_similarity_hash(&self) -> bool {
        self.lock()
            .file
            .vault
            .transactions
            .iter()
            .any(|t| t.similarity_hash.is_some())
    }
}

#[cfg_attr(feature = "ffi", uniffi::export)]
impl MoneyBook {
    /// `None`: a new book. Bytes that cannot be read are an error, never an empty book: the
    /// caller keeps the file aside and tells the user. `device` becomes the `hw_serial` of
    /// every record (`companion-<device id>`).
    #[cfg_attr(feature = "ffi", uniffi::constructor)]
    pub fn open(bytes: Option<Vec<u8>>, device: String) -> Result<Arc<MoneyBook>, MoneyError> {
        let file = match bytes {
            None => BookFile {
                format: BOOK_FORMAT,
                epoch: new_epoch(),
                last_seq: 0,
                seqs: HashMap::new(),
                dup_base: HashMap::new(),
                imported: BTreeSet::new(),
                removed: Vec::new(),
                config: MoneyConfigWire::default(),
                vault: TransactionsVault::default(),
            },
            Some(bytes) => {
                // Only the kind of failure goes into the error: the file holds money data.
                let mut file: BookFile =
                    serde_json::from_slice(&bytes).map_err(|e| MoneyError::Unreadable {
                        detail: format!("{:?}", e.classify()),
                    })?;
                if file.format > BOOK_FORMAT {
                    return Err(MoneyError::TooNew);
                }
                if file.epoch.is_empty() {
                    return Err(MoneyError::Unreadable {
                        detail: "no epoch".into(),
                    });
                }
                // A record without a `seq` (a damaged file) is sent again rather than lost.
                let mut next = file
                    .last_seq
                    .max(file.seqs.values().copied().max().unwrap_or(0));
                let ids: Vec<String> = file
                    .vault
                    .transactions
                    .iter()
                    .map(|t| t.id.clone())
                    .chain(file.vault.liability_events.iter().map(|e| e.id.clone()))
                    .collect();
                for id in ids {
                    file.seqs.entry(id).or_insert_with(|| {
                        next += 1;
                        next
                    });
                }
                file.last_seq = next;
                file
            }
        };
        let mut state = State {
            file,
            device,
            rules: rules(),
            loc: HashMap::new(),
            by_seq: BTreeMap::new(),
            by_identity: HashMap::new(),
        };
        state.reindex();
        Ok(Arc::new(MoneyBook {
            state: Mutex::new(state),
        }))
    }

    /// Feed notifications, read before any forwarding filter. `true`: the book changed,
    /// save it now.
    pub fn ingest(&self, notices: Vec<MoneyNoticeWire>, now_unix: i64) -> bool {
        let mut st = self.lock();
        if !st.file.config.capture_on {
            return false;
        }
        // Parse first: most notifications are no transaction, and then the book is not touched
        // (nor copied, which `before` would do).
        let mut outcomes: Vec<ParsedMoneyOutcome> = Vec::new();
        for n in &notices {
            let Some(sources) = st.sources_of(&n.package) else {
                continue;
            };
            // What a record may hold is bounded by what a frame may carry.
            if n.key.len() > MAX_KEY_BYTES {
                continue;
            }
            let (title, text) = (cut(&n.title, MAX_TITLE_CHARS), cut(&n.text, MAX_BODY_CHARS));
            let app_label = cut(&n.app_label, MAX_TITLE_CHARS);
            let posted_unix = n.posted_ms.div_euclid(1000);
            let identity_unix = if n.when_ms > 0 {
                n.when_ms.div_euclid(1000)
            } else {
                posted_unix
            };
            let notice = MoneyNotice {
                key: &n.key,
                package: &n.package,
                app_label: &app_label,
                title: &title,
                text: &text,
                posted_unix,
                identity_unix,
            };
            outcomes.extend(parse_notice(
                &st.rules,
                &st.device,
                &notice,
                sources,
                now_unix,
                &st.file.vault.rule_salt,
            ));
        }
        outcomes.retain(|o| !st.known(o).2);
        if outcomes.is_empty() {
            return false;
        }
        let before = st.before();
        let held = st.file.vault.transactions.len() + st.file.vault.liability_events.len();
        for outcome in outcomes {
            st.add(outcome);
        }
        let added = st.file.vault.transactions.len() + st.file.vault.liability_events.len() != held;
        let retention = st.file.config.retention;
        let pruned = prune_expired_transactions(
            &mut st.file.vault,
            retention,
            now_unix.saturating_mul(1000),
        );
        let capped = enforce_transactions_capacity(&mut st.file.vault);
        if !added && !pruned && !capped {
            return false;
        }
        st.settle(before)
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let st = self.lock();
        serde_json::to_vec(&st.file).expect("a book is always serialisable")
    }

    /// Everything after `seq` for a PC that stored up to `seq` of this book (`epoch`). Another
    /// or no epoch starts from 0.
    pub fn since(&self, epoch: Option<String>, seq: u64) -> MoneyBatch {
        self.since_limited(epoch, seq, MAX_BATCH_ITEMS, MAX_BATCH_BYTES)
    }

    pub fn summary(
        &self,
        period: MoneyPeriod,
        currency: Option<String>,
        now_ms: i64,
        utc_offset_min: i32,
    ) -> MoneySummary {
        let st = self.lock();
        let cfg = st.config_view();
        summarize(
            &st.file.vault,
            &cfg,
            period,
            currency.as_deref(),
            now_ms,
            utc_offset_min,
        )
    }

    pub fn rows(&self, filter: MoneyFilter, offset: u32, limit: u32) -> Vec<MoneyRow> {
        let st = self.lock();
        let cfg = st.config_view();
        list_rows(&st.file.vault, &cfg, &filter, offset, limit)
    }

    /// The book's own categories, most used first, at most eight: what the phone suggests.
    pub fn categories(&self) -> Vec<String> {
        let st = self.lock();
        let mut used: HashMap<&str, usize> = HashMap::new();
        for tx in &st.file.vault.transactions {
            let category = tx.manual_category.as_deref().filter(|c| !c.is_empty());
            let category = category.unwrap_or(&tx.category).trim();
            if !category.is_empty() {
                *used.entry(category).or_default() += 1;
            }
        }
        let mut used: Vec<(&str, usize)> = used.into_iter().collect();
        used.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        used.truncate(8);
        used.into_iter().map(|(c, _)| c.to_string()).collect()
    }

    /// A correction the user made here or a PC asked for. `true`: save now. Refused if it
    /// names something the book does not have.
    pub fn correct(&self, op: MoneyOp, now_unix: i64) -> Result<bool, MoneyError> {
        self.correct_limited(op, now_unix, TRANSACTIONS_CAPACITY)
    }

    /// Rows a PC read before this book did. `true`: save now.
    pub fn add_older(&self, records: Vec<MoneyRecord>, now_unix: i64) -> Result<bool, MoneyError> {
        self.add_older_limited(records, now_unix, TRANSACTIONS_CAPACITY)
    }

    /// The settings as a PC sees them, nicknames included.
    pub fn config(&self) -> MoneyConfigWire {
        self.lock().config_view()
    }

    /// Replace the settings (not the nicknames, which `correct` sets). `true`: save now.
    pub fn set_config(&self, cfg: MoneyConfigWire) -> bool {
        let cfg = cap_money_config(cfg);
        let mut st = self.lock();
        let cur = &st.file.config;
        if (
            cur.capture_on,
            &cur.apps,
            cur.retention,
            cur.transfer_window_minutes,
            &cur.large_income,
        ) == (
            cfg.capture_on,
            &cfg.apps,
            cfg.retention,
            cfg.transfer_window_minutes,
            &cfg.large_income,
        ) {
            return false;
        }
        let before = st.before();
        let revision = st.file.config.revision + 1;
        st.file.config = MoneyConfigWire {
            revision,
            nicknames: Vec::new(),
            ..cfg
        };
        // The matching window may have moved.
        st.settle(before);
        true
    }

    /// Replace the sources of one app (what `SetMoneySources` asks). `true`: save now.
    pub fn set_sources(&self, package: String, sources: Vec<MoneySourceConfig>) -> bool {
        let mut cfg = self.config();
        let sources = cap_sources(sources);
        match cfg.apps.iter_mut().find(|a| a.package == package) {
            Some(app) => app.sources = sources,
            None => cfg.apps.push(MoneyAppSources { package, sources }),
        }
        // An app left without sources is no longer read.
        cfg.apps.retain(|a| !a.sources.is_empty());
        self.set_config(cfg)
    }
}

#[cfg(test)]
mod bench {
    use super::*;
    use crate::money::types::{MoneySourceType, TxClassification, TxDirection};

    fn record(i: usize) -> StoredTransaction {
        StoredTransaction {
            id: format!("tx_{i:024x}"),
            dedupe_id: format!(
                "companion-dev1::0|com.example.bank|{i}|null|10001::{}",
                1_700_000_000 + i
            ),
            hw_serial: "companion-dev1".into(),
            package: "com.example.bank".into(),
            source_id: "bank_1".into(),
            app_label: "Example Bank".into(),
            source_type: MoneySourceType::Bank,
            sub_account: Some(format!("sa_{}", "ab12".repeat(16))),
            direction: if i.is_multiple_of(3) {
                TxDirection::In
            } else {
                TxDirection::Out
            },
            amount_minor: 10_000 + i as i64,
            scale: 2,
            currency: "IDR".into(),
            category: "Groceries".into(),
            classification: TxClassification::Normal,
            manual_classification: None,
            manual_category: None,
            transfer_pair_id: None,
            linked_liability_event_id: None,
            linked_liability_source_id: None,
            linked_sub_account: None,
            transfer_hint: None,
            similarity_hash: Some(format!("sim_{}", "cd34".repeat(16))),
            statement_due_minor: None,
            statement_due_unix: None,
            timestamp_ms: 1_700_000_000_000 + i as i64 * 1000,
            rule_id: "bank-out-generic".into(),
            note: None,
        }
    }

    /// `cargo test -p anyleap-proto --release --features ffi --locked bench -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn to_bytes_time_for_10k_and_50k_records() {
        for n in [10_000usize, 50_000] {
            let book = MoneyBook::open(None, "companion-dev1".into()).unwrap();
            {
                let mut st = book.lock();
                for i in 0..n {
                    let tx = record(i);
                    st.file.seqs.insert(tx.id.clone(), i as u64 + 1);
                    st.file.vault.transactions.push(tx);
                }
                st.file.last_seq = n as u64;
                st.file.config.apps = vec![MoneyAppSources {
                    package: "com.example.bank".into(),
                    sources: vec![MoneySourceConfig {
                        id: "bank_1".into(),
                        source_type: MoneySourceType::Bank,
                        rule_template: "generic_bank".into(),
                        enabled: true,
                        label: None,
                    }],
                }];
                st.reindex();
            }
            let notice = |text: &str, key: &str| MoneyNoticeWire {
                key: key.into(),
                package: "com.example.bank".into(),
                app_label: "Example Bank".into(),
                title: "Financial Diary".into(),
                text: text.into(),
                posted_ms: 1_700_100_000_000,
                when_ms: 0,
            };
            let t = std::time::Instant::now();
            book.ingest(vec![notice("Your OTP is 1", "o1")], 1_700_100_000);
            let ignored = t.elapsed();
            let t = std::time::Instant::now();
            book.ingest(
                vec![notice("You spent IDR 123.00 at Shop.", "n1")],
                1_700_100_000,
            );
            let one_new = t.elapsed();
            let t = std::time::Instant::now();
            book.ingest(
                vec![notice("You spent IDR 123.00 at Shop.", "n1")],
                1_700_100_001,
            );
            let repeated = t.elapsed();
            println!("records={n} ingest: not a transaction={ignored:?} one new transaction={one_new:?} the same again={repeated:?}");
            let mut times = Vec::new();
            let mut len = 0;
            for _ in 0..5 {
                let t = std::time::Instant::now();
                len = book.to_bytes().len();
                times.push(t.elapsed());
            }
            times.sort();
            let t = std::time::Instant::now();
            let reopened = MoneyBook::open(Some(book.to_bytes()), "companion-dev1".into()).unwrap();
            let open = t.elapsed();
            let t = std::time::Instant::now();
            let batch = reopened.since(None, 0);
            let since = t.elapsed();
            println!(
                "records={n} bytes={len} to_bytes median={:?} min={:?} max={:?} open={open:?} first_batch({} items)={since:?}",
                times[2], times[0], times[4], batch.items.len()
            );
        }
    }
}
