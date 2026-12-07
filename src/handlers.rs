use serde_json::{json, Map, Value};

use crate::api::{ApiError, LmRequest, LunchMoneyApi};
use crate::finance::{
    account_to_base, api_error_body, arg_bool, arg_str, array_of, compact_transaction,
    compile_regex, find_category_id, is_liability, json_f64, json_i64, json_i64_list,
    shift_days, CategoryRule, LocalMatch,
};

pub struct ToolOutput {
    pub is_error: bool,
    pub body: Value,
}

impl ToolOutput {
    pub fn ok(body: Value) -> Self {
        Self {
            is_error: false,
            body,
        }
    }

    pub fn err(message: impl Into<String>) -> Self {
        Self {
            is_error: true,
            body: json!({"error": message.into()}),
        }
    }
}

fn from_api(result: Result<Value, ApiError>) -> Result<Value, ToolOutput> {
    result.map_err(|err| ToolOutput {
        is_error: true,
        body: api_error_body(err),
    })
}

fn require_confirm(args: &Value) -> Result<(), ToolOutput> {
    if arg_bool(args, "confirm") == Some(true) {
        Ok(())
    } else {
        Err(ToolOutput::err(
            "This cannot be undone. Call again with confirm set to true after the user agrees.",
        ))
    }
}

fn dry_run(args: &Value) -> bool {
    arg_bool(args, "dry_run").unwrap_or(true)
}

fn limit_of(args: &Value, default: i64, max: i64) -> i64 {
    args.get("limit")
        .and_then(json_i64)
        .unwrap_or(default)
        .clamp(1, max)
}

fn require_str(args: &Value, key: &str) -> Result<String, ToolOutput> {
    arg_str(args, key)
        .map(|value| value.to_string())
        .ok_or_else(|| ToolOutput::err(format!("{key} is required")))
}

fn query_flag(query: &mut Vec<(String, String)>, args: &Value, key: &str) {
    if let Some(value) = arg_bool(args, key) {
        query.push((key.into(), value.to_string()));
    }
}

fn query_num(query: &mut Vec<(String, String)>, args: &Value, key: &str) {
    if let Some(value) = args.get(key).and_then(json_i64) {
        query.push((key.into(), value.to_string()));
    }
}

fn query_text(query: &mut Vec<(String, String)>, args: &Value, key: &str) {
    if let Some(value) = arg_str(args, key) {
        query.push((key.into(), value.to_string()));
    }
}

pub async fn get_me<A: LunchMoneyApi>(api: &A) -> ToolOutput {
    match from_api(api.call(LmRequest::get("/me", vec![])).await) {
        Ok(body) => ToolOutput::ok(body),
        Err(err) => err,
    }
}

pub async fn get_budget_summary<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    let Ok(start_date) = require_str(args, "start_date") else {
        return ToolOutput::err("start_date is required (YYYY-MM-DD)");
    };
    let Ok(end_date) = require_str(args, "end_date") else {
        return ToolOutput::err("end_date is required (YYYY-MM-DD)");
    };
    let mut query = vec![
        ("start_date".into(), start_date),
        ("end_date".into(), end_date),
    ];
    for key in [
        "include_exclude_from_budgets",
        "include_occurrences",
        "include_past_budget_dates",
        "include_totals",
        "include_rollover_pool",
    ] {
        query_flag(&mut query, args, key);
    }
    if !args.as_object().map(|o| o.contains_key("include_totals")).unwrap_or(false) {
        query.push(("include_totals".into(), "true".into()));
    }
    match from_api(api.call(LmRequest::get("/summary", query)).await) {
        Ok(body) => ToolOutput::ok(body),
        Err(err) => err,
    }
}

pub async fn spending_report<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    let summary = get_budget_summary(api, args).await;
    if summary.is_error {
        return summary;
    }
    let categories = match from_api(
        api.call(LmRequest::get(
            "/categories",
            vec![("format".into(), "flattened".into())],
        ))
        .await,
    ) {
        Ok(body) => array_of(&body, &["categories"]),
        Err(err) => return err,
    };
    let names: std::collections::HashMap<i64, Value> = categories
        .iter()
        .filter_map(|category| {
            let id = json_i64(category.get("id")?)?;
            Some((id, category.clone()))
        })
        .collect();
    let mut rows = Vec::new();
    for category in array_of(&summary.body, &["categories"]) {
        let id = category.get("category_id").and_then(json_i64);
        let meta = id.and_then(|id| names.get(&id));
        let totals = category.get("totals").cloned().unwrap_or(Value::Null);
        let other = totals.get("other_activity").and_then(json_f64).unwrap_or(0.0);
        let recurring = totals
            .get("recurring_activity")
            .and_then(json_f64)
            .unwrap_or(0.0);
        rows.push(json!({
            "category_id": id,
            "name": meta.and_then(|m| m.get("name")).cloned().unwrap_or(Value::Null),
            "is_income": meta.and_then(|m| m.get("is_income")).cloned().unwrap_or(Value::Null),
            "activity": round2(other + recurring),
            "other_activity": round2(other),
            "recurring_activity": round2(recurring),
            "budgeted": totals.get("budgeted").cloned().unwrap_or(Value::Null),
            "available": totals.get("available").cloned().unwrap_or(Value::Null),
        }));
    }
    rows.sort_by(|a, b| {
        let left = a.get("activity").and_then(json_f64).unwrap_or(0.0).abs();
        let right = b.get("activity").and_then(json_f64).unwrap_or(0.0).abs();
        right.partial_cmp(&left).unwrap_or(std::cmp::Ordering::Equal)
    });
    ToolOutput::ok(json!({
        "aligned": summary.body.get("aligned").cloned().unwrap_or(Value::Null),
        "totals": summary.body.get("totals").cloned().unwrap_or(Value::Null),
        "categories": rows,
        "amount_sign": "Positive activity is spending. Negative activity is income."
    }))
}

pub async fn net_worth<A: LunchMoneyApi>(api: &A) -> ToolOutput {
    let manual = match from_api(api.call(LmRequest::get("/manual_accounts", vec![])).await) {
        Ok(body) => array_of(&body, &["manual_accounts"]),
        Err(err) => return err,
    };
    let plaid = match from_api(api.call(LmRequest::get("/plaid_accounts", vec![])).await) {
        Ok(body) => array_of(&body, &["plaid_accounts"]),
        Err(err) => return err,
    };
    let crypto_manual = match from_api(api.call(LmRequest::get("/crypto/manual", vec![])).await) {
        Ok(body) => array_of(&body, &["crypto", "crypto_manual", "manual"]),
        Err(err) => return err,
    };
    let crypto_synced = match from_api(api.call(LmRequest::get("/crypto/synced", vec![])).await) {
        Ok(body) => array_of(&body, &["crypto", "crypto_synced", "accounts"]),
        Err(err) => return err,
    };

    let mut accounts = Vec::new();
    let mut assets = 0.0;
    let mut liabilities = 0.0;
    let mut unpriced = Vec::new();
    for (source, account) in manual
        .iter()
        .map(|a| ("manual", a))
        .chain(plaid.iter().map(|a| ("plaid", a)))
        .chain(crypto_manual.iter().map(|a| ("crypto_manual", a)))
        .chain(crypto_synced.iter().map(|a| ("crypto_synced", a)))
    {
        let kind = account
            .get("type")
            .or_else(|| account.get("subtype"))
            .and_then(|v| v.as_str())
            .unwrap_or(if source.starts_with("crypto") { "crypto" } else { "other" });
        let Some(amount) = account_to_base(account) else {
            unpriced.push(json!({
                "source": source,
                "id": account.get("id").cloned().unwrap_or(Value::Null),
                "name": display_name(account),
            }));
            continue;
        };
        let liability = is_liability(kind);
        if liability {
            if amount >= 0.0 {
                liabilities += amount;
            } else {
                assets += -amount;
            }
        } else {
            assets += amount;
        }
        accounts.push(json!({
            "source": source,
            "id": account.get("id").cloned().unwrap_or(Value::Null),
            "name": display_name(account),
            "type": kind,
            "currency": account.get("currency").or_else(|| account.get("symbol")).cloned().unwrap_or(Value::Null),
            "balance": account.get("balance").cloned().unwrap_or(Value::Null),
            "to_base": round2(amount),
            "treatment": if liability { "liability" } else { "asset" },
            "status": account.get("status").cloned().unwrap_or(Value::Null),
        }));
    }
    ToolOutput::ok(json!({
        "assets_to_base": round2(assets),
        "liabilities_to_base": round2(liabilities),
        "net_worth_to_base": round2(assets - liabilities),
        "accounts": accounts,
        "unpriced": unpriced,
        "note": "Credit and loan balances are treated as amounts owed. Other balances are summed in the budget's primary currency."
    }))
}

fn display_name(account: &Value) -> Value {
    account
        .get("display_name")
        .filter(|v| !v.is_null())
        .cloned()
        .or_else(|| account.get("name").cloned())
        .unwrap_or(Value::Null)
}

pub async fn list_categories<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    let mut query = Vec::new();
    query_text(&mut query, args, "format");
    if query.is_empty() {
        query.push(("format".into(), "flattened".into()));
    }
    query_flag(&mut query, args, "is_group");
    match from_api(api.call(LmRequest::get("/categories", query)).await) {
        Ok(body) => ToolOutput::ok(body),
        Err(err) => err,
    }
}

pub async fn create_category<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    let mut body = Map::new();
    let Ok(name) = require_str(args, "name") else {
        return ToolOutput::err("name is required");
    };
    body.insert("name".into(), json!(name));
    copy_fields(
        args,
        &mut body,
        &[
            "description",
            "is_income",
            "exclude_from_budget",
            "exclude_from_totals",
            "is_group",
            "group_id",
            "children",
            "archived",
            "order",
            "collapsed",
        ],
    );
    write_json(api, "POST", "/categories", Value::Object(body)).await
}

pub async fn update_category<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    let Some(id) = args.get("id").and_then(json_i64) else {
        return ToolOutput::err("id is required");
    };
    let mut body = Map::new();
    copy_fields(
        args,
        &mut body,
        &[
            "name",
            "description",
            "is_income",
            "exclude_from_budget",
            "exclude_from_totals",
            "archived",
            "group_id",
            "children",
            "order",
            "collapsed",
        ],
    );
    if body.is_empty() {
        return ToolOutput::err("provide at least one field to update");
    }
    write_json(api, "PUT", &format!("/categories/{id}"), Value::Object(body)).await
}

pub async fn delete_category<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    if let Err(err) = require_confirm(args) {
        return err;
    }
    let Some(id) = args.get("id").and_then(json_i64) else {
        return ToolOutput::err("id is required");
    };
    write_json(api, "DELETE", &format!("/categories/{id}"), Value::Null).await
}

pub async fn list_transactions<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    let limit = limit_of(args, 50, 500);
    let fetch_all = arg_bool(args, "fetch_all").unwrap_or(false);
    let verbose = arg_bool(args, "verbose").unwrap_or(false);
    let local = match local_match_from(args) {
        Ok(filter) => filter,
        Err(err) => return err,
    };
    let max_rows = if fetch_all || local.is_active() {
        limit_of(args, 500, 2000)
    } else {
        limit
    };
    match collect_transactions(api, args, max_rows, !fetch_all && !local.is_active()).await {
        Ok((transactions, has_more, next_offset)) => {
            let filtered_all: Vec<Value> = transactions
                .into_iter()
                .filter(|txn| local.matches(txn))
                .collect();
            let more_local = filtered_all.len() > limit as usize;
            let filtered: Vec<Value> = filtered_all.into_iter().take(limit as usize).collect();
            let rows: Vec<Value> = if verbose {
                filtered
            } else {
                filtered.iter().map(compact_transaction).collect()
            };
            ToolOutput::ok(json!({
                "transactions": rows,
                "returned": rows.len(),
                "has_more": has_more || more_local,
                "next_offset": next_offset,
                "amount_sign": "Positive amounts are expenses. Negative amounts are income."
            }))
        }
        Err(err) => err,
    }
}

pub async fn get_transaction<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    let Some(id) = args.get("id").and_then(json_i64) else {
        return ToolOutput::err("id is required");
    };
    match from_api(api.call(LmRequest::get(&format!("/transactions/{id}"), vec![])).await) {
        Ok(body) => ToolOutput::ok(body),
        Err(err) => err,
    }
}

pub async fn create_transactions<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    let Some(transactions) = args.get("transactions").and_then(|v| v.as_array()) else {
        return ToolOutput::err("transactions must be an array of 1 to 500 transactions");
    };
    if transactions.is_empty() || transactions.len() > 500 {
        return ToolOutput::err("transactions must contain between 1 and 500 items");
    }
    let mut body = Map::new();
    body.insert("transactions".into(), Value::Array(transactions.clone()));
    if let Some(value) = arg_bool(args, "apply_rules") {
        body.insert("apply_rules".into(), json!(value));
    }
    if let Some(value) = arg_bool(args, "skip_duplicates") {
        body.insert("skip_duplicates".into(), json!(value));
    }
    if let Some(value) = arg_bool(args, "skip_balance_update") {
        body.insert("skip_balance_update".into(), json!(value));
    }
    write_json(api, "POST", "/transactions", Value::Object(body)).await
}

pub async fn update_transaction<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    let Some(id) = args.get("id").and_then(json_i64) else {
        return ToolOutput::err("id is required");
    };
    let mut body = Map::new();
    copy_fields(
        args,
        &mut body,
        &[
            "date",
            "amount",
            "currency",
            "payee",
            "category_id",
            "notes",
            "status",
            "tag_ids",
            "additional_tag_ids",
            "manual_account_id",
            "plaid_account_id",
            "external_id",
            "custom_metadata",
            "recurring_id",
        ],
    );
    if let Some(name) = arg_str(args, "category_name") {
        match resolve_category(api, name).await {
            Ok(category_id) => {
                body.insert("category_id".into(), json!(category_id));
            }
            Err(err) => return err,
        }
    }
    if body.is_empty() {
        return ToolOutput::err("provide at least one field to update");
    }
    if body.contains_key("tag_ids") && body.contains_key("additional_tag_ids") {
        return ToolOutput::err("set tag_ids or additional_tag_ids, not both");
    }
    let mut request = LmRequest::write("PUT", &format!("/transactions/{id}"), Some(Value::Object(body)));
    if let Some(update_balance) = arg_bool(args, "update_balance") {
        request.query.push(("update_balance".into(), update_balance.to_string()));
    }
    match from_api(api.call(request).await) {
        Ok(body) => ToolOutput::ok(body),
        Err(err) => err,
    }
}

pub async fn bulk_label_transactions<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    let mut patch = Map::new();
    if let Some(name) = arg_str(args, "category_name") {
        match resolve_category(api, name).await {
            Ok(id) => {
                patch.insert("category_id".into(), json!(id));
            }
            Err(err) => return err,
        }
    }
    copy_fields(
        args,
        &mut patch,
        &[
            "category_id",
            "status",
            "notes",
            "payee",
            "tag_ids",
            "additional_tag_ids",
        ],
    );
    if args.get("clear_category").and_then(|v| v.as_bool()) == Some(true) {
        patch.insert("category_id".into(), Value::Null);
    }
    if patch.is_empty() {
        return ToolOutput::err(
            "set category_id, category_name, clear_category, status, notes, payee, tag_ids, or additional_tag_ids",
        );
    }
    if patch.contains_key("tag_ids") && patch.contains_key("additional_tag_ids") {
        return ToolOutput::err("set tag_ids or additional_tag_ids, not both");
    }
    let preview = dry_run(args);
    let cap = limit_of(args, 500, 2000);
    let targets = match transaction_targets(api, args, cap).await {
        Ok(targets) => targets,
        Err(err) => return err,
    };
    if targets.is_empty() {
        return ToolOutput::ok(json!({
            "dry_run": preview,
            "applied": !preview,
            "matched": 0,
            "updated": 0,
            "transactions": []
        }));
    }
    let preview_rows: Vec<Value> = targets.iter().take(50).map(compact_transaction).collect();
    if preview {
        return ToolOutput::ok(json!({
            "dry_run": true,
            "applied": false,
            "matched": targets.len(),
            "would_set": Value::Object(patch),
            "sample": preview_rows,
            "next": "Call again with dry_run false to apply this label."
        }));
    }
    let mut updates = Vec::new();
    for txn in &targets {
        let Some(id) = txn.get("id").and_then(json_i64) else {
            continue;
        };
        let mut row = patch.clone();
        row.insert("id".into(), json!(id));
        updates.push(Value::Object(row));
    }
    match put_transaction_batches(api, &updates).await {
        Ok(updated) => ToolOutput::ok(json!({
            "dry_run": false,
            "applied": true,
            "matched": targets.len(),
            "updated": updated,
        })),
        Err(err) => err,
    }
}

pub async fn apply_category_rules<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    let Some(raw_rules) = args.get("rules").and_then(|v| v.as_array()) else {
        return ToolOutput::err("rules must be an array");
    };
    if raw_rules.is_empty() {
        return ToolOutput::err("provide at least one rule");
    }
    let mut rules = Vec::new();
    for rule in raw_rules {
        let filter = match local_match_from(rule) {
            Ok(filter) => filter,
            Err(err) => return err,
        };
        if filter.payee_contains.is_none()
            && filter.payee_equals.is_none()
            && filter.payee_regex.is_none()
            && filter.notes_contains.is_none()
        {
            return ToolOutput::err("each rule needs payee_contains, payee_equals, payee_regex, or notes_contains");
        }
        let category_id = if let Some(name) = arg_str(rule, "category_name") {
            match resolve_category(api, name).await {
                Ok(id) => Some(id),
                Err(err) => return err,
            }
        } else {
            rule.get("category_id").and_then(json_i64)
        };
        let tag_ids = match rule.get("tag_ids").map(json_i64_list).transpose() {
            Ok(ids) => ids,
            Err(err) => return ToolOutput::err(err),
        };
        let additional = match rule.get("additional_tag_ids").map(json_i64_list).transpose() {
            Ok(ids) => ids,
            Err(err) => return ToolOutput::err(err),
        };
        if category_id.is_none() && arg_str(rule, "status").is_none() && tag_ids.is_none() && additional.is_none()
        {
            return ToolOutput::err("each rule needs a category, status, or tags to apply");
        }
        rules.push(CategoryRule {
            filter,
            category_id,
            category_name: arg_str(rule, "category_name").map(|s| s.to_string()),
            status: arg_str(rule, "status").map(|s| s.to_string()),
            tag_ids,
            additional_tag_ids: additional,
        });
    }

    let mut list_args = args.clone();
    if arg_bool(args, "only_uncategorized").unwrap_or(true) {
        if let Some(object) = list_args.as_object_mut() {
            object.insert("only_uncategorized".into(), json!(true));
        }
    }
    let cap = limit_of(args, 500, 2000);
    let transactions = match transaction_targets(api, &list_args, cap).await {
        Ok(transactions) => transactions,
        Err(err) => return err,
    };
    let mut grouped: Vec<(usize, Vec<i64>)> = Vec::new();
    let mut unmatched = Vec::new();
    for txn in &transactions {
        let Some(id) = txn.get("id").and_then(json_i64) else {
            continue;
        };
        if let Some(index) = rules.iter().position(|rule| rule.filter.matches(txn)) {
            if let Some(bucket) = grouped.iter_mut().find(|(idx, _)| *idx == index) {
                bucket.1.push(id);
            } else {
                grouped.push((index, vec![id]));
            }
        } else {
            if unmatched.len() < 30 {
                unmatched.push(compact_transaction(txn));
            }
        }
    }
    let preview = dry_run(args);
    let mut plan = Vec::new();
    for (index, ids) in &grouped {
        let rule = &rules[*index];
        plan.push(json!({
            "rule": index,
            "category_id": rule.category_id,
            "category_name": rule.category_name,
            "status": rule.status,
            "count": ids.len(),
        }));
    }
    if preview {
        return ToolOutput::ok(json!({
            "dry_run": true,
            "applied": false,
            "scanned": transactions.len(),
            "plan": plan,
            "unmatched_sample": unmatched,
            "next": "Call again with dry_run false to apply the first matching rule to each transaction."
        }));
    }
    let mut updated = 0;
    for (index, ids) in grouped {
        let rule = &rules[index];
        let mut rows = Vec::new();
        for id in ids {
            let mut row = Map::new();
            row.insert("id".into(), json!(id));
            if let Some(category_id) = rule.category_id {
                row.insert("category_id".into(), json!(category_id));
            }
            if let Some(status) = &rule.status {
                row.insert("status".into(), json!(status));
            }
            if let Some(tag_ids) = &rule.tag_ids {
                row.insert("tag_ids".into(), json!(tag_ids));
            }
            if let Some(tag_ids) = &rule.additional_tag_ids {
                row.insert("additional_tag_ids".into(), json!(tag_ids));
            }
            rows.push(Value::Object(row));
        }
        match put_transaction_batches(api, &rows).await {
            Ok(count) => updated += count,
            Err(err) => return err,
        }
    }
    ToolOutput::ok(json!({
        "dry_run": false,
        "applied": true,
        "scanned": transactions.len(),
        "updated": updated,
        "plan": plan,
    }))
}

pub async fn suggest_categories<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    let Ok(end_date) = require_str(args, "end_date") else {
        return ToolOutput::err("end_date is required (YYYY-MM-DD)");
    };
    let Some(start_date) = arg_str(args, "start_date")
        .map(|value| value.to_string())
        .or_else(|| shift_days(&end_date, -30))
    else {
        return ToolOutput::err("start_date must be YYYY-MM-DD");
    };
    let lookback_days = args
        .get("lookback_days")
        .and_then(json_i64)
        .unwrap_or(180)
        .clamp(30, 730);
    let Some(history_start) = shift_days(&end_date, -lookback_days) else {
        return ToolOutput::err("end_date must be YYYY-MM-DD");
    };

    let uncategorized_args = json!({
        "start_date": start_date,
        "end_date": end_date,
        "category_id": 0,
        "include_pending": true,
    });
    let pending = match collect_transactions(api, &uncategorized_args, 500, false).await {
        Ok(page) => page,
        Err(err) => return err,
    };
    let history_args = json!({
        "start_date": history_start,
        "end_date": end_date,
    });
    let history = match collect_transactions(api, &history_args, 2000, false).await {
        Ok(page) => page,
        Err(err) => return err,
    };
    let categories = match from_api(
        api.call(LmRequest::get("/categories", vec![("format".into(), "flattened".into())])).await,
    ) {
        Ok(body) => array_of(&body, &["categories"]),
        Err(err) => return err,
    };

    let mut counts: std::collections::HashMap<String, std::collections::HashMap<i64, usize>> =
        std::collections::HashMap::new();
    for txn in &history.0 {
        let Some(category_id) = txn.get("category_id").and_then(json_i64).filter(|id| *id != 0) else {
            continue;
        };
        let payee = crate::finance::normalize_payee(&crate::finance::txn_payee(txn));
        if payee.is_empty() {
            continue;
        }
        *counts.entry(payee).or_default().entry(category_id).or_default() += 1;
    }

    let mut suggestions = Vec::new();
    let mut unmatched = Vec::new();
    for txn in &pending.0 {
        let payee_key = crate::finance::normalize_payee(&crate::finance::txn_payee(txn));
        let best = counts.get(&payee_key).and_then(|cats| {
            cats.iter().max_by_key(|(_, count)| *count).map(|(id, count)| (*id, *count))
        });
        if let Some((category_id, count)) = best {
            let name = categories.iter().find_map(|category| {
                if json_i64(category.get("id").unwrap_or(&Value::Null)) == Some(category_id) {
                    category.get("name").and_then(|v| v.as_str()).map(|s| s.to_string())
                } else {
                    None
                }
            });
            suggestions.push(json!({
                "transaction_id": txn.get("id").cloned().unwrap_or(Value::Null),
                "date": txn.get("date").cloned().unwrap_or(Value::Null),
                "payee": txn.get("payee").cloned().unwrap_or(Value::Null),
                "amount": txn.get("amount").cloned().unwrap_or(Value::Null),
                "suggested_category_id": category_id,
                "suggested_category_name": name,
                "prior_matches": count,
            }));
        } else if unmatched.len() < 40 {
            unmatched.push(compact_transaction(txn));
        }
    }
    ToolOutput::ok(json!({
        "uncategorized": pending.0.len(),
        "suggestions": suggestions,
        "unmatched": unmatched,
        "note": "Suggestions are not saved. Group the ids you want and pass them to bulk_label_transactions."
    }))
}

pub async fn delete_transactions<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    if let Err(err) = require_confirm(args) {
        return err;
    }
    let ids = match args.get("ids").map(json_i64_list).transpose() {
        Ok(Some(ids)) if !ids.is_empty() => ids,
        _ => return ToolOutput::err("ids must be a non-empty array of transaction ids"),
    };
    let mut deleted = 0;
    for chunk in ids.chunks(500) {
        match from_api(
            api.call(LmRequest::write(
                "DELETE",
                "/transactions",
                Some(json!({"ids": chunk})),
            ))
            .await,
        ) {
            Ok(_) => deleted += chunk.len(),
            Err(err) => return err,
        }
    }
    ToolOutput::ok(json!({"deleted": deleted}))
}

pub async fn group_transactions<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    let ids = match args.get("ids").map(json_i64_list).transpose() {
        Ok(Some(ids)) if ids.len() >= 2 => ids,
        _ => return ToolOutput::err("ids must contain at least two transaction ids"),
    };
    let Ok(date) = require_str(args, "date") else {
        return ToolOutput::err("date is required");
    };
    let Ok(payee) = require_str(args, "payee") else {
        return ToolOutput::err("payee is required");
    };
    let mut body = Map::new();
    body.insert("ids".into(), json!(ids));
    body.insert("date".into(), json!(date));
    body.insert("payee".into(), json!(payee));
    if let Some(name) = arg_str(args, "category_name") {
        match resolve_category(api, name).await {
            Ok(id) => {
                body.insert("category_id".into(), json!(id));
            }
            Err(err) => return err,
        }
    }
    copy_fields(args, &mut body, &["category_id", "notes", "status", "tag_ids"]);
    write_json(api, "POST", "/transactions/group", Value::Object(body)).await
}

pub async fn ungroup_transactions<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    if let Err(err) = require_confirm(args) {
        return err;
    }
    let Some(id) = args.get("id").and_then(json_i64) else {
        return ToolOutput::err("id of the group parent is required");
    };
    write_json(api, "DELETE", &format!("/transactions/group/{id}"), Value::Null).await
}

pub async fn split_transaction<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    let Some(id) = args.get("id").and_then(json_i64) else {
        return ToolOutput::err("id is required");
    };
    let Some(children) = args.get("children").cloned() else {
        return ToolOutput::err("children is required. Amounts must sum to the parent amount.");
    };
    write_json(
        api,
        "POST",
        &format!("/transactions/split/{id}"),
        json!({"child_transactions": children}),
    )
    .await
}

pub async fn unsplit_transaction<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    if let Err(err) = require_confirm(args) {
        return err;
    }
    let Some(id) = args.get("id").and_then(json_i64) else {
        return ToolOutput::err("id of the split parent is required");
    };
    write_json(api, "DELETE", &format!("/transactions/split/{id}"), Value::Null).await
}

pub async fn list_tags<A: LunchMoneyApi>(api: &A) -> ToolOutput {
    passthrough_get(api, "/tags").await
}

pub async fn create_tag<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    let Ok(name) = require_str(args, "name") else {
        return ToolOutput::err("name is required");
    };
    let mut body = Map::new();
    body.insert("name".into(), json!(name));
    copy_fields(
        args,
        &mut body,
        &["description", "text_color", "background_color", "archived"],
    );
    write_json(api, "POST", "/tags", Value::Object(body)).await
}

pub async fn update_tag<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    let Some(id) = args.get("id").and_then(json_i64) else {
        return ToolOutput::err("id is required");
    };
    let mut body = Map::new();
    copy_fields(
        args,
        &mut body,
        &["name", "description", "text_color", "background_color", "archived"],
    );
    if body.is_empty() {
        return ToolOutput::err("provide at least one field to update");
    }
    write_json(api, "PUT", &format!("/tags/{id}"), Value::Object(body)).await
}

pub async fn delete_tag<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    if let Err(err) = require_confirm(args) {
        return err;
    }
    let Some(id) = args.get("id").and_then(json_i64) else {
        return ToolOutput::err("id is required");
    };
    let mut request = LmRequest::write("DELETE", &format!("/tags/{id}"), None);
    if arg_bool(args, "force") == Some(true) {
        request.query.push(("force".into(), "true".into()));
    }
    match from_api(api.call(request).await) {
        Ok(body) => ToolOutput::ok(json!({"deleted": id, "result": body})),
        Err(err) => err,
    }
}

pub async fn list_manual_accounts<A: LunchMoneyApi>(api: &A) -> ToolOutput {
    passthrough_get(api, "/manual_accounts").await
}

pub async fn create_manual_account<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    let mut body = Map::new();
    for key in ["name", "type", "balance"] {
        if require_str(args, key).is_err() && args.get(key).is_none() {
            return ToolOutput::err(format!("{key} is required"));
        }
    }
    copy_fields(
        args,
        &mut body,
        &[
            "name",
            "type",
            "subtype",
            "balance",
            "currency",
            "institution_name",
            "display_name",
            "balance_as_of",
            "exclude_from_transactions",
            "external_id",
        ],
    );
    write_json(api, "POST", "/manual_accounts", Value::Object(body)).await
}

pub async fn update_manual_account<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    let Some(id) = args.get("id").and_then(json_i64) else {
        return ToolOutput::err("id is required");
    };
    let mut body = Map::new();
    copy_fields(
        args,
        &mut body,
        &[
            "name",
            "type",
            "subtype",
            "balance",
            "currency",
            "institution_name",
            "display_name",
            "status",
            "balance_as_of",
            "closed_on",
            "exclude_from_transactions",
            "external_id",
        ],
    );
    if body.is_empty() {
        return ToolOutput::err("provide at least one field to update");
    }
    write_json(api, "PUT", &format!("/manual_accounts/{id}"), Value::Object(body)).await
}

pub async fn delete_manual_account<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    if let Err(err) = require_confirm(args) {
        return err;
    }
    let Some(id) = args.get("id").and_then(json_i64) else {
        return ToolOutput::err("id is required");
    };
    write_json(api, "DELETE", &format!("/manual_accounts/{id}"), Value::Null).await
}

pub async fn list_plaid_accounts<A: LunchMoneyApi>(api: &A) -> ToolOutput {
    passthrough_get(api, "/plaid_accounts").await
}

pub async fn refresh_plaid_accounts<A: LunchMoneyApi>(api: &A) -> ToolOutput {
    write_json(api, "POST", "/plaid_accounts/fetch", Value::Null).await
}

pub async fn list_manual_crypto<A: LunchMoneyApi>(api: &A) -> ToolOutput {
    passthrough_get(api, "/crypto/manual").await
}

pub async fn create_manual_crypto<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    let mut body = Map::new();
    copy_fields(
        args,
        &mut body,
        &[
            "name",
            "balance",
            "symbol",
            "display_name",
            "institution_name",
        ],
    );
    if !body.contains_key("name") || !body.contains_key("balance") || !body.contains_key("symbol") {
        return ToolOutput::err("name, symbol, and balance are required");
    }
    write_json(api, "POST", "/crypto/manual", Value::Object(body)).await
}

pub async fn update_manual_crypto<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    let Some(id) = args.get("id").and_then(json_i64) else {
        return ToolOutput::err("id is required");
    };
    let mut body = Map::new();
    copy_fields(
        args,
        &mut body,
        &["name", "balance", "symbol", "display_name", "institution_name"],
    );
    if body.is_empty() {
        return ToolOutput::err("provide at least one field to update");
    }
    write_json(api, "PUT", &format!("/crypto/manual/{id}"), Value::Object(body)).await
}

pub async fn delete_manual_crypto<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    if let Err(err) = require_confirm(args) {
        return err;
    }
    let Some(id) = args.get("id").and_then(json_i64) else {
        return ToolOutput::err("id is required");
    };
    write_json(api, "DELETE", &format!("/crypto/manual/{id}"), Value::Null).await
}

pub async fn list_synced_crypto<A: LunchMoneyApi>(api: &A) -> ToolOutput {
    passthrough_get(api, "/crypto/synced").await
}

pub async fn refresh_synced_crypto<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    let Some(id) = args.get("id").and_then(json_i64) else {
        return ToolOutput::err("id of the synced crypto account is required");
    };
    write_json(api, "POST", &format!("/crypto/synced/{id}/refresh"), Value::Null).await
}

pub async fn get_balance_history<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    if let (Some(account_type), Some(account_id)) = (
        arg_str(args, "account_type"),
        args.get("account_id").and_then(json_i64),
    ) {
        let mut query = Vec::new();
        query_text(&mut query, args, "start_month");
        query_text(&mut query, args, "end_month");
        return match from_api(
            api.call(LmRequest::get(
                &format!("/balance_history/{account_type}/{account_id}"),
                query,
            ))
            .await,
        ) {
            Ok(body) => ToolOutput::ok(body),
            Err(err) => err,
        };
    }
    let mut query = Vec::new();
    query_text(&mut query, args, "start_month");
    query_text(&mut query, args, "end_month");
    match from_api(api.call(LmRequest::get("/balance_history", query)).await) {
        Ok(body) => ToolOutput::ok(body),
        Err(err) => err,
    }
}

pub async fn upsert_balance_history<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    let Some(account_type) = arg_str(args, "account_type") else {
        return ToolOutput::err("account_type must be manual, plaid, crypto_manual, or deleted");
    };
    let Some(account_id) = args.get("account_id").and_then(json_i64) else {
        return ToolOutput::err("account_id is required");
    };
    let Some(balances) = args.get("balances").cloned() else {
        return ToolOutput::err("balances must be an array of {month, balance} entries. month is YYYY-MM and must be in the past.");
    };
    write_json(
        api,
        "PUT",
        &format!("/balance_history/{account_type}/{account_id}"),
        json!({"balances": balances}),
    )
    .await
}

pub async fn list_recurring_items<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    let mut query = Vec::new();
    query_text(&mut query, args, "start_date");
    query_text(&mut query, args, "end_date");
    query_flag(&mut query, args, "include_suggested");
    match from_api(api.call(LmRequest::get("/recurring_items", query)).await) {
        Ok(body) => ToolOutput::ok(body),
        Err(err) => err,
    }
}

pub async fn get_recurring_item<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    let Some(id) = args.get("id").and_then(json_i64) else {
        return ToolOutput::err("id is required");
    };
    let mut query = Vec::new();
    query_text(&mut query, args, "start_date");
    query_text(&mut query, args, "end_date");
    match from_api(api.call(LmRequest::get(&format!("/recurring_items/{id}"), query)).await) {
        Ok(body) => ToolOutput::ok(body),
        Err(err) => err,
    }
}

pub async fn get_budget_settings<A: LunchMoneyApi>(api: &A) -> ToolOutput {
    passthrough_get(api, "/budgets/settings").await
}

pub async fn upsert_budget<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    let Ok(start_date) = require_str(args, "start_date") else {
        return ToolOutput::err("start_date must be a budget period start (see get_budget_settings)");
    };
    let category_id = if let Some(name) = arg_str(args, "category_name") {
        match resolve_category(api, name).await {
            Ok(id) => id,
            Err(err) => return err,
        }
    } else if let Some(id) = args.get("category_id").and_then(json_i64) {
        id
    } else {
        return ToolOutput::err("category_id or category_name is required");
    };
    if args.get("amount").is_none() {
        return ToolOutput::err("amount is required");
    }
    let mut body = Map::new();
    body.insert("start_date".into(), json!(start_date));
    body.insert("category_id".into(), json!(category_id));
    copy_fields(args, &mut body, &["amount", "currency", "notes"]);
    write_json(api, "PUT", "/budgets", Value::Object(body)).await
}

pub async fn delete_budget<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    if let Err(err) = require_confirm(args) {
        return err;
    }
    let Ok(start_date) = require_str(args, "start_date") else {
        return ToolOutput::err("start_date is required");
    };
    let Some(category_id) = args.get("category_id").and_then(json_i64) else {
        return ToolOutput::err("category_id is required");
    };
    let request = LmRequest::get(
        "/budgets",
        vec![
            ("category_id".into(), category_id.to_string()),
            ("start_date".into(), start_date.clone()),
        ],
    );
    let request = LmRequest {
        method: "DELETE".into(),
        ..request
    };
    match from_api(api.call(request).await) {
        Ok(_) => ToolOutput::ok(json!({"deleted": true, "category_id": category_id, "start_date": start_date})),
        Err(err) => err,
    }
}

pub async fn list_uncategorized<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    if arg_str(args, "start_date").is_none() || arg_str(args, "end_date").is_none() {
        return ToolOutput::err("start_date and end_date are required");
    }
    let mut owned = args.clone();
    if let Some(object) = owned.as_object_mut() {
        object.insert("category_id".into(), json!(0));
        object.entry("include_pending").or_insert(json!(true));
    }
    list_transactions(api, &owned).await
}

pub async fn list_unreviewed<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    if arg_str(args, "start_date").is_none() || arg_str(args, "end_date").is_none() {
        return ToolOutput::err("start_date and end_date are required");
    }
    let mut owned = args.clone();
    if let Some(object) = owned.as_object_mut() {
        object.insert("status".into(), json!("unreviewed"));
        object.entry("include_pending").or_insert(json!(true));
    }
    list_transactions(api, &owned).await
}

pub async fn lunchmoney_request<A: LunchMoneyApi>(api: &A, args: &Value) -> ToolOutput {
    let method = arg_str(args, "method")
        .unwrap_or("GET")
        .to_ascii_uppercase();
    if !matches!(method.as_str(), "GET" | "POST" | "PUT" | "DELETE") {
        return ToolOutput::err("method must be GET, POST, PUT, or DELETE");
    }
    let Ok(path) = require_str(args, "path") else {
        return ToolOutput::err("path is required, for example /transactions");
    };
    let mut query = Vec::new();
    if let Some(object) = args.get("query").and_then(|v| v.as_object()) {
        for (key, value) in object {
            let rendered = match value {
                Value::String(text) => text.clone(),
                Value::Bool(flag) => flag.to_string(),
                Value::Number(number) => number.to_string(),
                Value::Null => continue,
                other => other.to_string(),
            };
            query.push((key.clone(), rendered));
        }
    }
    let body = if method == "GET" {
        None
    } else {
        args.get("body").cloned()
    };
    let request = LmRequest {
        method,
        path,
        query,
        body,
    };
    match from_api(api.call(request).await) {
        Ok(body) => ToolOutput::ok(body),
        Err(err) => err,
    }
}

async fn passthrough_get<A: LunchMoneyApi>(api: &A, path: &str) -> ToolOutput {
    match from_api(api.call(LmRequest::get(path, vec![])).await) {
        Ok(body) => ToolOutput::ok(body),
        Err(err) => err,
    }
}

async fn write_json<A: LunchMoneyApi>(
    api: &A,
    method: &str,
    path: &str,
    body: Value,
) -> ToolOutput {
    let payload = if body.is_null() { None } else { Some(body) };
    match from_api(api.call(LmRequest::write(method, path, payload)).await) {
        Ok(body) => ToolOutput::ok(if body.is_null() {
            json!({"ok": true})
        } else {
            body
        }),
        Err(err) => err,
    }
}

async fn resolve_category<A: LunchMoneyApi>(api: &A, name: &str) -> Result<i64, ToolOutput> {
    let body = from_api(
        api.call(LmRequest::get(
            "/categories",
            vec![("format".into(), "flattened".into())],
        ))
        .await,
    )?;
    let categories = array_of(&body, &["categories"]);
    find_category_id(&categories, name).map_err(ToolOutput::err)
}

fn copy_fields(args: &Value, body: &mut Map<String, Value>, keys: &[&str]) {
    for key in keys {
        if let Some(value) = args.get(*key) {
            if !value.is_null() || args.get(*key).is_some() {
                body.insert((*key).to_string(), value.clone());
            }
        }
    }
}

fn filter_args(args: &Value) -> Value {
    let mut filters = args
        .get("match")
        .and_then(|value| value.as_object())
        .cloned()
        .unwrap_or_default();
    for key in [
        "start_date",
        "end_date",
        "payee_contains",
        "payee_equals",
        "payee_regex",
        "notes_contains",
        "min_amount",
        "max_amount",
        "manual_account_id",
        "plaid_account_id",
        "tag_id",
        "recurring_id",
        "include_pending",
        "is_pending",
        "created_since",
        "updated_since",
    ] {
        if !filters.contains_key(key) {
            if let Some(value) = args.get(key) {
                filters.insert(key.to_string(), value.clone());
            }
        }
    }
    if arg_bool(args, "only_uncategorized") == Some(true) && !filters.contains_key("category_id") {
        filters.insert("category_id".into(), json!(0));
    }
    Value::Object(filters)
}

fn local_match_from(args: &Value) -> Result<LocalMatch, ToolOutput> {
    let payee_regex = match arg_str(args, "payee_regex") {
        Some(pattern) => Some(compile_regex(pattern).map_err(ToolOutput::err)?),
        None => None,
    };
    Ok(LocalMatch {
        payee_contains: arg_str(args, "payee_contains").map(|s| s.to_string()),
        payee_equals: arg_str(args, "payee_equals").map(|s| s.to_string()),
        payee_regex,
        notes_contains: arg_str(args, "notes_contains").map(|s| s.to_string()),
        min_amount: args.get("min_amount").and_then(json_f64),
        max_amount: args.get("max_amount").and_then(json_f64),
    })
}

async fn transaction_targets<A: LunchMoneyApi>(
    api: &A,
    args: &Value,
    cap: i64,
) -> Result<Vec<Value>, ToolOutput> {
    if let Some(ids_value) = args.get("transaction_ids") {
        if ids_value.is_array() {
            let ids = json_i64_list(ids_value).map_err(ToolOutput::err)?;
            if ids.len() > cap as usize {
                return Err(ToolOutput::err(format!(
                    "{count} ids exceeds the limit of {cap}. Raise limit or split the call.",
                    count = ids.len()
                )));
            }
            let mut rows = Vec::new();
            for id in ids {
                rows.push(json!({"id": id}));
            }
            return Ok(rows);
        }
    }
    let match_args = filter_args(args);
    if arg_str(&match_args, "start_date").is_none() || arg_str(&match_args, "end_date").is_none() {
        return Err(ToolOutput::err(
            "match filters require start_date and end_date, or pass transaction_ids",
        ));
    }
    let (transactions, has_more, _) = collect_transactions(api, &match_args, cap, false).await?;
    let local = local_match_from(&match_args)?;
    let filtered: Vec<Value> = transactions
        .into_iter()
        .filter(|txn| local.matches(txn))
        .collect();
    if has_more {
        return Err(ToolOutput::err(format!(
            "more than {cap} transactions matched. Narrow the dates or raise limit (max 2000) before labeling."
        )));
    }
    Ok(filtered)
}

async fn collect_transactions<A: LunchMoneyApi>(
    api: &A,
    args: &Value,
    max_rows: i64,
    single_page: bool,
) -> Result<(Vec<Value>, bool, i64), ToolOutput> {
    let page_limit = if single_page {
        max_rows
    } else {
        500.min(max_rows.max(1))
    };
    let mut offset = args.get("offset").and_then(json_i64).unwrap_or(0).max(0);
    let mut collected = Vec::new();
    let mut has_more;
    loop {
        let mut query = Vec::new();
        query_text(&mut query, args, "start_date");
        query_text(&mut query, args, "end_date");
        query_text(&mut query, args, "created_since");
        query_text(&mut query, args, "updated_since");
        query_text(&mut query, args, "status");
        query_num(&mut query, args, "manual_account_id");
        query_num(&mut query, args, "plaid_account_id");
        query_num(&mut query, args, "category_id");
        query_num(&mut query, args, "tag_id");
        query_num(&mut query, args, "recurring_id");
        query_flag(&mut query, args, "is_group_parent");
        query_flag(&mut query, args, "is_pending");
        query_flag(&mut query, args, "include_pending");
        query_flag(&mut query, args, "include_children");
        query.push(("limit".into(), page_limit.to_string()));
        query.push(("offset".into(), offset.to_string()));
        let body = from_api(api.call(LmRequest::get("/transactions", query)).await)?;
        let page = array_of(&body, &["transactions"]);
        has_more = body.get("has_more").and_then(|v| v.as_bool()).unwrap_or(false);
        let page_len = page.len() as i64;
        collected.extend(page);
        offset += page_len;
        if single_page || !has_more || collected.len() as i64 >= max_rows || page_len == 0 {
            break;
        }
    }
    let truncated = collected.len() as i64 > max_rows;
    if truncated {
        collected.truncate(max_rows as usize);
        has_more = true;
    }
    Ok((collected, has_more, offset))
}

async fn put_transaction_batches<A: LunchMoneyApi>(
    api: &A,
    updates: &[Value],
) -> Result<usize, ToolOutput> {
    let mut updated = 0;
    for chunk in updates.chunks(500) {
        from_api(
            api.call(LmRequest::write(
                "PUT",
                "/transactions",
                Some(json!({"transactions": chunk})),
            ))
            .await,
        )?;
        updated += chunk.len();
    }
    Ok(updated)
}

fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}
