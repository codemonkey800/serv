//! Read-only WebDAV at `/dav/`, behind `--webdav`: OPTIONS, PROPFIND, GET and HEAD. Every
//! other method is a 405.
//!
//! The raw, still percent-encoded URI path goes to [`safe_path::resolve`], never axum's
//! decoded `Path` extractor, so the rules for dotfiles and symlinks are the file server's.

use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use percent_encoding::percent_decode_str;

use crate::prefix::PathPrefix;
use crate::safe_path;
use crate::state::AppState;

pub mod propfind;
pub mod xml;

/// The methods a WebDAV client may use here.
const ALLOW: &str = "OPTIONS, GET, HEAD, PROPFIND";

/// True for `/dav` and anything under `/dav/`. Case-sensitive, on the raw path.
pub fn is_dav_path(path: &str) -> bool {
    path == "/dav" || path.starts_with("/dav/")
}

/// True for names macOS probes for and must never see or list.
pub fn is_probe_name(name: &str) -> bool {
    name.starts_with("._")
        || name.starts_with(".metadata_never_index")
        || matches!(
            name,
            ".DS_Store"
                | ".localized"
                | ".Spotlight-V100"
                | ".Trashes"
                | ".fseventsd"
                | ".TemporaryItems"
        )
}

/// The one handler behind `/dav`, `/dav/` and `/dav/{*rest}`.
pub async fn handle(State(s): State<AppState>, req: Request) -> Response {
    let method = req.method().clone();
    if method == Method::OPTIONS {
        return options();
    }
    let propfind = method.as_str() == "PROPFIND";
    let get = method == Method::GET || method == Method::HEAD;
    if !propfind && !get {
        return method_not_allowed();
    }

    if propfind {
        return propfind::handle(&s, req).await;
    }
    let resolved = match resolve_request(&s, req.uri().path()).await {
        Ok(r) => r,
        Err(res) => return res,
    };
    if resolved.is_dir() {
        return redirect_to_ui(&s.config.path_prefix, &resolved.rel);
    }
    let head = method == Method::HEAD;
    let headers: &HeaderMap = req.headers();
    let caller = crate::access::Caller::of(req.extensions());
    crate::files::serve_raw(&s, head, headers, resolved, &caller).await
}

/// The probe filter, then [`safe_path::resolve`] on the part of `raw` after `/dav`. The error
/// is the response to send.
async fn resolve_request(s: &AppState, raw: &str) -> Result<safe_path::Resolved, Response> {
    let rest = raw.strip_prefix("/dav").unwrap_or(raw);
    if has_probe_segment(rest) {
        return Err(StatusCode::NOT_FOUND.into_response());
    }
    let rest = if rest.is_empty() { "/" } else { rest }.to_owned();
    let root = s.root.clone();
    let opts = s.resolve_opts();
    match tokio::task::spawn_blocking(move || safe_path::resolve(&root, &rest, &opts)).await {
        Ok(Ok(r)) => Ok(r),
        Ok(Err(e)) => Err(crate::api::path_error(e)),
        Err(_) => Err(crate::api::path_error(safe_path::PathError::NotFound)),
    }
}

/// 200 with the WebDAV headers, for any path under `/dav`. The filesystem is not touched.
fn options() -> Response {
    let mut res = StatusCode::OK.into_response();
    let h = res.headers_mut();
    h.insert("dav", HeaderValue::from_static("1"));
    h.insert(header::ALLOW, HeaderValue::from_static(ALLOW));
    h.insert("ms-author-via", HeaderValue::from_static("DAV"));
    h.insert(header::CONTENT_LENGTH, HeaderValue::from_static("0"));
    res
}

/// 405 for every method this mount doesn't serve. The request body is never read, and
/// `--write` has no say: nothing here reaches the write routes or the proxy.
fn method_not_allowed() -> Response {
    let mut res = crate::api::error(
        StatusCode::METHOD_NOT_ALLOWED,
        "bad_request",
        "method not allowed",
    );
    res.headers_mut()
        .insert(header::ALLOW, HeaderValue::from_static(ALLOW));
    res
}

/// True when any segment of the percent-encoded `path` is a macOS probe name.
fn has_probe_segment(path: &str) -> bool {
    percent_decode_str(path)
        .decode_utf8_lossy()
        .split('/')
        .any(is_probe_name)
}

/// 302 to the same folder in the web UI, under the path prefix. `rel` is the decoded
/// root-relative path.
fn redirect_to_ui(prefix: &PathPrefix, rel: &str) -> Response {
    let mut path = String::from("/");
    for seg in rel.split('/').filter(|s| !s.is_empty()) {
        path.push_str(&xml::encode_segment(seg));
        path.push('/');
    }
    let location = prefix.join(&path);
    let mut res = StatusCode::FOUND.into_response();
    if let Ok(v) = HeaderValue::from_str(&location) {
        res.headers_mut().insert(header::LOCATION, v);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dav_paths() {
        assert!(is_dav_path("/dav"));
        assert!(is_dav_path("/dav/"));
        assert!(is_dav_path("/dav/a/b"));
        assert!(!is_dav_path("/davx"));
        assert!(!is_dav_path("/DAV/a"));
        assert!(!is_dav_path("/x/dav"));
    }

    #[test]
    fn probe_names() {
        for n in [
            ".DS_Store",
            "._a.txt",
            "._",
            ".metadata_never_index",
            ".metadata_never_index_unless_rootfs",
            ".localized",
            ".Spotlight-V100",
            ".Trashes",
            ".fseventsd",
            ".TemporaryItems",
        ] {
            assert!(is_probe_name(n), "{n}");
        }
        for n in [".env", "DS_Store", ".ds_store", "a._b", ".Trashes2", ""] {
            assert!(!is_probe_name(n), "{n}");
        }
    }

    #[test]
    fn probe_segments_are_decoded() {
        assert!(has_probe_segment("/a/%2EDS_Store/b"));
        assert!(has_probe_segment("/._x"));
        assert!(!has_probe_segment("/a/b.txt"));
    }
}
