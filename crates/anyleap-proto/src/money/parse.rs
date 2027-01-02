//! Reading a notification into a transaction or a liability event.

use super::rules::{CompiledRule, LoadedRules, NumberFormat, RuleEventKind, TargetField};
use super::sha256_hex_parts;
use super::types::{
    make_dedupe_id, LiabilityEvent, LiabilityEventStatus, LiabilityEventType, MoneySourceConfig,
    MoneySourceType, StoredTransaction, TransferHint, TxClassification, TxDirection,
};

const DEFAULT_CURRENCY_SCALE: u8 = 2;

/// What the parser reads from one notification. Borrowed, so the phone and the desktop can feed
/// it from their own notification types.
#[derive(Clone, Copy, Debug)]
pub struct MoneyNotice<'a> {
    pub key: &'a str,
    pub package: &'a str,
    pub app_label: &'a str,
    pub title: &'a str,
    pub text: &'a str,
    /// When the notification was posted: the record's time, used for ordering and display.
    pub posted_unix: i64,
    /// The time the record's identity is built on: the notification's own `when`, or the
    /// post time if it has none. Both roads (adb, phone) use the same rule, so one
    /// notification gets one identity.
    pub identity_unix: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParsedMoneyOutcome {
    Transaction(StoredTransaction),
    LiabilityEvent(LiabilityEvent),
}

pub fn normalize_currency(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("rp") || trimmed.eq_ignore_ascii_case("rp.") {
        return "IDR".to_string();
    }
    if trimmed == "$" {
        return "USD".to_string();
    }
    if trimmed.eq_ignore_ascii_case("rm") {
        return "MYR".to_string();
    }
    trimmed.to_ascii_uppercase()
}

pub(crate) fn is_indonesian_currency(currency_hint: Option<&str>) -> bool {
    let Some(c) = currency_hint else {
        return false;
    };
    let norm = normalize_currency(c);
    norm == "IDR"
}

pub(crate) fn parse_digits_u64(s: &str) -> Option<i64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<i64>().ok()
}

pub(crate) fn parse_with_decimal_sep(
    raw: &str,
    decimal_sep: char,
    thousands_sep: char,
) -> Option<(i64, u8)> {
    let mut dec_parts = raw.split(decimal_sep);
    let int_part_raw = dec_parts.next()?;
    let frac_part_raw = dec_parts.next();
    if dec_parts.next().is_some() {
        return None;
    }
    if int_part_raw.is_empty()
        || int_part_raw.starts_with(thousands_sep)
        || int_part_raw.ends_with(thousands_sep)
    {
        return None;
    }
    if int_part_raw.contains(&format!("{thousands_sep}{thousands_sep}")) {
        return None;
    }
    let int_clean: String = int_part_raw
        .chars()
        .filter(|&c| c != thousands_sep)
        .collect();
    let int_val = parse_digits_u64(&int_clean)?;

    let frac_val = match frac_part_raw {
        None => 0_i64,
        Some(f) => {
            if f.is_empty() || f.len() > 2 || !f.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let d = f.parse::<i64>().ok()?;
            if f.len() == 1 {
                d * 10
            } else {
                d
            }
        }
    };

    let minor = int_val.checked_mul(100)?.checked_add(frac_val)?;
    Some((minor, DEFAULT_CURRENCY_SCALE))
}

pub(crate) fn parse_thousands_only(raw: &str, sep: char) -> Option<(i64, u8)> {
    let groups: Vec<&str> = raw.split(sep).collect();
    if groups.len() < 2 {
        return None;
    }
    if groups[0].is_empty() || groups[0].len() > 3 || !groups[0].bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    for g in &groups[1..] {
        if g.len() != 3 || !g.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
    }
    let clean: String = groups.concat();
    let int_val = parse_digits_u64(&clean)?;
    Some((int_val.checked_mul(100)?, DEFAULT_CURRENCY_SCALE))
}

/// Parses localized amounts into exact integer minor units (`i64`) + `scale` (2).
pub fn parse_localized_amount(
    raw: &str,
    currency_hint: Option<&str>,
    format: NumberFormat,
) -> Option<(i64, u8)> {
    let s = raw.trim().trim_end_matches(['.', ',']);
    if s.is_empty() {
        return None;
    }
    if !s
        .bytes()
        .all(|b| b.is_ascii_digit() || b == b'.' || b == b',')
    {
        return None;
    }

    let dot_count = s.matches('.').count();
    let comma_count = s.matches(',').count();

    if dot_count == 0 && comma_count == 0 {
        let val = parse_digits_u64(s)?;
        return Some((val.checked_mul(100)?, DEFAULT_CURRENCY_SCALE));
    }

    match format {
        NumberFormat::DotDecimal => {
            if dot_count == 0 && comma_count >= 1 {
                return parse_thousands_only(s, ',');
            }
            parse_with_decimal_sep(s, '.', ',')
        }
        NumberFormat::CommaDecimal => {
            if comma_count == 0 && dot_count >= 1 {
                return parse_thousands_only(s, '.');
            }
            parse_with_decimal_sep(s, ',', '.')
        }
        NumberFormat::Auto => {
            if dot_count > 0 && comma_count > 0 {
                let last_dot = s.rfind('.');
                let last_comma = s.rfind(',');
                if last_dot > last_comma {
                    return parse_with_decimal_sep(s, '.', ',');
                }
                return parse_with_decimal_sep(s, ',', '.');
            }

            if dot_count > 1 {
                return parse_thousands_only(s, '.');
            }
            if comma_count > 1 {
                return parse_thousands_only(s, ',');
            }

            if dot_count == 1 {
                let (_, after) = s.split_once('.')?;
                if after.len() == 3 && is_indonesian_currency(currency_hint) {
                    return parse_thousands_only(s, '.');
                }
                if after.len() == 3 && currency_hint.is_none() {
                    if let Some(res) = parse_thousands_only(s, '.') {
                        return Some(res);
                    }
                }
                return parse_with_decimal_sep(s, '.', ',');
            }

            if comma_count == 1 {
                let (_, after) = s.split_once(',')?;
                if after.len() == 3 {
                    if let Some(res) = parse_thousands_only(s, ',') {
                        return Some(res);
                    }
                }
                return parse_with_decimal_sep(s, ',', '.');
            }

            None
        }
    }
}

pub fn compute_sub_account_key(
    rule_salt: &[u8; 32],
    package: &str,
    source_id: &str,
    card_last4_raw: &str,
) -> Option<String> {
    let digits: String = card_last4_raw
        .chars()
        .filter(|c| c.is_ascii_digit())
        .collect();
    if digits.len() < 4 {
        return None;
    }
    let last4 = &digits[digits.len() - 4..];
    let hash = sha256_hex_parts(&[
        rule_salt,
        b"sub_account::",
        package.as_bytes(),
        b"::",
        source_id.as_bytes(),
        b"::",
        last4.as_bytes(),
    ]);
    Some(format!("sa_{hash}"))
}

pub fn normalize_counterparty_pattern(raw: &str) -> String {
    let trimmed = raw
        .trim()
        .trim_matches(|c: char| matches!(c, '.' | ',' | ';' | ':' | '-' | '—' | '–'));
    let collapsed = trimmed
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    collapsed
}

pub fn compute_similarity_hash(
    rule_salt: &[u8; 32],
    package: &str,
    direction: TxDirection,
    counterparty_raw: &str,
) -> Option<String> {
    let normalized = normalize_counterparty_pattern(counterparty_raw);
    if normalized.is_empty() {
        return None;
    }
    let dir_str = match direction {
        TxDirection::In => "in",
        TxDirection::Out => "out",
    };
    Some(sha256_hex_parts(&[
        rule_salt,
        package.as_bytes(),
        b"::",
        dir_str.as_bytes(),
        b"::",
        normalized.as_bytes(),
    ]))
}

pub fn make_stable_record_id(
    prefix: &str,
    hw_serial: &str,
    key: &str,
    posted_unix: i64,
    rule_id: &str,
) -> String {
    let hash = sha256_hex_parts(&[
        hw_serial.as_bytes(),
        b"::",
        key.as_bytes(),
        b"::",
        posted_unix.to_string().as_bytes(),
        b"::",
        rule_id.as_bytes(),
    ]);
    format!("{prefix}_{}", &hash[..24])
}

pub(crate) fn is_generic_template(template: &str) -> bool {
    matches!(
        template,
        "generic_bank" | "generic_ewallet" | "generic_paylater" | "generic_credit_card"
    )
}

pub(crate) fn rule_target_text(item: &MoneyNotice, field: TargetField) -> String {
    match field {
        TargetField::Text => item.text.to_string(),
        TargetField::Title => item.title.to_string(),
        TargetField::TitleText => {
            if item.title.trim().is_empty() {
                item.text.to_string()
            } else if item.text.trim().is_empty() {
                item.title.to_string()
            } else {
                format!("{}\n{}", item.title, item.text)
            }
        }
    }
}

pub(crate) fn clean_category(raw: &str) -> Option<String> {
    let cleaned = raw
        .trim()
        .trim_end_matches(['.', ',', ';', ':', '!'])
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

/// Parses one notification against the configured sources. `sources` is the whole list of the
/// app (disabled ones are skipped here), so the index of a source is stable.
pub fn parse_notice(
    loaded: &LoadedRules,
    device: &str,
    notice: &MoneyNotice,
    sources: &[MoneySourceConfig],
    now_unix: i64,
    rule_salt: &[u8; 32],
) -> Option<ParsedMoneyOutcome> {
    let item = notice;
    let hw_serial = device;
    let enabled_sources: Vec<(usize, &MoneySourceConfig)> = sources
        .iter()
        .enumerate()
        .filter(|(_, s)| s.enabled)
        .collect();
    if enabled_sources.is_empty() {
        return None;
    }

    // Gather all (specificity, priority, source_idx, rule) candidates across enabled sources.
    #[derive(Clone, Copy)]
    struct Candidate<'a> {
        pkg_spec: u8,
        tmpl_spec: u8,
        user_tier: u8,
        priority: i32,
        source_idx: usize,
        source: &'a MoneySourceConfig,
        rule: &'a CompiledRule,
    }

    let mut candidates: Vec<Candidate<'_>> = Vec::new();
    for (source_idx, source) in &enabled_sources {
        for rule in &loaded.rules {
            if !rule.def.source_types.contains(&source.source_type) {
                continue;
            }
            let pkg_match = rule.def.package == item.package || rule.def.package == "*";
            if !pkg_match {
                continue;
            }
            let pkg_spec = u8::from(rule.def.package == item.package);

            let tmpl_spec = if rule.def.rule_template == source.rule_template {
                2
            } else if rule.def.rule_template == "*"
                && (rule.def.package == item.package || is_generic_template(&source.rule_template))
            {
                0
            } else {
                continue;
            };

            candidates.push(Candidate {
                pkg_spec,
                tmpl_spec,
                user_tier: u8::from(rule.from_user),
                priority: rule.def.priority,
                source_idx: *source_idx,
                source,
                rule,
            });
        }
    }

    candidates.sort_by(|a, b| {
        b.pkg_spec
            .cmp(&a.pkg_spec)
            .then_with(|| b.tmpl_spec.cmp(&a.tmpl_spec))
            .then_with(|| b.user_tier.cmp(&a.user_tier))
            .then_with(|| b.priority.cmp(&a.priority))
            .then_with(|| a.source_idx.cmp(&b.source_idx))
            .then_with(|| a.rule.def.id.cmp(&b.rule.def.id))
    });

    let timestamp_secs = if item.posted_unix > 0 {
        item.posted_unix
    } else {
        now_unix
    };
    let timestamp_ms = timestamp_secs.saturating_mul(1000);
    let dedupe_id = make_dedupe_id(hw_serial, item.key, item.identity_unix);

    for cand in candidates {
        let target = rule_target_text(item, cand.rule.def.target_field);
        if let Some(ref excl) = cand.rule.exclude_regex {
            if excl.is_match(&target) {
                continue;
            }
        }
        let Some(caps) = cand.rule.regex.captures(&target) else {
            continue;
        };

        let sub_account = caps.name("cardLast4").and_then(|m| {
            compute_sub_account_key(rule_salt, item.package, &cand.source.id, m.as_str())
        });

        match cand.rule.def.event_kind {
            RuleEventKind::BillPaid => {
                if !matches!(
                    cand.source.source_type,
                    MoneySourceType::Paylater | MoneySourceType::CreditCard
                ) {
                    continue;
                }
                let id = make_stable_record_id(
                    "le",
                    hw_serial,
                    item.key,
                    item.identity_unix,
                    &cand.rule.def.id,
                );
                return Some(ParsedMoneyOutcome::LiabilityEvent(LiabilityEvent {
                    id,
                    dedupe_id,
                    hw_serial: hw_serial.to_string(),
                    package: item.package.to_string(),
                    source_id: cand.source.id.clone(),
                    app_label: item.app_label.to_string(),
                    source_type: cand.source.source_type,
                    event_type: LiabilityEventType::BillPaid,
                    sub_account,
                    status: LiabilityEventStatus::UnmatchedNeedsReview,
                    linked_tx_id: None,
                    resolved_amount_minor: None,
                    resolved_currency: None,
                    scale: None,
                    manual_locked: false,
                    duplicate_of: None,
                    timestamp_ms,
                    rule_id: cand.rule.def.id.clone(),
                }));
            }
            RuleEventKind::Transaction => {
                let Some(direction) = cand.rule.def.direction else {
                    continue;
                };

                let raw_currency = caps.name("currency").map(|m| m.as_str()).or(cand
                    .rule
                    .def
                    .default_currency
                    .as_deref());
                let Some(cur_str) = raw_currency else {
                    continue;
                };
                let currency = normalize_currency(cur_str);
                if currency.is_empty() {
                    continue;
                }

                if cand.rule.def.is_statement_due {
                    let Some(due_raw) = caps.name("billDue").map(|m| m.as_str()) else {
                        continue;
                    };
                    let Some((due_minor, scale)) = parse_localized_amount(
                        due_raw,
                        Some(&currency),
                        cand.rule.def.number_format,
                    ) else {
                        continue;
                    };
                    if due_minor <= 0 {
                        continue;
                    }
                    let id = make_stable_record_id(
                        "tx",
                        hw_serial,
                        item.key,
                        item.identity_unix,
                        &cand.rule.def.id,
                    );
                    return Some(ParsedMoneyOutcome::Transaction(StoredTransaction {
                        id,
                        dedupe_id,
                        hw_serial: hw_serial.to_string(),
                        package: item.package.to_string(),
                        source_id: cand.source.id.clone(),
                        app_label: item.app_label.to_string(),
                        source_type: cand.source.source_type,
                        sub_account,
                        direction,
                        amount_minor: 0,
                        scale,
                        currency,
                        category: cand
                            .rule
                            .def
                            .default_category
                            .clone()
                            .unwrap_or_else(|| "Statement due".to_string()),
                        classification: TxClassification::Ignored,
                        manual_classification: None,
                        manual_category: None,
                        transfer_pair_id: None,
                        linked_liability_event_id: None,
                        linked_liability_source_id: None,
                        linked_sub_account: None,
                        transfer_hint: None,
                        similarity_hash: None,
                        statement_due_minor: Some(due_minor),
                        statement_due_unix: Some(timestamp_secs),
                        timestamp_ms,
                        rule_id: cand.rule.def.id.clone(),
                        note: None,
                    }));
                }

                let Some(amt_raw) = caps.name("amount").map(|m| m.as_str()) else {
                    continue;
                };
                let Some((amount_minor, scale)) =
                    parse_localized_amount(amt_raw, Some(&currency), cand.rule.def.number_format)
                else {
                    continue;
                };
                if amount_minor <= 0 {
                    continue;
                }

                let bill_due_minor = caps
                    .name("billDue")
                    .and_then(|m| {
                        parse_localized_amount(
                            m.as_str(),
                            Some(&currency),
                            cand.rule.def.number_format,
                        )
                    })
                    .map(|(v, _)| v);

                let category = caps
                    .name("category")
                    .and_then(|m| clean_category(m.as_str()))
                    .or_else(|| cand.rule.def.default_category.clone())
                    .unwrap_or_else(|| "Uncategorized".to_string());

                let similarity_hash = caps.name("counterparty").and_then(|m| {
                    compute_similarity_hash(rule_salt, item.package, direction, m.as_str())
                });

                let initial_classification = if direction == TxDirection::Out
                    && cand.rule.def.transfer_hint == Some(TransferHint::Repayment)
                {
                    TxClassification::DebtPayment
                } else {
                    TxClassification::Normal
                };

                let id = make_stable_record_id(
                    "tx",
                    hw_serial,
                    item.key,
                    item.identity_unix,
                    &cand.rule.def.id,
                );
                return Some(ParsedMoneyOutcome::Transaction(StoredTransaction {
                    id,
                    dedupe_id,
                    hw_serial: hw_serial.to_string(),
                    package: item.package.to_string(),
                    source_id: cand.source.id.clone(),
                    app_label: item.app_label.to_string(),
                    source_type: cand.source.source_type,
                    sub_account,
                    direction,
                    amount_minor,
                    scale,
                    currency,
                    category,
                    classification: initial_classification,
                    manual_classification: None,
                    manual_category: None,
                    transfer_pair_id: None,
                    linked_liability_event_id: None,
                    linked_liability_source_id: None,
                    linked_sub_account: None,
                    transfer_hint: cand.rule.def.transfer_hint,
                    similarity_hash,
                    statement_due_minor: bill_due_minor,
                    statement_due_unix: bill_due_minor.map(|_| timestamp_secs),
                    timestamp_ms,
                    rule_id: cand.rule.def.id.clone(),
                    note: None,
                }));
            }
        }
    }

    None
}
