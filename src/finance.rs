use chrono::NaiveDate;
use regex::Regex;
use serde_json::{json, Value};

use crate::api::ApiError;

pub fn json_i64(value: &Value) -> Option<i64> {
    if let Some(n) = value.as_i64() {
        return Some(n);
    }
    if let Some(n) = value.as_u64() {
        return i64::try_from(n).ok();
    }
    if let Some(n) = value.as_f64() {
        if n.fract() == 0.0 && n >= i64::MIN as f64 && n <= i64::MAX as f64 {
            return Some(n as i64);
        }
    }
    if let Some(s) = value.as_str() {
        return s.trim().parse().ok();
    }
    None
}

pub fn json_f64(value: &Value) -> Option<f64> {
    if let Some(n) = value.as_f64() {
        return Some(n);
    }
    if let Some(n) = value.as_i64() {
        return Some(n as f64);
    }
    value
        .as_str()
        .map(|s| s.trim().replace(',', ""))
        .and_then(|s| s.parse().ok())
}

pub fn json_i64_list(value: &Value) -> Result<Vec<i64>, String> {
    let array = value
        .as_array()
        .ok_or_else(|| "expected an array of ids".to_string())?;
    array
        .iter()
        .map(|item| json_i64(item).ok_or_else(|| format!("invalid id: {item}")))
        .collect()
}

pub fn arg_bool(args: &Value, key: &str) -> Option<bool> {
    args.get(key).and_then(|v| v.as_bool())
}

pub fn arg_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty())
}

pub fn normalize_payee(payee: &str) -> String {
    payee
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

pub fn txn_payee(txn: &Value) -> String {
    txn.get("payee")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

pub fn txn_amount(txn: &Value) -> Option<f64> {
    txn.get("to_base")
        .and_then(json_f64)
        .or_else(|| txn.get("amount").and_then(json_f64))
}

pub fn shift_days(date: &str, days: i64) -> Option<String> {
    let parsed = NaiveDate::parse_from_str(date.trim(), "%Y-%m-%d").ok()?;
    let shifted = parsed.checked_add_signed(chrono::Duration::days(days))?;
    Some(shifted.format("%Y-%m-%d").to_string())
}

#[derive(Debug, Default)]
pub struct LocalMatch {
    pub payee_contains: Option<String>,
    pub payee_equals: Option<String>,
    pub payee_regex: Option<Regex>,
    pub notes_contains: Option<String>,
    pub min_amount: Option<f64>,
    pub max_amount: Option<f64>,
}

impl LocalMatch {
    pub fn is_active(&self) -> bool {
        self.payee_contains.is_some()
            || self.payee_equals.is_some()
            || self.payee_regex.is_some()
            || self.notes_contains.is_some()
            || self.min_amount.is_some()
            || self.max_amount.is_some()
    }

    pub fn matches(&self, txn: &Value) -> bool {
        let payee = normalize_payee(&txn_payee(txn));
        if let Some(needle) = &self.payee_contains {
            if !payee.contains(&normalize_payee(needle)) {
                return false;
            }
        }
        if let Some(exact) = &self.payee_equals {
            if payee != normalize_payee(exact) {
                return false;
            }
        }
        if let Some(pattern) = &self.payee_regex {
            if !pattern.is_match(&txn_payee(txn)) {
                return false;
            }
        }
        if let Some(needle) = &self.notes_contains {
            let notes = txn.get("notes").and_then(|v| v.as_str()).unwrap_or("");
            if !notes.to_lowercase().contains(&needle.to_lowercase()) {
                return false;
            }
        }
        if self.min_amount.is_some() || self.max_amount.is_some() {
            let Some(amount) = txn_amount(txn) else {
                return false;
            };
            if let Some(min) = self.min_amount {
                if amount < min {
                    return false;
                }
            }
            if let Some(max) = self.max_amount {
                if amount > max {
                    return false;
                }
            }
        }
        true
    }
}

#[derive(Debug)]
pub struct CategoryRule {
    pub filter: LocalMatch,
    pub category_id: Option<i64>,
    pub category_name: Option<String>,
    pub status: Option<String>,
    pub tag_ids: Option<Vec<i64>>,
    pub additional_tag_ids: Option<Vec<i64>>,
}

pub fn compile_regex(pattern: &str) -> Result<Regex, String> {
    Regex::new(&format!("(?i){pattern}")).map_err(|err| format!("invalid payee_regex: {err}"))
}

pub fn compact_transaction(txn: &Value) -> Value {
    json!({
        "id": txn.get("id").cloned().unwrap_or(Value::Null),
        "date": txn.get("date").cloned().unwrap_or(Value::Null),
        "payee": txn.get("payee").cloned().unwrap_or(Value::Null),
        "amount": txn.get("amount").cloned().unwrap_or(Value::Null),
        "currency": txn.get("currency").cloned().unwrap_or(Value::Null),
        "to_base": txn.get("to_base").cloned().unwrap_or(Value::Null),
        "category_id": txn.get("category_id").cloned().unwrap_or(Value::Null),
        "status": txn.get("status").cloned().unwrap_or(Value::Null),
        "notes": txn.get("notes").cloned().unwrap_or(Value::Null),
        "tag_ids": txn.get("tag_ids").cloned().unwrap_or(json!([])),
        "manual_account_id": txn.get("manual_account_id").cloned().unwrap_or(Value::Null),
        "plaid_account_id": txn.get("plaid_account_id").cloned().unwrap_or(Value::Null),
        "is_pending": txn.get("is_pending").cloned().unwrap_or(Value::Null),
        "recurring_id": txn.get("recurring_id").cloned().unwrap_or(Value::Null),
    })
}

pub fn array_of<'a>(value: &'a Value, keys: &[&str]) -> Vec<Value> {
    if let Some(items) = value.as_array() {
        return items.clone();
    }
    for key in keys {
        if let Some(items) = value.get(*key).and_then(|v| v.as_array()) {
            return items.clone();
        }
    }
    Vec::new()
}

pub fn find_category_id(categories: &[Value], name: &str) -> Result<i64, String> {
    let needle = name.trim().to_lowercase();
    let mut matches: Vec<&Value> = categories
        .iter()
        .filter(|category| {
            category
                .get("name")
                .and_then(|v| v.as_str())
                .map(|existing| existing.trim().eq_ignore_ascii_case(&needle))
                .unwrap_or(false)
                && category.get("is_group").and_then(|v| v.as_bool()) != Some(true)
        })
        .collect();
    if matches.is_empty() {
        return Err(format!(
            "no category named \"{name}\". Call list_categories and use an existing name or id."
        ));
    }
    if matches.len() > 1 {
        matches.sort_by_key(|category| category.get("archived").and_then(|v| v.as_bool()).unwrap_or(false));
        let active: Vec<_> = matches
            .iter()
            .copied()
            .filter(|category| category.get("archived").and_then(|v| v.as_bool()) != Some(true))
            .collect();
        if active.len() == 1 {
            matches = active;
        }
    }
    if matches.len() != 1 {
        let ids: Vec<String> = matches
            .iter()
            .filter_map(|category| json_i64(&category.get("id").cloned().unwrap_or(Value::Null)))
            .map(|id| id.to_string())
            .collect();
        return Err(format!(
            "more than one category is named \"{name}\" (ids: {}). Pass category_id.",
            ids.join(", ")
        ));
    }
    json_i64(matches[0].get("id").unwrap_or(&Value::Null))
        .ok_or_else(|| format!("category \"{name}\" has no id"))
}

pub fn is_liability(account_type: &str) -> bool {
    let kind = account_type.to_lowercase();
    kind.contains("credit") || kind.contains("loan")
}

pub fn account_to_base(account: &Value) -> Option<f64> {
    account
        .get("to_base")
        .and_then(json_f64)
        .or_else(|| account.get("balance").and_then(json_f64))
}

pub fn api_error_body(err: ApiError) -> Value {
    match err {
        ApiError::Status { status, body } => json!({
            "error": "Lunch Money rejected the request",
            "status": status,
            "details": body,
        }),
        other => json!({ "error": other.to_string() }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payee_match_is_case_insensitive() {
        let filter = LocalMatch {
            payee_contains: Some("starbucks".into()),
            ..LocalMatch::default()
        };
        let txn = json!({"payee": "STARBUCKS STORE 42", "amount": "5.2500", "to_base": 5.25});
        assert!(filter.matches(&txn));
        assert!(!LocalMatch {
            payee_equals: Some("starbucks".into()),
            ..LocalMatch::default()
        }
        .matches(&txn));
    }

    #[test]
    fn amount_window_uses_to_base() {
        let filter = LocalMatch {
            min_amount: Some(10.0),
            max_amount: Some(20.0),
            ..LocalMatch::default()
        };
        assert!(filter.matches(&json!({"payee": "Cafe", "to_base": 12.5})));
        assert!(!filter.matches(&json!({"payee": "Cafe", "to_base": 4.0})));
    }

    #[test]
    fn category_lookup_skips_groups() {
        let categories = vec![
            json!({"id": 1, "name": "Food", "is_group": true}),
            json!({"id": 2, "name": "Food", "is_group": false, "archived": false}),
        ];
        assert_eq!(find_category_id(&categories, "food").unwrap(), 2);
    }

    #[test]
    fn shifts_dates() {
        assert_eq!(shift_days("2026-03-01", -1).as_deref(), Some("2026-02-28"));
    }
}
