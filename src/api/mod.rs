//! The complete route table and the shared JSON error helper. See `docs/api.md`.

pub mod authz;
pub mod download;
pub mod fs;
pub mod health;
pub mod info;
pub mod list;
pub mod livereload;
pub mod login;
pub mod meta;
pub mod search;
pub mod size;
pub mod subtitles;
pub mod thumb;
pub mod zip;

use std::io;

use axum::Router;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post, put};
use serde::Serialize;
use serde_json::json;

use crate::config::Config;
use crate::safe_path::PathError;
use crate::state::AppState;

/// Every route. With `--webdav`, `/dav` is the WebDAV mount; anything else not under
/// `/__serv/` falls through to [`crate::files::handle`]. Without the flag `/dav/...` is an
/// ordinary file path.
pub fn routes(config: &Config) -> Router<AppState> {
    let mut router = Router::new()
        .route("/__serv/api/info", get(info::handler))
        .route("/__serv/api/list", get(list::handler))
        .route("/__serv/api/search", get(search::handler))
        .route("/__serv/api/size", get(size::handler))
        .route("/__serv/api/meta", get(meta::handler))
        .route("/__serv/api/subtitles", get(subtitles::handler))
        .route("/__serv/api/zip/list", get(zip::list))
        .route("/__serv/zip/entry", get(zip::entry))
        .route("/__serv/thumb", get(thumb::handler))
        .route("/__serv/vtt", get(subtitles::vtt))
        .route(
            "/__serv/download",
            get(download::handler).post(download::post),
        )
        .route(
            "/__serv/api/fs/upload",
            put(fs::upload)
                .patch(fs::resume::patch)
                .head(fs::resume::head)
                .delete(fs::resume::delete),
        )
        .route("/__serv/api/fs/edit", put(fs::edit))
        .route("/__serv/api/fs/mkdir", post(fs::mkdir))
        .route("/__serv/api/fs/rename", post(fs::rename))
        .route("/__serv/api/fs/move", post(fs::mv::handler))
        .route("/__serv/api/fs/copy", post(fs::copy::handler))
        .route("/__serv/api/fs/delete", post(fs::delete))
        .route("/__serv/livereload", get(livereload::events))
        .route("/__serv/livereload.js", get(livereload::script))
        .route("/__serv/assets/{*file}", get(crate::ui::asset))
        .route(health::PATH, get(health::handler))
        .route("/__serv", any(login::handler))
        .route("/__serv/", any(unknown))
        .route("/__serv/{*rest}", any(unknown));
    if config.webdav {
        router = router
            .route("/dav", any(crate::dav::handle))
            .route("/dav/", any(crate::dav::handle))
            .route("/dav/{*rest}", any(crate::dav::handle));
    }
    router
        .method_not_allowed_fallback(method_not_allowed)
        .fallback(crate::files::handle)
}

/// The one JSON error shape: `{"error": code, "message": message}`.
pub fn error(status: StatusCode, code: &str, message: impl Into<String>) -> Response {
    let body = json!({ "error": code, "message": message.into() });
    let mut res = json_ok(&body);
    *res.status_mut() = status;
    res
}

/// The 507 answer when a folder holds more than `limit` entries (see `crate::dir_limit`).
pub(crate) fn too_many_entries(limit: usize) -> Response {
    error(
        StatusCode::INSUFFICIENT_STORAGE,
        "too_many_entries",
        format!("the folder has more than {limit} entries"),
    )
}

/// A 200 JSON response. Every serv JSON body goes through here: `<`, `>` and `&` inside
/// strings are written as `\u003c`, `\u003e` and `\u0026`, and `nosniff` is set, so a file
/// name like `<script>` can never be read as HTML. `Cache-Control: no-store` is set too, so a
/// listing is never stale after a write and a custom `--header 'Cache-Control: ...'` (which
/// only fills a gap) never reaches a JSON response.
pub fn json_ok<T: Serialize + ?Sized>(value: &T) -> Response {
    match json_vec(value, 256) {
        Ok(buf) => json_bytes(buf),
        Err(e) => serialization_failed(e),
    }
}

/// `value` as HTML-safe compact JSON, into a buffer of `capacity` bytes to start with.
pub(crate) fn json_vec<T: Serialize + ?Sized>(
    value: &T,
    capacity: usize,
) -> serde_json::Result<Vec<u8>> {
    let mut buf = Vec::with_capacity(capacity);
    json_into(&mut buf, value)?;
    Ok(buf)
}

/// Appends `value` as HTML-safe compact JSON to `buf`.
pub(crate) fn json_into<T: Serialize + ?Sized>(
    buf: &mut Vec<u8>,
    value: &T,
) -> serde_json::Result<()> {
    let mut ser = serde_json::Serializer::with_formatter(buf, HtmlSafe);
    value.serialize(&mut ser)
}

/// The 500 sent when a body can't be serialized.
pub(crate) fn serialization_failed(e: serde_json::Error) -> Response {
    tracing::warn!("could not serialize a JSON response: {e}");
    let buf = br#"{"error":"internal","message":"serialization failed"}"#.to_vec();
    let mut res = json_bytes(buf);
    *res.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
    res
}

/// A 200 response with an already-serialized JSON body and the JSON headers.
pub(crate) fn json_bytes(buf: Vec<u8>) -> Response {
    let mut res = buf.into_response();
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

/// The compact JSON formatter, with HTML-significant characters escaped inside strings.
struct HtmlSafe;

impl serde_json::ser::Formatter for HtmlSafe {
    fn write_string_fragment<W: ?Sized + io::Write>(
        &mut self,
        writer: &mut W,
        fragment: &str,
    ) -> io::Result<()> {
        let bytes = fragment.as_bytes();
        let mut start = 0;
        for (i, b) in bytes.iter().enumerate() {
            let escaped: &[u8] = match b {
                b'<' => b"\\u003c",
                b'>' => b"\\u003e",
                b'&' => b"\\u0026",
                _ => continue,
            };
            writer.write_all(&bytes[start..i])?;
            writer.write_all(escaped)?;
            start = i + 1;
        }
        writer.write_all(&bytes[start..])
    }
}

/// 501 for routes whose task hasn't landed yet.
pub fn not_implemented() -> Response {
    error(
        StatusCode::NOT_IMPLEMENTED,
        "not_implemented",
        "not implemented yet",
    )
}

/// Maps a [`PathError`] to its JSON error: 400 `bad_request`, 403 `forbidden`, 404 `not_found`.
pub fn path_error(e: PathError) -> Response {
    match e {
        PathError::BadRequest => error(StatusCode::BAD_REQUEST, "bad_request", "invalid path"),
        PathError::Forbidden => error(StatusCode::FORBIDDEN, "forbidden", "forbidden"),
        PathError::NotFound => error(StatusCode::NOT_FOUND, "not_found", "not found"),
    }
}

pub(crate) async fn unknown() -> Response {
    error(StatusCode::NOT_FOUND, "not_found", "unknown serv route")
}

async fn method_not_allowed() -> Response {
    error(
        StatusCode::METHOD_NOT_ALLOWED,
        "bad_request",
        "method not allowed",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_safe_json() {
        let v = json!({ "<k>": "a<script>&b</script>\"" });
        let mut buf = Vec::new();
        let mut ser = serde_json::Serializer::with_formatter(&mut buf, HtmlSafe);
        v.serialize(&mut ser).unwrap();
        let text = String::from_utf8(buf).unwrap();
        assert_eq!(
            text,
            r#"{"\u003ck\u003e":"a\u003cscript\u003e\u0026b\u003c/script\u003e\""}"#
        );
        let back: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(back, v);
    }
}
