//! Lunch Money MCP server.
//!
//! The same tool router runs in a native HTTP container and, with
//! `--no-default-features --features worker`, as a Cloudflare Worker.

pub mod api;
pub mod finance;
pub mod handlers;
pub mod mcp;
pub mod tools;

#[cfg(feature = "native")]
pub mod native;

#[cfg(feature = "worker")]
mod worker_entry;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const SERVER_NAME: &str = "lunch-money-mcp";
pub const DEFAULT_API_BASE: &str = "https://api.lunchmoney.dev/v2";
pub const USER_AGENT: &str = concat!("lunch-money-mcp/", env!("CARGO_PKG_VERSION"));
