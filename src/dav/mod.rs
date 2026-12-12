//! WebDAV at `/dav/`, behind `--webdav`: OPTIONS, PROPFIND, GET and HEAD for everyone, and the
//! write verbs (`PUT`, `MKCOL`, `DELETE`, `MOVE`, `COPY`, `LOCK`, `UNLOCK`, `PROPPATCH`) for a
//! signed-in caller who holds a write permission somewhere (see [`door::is_open`]). For every
//! other caller those verbs are a 405, exactly as on a read-only mount, and so is every other
//! method.
//!
//! One module per write verb, each with `pub async fn handle(&AppState, Request) -> Response`;
//! [`door`] holds what they share.
//!
//! The raw, still percent-encoded URI path goes to [`safe_path::resolve`], never axum's
//! decoded `Path` extractor, so the rules for dotfiles and symlinks are the file server's.

use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use percent_encoding::percent_decode_str;

use crate::api::authz::{self, Asker};
use crate::prefix::PathPrefix;
use crate::safe_path;
use crate::state::AppState;

pub mod copy;
pub mod delete;
pub mod door;
pub mod ifheader;
pub mod lock;
pub mod locks;
pub mod mkcol;
pub mod mv;
pub mod propfind;
pub mod proppatch;
pub mod put;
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
        return write_verb(&s, req).await;
    }

    if propfind {
        return propfind::handle(&s, req).await;
    }
    let asker = Asker::of(&req);
    let resolved = match resolve_request(&s, &asker, req.uri().path()).await {
        Ok(r) => r,
        Err(res) => return res,
    };
    if resolved.is_dir() {
        return redirect_to_ui(&s.config.path_prefix, &resolved.rel);
    }
    let head = method == Method::HEAD;
    let headers: &HeaderMap = req.headers();
    crate::files::serve_raw(&s, head, headers, resolved, &asker.caller).await
}

/// A method other than the read ones: a write verb for a caller the door is open to, else the
/// 405 of a read-only mount.
async fn write_verb(s: &AppState, req: Request) -> Response {
    let method = req.method().clone();
    let verb = match method.as_str() {
        "PUT" | "MKCOL" | "DELETE" | "MOVE" | "COPY" | "LOCK" | "UNLOCK" | "PROPPATCH" => {
            method.as_str()
        }
        _ => return method_not_allowed(),
    };
    if !door::is_open(s, &Asker::of(&req).caller) {
        return method_not_allowed();
    }
    match verb {
        "PUT" => put::handle(s, req).await,
        "MKCOL" => mkcol::handle(s, req).await,
        "DELETE" => delete::handle(s, req).await,
        "MOVE" => mv::handle(s, req).await,
        "COPY" => copy::handle(s, req).await,
        "LOCK" | "UNLOCK" => lock::handle(s, req).await,
        _ => proppatch::handle(s, req).await,
    }
}

/// The probe filter, then the read check ([`authz::resolve_read`]) on the part of `raw` after
/// `/dav`. The error is the response to send.
pub(crate) async fn resolve_request(
    s: &AppState,
    asker: &Asker,
    raw: &str,
) -> Result<safe_path::Resolved, Response> {
    let rest = raw.strip_prefix("/dav").unwrap_or(raw);
    if has_probe_segment(rest) {
        return Err(StatusCode::NOT_FOUND.into_response());
    }
    let rest = if rest.is_empty() { "/" } else { rest };
    authz::resolve_read(s, asker, rest)
        .await
        .map_err(authz::ReadError::into_response)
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
pub(crate) fn method_not_allowed() -> Response {
    let mut res = crate::api::error(
        StatusCode::METHOD_NOT_ALLOWED,
        "bad_request",
        "method not allowed",
    );
    res.headers_mut()
        .insert(header::ALLOW, HeaderValue::from_static(ALLOW));
    res
}

/// The 405 of [`method_not_allowed`] with its own message (`MKCOL` on a name that exists).
pub(crate) fn method_not_allowed_with(message: &str) -> Response {
    let mut res = crate::api::error(StatusCode::METHOD_NOT_ALLOWED, "conflict", message);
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
