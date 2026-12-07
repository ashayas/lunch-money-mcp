use serde_json::{json, Value};

use crate::api::{clean_token, LunchMoneyApi};
use crate::tools::{call_tool, tool_specs};
use crate::{SERVER_NAME, VERSION};

const PROTOCOL_FALLBACK: &str = "2025-03-26";

pub struct IncomingHttp {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub default_token: Option<String>,
    pub require_client_token: bool,
}

pub struct OutgoingHttp {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

pub async fn handle_http<A, F>(incoming: IncomingHttp, make_api: F) -> OutgoingHttp
where
    A: LunchMoneyApi,
    F: Fn(String) -> A,
{
    let method = incoming.method.to_ascii_uppercase();
    let path = incoming.path.split('?').next().unwrap_or("/");
    if method == "OPTIONS" {
        return empty(204);
    }
    if method == "GET" && (path == "/health" || path == "/healthz") {
        return json_response(200, &json!({"ok": true, "name": SERVER_NAME, "version": VERSION}));
    }
    if method == "GET" && path == "/" {
        return json_response(200, &info_document());
    }
    if path != "/mcp" && path != "/mcp/" && !(method == "POST" && path == "/") {
        return json_response(
            404,
            &json!({"error": "not found", "mcp_endpoint": "/mcp"}),
        );
    }
    if method == "GET" {
        return json_response(
            405,
            &json!({
                "jsonrpc": "2.0",
                "id": null,
                "error": {
                    "code": -32000,
                    "message": "Stateless MCP endpoint. POST JSON-RPC messages to /mcp."
                }
            }),
        );
    }
    if method == "DELETE" {
        return empty(200);
    }
    if method != "POST" {
        return json_response(405, &json!({"error": "method not allowed"}));
    }

    let parsed: Value = match serde_json::from_slice(&incoming.body) {
        Ok(value) => value,
        Err(_) => {
            return json_response(
                400,
                &rpc_error(Value::Null, -32700, "Parse error"),
            );
        }
    };

    let token = resolve_token(
        &incoming.headers,
        incoming.default_token.as_deref(),
        incoming.require_client_token,
    );

    if let Some(batch) = parsed.as_array() {
        if batch.is_empty() {
            return json_response(400, &rpc_error(Value::Null, -32600, "Invalid request"));
        }
        let mut responses = Vec::new();
        for message in batch {
            if let Some(response) = handle_message(message, token.clone(), &make_api).await {
                responses.push(response);
            }
        }
        if responses.is_empty() {
            return empty(202);
        }
        return json_response(200, &Value::Array(responses));
    }

    match handle_message(&parsed, token, &make_api).await {
        Some(response) => json_response(200, &response),
        None => empty(202),
    }
}

async fn handle_message<A, F>(message: &Value, token: Option<String>, make_api: &F) -> Option<Value>
where
    A: LunchMoneyApi,
    F: Fn(String) -> A,
{
    let Some(object) = message.as_object() else {
        return Some(rpc_error(Value::Null, -32600, "Invalid request"));
    };
    let id = object.get("id").cloned().unwrap_or(Value::Null);
    let is_notification = !object.contains_key("id");
    let method = object.get("method").and_then(|v| v.as_str()).unwrap_or("");
    if method.is_empty() {
        return notification_or(is_notification, rpc_error(id, -32600, "Invalid request"));
    }

    let result = match method {
        "initialize" => Ok(initialize_result(object.get("params"))),
        "ping" => Ok(json!({})),
        "notifications/initialized" | "notifications/cancelled" | "notifications/progress" => {
            return None;
        }
        "logging/setLevel" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tool_specs()})),
        "resources/list" => Ok(json!({"resources": []})),
        "prompts/list" => Ok(json!({"prompts": []})),
        "tools/call" => {
            let params = object.get("params").cloned().unwrap_or_else(|| json!({}));
            let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if name.is_empty() {
                Err(rpc_error(id.clone(), -32602, "tools/call requires a tool name"))
            } else {
                let arguments = normalize_arguments(params.get("arguments"));
                let Some(token) = token else {
                    return notification_or(
                        is_notification,
                        rpc_result(
                            id,
                            tool_result(
                                true,
                                json!({"error": "Missing Lunch Money access token. Send Authorization: Bearer <token> or X-Lunch-Money-Token. For a private single-tenant server, set LUNCH_MONEY_API_TOKEN."}),
                            ),
                        ),
                    );
                };
                let api = make_api(token);
                let output = call_tool(&api, name, &arguments).await;
                Ok(tool_result(output.is_error, output.body))
            }
        }
        other if other.starts_with("notifications/") => return None,
        _ => Err(rpc_error(id.clone(), -32601, format!("Method not found: {method}"))),
    };

    let response = match result {
        Ok(value) => rpc_result(id, value),
        Err(error) => error,
    };
    notification_or(is_notification, response)
}

fn notification_or(is_notification: bool, response: Value) -> Option<Value> {
    if is_notification {
        None
    } else {
        Some(response)
    }
}

fn initialize_result(params: Option<&Value>) -> Value {
    let requested = params
        .and_then(|p| p.get("protocolVersion"))
        .and_then(|v| v.as_str())
        .unwrap_or(PROTOCOL_FALLBACK);
    let protocol = if requested.len() >= 10 && requested.as_bytes().get(4) == Some(&b'-') {
        requested
    } else {
        PROTOCOL_FALLBACK
    };
    json!({
        "protocolVersion": protocol,
        "capabilities": {
            "tools": { "listChanged": false }
        },
        "serverInfo": {
            "name": SERVER_NAME,
            "version": VERSION
        },
        "instructions": INSTRUCTIONS
    })
}

fn normalize_arguments(value: Option<&Value>) -> Value {
    match value {
        Some(Value::String(text)) => serde_json::from_str(text).unwrap_or_else(|_| json!({})),
        Some(Value::Object(_)) => value.cloned().unwrap_or_else(|| json!({})),
        _ => json!({}),
    }
}

fn tool_result(is_error: bool, body: Value) -> Value {
    let mut text = serde_json::to_string_pretty(&body).unwrap_or_else(|_| body.to_string());
    const MAX: usize = 120_000;
    if text.len() > MAX {
        text.truncate(MAX);
        text.push_str("\n…truncated. Narrow the date range or set a smaller limit.");
    }
    json!({
        "content": [{"type": "text", "text": text}],
        "isError": is_error
    })
}

fn rpc_result(id: Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn rpc_error(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {"code": code, "message": message.into()}
    })
}

pub fn resolve_token(
    headers: &[(String, String)],
    default_token: Option<&str>,
    require_client_token: bool,
) -> Option<String> {
    let client = headers.iter().find_map(|(name, value)| {
        let name = name.to_ascii_lowercase();
        if name == "authorization" || name == "x-lunch-money-token" || name == "x-api-key" {
            clean_token(value)
        } else {
            None
        }
    });
    if client.is_some() {
        return client;
    }
    if require_client_token {
        return None;
    }
    default_token.and_then(clean_token)
}

fn info_document() -> Value {
    json!({
        "name": SERVER_NAME,
        "version": VERSION,
        "mcp_endpoint": "/mcp",
        "protocol": "mcp-streamable-http",
        "auth": "Authorization: Bearer <lunch money access token> or X-Lunch-Money-Token",
        "docs": "https://github.com/ashayas/lunch-money-mcp",
        "api": "https://lunchmoney.dev/"
    })
}

fn json_response(status: u16, body: &Value) -> OutgoingHttp {
    let mut payload = serde_json::to_vec(body).unwrap_or_else(|_| b"{}".to_vec());
    payload.push(b'\n');
    let mut headers = cors_headers();
    headers.push(("content-type".into(), "application/json".into()));
    if status == 405 {
        headers.push(("allow".into(), "POST, DELETE, OPTIONS".into()));
    }
    OutgoingHttp {
        status,
        headers,
        body: payload,
    }
}

fn empty(status: u16) -> OutgoingHttp {
    OutgoingHttp {
        status,
        headers: cors_headers(),
        body: Vec::new(),
    }
}

fn cors_headers() -> Vec<(String, String)> {
    vec![
        ("access-control-allow-origin".into(), "*".into()),
        (
            "access-control-allow-methods".into(),
            "GET, POST, DELETE, OPTIONS".into(),
        ),
        (
            "access-control-allow-headers".into(),
            "Authorization, Content-Type, Accept, Mcp-Protocol-Version, Mcp-Session-Id, X-Lunch-Money-Token, X-Api-Key, Last-Event-ID".into(),
        ),
        (
            "access-control-expose-headers".into(),
            "Mcp-Session-Id, MCP-Protocol-Version".into(),
        ),
    ]
}

const INSTRUCTIONS: &str = "\
Lunch Money v2 tools. Amounts are positive for expenses (debits) and negative for income (credits). \
Dates are YYYY-MM-DD. Category id 0 means uncategorized. Do not invent ids: call list_categories, list_tags, or list accounts first. \
bulk_label_transactions and apply_category_rules default to dry_run true and change nothing until dry_run is false. \
Delete and ungroup tools require confirm true. Split and grouped transactions cannot be edited with update_transaction; unsplit or ungroup them first. \
Use spending_report for a period, list_uncategorized and suggest_categories to clean up imports, and refresh_plaid_accounts sparingly. \
lunchmoney_request can call any other v2 endpoint on api.lunchmoney.dev.";

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::*;
    use crate::api::{ApiError, LmRequest};

    struct Mock(Arc<dyn Fn(&LmRequest) -> Result<Value, ApiError> + Send + Sync>);

    impl LunchMoneyApi for Mock {
        fn call<'a>(
            &'a self,
            req: LmRequest,
        ) -> impl std::future::Future<Output = Result<Value, ApiError>> + Send + 'a {
            let result = (self.0)(&req);
            async move { result }
        }
    }

    fn post(body: Value, token: Option<&str>) -> IncomingHttp {
        let mut headers = Vec::new();
        if let Some(token) = token {
            headers.push(("authorization".into(), format!("Bearer {token}")));
        }
        IncomingHttp {
            method: "POST".into(),
            path: "/mcp".into(),
            headers,
            body: serde_json::to_vec(&body).unwrap(),
            default_token: None,
            require_client_token: true,
        }
    }

    async fn roundtrip(body: Value, token: Option<&str>) -> Value {
        let response = handle_http(post(body, token), |_token| {
            Mock(Arc::new(|req: &LmRequest| {
                if req.path == "/me" {
                    Ok(json!({"id": 1, "name": "Test", "budget_name": "Home"}))
                } else {
                    Err(ApiError::Network("unexpected".into()))
                }
            }))
        })
        .await;
        serde_json::from_slice(&response.body).unwrap()
    }

    #[tokio::test]
    async fn initialize_and_list_tools_need_no_token() {
        let init = roundtrip(
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}),
            None,
        )
        .await;
        assert_eq!(init["result"]["serverInfo"]["name"], "lunch-money-mcp");
        let tools = roundtrip(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}), None).await;
        let names: Vec<_> = tools["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|tool| tool["name"].as_str())
            .collect();
        assert!(names.contains(&"bulk_label_transactions"));
        assert!(names.contains(&"spending_report"));
        assert!(names.contains(&"lunchmoney_request"));
    }

    #[tokio::test]
    async fn tool_call_requires_a_client_token_when_configured() {
        let response = roundtrip(
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"get_me","arguments":{}}}),
            None,
        )
        .await;
        assert_eq!(response["result"]["isError"], true);
    }

    #[tokio::test]
    async fn tool_call_uses_the_request_token() {
        let response = roundtrip(
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"get_me"}}),
            Some("token-from-client"),
        )
        .await;
        assert_eq!(response["result"]["isError"], false);
        assert!(response["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Home"));
    }

    #[test]
    fn env_token_is_ignored_when_a_client_token_is_required() {
        assert!(resolve_token(&[], Some("server-token"), true).is_none());
        assert_eq!(
            resolve_token(
                &[("x-lunch-money-token".into(), "client".into())],
                Some("server-token"),
                true
            )
            .as_deref(),
            Some("client")
        );
        assert_eq!(
            resolve_token(&[], Some("server-token"), false).as_deref(),
            Some("server-token")
        );
    }
}
