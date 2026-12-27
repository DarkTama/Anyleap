//! The Money dashboard and list, computed from a vault. The figures equal those of
//! `src/lib/moneySummary.ts`; the shared cases in `src/lib/testdata/money_summary_cases.json`
//! keep the two in step. No formatting here: amounts stay minor units.
//!
//! Time zone: the caller passes its UTC offset in minutes. A zone that changes its offset
//! inside a period (daylight saving) is read with the offset of `now`.
// ponytail: fixed offset per call; use the zone's rules if daylight saving ever matters.

use std::collections::{BTreeSet, HashMap};

use super::manual::is_by_hand;
use super::matching::is_statement_due_record;
use super::types::{
    LiabilityEvent, LiabilityEventStatus, StoredTransaction, TransactionsVault, TxClassification,
    TxDirection,
};
use super::wire::{
    direction_sign, CategoryShare, DayTotals, MoneyConfigWire, MoneyDirectionFilter, MoneyFilter,
    MoneyPeriod, MoneyRow, MoneyRowKind, MoneySummary,
};

const MS_PER_DAY: i64 = 86_400_000;
const DAILY_DAYS: i64 = 7;

// Days since 1970-01-01 <-> civil date (proleptic Gregorian), after Howard Hinnant.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

pub(crate) fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if m > 2 { m - 3 } else { m + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Local midnight of the day `ms` falls on, as a UTC instant, plus the day number.
fn local_day(ms: i64, utc_offset_min: i32) -> (i64, i64) {
    let off = utc_offset_min as i64 * 60_000;
    let day = (ms + off).div_euclid(MS_PER_DAY);
    (day, day * MS_PER_DAY - off)
}

pub fn period_start_ms(period: MoneyPeriod, now_ms: i64, utc_offset_min: i32) -> i64 {
    let off = utc_offset_min as i64 * 60_000;
    let (day, midnight) = local_day(now_ms, utc_offset_min);
    match period {
        MoneyPeriod::Today => midnight,
        MoneyPeriod::Week => {
            // 1970-01-01 was a Thursday; the week starts on Monday.
            let since_monday = (day + 3).rem_euclid(7);
            midnight - since_monday * MS_PER_DAY
        }
        MoneyPeriod::Month => {
            let (y, m, _) = civil_from_days(day);
            days_from_civil(y, m, 1) * MS_PER_DAY - off
        }
    }
}

fn date_key(ms: i64, utc_offset_min: i32) -> String {
    let (day, _) = local_day(ms, utc_offset_min);
    let (y, m, d) = civil_from_days(day);
    format!("{y:04}-{m:02}-{d:02}")
}

fn counts_in_totals(tx: &StoredTransaction) -> bool {
    tx.amount_minor > 0
        && matches!(
            tx.classification,
            TxClassification::Normal | TxClassification::PossibleTransfer
        )
}

/// What the dashboard and list work on: transactions without statement-due records.
fn visible_txs(vault: &TransactionsVault) -> impl Iterator<Item = &StoredTransaction> {
    vault
        .transactions
        .iter()
        .filter(|tx| !is_statement_due_record(tx))
}

fn currencies(vault: &TransactionsVault) -> Vec<String> {
    let set: BTreeSet<&str> = visible_txs(vault)
        .filter(|tx| tx.classification != TxClassification::Ignored && !tx.currency.is_empty())
        .map(|tx| tx.currency.as_str())
        .collect();
    set.into_iter().map(str::to_string).collect()
}

fn primary_currency(
    vault: &TransactionsVault,
    all: &[String],
    preferred: Option<&str>,
) -> Option<String> {
    if let Some(p) = preferred.filter(|p| all.iter().any(|c| c == p)) {
        return Some(p.to_string());
    }
    let mut counts: HashMap<&str, (u32, i64)> = HashMap::new();
    for tx in visible_txs(vault) {
        if tx.classification == TxClassification::Ignored || tx.currency.is_empty() {
            continue;
        }
        let e = counts.entry(&tx.currency).or_insert((0, i64::MIN));
        e.0 += 1;
        e.1 = e.1.max(tx.timestamp_ms);
    }
    let mut cands: Vec<(&str, (u32, i64))> = if counts.is_empty() {
        all.iter().map(|c| (c.as_str(), (0, 0))).collect()
    } else {
        counts.into_iter().collect()
    };
    cands.sort_by(|a, b| {
        b.1 .0
            .cmp(&a.1 .0)
            .then_with(|| b.1 .1.cmp(&a.1 .1))
            .then_with(|| a.0.cmp(b.0))
    });
    cands.first().map(|c| c.0.to_string())
}

fn sub_accounts(vault: &TransactionsVault) -> Vec<&str> {
    let set: BTreeSet<&str> = vault
        .transactions
        .iter()
        .filter_map(|t| t.sub_account.as_deref())
        .chain(
            vault
                .liability_events
                .iter()
                .filter_map(|e| e.sub_account.as_deref()),
        )
        .collect();
    set.into_iter().collect()
}

struct RowContext<'a> {
    vault: &'a TransactionsVault,
    cfg: &'a MoneyConfigWire,
    subs: Vec<&'a str>,
}

impl<'a> RowContext<'a> {
    fn new(vault: &'a TransactionsVault, cfg: &'a MoneyConfigWire) -> Self {
        Self {
            vault,
            cfg,
            subs: sub_accounts(vault),
        }
    }

    fn sub(&self, sub: Option<&str>) -> (Option<String>, Option<u32>) {
        let Some(sub) = sub else {
            return (None, None);
        };
        let nick = self
            .vault
            .sub_account_nicknames
            .get(sub)
            .map(|n| n.trim())
            .filter(|n| !n.is_empty())
            .map(str::to_string);
        let number = self
            .subs
            .iter()
            .position(|s| *s == sub)
            .map(|i| i as u32 + 1);
        (nick, number)
    }

    fn source_label(&self, package: &str, source_id: &str) -> Option<String> {
        self.cfg
            .apps
            .iter()
            .find(|a| a.package == package)?
            .sources
            .iter()
            .find(|s| s.id == source_id)?
            .label
            .clone()
    }

    fn tx_row(&self, tx: &StoredTransaction) -> MoneyRow {
        let (nick, number) = self.sub(tx.sub_account.as_deref());
        let category = tx
            .manual_category
            .as_deref()
            .filter(|c| !c.is_empty())
            .unwrap_or(&tx.category);
        let by_hand = is_by_hand(tx);
        // "Normal" is where a row added by hand starts, not a correction.
        let chosen = tx
            .manual_classification
            .is_some_and(|c| !(by_hand && c == TxClassification::Normal));
        MoneyRow {
            id: tx.id.clone(),
            kind: MoneyRowKind::Transaction,
            timestamp_ms: tx.timestamp_ms,
            package: tx.package.clone(),
            app_label: tx.app_label.clone(),
            source_label: self.source_label(&tx.package, &tx.source_id),
            source_type: tx.source_type,
            sub_account_nickname: nick,
            sub_account_number: number,
            sub_account: tx.sub_account.clone(),
            signed_minor: direction_sign(tx.direction) * tx.amount_minor,
            scale: tx.scale,
            currency: tx.currency.clone(),
            category: category.to_string(),
            classification: tx.classification,
            needs_review: tx.classification == TxClassification::PossibleTransfer,
            corrected: chosen || tx.manual_category.is_some(),
            manual_class: tx.manual_classification,
            statement_due_minor: tx.statement_due_minor,
            by_hand,
            note: tx.note.clone(),
        }
    }

    fn event_row(&self, ev: &LiabilityEvent) -> MoneyRow {
        let (nick, number) = self.sub(ev.sub_account.as_deref());
        MoneyRow {
            id: ev.id.clone(),
            kind: MoneyRowKind::BillEvent,
            timestamp_ms: ev.timestamp_ms,
            package: ev.package.clone(),
            app_label: ev.app_label.clone(),
            source_label: self.source_label(&ev.package, &ev.source_id),
            source_type: ev.source_type,
            sub_account_nickname: nick,
            sub_account_number: number,
            sub_account: ev.sub_account.clone(),
            signed_minor: -ev.resolved_amount_minor.unwrap_or(0),
            scale: ev.scale.unwrap_or(2),
            currency: ev.resolved_currency.clone().unwrap_or_default(),
            category: String::new(),
            classification: TxClassification::Normal,
            needs_review: ev.status == LiabilityEventStatus::UnmatchedNeedsReview,
            corrected: ev.manual_locked,
            manual_class: None,
            statement_due_minor: None,
            by_hand: false,
            note: None,
        }
    }
}

pub fn summarize(
    vault: &TransactionsVault,
    cfg: &MoneyConfigWire,
    period: MoneyPeriod,
    preferred_currency: Option<&str>,
    now_ms: i64,
    utc_offset_min: i32,
) -> MoneySummary {
    let all = currencies(vault);
    let currency = primary_currency(vault, &all, preferred_currency);
    let start = period_start_ms(period, now_ms, utc_offset_min);
    let ctx = RowContext::new(vault, cfg);

    let mut s = MoneySummary {
        currency: currency.clone(),
        currencies: all,
        in_minor: 0,
        in_count: 0,
        out_minor: 0,
        out_count: 0,
        net_minor: 0,
        net_count: 0,
        large_incomes: Vec::new(),
        review_count: 0,
        daily: Vec::new(),
        categories: Vec::new(),
    };
    let Some(cur) = currency else {
        s.review_count = review_count(vault, None);
        s.daily = empty_days(now_ms, utc_offset_min);
        return s;
    };

    let threshold = cfg
        .large_income
        .iter()
        .find(|l| l.currency == cur)
        .map_or(0, |l| l.minor);
    let mut large: Vec<&StoredTransaction> = Vec::new();
    let mut cats: HashMap<String, (i64, u32)> = HashMap::new();
    let mut out_total = 0i64;
    for tx in visible_txs(vault) {
        if tx.currency != cur || tx.timestamp_ms < start || !counts_in_totals(tx) {
            continue;
        }
        match tx.direction {
            TxDirection::In => {
                s.in_minor += tx.amount_minor;
                s.in_count += 1;
                if threshold > 0 && tx.amount_minor >= threshold {
                    large.push(tx);
                }
            }
            TxDirection::Out => {
                s.out_minor += tx.amount_minor;
                s.out_count += 1;
                let cat = tx
                    .manual_category
                    .as_deref()
                    .filter(|c| !c.is_empty())
                    .unwrap_or(&tx.category)
                    .trim();
                let cat = if cat.is_empty() { "Uncategorized" } else { cat };
                let e = cats.entry(cat.to_string()).or_default();
                e.0 += tx.amount_minor;
                e.1 += 1;
                out_total += tx.amount_minor;
            }
        }
    }
    s.net_minor = s.in_minor - s.out_minor;
    s.net_count = s.in_count + s.out_count;
    large.sort_by(|a, b| {
        b.amount_minor
            .cmp(&a.amount_minor)
            .then_with(|| b.timestamp_ms.cmp(&a.timestamp_ms))
    });
    s.large_incomes = large.into_iter().map(|tx| ctx.tx_row(tx)).collect();
    s.review_count = review_count(vault, Some(&cur));

    let mut cats: Vec<(String, (i64, u32))> = cats.into_iter().collect();
    cats.sort_by(|a, b| b.1 .0.cmp(&a.1 .0).then_with(|| a.0.cmp(&b.0)));
    s.categories = cats
        .into_iter()
        .map(|(category, (total_minor, count))| CategoryShare {
            category,
            total_minor,
            count,
            share_pct: if out_total > 0 {
                (total_minor as f64 / out_total as f64 * 100.0).round() as u32
            } else {
                0
            },
        })
        .collect();

    s.daily = empty_days(now_ms, utc_offset_min);
    for tx in visible_txs(vault) {
        if tx.currency != cur || !counts_in_totals(tx) {
            continue;
        }
        let key = date_key(tx.timestamp_ms, utc_offset_min);
        if let Some(d) = s.daily.iter_mut().find(|d| d.date_key == key) {
            match tx.direction {
                TxDirection::In => d.in_minor += tx.amount_minor,
                TxDirection::Out => d.out_minor += tx.amount_minor,
            }
            d.net_minor = d.in_minor - d.out_minor;
        }
    }
    s
}

fn empty_days(now_ms: i64, utc_offset_min: i32) -> Vec<DayTotals> {
    let (today, _) = local_day(now_ms, utc_offset_min);
    (0..DAILY_DAYS)
        .rev()
        .map(|back| {
            let (y, m, d) = civil_from_days(today - back);
            DayTotals {
                date_key: format!("{y:04}-{m:02}-{d:02}"),
                in_minor: 0,
                out_minor: 0,
                net_minor: 0,
            }
        })
        .collect()
}

fn review_count(vault: &TransactionsVault, currency: Option<&str>) -> u32 {
    let txs = visible_txs(vault)
        .filter(|tx| {
            tx.classification == TxClassification::PossibleTransfer
                && currency.is_none_or(|c| tx.currency == c)
        })
        .count();
    let evs = vault
        .liability_events
        .iter()
        .filter(|e| {
            e.duplicate_of.is_none() && e.status == LiabilityEventStatus::UnmatchedNeedsReview
        })
        .count();
    (txs + evs) as u32
}

pub fn list_rows(
    vault: &TransactionsVault,
    cfg: &MoneyConfigWire,
    filter: &MoneyFilter,
    offset: u32,
    limit: u32,
) -> Vec<MoneyRow> {
    let start = period_start_ms(filter.period, filter.now_ms, filter.utc_offset_min);
    let ctx = RowContext::new(vault, cfg);
    let source_ok = |package: &str, source_id: &str| {
        filter
            .source
            .as_deref()
            .is_none_or(|s| s == format!("{package}::{source_id}"))
    };
    let mut rows: Vec<MoneyRow> = Vec::new();
    for tx in visible_txs(vault) {
        // Left-out rows show under their own filter and under no other.
        let left_out = tx.classification == TxClassification::Ignored;
        if tx.timestamp_ms < start
            || left_out != (filter.direction == MoneyDirectionFilter::LeftOut)
            || filter.currency.as_deref().is_some_and(|c| tx.currency != c)
            || !source_ok(&tx.package, &tx.source_id)
        {
            continue;
        }
        let keep = match filter.direction {
            MoneyDirectionFilter::All | MoneyDirectionFilter::LeftOut => true,
            MoneyDirectionFilter::In => tx.direction == TxDirection::In,
            MoneyDirectionFilter::Out => tx.direction == TxDirection::Out,
            MoneyDirectionFilter::Transfers => tx.classification == TxClassification::Transfer,
            MoneyDirectionFilter::DebtPayment => matches!(
                tx.classification,
                TxClassification::DebtPayment | TxClassification::RepaymentReceived
            ),
            MoneyDirectionFilter::NeedsReview => {
                tx.classification == TxClassification::PossibleTransfer
            }
        };
        if keep {
            rows.push(ctx.tx_row(tx));
        }
    }
    if matches!(
        filter.direction,
        MoneyDirectionFilter::All | MoneyDirectionFilter::NeedsReview
    ) {
        for ev in &vault.liability_events {
            if ev.duplicate_of.is_none()
                && ev.timestamp_ms >= start
                && ev.status == LiabilityEventStatus::UnmatchedNeedsReview
                && source_ok(&ev.package, &ev.source_id)
            {
                rows.push(ctx.event_row(ev));
            }
        }
    }
    rows.sort_by(|a, b| {
        b.timestamp_ms
            .cmp(&a.timestamp_ms)
            .then_with(|| a.id.cmp(&b.id))
    });
    rows.into_iter()
        .skip(offset as usize)
        .take(limit as usize)
        .collect()
}
