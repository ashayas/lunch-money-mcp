use std::net::SocketAddr;
use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::http::{header::HOST, HeaderMap, StatusCode};
use axum::response::Response;
use axum::Router;
use http_body_util::BodyExt;
use serde_json::Value;

use crate::api::{build_url, execute_with_retry, LunchMoneyApi, LmRequest};
use crate::mcp::{handle_http, IncomingHttp, OutgoingHttp};
use crate::{DEFAULT_API_BASE, USER_AGENT};

#[derive(Clone)]
struct ReqwestLunchMoney {
    http: reqwest::Client,
    token: String,
    base: String,
}

impl LunchMoneyApi for ReqwestLunchMoney {
    fn call<'a>(
        &'a self,
        req: LmRequest,
    ) -> impl std::future::Future<Output = Result<Value, crate::api::ApiError>> + Send + 'a {
        async move {
            let method = req.method.clone();
            execute_with_retry(
                &method,
                || {
                    let req = req.clone();
                    async move { self.once(&req).await }
                },
                |seconds| async move {
                    tokio::time::sleep(Duration::from_secs(seconds)).await;
                },
            )
            .await
        }
    }
}

impl ReqwestLunchMoney {
    async fn once(
        &self,
        req: &LmRequest,
    ) -> Result<(u16, String, Option<u64>), crate::api::ApiError> {
        let url = build_url(&self.base, req)?;
        let method = reqwest::Method::from_bytes(req.method.as_bytes())
            .map_err(|err| crate::api::ApiError::Network(err.to_string()))?;
        let mut builder = self
            .http
            .request(method, &url)
            .bearer_auth(&self.token)
            .header("accept", "application/json")
            .header("user-agent", USER_AGENT);
        if let Some(body) = &req.body {
            builder = builder.json(body);
        }
        let response = builder
            .send()
            .await
            .map_err(|err| crate::api::ApiError::Network(err.to_string()))?;
        let status = response.status().as_u16();
        let retry_after = response
            .headers()
            .get("retry-after")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse().ok());
        let text = response
            .text()
            .await
            .map_err(|err| crate::api::ApiError::Network(err.to_string()))?;
        Ok((status, text, retry_after))
    }
}

#[derive(Clone)]
struct AppState {
    http: reqwest::Client,
    base: String,
    default_token: Option<String>,
    require_client_token: bool,
}

pub async fn serve() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "lunch_money_mcp=info,tower_http=info".into()),
        )
        .init();

    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(8080);
    let state = AppState {
        http: reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .connect_timeout(Duration::from_secs(15))
            .build()
            .expect("reqwest client"),
        base: std::env::var("LUNCH_MONEY_API_BASE_URL").unwrap_or_else(|_| DEFAULT_API_BASE.into()),
        default_token: std::env::var("LUNCH_MONEY_API_TOKEN")
            .ok()
            .and_then(|value| crate::api::clean_token(&value)),
        require_client_token: env_flag("REQUIRE_CLIENT_TOKEN"),
    };
    let app = Router::new().fallback(dispatch).with_state(state);
    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .unwrap_or_else(|err| panic!("bind {addr}: {err}"));
    tracing::info!("lunch-money-mcp listening on {addr}");
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .expect("server");
}

async fn dispatch(State(state): State<AppState>, request: axum::http::Request<Body>) -> Response {
    let method = request.method().to_string();
    let path = request.uri().path().to_string();
    let headers = header_pairs(request.headers());
    let body = request.into_body();
    let bytes = match body.collect().await {
        Ok(collected) => collected.to_bytes(),
        Err(_) => return text(StatusCode::BAD_REQUEST, "could not read body"),
    };
    if bytes.len() > 2 * 1024 * 1024 {
        return text(StatusCode::PAYLOAD_TOO_LARGE, "body exceeds 2 MB");
    }
    let outgoing = handle_http(
        IncomingHttp {
            method,
            path,
            headers,
            body: bytes.to_vec(),
            default_token: state.default_token.clone(),
            require_client_token: state.require_client_token,
        },
        |token| ReqwestLunchMoney {
            http: state.http.clone(),
            token,
            base: state.base.clone(),
        },
    )
    .await;
    to_response(outgoing)
}

fn header_pairs(headers: &HeaderMap) -> Vec<(String, String)> {
    headers
        .iter()
        .filter(|(name, _)| *name != HOST)
        .filter_map(|(name, value)| {
            value
                .to_str()
                .ok()
                .map(|text| (name.as_str().to_ascii_lowercase(), text.to_string()))
        })
        .collect()
}

fn to_response(outgoing: OutgoingHttp) -> Response {
    let mut builder = Response::builder().status(outgoing.status);
    for (name, value) in outgoing.headers {
        builder = builder.header(name, value);
    }
    builder.body(Body::from(outgoing.body)).unwrap_or_else(|_| {
        Response::builder()
            .status(StatusCode::INTERNAL_SERVER_ERROR)
            .body(Body::from("response build failed"))
            .expect("fallback response")
    })
}

fn text(status: StatusCode, message: &str) -> Response {
    Response::builder()
        .status(status)
        .header("content-type", "text/plain")
        .body(Body::from(message.to_string()))
        .expect("text response")
}

fn env_flag(name: &str) -> bool {
    matches!(
        std::env::var(name).ok().as_deref().map(str::trim),
        Some("1" | "true" | "TRUE" | "yes" | "on")
    )
}
