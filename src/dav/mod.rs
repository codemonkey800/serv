//! WebDAV at `/dav/`, behind `--webdav`: OPTIONS, PROPFIND, GET and HEAD for everyone, and the
//! write verbs (`PUT`, `MKCOL`, `DELETE`, `MOVE`, `COPY`, `LOCK`, `UNLOCK`, `PROPPATCH`) for a
//! caller signed in by password who holds a write permission somewhere (see [`door::is_open`]).
//! For every other caller those verbs are a 405, exactly as on a read-only mount, and so is
//! every other method.
//!
//! One module per write verb, each with `pub async fn handle(&AppState, Request) -> Response`;
//! [`door`] holds what they share.
//!
//! The raw, still percent-encoded URI path goes to [`Roots::resolve`](crate::roots::Roots::resolve),
//! never axum's decoded `Path` extractor, so the rules for dotfiles and symlinks are the file
//! server's.
//!
//! With several roots `/dav/` is the virtual top level: a collection holding one collection per
//! root, read-only for every write verb (see [`door::refuse_top`]).

use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use percent_encoding::percent_decode_str;

use crate::access::{Caller, Op};
use crate::api::authz::{self, Asker, Target};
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

/// The methods every caller may use here: the four read verbs. A caller who may write also gets
/// the write verbs of [`allowed`].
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
        let asker = Asker::of(&req);
        return options(&s, &asker.caller, door::rest(req.uri().path()));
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
    let resolved = match resolve_request_target(&s, &asker, req.uri().path()).await {
        Ok(Target::Path(r)) => r,
        Ok(Target::Top) => return redirect_to_ui(&s.config.path_prefix, "/"),
        Err(res) => return res,
    };
    if resolved.is_dir() {
        return redirect_to_ui(&s.config.path_prefix, &resolved.rel);
    }
    let head = method == Method::HEAD;
    let headers: &HeaderMap = req.headers();
    crate::files::serve_raw(&s, head, headers, resolved, &asker.caller).await
}

/// Gives a request that has no `Host` header the one its URI authority says. Over HTTP/2 the host
/// travels in `:authority` and there is no `Host` (RFC 9113 section 8.3.1), and the `Destination`
/// and `If` checks compare a full URL against the host the request was made to.
fn fill_host(req: &mut Request) {
    if req.headers().contains_key(header::HOST) {
        return;
    }
    let Some(host) = req
        .uri()
        .authority()
        .and_then(|a| HeaderValue::from_str(a.as_str()).ok())
    else {
        return;
    };
    req.headers_mut().insert(header::HOST, host);
}

/// A method other than the read ones: a write verb for a caller the door is open to, else the
/// 405 of a read-only mount. Every 405 leaving here, a verb's own included, carries the `Allow`
/// of [`allowed`] for the caller and path.
async fn write_verb(s: &AppState, mut req: Request) -> Response {
    fill_host(&mut req);
    let method = req.method().clone();
    let asker = Asker::of(&req);
    let rest = door::rest(req.uri().path()).to_owned();
    let verb = match method.as_str() {
        "PUT" | "MKCOL" | "DELETE" | "MOVE" | "COPY" | "LOCK" | "UNLOCK" | "PROPPATCH" => {
            method.as_str()
        }
        _ => return method_not_allowed(s, &asker.caller, &rest),
    };
    if !door::is_open(s, &asker.caller) {
        return method_not_allowed(s, &asker.caller, &rest);
    }
    let mut res = match verb {
        "PUT" => put::handle(s, req).await,
        "MKCOL" => mkcol::handle(s, req).await,
        "DELETE" => delete::handle(s, req).await,
        "MOVE" => mv::handle(s, req).await,
        "COPY" => copy::handle(s, req).await,
        "LOCK" | "UNLOCK" => lock::handle(s, req).await,
        _ => proppatch::handle(s, req).await,
    };
    if res.status() == StatusCode::METHOD_NOT_ALLOWED {
        set_allow(&mut res, &allowed(s, &asker.caller, &rest).0);
    }
    res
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

/// [`resolve_request`], or [`Target::Top`] for `/dav/` with several roots, which needs `read` at
/// `/`. For the read verbs, the only ones that answer for the top level.
pub(crate) async fn resolve_request_target(
    s: &AppState,
    asker: &Asker,
    raw: &str,
) -> Result<Target, Response> {
    let rest = door::rest(raw);
    if !s.roots.is_top(rest) {
        return resolve_request(s, asker, raw).await.map(Target::Path);
    }
    authz::resolve_target(s, asker, rest)
        .await
        .map_err(authz::ReadError::into_response)
}

/// The write verbs a caller may use at `rest` (the part of the request path after `/dav`),
/// and whether that makes the mount class 2 (`DAV: 1, 2`). Decided from the rules alone, so
/// the filesystem is never touched (D29).
///
/// With the write door closed ([`door::is_open`]) it is the four read verbs and class 1.
/// Open, `ops` is what the caller holds at the path as asked together with what it holds in the
/// folder above it, and the answer lists `PUT` (`upload` or `edit`), `MKCOL` (`mkdir`), `DELETE`
/// (`delete`), `MOVE` (`rename` in `ops`, or `delete` in `ops` and `upload` anywhere), and
/// `COPY` (`upload` or `mkdir` anywhere). For `MOVE` and `COPY`, the destination can be anywhere.
/// Any write operation in `ops` lists `LOCK`, `UNLOCK` and `PROPPATCH`. Class 2 goes with `LOCK`.
pub(crate) fn allowed(s: &AppState, caller: &Caller, rest: &str) -> (String, bool) {
    let mut allow = String::from(ALLOW);
    if !door::is_open(s, caller) {
        return (allow, false);
    }
    // A path the lock table can't key has no rule to look up: read verbs only.
    let Ok(key) = door::lock_key(rest) else {
        return (allow, false);
    };
    let mut ops = s.access.ops(caller, &key);
    if let Some(parent) = key.parent() {
        ops = ops.union(s.access.ops(caller, parent));
    }
    let anywhere = s.access.ops_anywhere(caller);
    let move_allowed =
        ops.contains(Op::Rename) || (ops.contains(Op::Delete) && anywhere.contains(Op::Upload));
    let copy = anywhere.contains(Op::Upload) || anywhere.contains(Op::Mkdir);
    let lock = ops.any_write();
    for (verb, listed) in [
        ("PUT", ops.contains(Op::Upload) || ops.contains(Op::Edit)),
        ("MKCOL", ops.contains(Op::Mkdir)),
        ("DELETE", ops.contains(Op::Delete)),
        ("MOVE", move_allowed),
        ("COPY", copy),
        ("LOCK", lock),
        ("UNLOCK", lock),
        ("PROPPATCH", lock),
    ] {
        if listed {
            allow.push_str(", ");
            allow.push_str(verb);
        }
    }
    (allow, lock)
}

/// 200 with the WebDAV headers, for any path under `/dav`. The filesystem is not touched.
fn options(s: &AppState, caller: &Caller, rest: &str) -> Response {
    let (allow, class2) = allowed(s, caller, rest);
    let mut res = StatusCode::OK.into_response();
    let h = res.headers_mut();
    h.insert(
        "dav",
        HeaderValue::from_static(if class2 { "1, 2" } else { "1" }),
    );
    if let Ok(v) = HeaderValue::from_str(&allow) {
        h.insert(header::ALLOW, v);
    }
    h.insert("ms-author-via", HeaderValue::from_static("DAV"));
    h.insert(header::CONTENT_LENGTH, HeaderValue::from_static("0"));
    res
}

/// Replaces the `Allow` header of `res`.
fn set_allow(res: &mut Response, allow: &str) {
    if let Ok(v) = HeaderValue::from_str(allow) {
        res.headers_mut().insert(header::ALLOW, v);
    }
}

/// 405 for every method this mount doesn't serve to this caller here. The request body is never
/// read, and `--write` has no say: nothing here reaches the write routes or the proxy.
fn method_not_allowed(s: &AppState, caller: &Caller, rest: &str) -> Response {
    let mut res = crate::api::error(
        StatusCode::METHOD_NOT_ALLOWED,
        "bad_request",
        "method not allowed",
    );
    set_allow(&mut res, &allowed(s, caller, rest).0);
    res
}

/// A 405 with its own message (`MKCOL` on a name that exists). It carries the read verbs only:
/// the dispatcher swaps in the caller's [`allowed`] list on the way out.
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
