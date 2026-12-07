use std::future::Future;

use serde_json::Value;
use worker::wasm_bindgen;
use worker::{Delay, Env, Fetch, Headers, Method, Request, RequestInit, Response};

use crate::api::{build_url, execute_with_retry, ApiError, LmRequest, LunchMoneyApi};
use crate::mcp::{handle_http, IncomingHttp};
use crate::{DEFAULT_API_BASE, USER_AGENT};

struct WorkerLunchMoney {
    token: String,
    base: String,
}

impl LunchMoneyApi for WorkerLunchMoney {
    fn call<'a>(
        &'a self,
        req: LmRequest,
    ) -> impl Future<Output = std::result::Result<Value, ApiError>> + 'a {
        async move {
            let method = req.method.clone();
            execute_with_retry(
                &method,
                || {
                    let req = req.clone();
                    async move { self.once(&req).await }
                },
                |seconds| async move {
                    Delay::from(std::time::Duration::from_secs(seconds)).await;
                },
            )
            .await
        }
    }
}

impl WorkerLunchMoney {
    async fn once(
        &self,
        req: &LmRequest,
    ) -> std::result::Result<(u16, String, Option<u64>), ApiError> {
        let url = build_url(&self.base, req)?;
        let mut headers = Headers::new();
        headers
            .set("Authorization", &format!("Bearer {}", self.token))
            .map_err(|err| ApiError::Network(err.to_string()))?;
        headers
            .set("Accept", "application/json")
            .map_err(|err| ApiError::Network(err.to_string()))?;
        headers
            .set("User-Agent", USER_AGENT)
            .map_err(|err| ApiError::Network(err.to_string()))?;
        let mut init = RequestInit::new();
        init.with_method(match req.method.as_str() {
            "POST" => Method::Post,
            "PUT" => Method::Put,
            "DELETE" => Method::Delete,
            _ => Method::Get,
        });
        if let Some(body) = &req.body {
            headers
                .set("Content-Type", "application/json")
                .map_err(|err| ApiError::Network(err.to_string()))?;
            let text =
                serde_json::to_string(body).map_err(|err| ApiError::Network(err.to_string()))?;
            init.with_body(Some(wasm_bindgen::JsValue::from_str(&text)));
        }
        init.with_headers(headers);
        let http_request = Request::new_with_init(&url, &init)
            .map_err(|err| ApiError::Network(err.to_string()))?;
        let mut response = Fetch::Request(http_request)
            .send()
            .await
            .map_err(|err| ApiError::Network(err.to_string()))?;
        let status = response.status_code();
        let retry_after = response
            .headers()
            .get("retry-after")
            .ok()
            .flatten()
            .and_then(|value| value.parse().ok());
        let text = response
            .text()
            .await
            .map_err(|err| ApiError::Network(err.to_string()))?;
        Ok((status, text, retry_after))
    }
}

fn http_method(method: Method) -> String {
    match method {
        Method::Post => "POST",
        Method::Put => "PUT",
        Method::Delete => "DELETE",
        Method::Options => "OPTIONS",
        Method::Head => "HEAD",
        Method::Patch => "PATCH",
        _ => "GET",
    }
    .to_string()
}

#[worker::event(fetch)]
async fn fetch(mut req: Request, env: Env, _ctx: worker::Context) -> worker::Result<Response> {
    let method = http_method(req.method());
    let path = req.path();
    let mut headers = Vec::new();
    for name in [
        "authorization",
        "x-lunch-money-token",
        "x-api-key",
        "content-type",
        "accept",
        "mcp-protocol-version",
    ] {
        if let Ok(Some(value)) = req.headers().get(name) {
            headers.push((name.to_string(), value));
        }
    }
    let body = req.bytes().await.unwrap_or_default();
    let default_token = env
        .secret("LUNCH_MONEY_API_TOKEN")
        .ok()
        .map(|secret| secret.to_string())
        .or_else(|| env.var("LUNCH_MONEY_API_TOKEN").ok().map(|var| var.to_string()));
    let require_client_token = env
        .var("REQUIRE_CLIENT_TOKEN")
        .ok()
        .map(|var| var.to_string())
        .as_deref()
        == Some("true");
    let base = env
        .var("LUNCH_MONEY_API_BASE_URL")
        .ok()
        .map(|var| var.to_string())
        .unwrap_or_else(|| DEFAULT_API_BASE.to_string());
    let outgoing = handle_http(
        IncomingHttp {
            method,
            path,
            headers,
            body,
            default_token,
            require_client_token,
        },
        |token| WorkerLunchMoney {
            token,
            base: base.clone(),
        },
    )
    .await;
    let mut response = Response::from_bytes(outgoing.body)?.with_status(outgoing.status);
    for (name, value) in outgoing.headers {
        response.headers_mut().set(&name, &value)?;
    }
    Ok(response)
}
