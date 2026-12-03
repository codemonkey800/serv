//! The embedded web UI: the SPA shell and its assets.
//!
//! `build.rs` builds `web/` into `web/dist`, which is embedded here. Vite writes hashed files
//! under `immutable/`, so those are cached forever. Everything else, such as `index.html` and
//! files copied from `web/public/`, is served `no-cache`.

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, ETAG, IF_NONE_MATCH,
    X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use rust_embed::RustEmbed;

use crate::state::AppState;

#[derive(RustEmbed)]
#[folder = "web/dist"]
struct Dist;

/// The Content-Security-Policy sent with the shell. No inline scripts: anything that must run
/// before first paint is an external file in `web/public/`. `frame-ancestors` stops another
/// site from framing the UI to click its write buttons.
pub const CSP: &str = "default-src 'self'; \
    img-src * data: blob:; \
    media-src 'self' blob:; \
    style-src 'self' 'unsafe-inline'; \
    script-src 'self' 'wasm-unsafe-eval'; \
    worker-src 'self' blob:; \
    font-src 'self' blob: data:; \
    frame-src 'self'; \
    frame-ancestors 'self'";

const IMMUTABLE: &str = "public, max-age=31536000, immutable";
const NO_CACHE: &str = "no-cache";

/// The SPA `index.html`.
pub fn shell(_s: &AppState) -> Response {
    let Some(file) = Dist::get("index.html") else {
        return crate::api::error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "the UI shell is missing from this build",
        );
    };
    (
        [
            (
                CONTENT_TYPE,
                HeaderValue::from_static("text/html; charset=utf-8"),
            ),
            (CACHE_CONTROL, HeaderValue::from_static(NO_CACHE)),
            (CONTENT_SECURITY_POLICY, HeaderValue::from_static(CSP)),
            (X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
        ],
        Body::from(file.data.into_owned()),
    )
        .into_response()
}

/// `GET /__serv/assets/*file`.
///
/// Lookups go to the embedded table, never the filesystem, so the request path needs no
/// `safe_path` resolution: a name that isn't in the table is a 404.
pub async fn asset(
    State(_s): State<AppState>,
    Path(file): Path<String>,
    headers: HeaderMap,
) -> Response {
    let name = file.trim_start_matches('/');
    let Some(entry) = Dist::get(name) else {
        return crate::api::error(StatusCode::NOT_FOUND, "not_found", "unknown asset");
    };

    let etag = etag_for(&entry.metadata.sha256_hash());
    let cache = if is_hashed(name) { IMMUTABLE } else { NO_CACHE };
    let mut out = HeaderMap::new();
    out.insert(CACHE_CONTROL, HeaderValue::from_static(cache));
    out.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    if let Ok(v) = HeaderValue::from_str(&etag) {
        out.insert(ETAG, v);
    }

    if matches_etag(&headers, &etag) {
        return (StatusCode::NOT_MODIFIED, out).into_response();
    }

    if let Ok(v) = HeaderValue::from_str(&content_type(name)) {
        out.insert(CONTENT_TYPE, v);
    }
    (out, Body::from(entry.data.into_owned())).into_response()
}

/// Whether `name` is a content-hashed Vite output, which never changes under the same name.
pub fn is_hashed(name: &str) -> bool {
    name.starts_with("immutable/")
}

fn content_type(name: &str) -> String {
    let mime = mime_guess::from_path(name).first_or_octet_stream();
    let textual = mime.type_() == mime_guess::mime::TEXT
        || matches!(
            mime.essence_str(),
            "application/javascript" | "application/json" | "image/svg+xml"
        );
    if textual && mime.get_param(mime_guess::mime::CHARSET).is_none() {
        format!("{}; charset=utf-8", mime.essence_str())
    } else {
        mime.to_string()
    }
}

fn etag_for(hash: &[u8; 32]) -> String {
    let hex: String = hash[..16].iter().map(|b| format!("{b:02x}")).collect();
    format!("\"{hex}\"")
}

fn matches_etag(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get_all(IF_NONE_MATCH)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(|t| t.trim().trim_start_matches("W/"))
        .any(|t| t == "*" || t == etag)
}
