//! `GET /__serv/api/zip/list` and `GET /__serv/zip/entry`.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::json;

use super::authz::{self, Asker};
use crate::archive::{self, ArchiveError, ZipIndex};
use crate::files::{mime, set_media_cache_control};
use crate::safe_path::Resolved;
use crate::state::AppState;

pub async fn list(State(s): State<AppState>, req: Request) -> Response {
    let query = req.uri().query().unwrap_or("");
    let prefix = match raw_param(query, "prefix").map(decode).transpose() {
        Ok(p) => archive::normalize_prefix(p.as_deref().unwrap_or("")),
        Err(r) => return r,
    };
    let index = match open(&s, &Asker::of(&req), query).await {
        Ok((i, _)) => i,
        Err(r) => return r,
    };
    let Some(entries) = index.list(&prefix) else {
        return super::error(
            StatusCode::NOT_FOUND,
            "not_found",
            "no such folder in the archive",
        );
    };
    super::json_ok(&json!({ "prefix": prefix, "entries": entries }))
}

pub async fn entry(State(s): State<AppState>, req: Request) -> Response {
    let query = req.uri().query().unwrap_or("");
    let name = match raw_param(query, "entry").map(decode) {
        Some(Ok(n)) if !n.is_empty() => n,
        Some(Err(r)) => return r,
        _ => return super::error(StatusCode::BAD_REQUEST, "bad_request", "entry is required"),
    };
    let (index, zip) = match open(&s, &Asker::of(&req), query).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let display = archive::sanitize(&name)
        .and_then(|(segs, _)| segs.last().cloned())
        .unwrap_or_default();
    let content_type = content_type_for(&s, &display).await;
    let Ok(permit) = s.archive_streams.clone().try_acquire_owned() else {
        return super::download::busy();
    };
    let permit = Arc::new(permit);
    let (size, mut rx) = match index.stream_entry(name, permit.clone()).await {
        Ok(v) => v,
        Err(e) => return archive_error(&e),
    };
    let stream = futures_util::stream::poll_fn(move |cx| {
        let _permit = &permit;
        rx.poll_recv(cx)
    });
    let mut res = Body::from_stream(stream).into_response();
    // A zip planted where a limited caller can upload could hold a page: the zip's rule decides.
    let sandbox = authz::sandbox_file(&s, &zip, &content_type);
    let h = res.headers_mut();
    if sandbox {
        authz::add_sandbox(h);
    }
    if let Ok(v) = HeaderValue::from_str(&content_type) {
        h.insert(header::CONTENT_TYPE, v);
    }
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(size));
    h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("none"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    set_media_cache_control(&s, h);
    res
}

/// Resolves `path` through the read check and opens its parsed index from the cache. The zip's
/// own resolution comes back too, for the rule that applies to its entries.
async fn open(
    s: &AppState,
    asker: &Asker,
    query: &str,
) -> Result<(Arc<ZipIndex>, Resolved), Response> {
    let resolved = resolve_param(s, asker, query).await?;
    if resolved.is_dir() {
        return Err(super::error(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "path must be a zip file",
        ));
    }
    match s.zip.open(&resolved.fs_path).await {
        Ok(index) => Ok((index, resolved)),
        Err(e) => Err(archive_error(&e)),
    }
}

/// Resolves the still percent-encoded `path` param (form `+` as `%20`). `safe_path` decodes
/// it exactly once. The caller must be able to read the path, as asked and where it really is.
pub(super) async fn resolve_param(
    s: &AppState,
    asker: &Asker,
    query: &str,
) -> Result<Resolved, Response> {
    let Some(path) = raw_param(query, "path").map(super::search::raw_path) else {
        return Err(super::error(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "path is required",
        ));
    };
    authz::resolve_read(s, asker, &path)
        .await
        .map_err(authz::ReadError::into_response)
}

fn archive_error(e: &ArchiveError) -> Response {
    match e {
        ArchiveError::NotFound => super::error(StatusCode::NOT_FOUND, "not_found", e.to_string()),
        ArchiveError::Io(io) if io.kind() == std::io::ErrorKind::NotFound => {
            super::error(StatusCode::NOT_FOUND, "not_found", "not found")
        }
        _ => super::error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported",
            e.to_string(),
        ),
    }
}

/// The first `name=` value in a raw query string, not decoded.
pub(super) fn raw_param<'a>(query: &'a str, name: &str) -> Option<&'a str> {
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        (k == name).then_some(v)
    })
}

/// Fully decodes a form value: `+` is a space.
fn decode(v: &str) -> Result<String, Response> {
    super::search::decode_value(v)
        .ok_or_else(|| super::error(StatusCode::BAD_REQUEST, "bad_request", "invalid encoding"))
}

async fn content_type_for(s: &AppState, name: &str) -> String {
    let overrides = match &s.config.mimetypes {
        Some(p) => {
            let p = p.clone();
            tokio::task::spawn_blocking(move || mime::load_overrides(&p))
                .await
                .ok()
        }
        None => None,
    };
    mime::content_type(name, overrides.as_deref())
}
