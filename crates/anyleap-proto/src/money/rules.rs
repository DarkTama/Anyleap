//! The transaction rule pack: definitions, compiling and loading.

use regex::Regex;
use serde::{Deserialize, Serialize};

use super::types::{MoneySourceType, TransferHint, TxDirection};

pub const DEFAULT_RULES_JSON: &str = include_str!("../../resources/transaction_rules.default.json");

pub(crate) fn default_true() -> bool {
    true
}

pub(crate) fn default_star() -> String {
    "*".to_string()
}

pub(crate) fn default_rule_pack_version() -> u32 {
    1
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum RuleEventKind {
    #[default]
    Transaction,
    BillPaid,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum NumberFormat {
    #[default]
    Auto,
    DotDecimal,
    CommaDecimal,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum TargetField {
    Text,
    Title,
    #[default]
    TitleText,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TransactionRuleDef {
    pub id: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub priority: i32,
    #[serde(default = "default_star")]
    pub package: String,
    #[serde(default = "default_star")]
    pub rule_template: String,
    #[serde(default)]
    pub source_types: Vec<MoneySourceType>,
    #[serde(default)]
    pub event_kind: RuleEventKind,
    #[serde(default)]
    pub direction: Option<TxDirection>,
    #[serde(default)]
    pub number_format: NumberFormat,
    #[serde(default)]
    pub target_field: TargetField,
    pub pattern: String,
    #[serde(default)]
    pub exclude_pattern: Option<String>,
    #[serde(default)]
    pub default_category: Option<String>,
    #[serde(default)]
    pub transfer_hint: Option<TransferHint>,
    #[serde(default)]
    pub default_currency: Option<String>,
    #[serde(default)]
    pub is_statement_due: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TransactionRulePack {
    #[serde(default = "default_rule_pack_version")]
    pub version: u32,
    #[serde(default)]
    pub rules: Vec<TransactionRuleDef>,
}

#[derive(Clone, Debug)]
pub struct CompiledRule {
    pub def: TransactionRuleDef,
    pub regex: Regex,
    pub exclude_regex: Option<Regex>,
    pub from_user: bool,
}

#[derive(Clone, Debug, Default)]
pub struct LoadedRules {
    pub rules: Vec<CompiledRule>,
    pub warnings: Vec<String>,
}

pub(crate) fn compile_rule_pack(
    raw_json: &str,
    from_user: bool,
) -> Result<(Vec<CompiledRule>, Vec<String>), String> {
    let pack: TransactionRulePack =
        serde_json::from_str(raw_json).map_err(|e| format!("Invalid rule pack JSON: {e}"))?;
    let mut compiled = Vec::new();
    let mut warnings = Vec::new();

    for def in pack.rules {
        let id_clean = def.id.trim();
        if id_clean.is_empty() || def.source_types.is_empty() {
            let safe_id = if id_clean.is_empty() {
                "unnamed-rule".to_string()
            } else {
                id_clean.to_string()
            };
            warnings.push(safe_id);
            continue;
        }
        if !def.enabled {
            continue;
        }
        let regex = match Regex::new(&def.pattern) {
            Ok(r) => r,
            Err(_) => {
                #[cfg(debug_assertions)]
                eprintln!("[phone_hub::money] skipped invalid rule id={}", def.id);
                warnings.push(def.id.clone());
                continue;
            }
        };
        let exclude_regex = match def.exclude_pattern.as_deref() {
            Some(pat) if !pat.trim().is_empty() => match Regex::new(pat) {
                Ok(r) => Some(r),
                Err(_) => {
                    #[cfg(debug_assertions)]
                    eprintln!("[phone_hub::money] skipped invalid rule id={}", def.id);
                    warnings.push(def.id.clone());
                    continue;
                }
            },
            _ => None,
        };
        compiled.push(CompiledRule {
            def,
            regex,
            exclude_regex,
            from_user,
        });
    }

    Ok((compiled, warnings))
}

pub fn load_rules_from_strings(default_json: &str, user_json: Option<&str>) -> LoadedRules {
    let mut all_rules = Vec::new();
    let mut warnings = Vec::new();

    if let Some(ujson) = user_json {
        match compile_rule_pack(ujson, true) {
            Ok((user_rules, user_warnings)) => {
                all_rules.extend(user_rules);
                warnings.extend(user_warnings);
            }
            Err(_) => {
                #[cfg(debug_assertions)]
                eprintln!("[phone_hub::money] skipped unreadable user rule pack");
                warnings.push("user-rule-pack".to_string());
            }
        }
    }

    if let Ok((def_rules, def_warnings)) = compile_rule_pack(default_json, false) {
        all_rules.extend(def_rules);
        warnings.extend(def_warnings);
    }

    LoadedRules {
        rules: all_rules,
        warnings,
    }
}
