use serde_json::{json, Value};

use crate::api::LunchMoneyApi;
use crate::handlers::{self, ToolOutput};

pub fn tool_specs() -> Vec<Value> {
    vec![
        tool("get_me", "Get the Lunch Money user, budget name, and primary currency for the access token in use.", obj(json!({}), &[])),
        tool("get_budget_summary", "Budget summary for a date range. Positive activity is spending and negative activity is income. Includes totals unless include_totals is false.", obj(json!({
            "start_date": date(),
            "end_date": date(),
            "include_totals": bool(),
            "include_exclude_from_budgets": bool(),
            "include_occurrences": bool(),
            "include_past_budget_dates": bool(),
            "include_rollover_pool": bool()
        }), &["start_date", "end_date"])),
        tool("spending_report", "Compact spending and budget report for a date range, with category names joined on. Use this before raw summary dumps.", obj(json!({
            "start_date": date(),
            "end_date": date(),
            "include_occurrences": bool(),
            "include_exclude_from_budgets": bool()
        }), &["start_date", "end_date"])),
        tool("net_worth", "Balances for manual accounts, Plaid accounts, and crypto, split into assets and liabilities in the budget currency.", obj(json!({}), &[])),
        tool("list_categories", "List categories. Flattened by default. Category groups have is_group true and cannot be assigned to transactions.", obj(json!({
            "format": {"type": "string", "enum": ["flattened", "nested"]},
            "is_group": bool()
        }), &[])),
        tool("create_category", "Create a category or, when is_group is true, a category group. children may mix existing category ids and new category names.", obj(json!({
            "name": {"type": "string"},
            "description": {"type": "string"},
            "is_income": bool(),
            "exclude_from_budget": bool(),
            "exclude_from_totals": bool(),
            "is_group": bool(),
            "group_id": id(),
            "children": {"type": "array"},
            "archived": bool()
        }), &["name"])),
        tool("update_category", "Update a category or category group. This cannot convert a category into a group.", obj(json!({
            "id": id(),
            "name": {"type": "string"},
            "description": {"type": ["string", "null"]},
            "is_income": bool(),
            "exclude_from_budget": bool(),
            "exclude_from_totals": bool(),
            "archived": bool(),
            "group_id": {"type": ["integer", "null"]},
            "children": {"type": "array"}
        }), &["id"])),
        tool("delete_category", "Delete a category. Fails when transactions still use it. Requires confirm true.", obj(json!({
            "id": id(),
            "confirm": bool()
        }), &["id", "confirm"])),
        tool("list_transactions", "List transactions. Positive amounts are expenses and negative amounts are income. category_id 0 returns uncategorized transactions. Compact rows are returned unless verbose is true.", txn_filters(json!({
            "limit": {"type": "integer", "description": "Page size, default 50, max 500. With fetch_all, the total cap, default 500, max 2000."},
            "offset": {"type": "integer"},
            "fetch_all": {"type": "boolean", "description": "Follow pagination up to limit."},
            "verbose": bool()
        }), &[])),
        tool("get_transaction", "Get one transaction, including split or group children when present.", obj(json!({"id": id()}), &["id"])),
        tool("create_transactions", "Insert up to 500 transactions. Positive amount is an expense. Set skip_duplicates to skip same payee, amount, and date on the same account.", obj(json!({
            "transactions": {"type": "array", "items": {"type": "object"}},
            "apply_rules": bool(),
            "skip_duplicates": bool(),
            "skip_balance_update": bool()
        }), &["transactions"])),
        tool("update_transaction", "Update one transaction. Split or grouped transactions cannot be edited here. category_name is resolved for you. tag_ids replaces tags; additional_tag_ids adds them.", obj(json!({
            "id": id(),
            "date": date(),
            "amount": {"type": ["number", "string"]},
            "currency": {"type": "string"},
            "payee": {"type": "string"},
            "category_id": {"type": ["integer", "null"]},
            "category_name": {"type": "string"},
            "notes": {"type": ["string", "null"]},
            "status": status(),
            "tag_ids": ids(),
            "additional_tag_ids": ids(),
            "manual_account_id": {"type": ["integer", "null"]},
            "plaid_account_id": {"type": ["integer", "null"]},
            "external_id": {"type": ["string", "null"]},
            "update_balance": bool()
        }), &["id"])),
        tool("bulk_label_transactions", "Mass-apply a category, tags, payee, notes, or reviewed status. Defaults to dry_run true, which changes nothing. Pass transaction_ids, or a match with start_date and end_date. category_id 0 or clear_category removes the category. At most 2000 transactions per call, sent to Lunch Money in batches of 500.", obj(json!({
            "transaction_ids": ids(),
            "match": {"type": "object"},
            "start_date": date(),
            "end_date": date(),
            "payee_contains": {"type": "string"},
            "payee_equals": {"type": "string"},
            "payee_regex": {"type": "string"},
            "notes_contains": {"type": "string"},
            "category_id": {"type": "integer", "description": "Filter when matching. 0 means uncategorized. Also the category to set when labeling by id."},
            "category_name": {"type": "string"},
            "clear_category": bool(),
            "status": {"type": "string"},
            "notes": {"type": "string"},
            "payee": {"type": "string"},
            "tag_ids": ids(),
            "additional_tag_ids": ids(),
            "min_amount": {"type": "number"},
            "max_amount": {"type": "number"},
            "manual_account_id": id(),
            "plaid_account_id": id(),
            "tag_id": id(),
            "include_pending": bool(),
            "only_uncategorized": {"type": "boolean", "description": "When matching without transaction_ids, limit to uncategorized transactions."},
            "dry_run": {"type": "boolean", "description": "Defaults to true."},
            "limit": {"type": "integer"}
        }), &[])),
        tool("apply_category_rules", "Apply the first matching payee or notes rule to transactions in a date range. only_uncategorized defaults to true. dry_run defaults to true.", obj(json!({
            "start_date": date(),
            "end_date": date(),
            "only_uncategorized": bool(),
            "dry_run": bool(),
            "limit": {"type": "integer"},
            "include_pending": bool(),
            "rules": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "payee_contains": {"type": "string"},
                        "payee_equals": {"type": "string"},
                        "payee_regex": {"type": "string"},
                        "notes_contains": {"type": "string"},
                        "min_amount": {"type": "number"},
                        "max_amount": {"type": "number"},
                        "category_id": id(),
                        "category_name": {"type": "string"},
                        "status": status(),
                        "tag_ids": ids(),
                        "additional_tag_ids": ids()
                    }
                }
            }
        }), &["start_date", "end_date", "rules"])),
        tool("suggest_categories", "Suggest categories for uncategorized transactions from the payee's recent history. Does not write anything.", obj(json!({
            "start_date": date(),
            "end_date": date(),
            "lookback_days": {"type": "integer", "description": "History window ending at end_date. Default 180."}
        }), &["end_date"])),
        tool("list_uncategorized", "Uncategorized transactions in a date range, including pending imports.", txn_filters(json!({}), &["start_date", "end_date"])),
        tool("list_unreviewed", "Transactions still waiting for review, including pending imports.", txn_filters(json!({}), &["start_date", "end_date"])),
        tool("delete_transactions", "Permanently delete transactions by id. Split or grouped transactions must be unsplit or ungrouped first. Requires confirm true.", obj(json!({
            "ids": ids(),
            "confirm": bool()
        }), &["ids", "confirm"])),
        tool("group_transactions", "Group existing transactions into one parent. The parent amount is the sum. At least two ids.", obj(json!({
            "ids": ids(),
            "date": date(),
            "payee": {"type": "string"},
            "category_id": id(),
            "category_name": {"type": "string"},
            "notes": {"type": "string"},
            "status": status(),
            "tag_ids": ids()
        }), &["ids", "date", "payee"])),
        tool("ungroup_transactions", "Delete a transaction group and restore the original transactions. Requires confirm true. id is the group parent.", obj(json!({
            "id": id(),
            "confirm": bool()
        }), &["id", "confirm"])),
        tool("split_transaction", "Split one transaction. children amounts must sum to the parent amount. Each child may set amount, payee, date, category_id, notes, and tag_ids.", obj(json!({
            "id": id(),
            "children": {"type": "array", "items": {"type": "object"}}
        }), &["id", "children"])),
        tool("unsplit_transaction", "Remove split children and restore the parent. id is the split parent. Requires confirm true.", obj(json!({
            "id": id(),
            "confirm": bool()
        }), &["id", "confirm"])),
        tool("list_tags", "List tags.", obj(json!({}), &[])),
        tool("create_tag", "Create a tag.", obj(json!({
            "name": {"type": "string"},
            "description": {"type": "string"},
            "text_color": {"type": "string"},
            "background_color": {"type": "string"},
            "archived": bool()
        }), &["name"])),
        tool("update_tag", "Update a tag.", obj(json!({
            "id": id(),
            "name": {"type": "string"},
            "description": {"type": ["string", "null"]},
            "text_color": {"type": "string"},
            "background_color": {"type": "string"},
            "archived": bool()
        }), &["id"])),
        tool("delete_tag", "Delete a tag. If transactions still use it, pass force true after the user agrees. Requires confirm true.", obj(json!({
            "id": id(),
            "confirm": bool(),
            "force": bool()
        }), &["id", "confirm"])),
        tool("list_manual_accounts", "List manually managed accounts and their balances.", obj(json!({}), &[])),
        tool("create_manual_account", "Create a manual account. type examples: cash, credit, investment, loan, vehicle, real estate, other.", obj(json!({
            "name": {"type": "string"},
            "type": {"type": "string"},
            "balance": {"type": ["string", "number"]},
            "subtype": {"type": "string"},
            "currency": {"type": "string"},
            "institution_name": {"type": "string"},
            "display_name": {"type": "string"},
            "balance_as_of": date(),
            "exclude_from_transactions": bool()
        }), &["name", "type", "balance"])),
        tool("update_manual_account", "Update a manual account, including its balance.", obj(json!({
            "id": id(),
            "name": {"type": "string"},
            "type": {"type": "string"},
            "subtype": {"type": "string"},
            "balance": {"type": ["string", "number"]},
            "currency": {"type": "string"},
            "institution_name": {"type": "string"},
            "display_name": {"type": "string"},
            "status": {"type": "string"},
            "balance_as_of": {"type": "string"},
            "closed_on": {"type": ["string", "null"]},
            "exclude_from_transactions": bool()
        }), &["id"])),
        tool("delete_manual_account", "Delete a manual account. Requires confirm true.", obj(json!({"id": id(), "confirm": bool()}), &["id", "confirm"])),
        tool("list_plaid_accounts", "List accounts synced through Plaid, including status such as relink or error.", obj(json!({}), &[])),
        tool("refresh_plaid_accounts", "Queue a Plaid refresh. Lunch Money allows this about once a minute and returns 425 when called too soon. Use sparingly.", obj(json!({}), &[])),
        tool("list_manual_crypto", "List manually tracked crypto balances.", obj(json!({}), &[])),
        tool("create_manual_crypto", "Create a manual crypto balance.", obj(json!({
            "name": {"type": "string"},
            "symbol": {"type": "string"},
            "balance": {"type": ["string", "number"]},
            "institution_name": {"type": "string"},
            "display_name": {"type": "string"}
        }), &["name", "symbol", "balance"])),
        tool("update_manual_crypto", "Update a manual crypto balance.", obj(json!({
            "id": id(),
            "name": {"type": "string"},
            "symbol": {"type": "string"},
            "balance": {"type": ["string", "number"]},
            "institution_name": {"type": "string"},
            "display_name": {"type": "string"}
        }), &["id"])),
        tool("delete_manual_crypto", "Delete a manual crypto balance. Requires confirm true.", obj(json!({"id": id(), "confirm": bool()}), &["id", "confirm"])),
        tool("list_synced_crypto", "List synced crypto accounts.", obj(json!({}), &[])),
        tool("refresh_synced_crypto", "Refresh balances for one synced crypto account.", obj(json!({"id": id()}), &["id"])),
        tool("get_balance_history", "Monthly balance history. Pass account_type (manual, plaid, crypto_manual, deleted) and account_id for one account. Months are YYYY-MM.", obj(json!({
            "account_type": {"type": "string"},
            "account_id": id(),
            "start_month": {"type": "string"},
            "end_month": {"type": "string"}
        }), &[])),
        tool("upsert_balance_history", "Write historical month-end balances. month is YYYY-MM and must be a past month. The current month cannot be written here.", obj(json!({
            "account_type": {"type": "string", "enum": ["manual", "plaid", "crypto_manual", "deleted"]},
            "account_id": id(),
            "balances": {"type": "array", "items": {"type": "object"}}
        }), &["account_type", "account_id", "balances"])),
        tool("list_recurring_items", "Recurring items, including which expected occurrences are missing in the date range.", obj(json!({
            "start_date": date(),
            "end_date": date(),
            "include_suggested": bool()
        }), &[])),
        tool("get_recurring_item", "One recurring item and its matches in an optional date range.", obj(json!({
            "id": id(),
            "start_date": date(),
            "end_date": date()
        }), &["id"])),
        tool("get_budget_settings", "Budget period settings. start_date on budget writes must be a valid period start.", obj(json!({}), &[])),
        tool("upsert_budget", "Create or update the budget for a category and period. start_date must be a valid period start from get_budget_settings.", obj(json!({
            "start_date": date(),
            "category_id": id(),
            "category_name": {"type": "string"},
            "amount": {"type": ["number", "string"]},
            "currency": {"type": "string"},
            "notes": {"type": "string"}
        }), &["start_date", "amount"])),
        tool("delete_budget", "Remove the budget for a category and period. Requires confirm true.", obj(json!({
            "category_id": id(),
            "start_date": date(),
            "confirm": bool()
        }), &["category_id", "start_date", "confirm"])),
        tool("lunchmoney_request", "Call any other Lunch Money v2 endpoint. path is a relative path such as /me/account/settings. The host is fixed to the Lunch Money API.", obj(json!({
            "method": {"type": "string", "enum": ["GET", "POST", "PUT", "DELETE"]},
            "path": {"type": "string"},
            "query": {"type": "object"},
            "body": {}
        }), &["path"])),
    ]
}

pub async fn call_tool<A: LunchMoneyApi>(api: &A, name: &str, args: &Value) -> ToolOutput {
    match name {
        "get_me" => handlers::get_me(api).await,
        "get_budget_summary" => handlers::get_budget_summary(api, args).await,
        "spending_report" => handlers::spending_report(api, args).await,
        "net_worth" => handlers::net_worth(api).await,
        "list_categories" => handlers::list_categories(api, args).await,
        "create_category" => handlers::create_category(api, args).await,
        "update_category" => handlers::update_category(api, args).await,
        "delete_category" => handlers::delete_category(api, args).await,
        "list_transactions" => handlers::list_transactions(api, args).await,
        "get_transaction" => handlers::get_transaction(api, args).await,
        "create_transactions" => handlers::create_transactions(api, args).await,
        "update_transaction" => handlers::update_transaction(api, args).await,
        "bulk_label_transactions" => handlers::bulk_label_transactions(api, args).await,
        "apply_category_rules" => handlers::apply_category_rules(api, args).await,
        "suggest_categories" => handlers::suggest_categories(api, args).await,
        "list_uncategorized" => handlers::list_uncategorized(api, args).await,
        "list_unreviewed" => handlers::list_unreviewed(api, args).await,
        "delete_transactions" => handlers::delete_transactions(api, args).await,
        "group_transactions" => handlers::group_transactions(api, args).await,
        "ungroup_transactions" => handlers::ungroup_transactions(api, args).await,
        "split_transaction" => handlers::split_transaction(api, args).await,
        "unsplit_transaction" => handlers::unsplit_transaction(api, args).await,
        "list_tags" => handlers::list_tags(api).await,
        "create_tag" => handlers::create_tag(api, args).await,
        "update_tag" => handlers::update_tag(api, args).await,
        "delete_tag" => handlers::delete_tag(api, args).await,
        "list_manual_accounts" => handlers::list_manual_accounts(api).await,
        "create_manual_account" => handlers::create_manual_account(api, args).await,
        "update_manual_account" => handlers::update_manual_account(api, args).await,
        "delete_manual_account" => handlers::delete_manual_account(api, args).await,
        "list_plaid_accounts" => handlers::list_plaid_accounts(api).await,
        "refresh_plaid_accounts" => handlers::refresh_plaid_accounts(api).await,
        "list_manual_crypto" => handlers::list_manual_crypto(api).await,
        "create_manual_crypto" => handlers::create_manual_crypto(api, args).await,
        "update_manual_crypto" => handlers::update_manual_crypto(api, args).await,
        "delete_manual_crypto" => handlers::delete_manual_crypto(api, args).await,
        "list_synced_crypto" => handlers::list_synced_crypto(api).await,
        "refresh_synced_crypto" => handlers::refresh_synced_crypto(api, args).await,
        "get_balance_history" => handlers::get_balance_history(api, args).await,
        "upsert_balance_history" => handlers::upsert_balance_history(api, args).await,
        "list_recurring_items" => handlers::list_recurring_items(api, args).await,
        "get_recurring_item" => handlers::get_recurring_item(api, args).await,
        "get_budget_settings" => handlers::get_budget_settings(api).await,
        "upsert_budget" => handlers::upsert_budget(api, args).await,
        "delete_budget" => handlers::delete_budget(api, args).await,
        "lunchmoney_request" => handlers::lunchmoney_request(api, args).await,
        _ => ToolOutput::err(format!("unknown tool {name}")),
    }
}

fn tool(name: &str, description: &str, schema: Value) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": schema
    })
}

fn obj(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false
    })
}

fn txn_filters(mut extra: Value, required: &[&str]) -> Value {
    let properties = extra.as_object_mut().expect("object");
    let base = json!({
        "start_date": date(),
        "end_date": date(),
        "category_id": {"type": "integer", "description": "0 returns only uncategorized transactions."},
        "tag_id": id(),
        "manual_account_id": id(),
        "plaid_account_id": id(),
        "recurring_id": id(),
        "status": {"type": "string", "enum": ["reviewed", "unreviewed", "delete_pending"]},
        "is_pending": bool(),
        "include_pending": bool(),
        "is_group_parent": bool(),
        "include_children": bool(),
        "payee_contains": {"type": "string"},
        "notes_contains": {"type": "string"},
        "min_amount": {"type": "number"},
        "max_amount": {"type": "number"},
        "limit": {"type": "integer"},
        "offset": {"type": "integer"},
        "fetch_all": bool(),
        "verbose": bool()
    });
    for (key, value) in base.as_object().unwrap().clone() {
        properties.entry(key).or_insert(value);
    }
    obj(extra, required)
}

fn date() -> Value {
    json!({"type": "string", "description": "YYYY-MM-DD"})
}

fn bool() -> Value {
    json!({"type": "boolean"})
}

fn id() -> Value {
    json!({"type": "integer"})
}

fn ids() -> Value {
    json!({"type": "array", "items": {"type": "integer"}})
}

fn status() -> Value {
    json!({"type": "string", "enum": ["reviewed", "unreviewed"]})
}
