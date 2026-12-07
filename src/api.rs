use std::future::Future;

use serde_json::Value;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ApiError {
    #[error("{0}")]
    BadPath(String),
    #[error("lunch money request failed: {0}")]
    Network(String),
    #[error("lunch money returned HTTP {status}")]
    Status { status: u16, body: Value },
}

#[derive(Clone, Debug)]
pub struct LmRequest {
    pub method: String,
    pub path: String,
    pub query: Vec<(String, String)>,
    pub body: Option<Value>,
}

impl LmRequest {
    pub fn get(path: &str, query: Vec<(String, String)>) -> Self {
        Self {
            method: "GET".into(),
            path: path.into(),
            query,
            body: None,
        }
    }

    pub fn write(method: &str, path: &str, body: Option<Value>) -> Self {
        Self {
            method: method.into(),
            path: path.into(),
            query: Vec::new(),
            body,
        }
    }
}

/// Lunch Money HTTP client. The `Send` bound is required by the native
/// server and omitted on the Worker target, whose futures are not `Send`.
#[cfg(not(feature = "worker"))]
pub trait LunchMoneyApi: Send + Sync {
    fn call<'a>(
        &'a self,
        req: LmRequest,
    ) -> impl Future<Output = Result<Value, ApiError>> + Send + 'a;
}

#[cfg(feature = "worker")]
pub trait LunchMoneyApi {
    fn call<'a>(&'a self, req: LmRequest) -> impl Future<Output = Result<Value, ApiError>> + 'a;
}

const PREFIXES: &[&str] = &[
    "/me",
    "/summary",
    "/categories",
    "/cryptocurrencies",
    "/crypto",
    "/balance_history",
    "/manual_accounts",
    "/plaid_accounts",
    "/transactions",
    "/tags",
    "/recurring_items",
    "/budgets",
];

pub fn normalize_path(raw: &str) -> Result<String, ApiError> {
    let mut path = raw.trim();
    for prefix in [
        "https://api.lunchmoney.dev/v2",
        "https://mock.lunchmoney.dev/v2",
        "http://api.lunchmoney.dev/v2",
    ] {
        if let Some(rest) = path.strip_prefix(prefix) {
            path = rest;
            break;
        }
    }
    path = path.split(['?', '#']).next().unwrap_or(path);
    if path.is_empty() {
        path = "/";
    }
    let path = if let Some(stripped) = path.strip_prefix('/') {
        format!("/{stripped}")
    } else {
        format!("/{path}")
    };
    if path.contains("..") || path.contains('\\') || path.contains("//") {
        return Err(ApiError::BadPath(
            "path must stay inside the Lunch Money v2 API".into(),
        ));
    }
    if !path
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '.'))
    {
        return Err(ApiError::BadPath(
            "path contains characters that are not allowed".into(),
        ));
    }
    let allowed = PREFIXES.iter().any(|prefix| {
        path == *prefix || path.starts_with(&format!("{prefix}/"))
    });
    if !allowed {
        return Err(ApiError::BadPath(format!(
            "{path} is not a Lunch Money v2 endpoint"
        )));
    }
    Ok(path)
}

pub fn build_url(base: &str, req: &LmRequest) -> Result<String, ApiError> {
    let path = normalize_path(&req.path)?;
    let mut url = format!("{}{path}", base.trim_end_matches('/'));
    if !req.query.is_empty() {
        url.push('?');
        url.push_str(&encode_query(&req.query));
    }
    Ok(url)
}

pub fn encode_query(query: &[(String, String)]) -> String {
    query
        .iter()
        .map(|(k, v)| format!("{}={}", encode_component(k), encode_component(v)))
        .collect::<Vec<_>>()
        .join("&")
}

fn encode_component(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

pub fn clean_token(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches('"').trim();
    let stripped = trimmed
        .strip_prefix("Bearer ")
        .or_else(|| trimmed.strip_prefix("bearer "))
        .unwrap_or(trimmed)
        .trim();
    if stripped.is_empty() {
        None
    } else {
        Some(stripped.to_string())
    }
}

pub fn parse_api_result(status: u16, text: &str) -> Result<Value, ApiError> {
    if (200..300).contains(&status) && text.trim().is_empty() {
        return Ok(Value::Null);
    }
    let body = if text.trim().is_empty() {
        Value::Null
    } else {
        serde_json::from_str(text).unwrap_or_else(|_| serde_json::json!({ "raw": text }))
    };
    if (200..300).contains(&status) {
        Ok(body)
    } else {
        Err(ApiError::Status { status, body })
    }
}

pub fn retryable(method: &str, status: u16) -> bool {
    status == 429 || (method.eq_ignore_ascii_case("GET") && matches!(status, 502 | 503 | 504))
}

pub async fn execute_with_retry<F, Fut, S, SleepFut>(
    method: &str,
    mut call: F,
    mut sleep: S,
) -> Result<Value, ApiError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<(u16, String, Option<u64>), ApiError>>,
    S: FnMut(u64) -> SleepFut,
    SleepFut: Future<Output = ()>,
{
    let (status, text, retry_after) = call().await?;
    if retryable(method, status) {
        let seconds = retry_after.unwrap_or(1).clamp(1, 20);
        sleep(seconds).await;
        let (status, text, _) = call().await?;
        return parse_api_result(status, &text);
    }
    parse_api_result(status, &text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_paths_outside_the_api() {
        assert!(normalize_path("/me").is_ok());
        assert!(normalize_path("/transactions/group/12").is_ok());
        assert!(normalize_path("https://api.lunchmoney.dev/v2/categories").is_ok());
        assert!(normalize_path("https://evil.example/me").is_err());
        assert!(normalize_path("/transactions/../me").is_err());
        assert!(normalize_path("//api.lunchmoney.dev/v2/me").is_err());
        assert!(normalize_path("/admin").is_err());
    }

    #[test]
    fn strips_bearer_prefix() {
        assert_eq!(clean_token("  Bearer abc ").as_deref(), Some("abc"));
        assert_eq!(clean_token("").as_deref(), None);
    }
}
