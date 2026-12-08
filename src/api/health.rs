//! `GET /__serv/health`: the liveness probe.

use axum::http::header;
use axum::response::IntoResponse;

/// The route's path. The auth layer skips sign-in for exactly this path.
pub const PATH: &str = "/__serv/health";

/// 200 `ok`. `no-store` keeps a proxy from replaying a cached 200 after serv has died.
pub async fn handler() -> impl IntoResponse {
    ([(header::CACHE_CONTROL, "no-store")], "ok")
}
