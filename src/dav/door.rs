//! The write door of `/dav/`: who may write, the guards, and the helpers every write verb
//! (`PUT`, `MKCOL`, `DELETE`, `MOVE`, `COPY`, `LOCK`, `UNLOCK`, `PROPPATCH`) shares.
//!
//! Every verb handler follows one order, refusing before it reads any body:
//! [`guard`] (or [`guard_any`]) -> [`refuse_probe`] -> [`lock_gate`] -> the `write::*` call on a
//! blocking thread -> [`error`] or the success status. Nothing here changes what a read-only
//! caller sees: [`is_open`] is false for them, and the dispatcher answers the usual 405.
//!
//! Paths. A verb's `rest` is the part of the raw, still percent-encoded URI path after `/dav`
//! (`/` for the mount, see [`rest`]). `write::*` takes such a path for a folder and a decoded
//! name, which is what [`split`] returns. The lock table is keyed by the decoded, root-relative
//! path with no trailing slash ([`lock_key`]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::Response;
use percent_encoding::percent_decode_str;

pub use super::locks::Scope as Touch;
use super::{has_probe_segment, ifheader, xml};
use crate::access::{Caller, Op, Ops};
use crate::api::authz::{self, Asker};
use crate::api::fs::{self as api_fs, Door};
use crate::api::{error as json_error, path_error};
use crate::names::{NameFilter, is_reserved};
use crate::prefix::Stripped;
use crate::safe_path::{self, PathError};
use crate::state::AppState;
use crate::write::{Current, TOP_READ_ONLY, WriteError};

/// What a refused request says when the `Destination` is not ours (a 502, RFC 4918 9.9.4).
const FOREIGN: &str = "the Destination is not on this server's /dav mount";

/// Which verb an error comes from, for the remaps of [`error`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    /// `PUT`: a missing parent is a 409.
    Put,
    /// `MKCOL`: a missing parent is a 409, an existing name a 405.
    Mkcol,
    /// `LOCK` on a missing path (it creates the file): a missing parent is a 409.
    Lock,
    /// The destination half of `MOVE` and `COPY`: a missing parent is a 409. A handler that
    /// reports a missing source (404) checks the source itself before it calls `write::*`.
    Destination,
    /// Everything else: the errors are exactly [`api_fs::write_error`]'s.
    Other,
}

/// The `Depth` header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Depth {
    Zero,
    One,
    Infinity,
}

/// Whether this caller gets the write verbs at all (D1): some rule grants a write operation,
/// the caller is signed in by password (D2: anonymous and header identities never write over
/// DAV) and holds a write operation in some rule. When this is false, a write verb is the 405 of
/// a read-only mount.
pub fn is_open(s: &AppState, caller: &Caller) -> bool {
    s.access.any_write() && caller.by_password() && s.access.ops_anywhere(caller).any_write()
}

/// The guards for a verb that needs `op`: [`api_fs::guard`] on the raw door (signed in by
/// password, `op` held somewhere, same-origin `Origin`, `Sec-Fetch-Site`, no `X-Serv-Write`
/// needed).
pub fn guard(
    s: &AppState,
    asker: &Asker,
    op: Op,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<(), Response> {
    api_fs::guard(s, asker, op, Door::RawPut, headers, uri)
}

/// [`guard`] for a verb that needs any write operation (`LOCK`, `UNLOCK`, `PROPPATCH`): it asks
/// for the first one the caller holds somewhere, so the refusal of a caller with none reads as
/// an `upload` refusal.
pub fn guard_any(
    s: &AppState,
    asker: &Asker,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<(), Response> {
    let held = s.access.ops_anywhere(&asker.caller);
    let op = Op::WRITE
        .into_iter()
        .find(|op| held.contains(*op))
        .unwrap_or(Op::Upload);
    guard(s, asker, op, headers, uri)
}

/// The part of the raw request path after `/dav`: `/` for the mount itself.
pub fn rest(raw: &str) -> &str {
    let rest = raw.strip_prefix("/dav").unwrap_or(raw);
    if rest.is_empty() { "/" } else { rest }
}

/// Splits `rest` into the percent-encoded parent folder (`/` for a name at the root) and the
/// decoded last name. A trailing `/` is allowed (a folder's own URL). A 400 for the mount itself,
/// a name that isn't UTF-8, is empty, `.` or `..`, or holds `/` or NUL.
pub fn split(rest: &str) -> Result<(String, String), Response> {
    let bad = || {
        json_error(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "the path needs a valid name",
        )
    };
    let trimmed = rest.trim_end_matches('/');
    let (parent, raw_name) = trimmed.rsplit_once('/').ok_or_else(bad)?;
    let name = percent_decode_str(raw_name)
        .decode_utf8()
        .map_err(|_| bad())?;
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\0']) {
        return Err(bad());
    }
    let parent = if parent.is_empty() { "/" } else { parent };
    Ok((parent.to_owned(), name.into_owned()))
}

/// Keeps macOS probe names (`.DS_Store`, `._x`, ...) off the share (D10): a creating verb on one
/// is a 403, any other verb a 404, as for a read.
pub fn refuse_probe(rest: &str, creating: bool) -> Result<(), Response> {
    if !has_probe_segment(rest) {
        return Ok(());
    }
    Err(if creating {
        json_error(
            StatusCode::FORBIDDEN,
            "forbidden",
            "that name is reserved for macOS and is never stored",
        )
    } else {
        path_error(PathError::NotFound)
    })
}

/// A 403 when `rest` is the virtual top level of several roots or something directly in it, a
/// root included: the top level only lists the roots, so nothing is made, changed or removed
/// there. Every write verb calls it on what it would change (the `Destination` of `MOVE` and
/// `COPY`, and the source of a `MOVE`), after [`guard`], so the answer is the same whatever the
/// rules grant. A root can still be the source of a `COPY`. Never refuses with one root.
pub fn refuse_top(s: &AppState, rest: &str) -> Result<(), Response> {
    if !s.roots.has_top() || lock_key(rest)?.components().nth(1).is_some() {
        return Ok(());
    }
    Err(json_error(
        StatusCode::FORBIDDEN,
        "forbidden",
        TOP_READ_ONLY,
    ))
}

/// The `Destination` header of `MOVE` and `COPY`, as a `rest` (percent-encoded, after `/dav`).
/// An absolute URI or an absolute path both work. Another host, a path outside the path prefix
/// or outside `/dav` is a 502; a missing or unreadable header is a 400.
pub fn destination(s: &AppState, headers: &HeaderMap) -> Result<String, Response> {
    let Some(value) = headers.get("destination") else {
        return Err(json_error(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "the Destination header is required",
        ));
    };
    let value = value.to_str().map_err(|_| {
        json_error(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "invalid Destination header",
        )
    })?;
    local_rest(s, headers, value.trim())
        .ok_or_else(|| json_error(StatusCode::BAD_GATEWAY, "bad_gateway", FOREIGN))
}

/// The `rest` of `target` (an absolute URI or an absolute path) when it names a resource under
/// this server's `/dav`, else `None`.
fn local_rest(s: &AppState, headers: &HeaderMap, target: &str) -> Option<String> {
    let path = match target.split_once("://") {
        Some((scheme, tail)) if !target.starts_with('/') => {
            let (authority, path) = match tail.find('/') {
                Some(i) => tail.split_at(i),
                None => (tail, ""),
            };
            let host = headers.get(header::HOST)?.to_str().ok()?;
            let origin = format!("{scheme}://{authority}");
            if !api_fs::origin_matches(&origin, host) {
                return None;
            }
            path
        }
        _ => target,
    };
    let path = path.split(['?', '#']).next().unwrap_or(path);
    let inside = match s.config.path_prefix.strip(path) {
        Stripped::Inside(rest) => rest,
        Stripped::Bare | Stripped::Outside => return None,
    };
    super::is_dav_path(inside).then(|| rest(inside).to_owned())
}

/// The `Depth` header: `None` when absent, else `0`, `1` or `infinity`. Anything else is a 400.
pub fn depth(headers: &HeaderMap) -> Result<Option<Depth>, Response> {
    let Some(v) = headers.get("depth") else {
        return Ok(None);
    };
    match v.to_str().map(str::trim) {
        Ok("0") => Ok(Some(Depth::Zero)),
        Ok("1") => Ok(Some(Depth::One)),
        Ok(v) if v.eq_ignore_ascii_case("infinity") => Ok(Some(Depth::Infinity)),
        _ => Err(json_error(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "invalid Depth header",
        )),
    }
}

/// The `Overwrite` header: `T` (also when absent) is true, `F` false, anything else a 400.
pub fn overwrite(headers: &HeaderMap) -> Result<bool, Response> {
    let Some(v) = headers.get("overwrite") else {
        return Ok(true);
    };
    match v.to_str().map(str::trim) {
        Ok(v) if v.eq_ignore_ascii_case("t") => Ok(true),
        Ok(v) if v.eq_ignore_ascii_case("f") => Ok(false),
        _ => Err(json_error(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "invalid Overwrite header",
        )),
    }
}

/// The lock table's key for `rest`: decoded, root-relative, no trailing slash, with no name
/// filter (a lock can name any path). A 400 for a bad path.
pub fn lock_key(rest: &str) -> Result<PathBuf, Response> {
    safe_path::asked(rest, &NameFilter::default()).map_err(path_error)
}

/// A 403 when the first segment of `rest` is a name serv answers itself (`__serv`, and `dav`
/// while the mount is on), or the new `name` is one serv reserves for itself
/// ([`is_reserved`]: upload temp files and the trash folder). The segment is compared decoded, as the file server resolves it.
/// A creating verb (`PUT`, `MKCOL`, `LOCK` on a missing path, a `MOVE` or `COPY` destination)
/// calls this before resolving the path, so the reserved name gets a 403.
pub fn refuse_reserved(rest: &str, name: &str) -> Result<(), Response> {
    let key = lock_key(rest).unwrap_or_default();
    let first = key.components().next().map(|c| c.as_os_str());
    if is_reserved(name) || first.is_some_and(|f| f == "__serv" || f == "dav") {
        return Err(json_error(
            StatusCode::FORBIDDEN,
            "forbidden",
            "that name is reserved for serv",
        ));
    }
    Ok(())
}

/// Whether `caller` holds a write operation at the path `key` or in the folder holding it
/// (D29: `ops(P) ∪ ops(parent(P))`), each as asked and, when known, at its real location.
/// The rule used by `PROPPATCH` and by the lock verbs for files.
pub fn may_write_at(
    s: &AppState,
    caller: &Caller,
    key: &Path,
    real: Option<&Path>,
    real_parent: Option<&Path>,
) -> bool {
    let own = s.access.ops_at(caller, key, real);
    let parent = key
        .parent()
        .map_or(Ops::NONE, |p| s.access.ops_at(caller, p, real_parent));
    own.union(parent).any_write()
}

/// A folder lock controls membership at either depth, so it needs a write operation in the
/// folder itself, both as asked and at its real location when known. Files use [`may_write_at`].
pub fn may_lock_at(
    s: &AppState,
    caller: &Caller,
    key: &Path,
    real: Option<&Path>,
    real_parent: Option<&Path>,
    is_dir: bool,
) -> bool {
    if is_dir {
        s.access.ops_at(caller, key, real).any_write()
    } else {
        may_write_at(s, caller, key, real, real_parent)
    }
}

/// A 423 `locked`.
pub fn locked() -> Response {
    json_error(
        StatusCode::LOCKED,
        "locked",
        "the resource is locked, and the request holds no matching lock token",
    )
}

/// Parses the optional `If` header without consulting paths or locks.
pub(super) fn parse_if_header(headers: &HeaderMap) -> Result<Option<ifheader::IfHeader>, Response> {
    let mut lines = headers.get_all("if").iter();
    let Some(first) = lines.next() else {
        return Ok(None);
    };
    let bad = || json_error(StatusCode::BAD_REQUEST, "bad_request", "invalid If header");
    if lines.next().is_some() {
        return Err(bad());
    }
    first
        .to_str()
        .ok()
        .and_then(|v| ifheader::parse(v).ok())
        .map(Some)
        .ok_or_else(bad)
}

/// The lock check every write verb runs after its guards (D24, D25). `request_rest` is the
/// request URL's `rest` (what an untagged `If` list is about); each `touches` entry says what
/// the verb does at a `rest`: [`Touch::Path`] (an existing resource's content), [`Touch::Member`]
/// (creates or removes it) or [`Touch::Tree`] (removes or moves a folder).
///
/// A malformed `If` header is a 400; one with no list that holds is a 412 (a state token holds
/// when it names a live lock covering the resource, whoever took it). Then every live lock that
/// covers a touched path must have its token among the submitted ones, and belong to this
/// caller, else 423: another user's token never unlocks. Returns the submitted state tokens.
pub async fn lock_gate(
    s: &AppState,
    asker: &Asker,
    headers: &HeaderMap,
    request_rest: &str,
    touches: &[(Touch, &str)],
) -> Result<Vec<String>, Response> {
    let parsed = parse_if_header(headers)?;
    lock_gate_with_parsed_if(s, asker, headers, request_rest, touches, parsed).await
}

/// Evaluates the conditions and checks the locks after the caller's path checks.
pub(super) async fn lock_gate_with_parsed_if(
    s: &AppState,
    asker: &Asker,
    headers: &HeaderMap,
    request_rest: &str,
    touches: &[(Touch, &str)],
    parsed: Option<ifheader::IfHeader>,
) -> Result<Vec<String>, Response> {
    let mut tokens = Vec::new();
    if let Some(parsed) = parsed {
        let etags = current_etags(s, asker, headers, request_rest, &parsed).await;
        let now = Instant::now();
        let holds = parsed.holds(|resource, cond| {
            let rest = match resource {
                None => Some(request_rest.to_owned()),
                Some(tag) => local_rest(s, headers, tag),
            };
            let Some(rest) = rest else { return false };
            match cond {
                // Whether the token names a live lock on the resource, whoever took it: the
                // owner check comes after, as a 423 (D23).
                ifheader::Cond::Token(t) => lock_key(&rest)
                    .is_ok_and(|key| s.locks.covering(&key, now).iter().any(|l| l.token == *t)),
                ifheader::Cond::Etag { weak, value } => {
                    let Some(Some(current)) = etags.get(&rest) else {
                        return false;
                    };
                    let listed = if *weak {
                        format!("W/{value}")
                    } else {
                        value.clone()
                    };
                    crate::files::etag_in_list(&listed, current, !*weak)
                }
            }
        });
        if !holds {
            return Err(json_error(
                StatusCode::PRECONDITION_FAILED,
                "conflict",
                "the If header's conditions don't hold",
            ));
        }
        tokens = parsed.tokens();
    }
    let now = Instant::now();
    for (scope, rest) in touches {
        let key = lock_key(rest)?;
        if s.locks.blocked(*scope, &key, &asker.caller, &tokens, now) {
            return Err(locked());
        }
    }
    Ok(tokens)
}

/// The current etag of every resource an `If` etag condition names, by `rest`. A resource that
/// is missing, hidden or unreadable by the caller is `None`: the condition is false.
async fn current_etags(
    s: &AppState,
    asker: &Asker,
    headers: &HeaderMap,
    request_rest: &str,
    parsed: &ifheader::IfHeader,
) -> HashMap<String, Option<String>> {
    let mut out: HashMap<String, Option<String>> = HashMap::new();
    for list in &parsed.lists {
        if !list
            .conditions
            .iter()
            .any(|c| matches!(c.what, ifheader::Cond::Etag { .. }))
        {
            continue;
        }
        let rest = match &list.resource {
            None => Some(request_rest.to_owned()),
            Some(tag) => local_rest(s, headers, tag),
        };
        let Some(rest) = rest else { continue };
        if out.contains_key(&rest) {
            continue;
        }
        let etag = match authz::resolve_quiet(s, &asker.caller, &rest).await {
            Some(resolved) => {
                let path = resolved.fs_path;
                tokio::task::spawn_blocking(move || Current::at(&path).map(|c| c.etag))
                    .await
                    .ok()
                    .flatten()
            }
            None => None,
        };
        out.insert(rest, etag);
    }
    out
}

/// Whether the request carries a token of a lock this caller holds that covers `rest` (D6: a
/// `PUT` under its own lock may finish a save that began as an empty file).
pub fn own_lock(s: &AppState, asker: &Asker, rest: &str, tokens: &[String]) -> bool {
    let Ok(key) = lock_key(rest) else {
        return false;
    };
    let now = Instant::now();
    tokens
        .iter()
        .any(|t| s.locks.holds(t, &key, &asker.caller, now))
}

/// The response for a failed `write::*` call: [`api_fs::write_error`], with the per-verb remaps
/// of a missing parent folder (409 for the verbs that create) and an existing `MKCOL` name (405).
pub fn error(s: &AppState, asker: &Asker, e: WriteError, verb: Verb) -> Response {
    let creating = matches!(
        verb,
        Verb::Put | Verb::Mkcol | Verb::Lock | Verb::Destination
    );
    match e {
        WriteError::Path(PathError::NotFound) | WriteError::BadRequest("path must be a folder")
            if creating =>
        {
            json_error(
                StatusCode::CONFLICT,
                "conflict",
                "the parent folder doesn't exist",
            )
        }
        WriteError::Conflict("the name already exists") if verb == Verb::Mkcol => {
            super::method_not_allowed_with("the name already exists")
        }
        e => api_fs::write_error(s, asker, e),
    }
}

/// An empty response with `status`.
pub fn empty(status: StatusCode) -> Response {
    let mut res = Response::new(Body::empty());
    *res.status_mut() = status;
    res
}

/// A 201 with `Location: href` (the full URL path, path prefix included) and no body.
pub fn created(href: &str) -> Response {
    let mut res = empty(StatusCode::CREATED);
    if let Ok(v) = HeaderValue::from_str(href) {
        res.headers_mut().insert(header::LOCATION, v);
    }
    res
}

/// The `/dav` URL path of the root-relative `rel` (`/a/b`), percent-encoded and under the path
/// prefix, with a trailing `/` when `is_dir`: what `Location` and `D:href` carry.
pub fn href(s: &AppState, rel: &str, is_dir: bool) -> String {
    s.config.path_prefix.join(&xml::href(rel, is_dir))
}

/// A 207 Multi-Status with an XML body.
pub fn multistatus(body: impl Into<Body>) -> Response {
    let mut res = Response::new(body.into());
    *res.status_mut() = StatusCode::MULTI_STATUS;
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/xml; charset=utf-8"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    res
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use super::*;
    use crate::access::{Access, Grants, Ops, Rule, User, Users};
    use crate::config::Config;
    use crate::prefix::PathPrefix;

    fn state(grants: Vec<Grants>) -> (AppState, tempfile::TempDir) {
        let tmp = tempfile::tempdir().unwrap();
        let mut s = AppState::new(Config::for_root(tmp.path()), None).unwrap();
        s.users = Users::new(vec![
            User::parse("alice:pw-a").unwrap(),
            User::parse("bob:pw-b").unwrap(),
        ])
        .unwrap()
        .into();
        s.access = Access::from_rules(
            grants
                .into_iter()
                .enumerate()
                .map(|(i, grants)| Rule {
                    folder: if i == 0 {
                        PathBuf::new()
                    } else {
                        PathBuf::from(format!("f{i}"))
                    },
                    grants,
                })
                .collect(),
        )
        .into();
        (s, tmp)
    }

    fn alice() -> Caller {
        Caller::User("alice".into())
    }

    fn bob() -> Caller {
        Caller::User("bob".into())
    }

    fn asker(caller: Caller) -> Asker {
        Asker {
            caller,
            challenge: false,
        }
    }

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.insert(
                header::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                HeaderValue::from_str(v).unwrap(),
            );
        }
        h
    }

    #[test]
    fn the_door_is_open_only_to_a_signed_in_caller_who_may_write() {
        // Nobody may write: closed for everyone.
        let (s, _t) = state(vec![Grants::users(Ops::READ)]);
        assert!(!is_open(&s, &alice()));
        // Every user may write: open for users, never for anonymous.
        let (s, _t) = state(vec![Grants::users(Ops::ALL)]);
        assert!(is_open(&s, &alice()));
        assert!(is_open(&s, &bob()));
        assert!(!is_open(&s, &Caller::Anonymous));
        // `anyone` holds `upload`: still closed to anonymous (D2).
        let (s, _t) = state(vec![Grants::anyone(Ops::READ.with(Op::Upload))]);
        assert!(!is_open(&s, &Caller::Anonymous));
        assert!(is_open(&s, &alice()));
        // Only alice may write.
        let (s, _t) = state(vec![Grants::users(Ops::READ).with_named("alice", Ops::ALL)]);
        assert!(is_open(&s, &alice()));
        assert!(!is_open(&s, &bob()));
        // A write op in a subfolder is enough.
        let (s, _t) = state(vec![
            Grants::users(Ops::READ),
            Grants::users(Ops::READ.with(Op::Mkdir)),
        ]);
        assert!(is_open(&s, &bob()));
    }

    #[test]
    fn guard_any_asks_for_the_first_op_held() {
        let (s, _t) = state(vec![Grants::users(Ops::READ.with(Op::Delete))]);
        let uri: Uri = "/dav/x".parse().unwrap();
        let h = headers(&[("host", "127.0.0.1:1")]);
        assert!(guard_any(&s, &asker(alice()), &h, &uri).is_ok());
        let r = guard_any(&s, &asker(Caller::Anonymous), &h, &uri).unwrap_err();
        assert_eq!(r.status(), 401);
        let (s, _t) = state(vec![Grants::users(Ops::READ)]);
        let r = guard_any(&s, &asker(alice()), &h, &uri).unwrap_err();
        assert_eq!(r.status(), 403);
        // The cross-origin guards apply.
        let (s, _t) = state(vec![Grants::users(Ops::ALL)]);
        let h = headers(&[("host", "127.0.0.1:1"), ("origin", "http://evil.example")]);
        assert_eq!(
            guard(&s, &asker(alice()), Op::Upload, &h, &uri)
                .unwrap_err()
                .status(),
            403
        );
        let h = headers(&[("host", "127.0.0.1:1"), ("sec-fetch-site", "cross-site")]);
        assert!(guard(&s, &asker(alice()), Op::Upload, &h, &uri).is_err());
        let h = headers(&[("host", "127.0.0.1:1"), ("sec-fetch-site", "same-origin")]);
        assert!(guard(&s, &asker(alice()), Op::Upload, &h, &uri).is_ok());
    }

    /// A name from the proxy header holds what the same name holds by password, and still gets
    /// the mount read-only.
    #[tokio::test]
    async fn a_header_identity_never_writes_over_dav() {
        use axum::extract::{Request, State};

        let (mut s, tmp) = state(vec![Grants::users(Ops::ALL)]);
        std::sync::Arc::make_mut(&mut s.config).webdav = true;
        std::fs::write(tmp.path().join("old.txt"), "old").unwrap();
        let proxied = Caller::Proxied("alice".into());
        assert!(is_open(&s, &alice()));
        assert!(!is_open(&s, &proxied));

        // The guards refuse on their own too, whatever the dispatcher decided.
        let uri: Uri = "/dav/x".parse().unwrap();
        let h = headers(&[("host", "127.0.0.1:1")]);
        let r = guard_any(&s, &asker(proxied.clone()), &h, &uri).unwrap_err();
        assert_eq!(r.status(), 401);
        let r = guard(&s, &asker(proxied.clone()), Op::Upload, &h, &uri).unwrap_err();
        assert_eq!(r.status(), 401);

        for method in [
            "PUT",
            "MKCOL",
            "DELETE",
            "MOVE",
            "COPY",
            "LOCK",
            "UNLOCK",
            "PROPPATCH",
        ] {
            let mut req = Request::builder()
                .method(method)
                .uri("/dav/old.txt")
                .header(header::HOST, "127.0.0.1:1")
                .header("destination", "/dav/new.txt")
                .body(Body::from("new"))
                .unwrap();
            req.extensions_mut().insert(proxied.clone());
            let res = crate::dav::handle(State(s.clone()), req).await;
            assert_eq!(res.status(), 405, "{method}");
            assert_eq!(
                res.headers()[header::ALLOW],
                "OPTIONS, GET, HEAD, PROPFIND",
                "{method}"
            );
        }
        let old = std::fs::read_to_string(tmp.path().join("old.txt")).unwrap();
        assert_eq!(old, "old");
        assert!(!tmp.path().join("new.txt").exists());
    }

    #[test]
    fn rest_is_what_follows_dav() {
        assert_eq!(rest("/dav"), "/");
        assert_eq!(rest("/dav/"), "/");
        assert_eq!(rest("/dav/a/b%20c"), "/a/b%20c");
    }

    #[test]
    fn split_gives_the_parent_and_the_decoded_name() {
        let ok = |r: &str| split(r).unwrap();
        assert_eq!(ok("/a.txt"), ("/".into(), "a.txt".into()));
        assert_eq!(ok("/d/a.txt"), ("/d".into(), "a.txt".into()));
        assert_eq!(ok("/d/e%20f/"), ("/d".into(), "e f".into()));
        assert_eq!(ok("/d%20x/%C3%A9"), ("/d%20x".into(), "é".into()));
        assert_eq!(ok("/a//b"), ("/a/".into(), "b".into()));
        for bad in [
            "/",
            "",
            "//",
            "/a/..",
            "/a/.",
            "/a/%2E%2E",
            "/a/b%2Fc",
            "/%FF",
            "/a/%00",
        ] {
            assert_eq!(split(bad).unwrap_err().status(), 400, "{bad:?}");
        }
    }

    #[test]
    fn probe_names_are_403_when_creating_and_404_otherwise() {
        assert!(refuse_probe("/a/b.txt", true).is_ok());
        assert!(refuse_probe("/a/b.txt", false).is_ok());
        assert_eq!(
            refuse_probe("/a/.DS_Store", true).unwrap_err().status(),
            403
        );
        assert_eq!(refuse_probe("/a/._x", false).unwrap_err().status(), 404);
        assert_eq!(
            refuse_probe("/%2EDS_Store/x", true).unwrap_err().status(),
            403
        );
    }

    #[test]
    fn destination_forms() {
        let (mut s, _t) = state(vec![Grants::users(Ops::ALL)]);
        let h = |d: &str| headers(&[("host", "serv.test:8080"), ("destination", d)]);
        let ok = |s: &AppState, d: &str| destination(s, &h(d)).unwrap();
        assert_eq!(ok(&s, "http://serv.test:8080/dav/a/b.txt"), "/a/b.txt");
        assert_eq!(ok(&s, "HTTP://SERV.test:8080/dav/a%20b/"), "/a%20b/");
        assert_eq!(ok(&s, "/dav/a/b.txt"), "/a/b.txt");
        assert_eq!(ok(&s, "/dav/a/b.txt?x=1"), "/a/b.txt");
        assert_eq!(ok(&s, "/dav"), "/");
        assert_eq!(ok(&s, "/dav/"), "/");
        assert_eq!(ok(&s, "http://serv.test:8080/dav"), "/");
        let status = |s: &AppState, hdrs: HeaderMap| destination(s, &hdrs).unwrap_err().status();
        // Another host, another scheme's port, outside /dav.
        assert_eq!(status(&s, h("http://other.test/dav/a")), 502);
        assert_eq!(status(&s, h("http://serv.test:9/dav/a")), 502);
        assert_eq!(status(&s, h("/files/a")), 502);
        assert_eq!(status(&s, h("/davx/a")), 502);
        assert_eq!(status(&s, h("http://serv.test:8080")), 502);
        assert_eq!(status(&s, h("dav/a")), 502);
        // Missing, or not text.
        assert_eq!(status(&s, headers(&[("host", "serv.test")])), 400);
        let mut bad = HeaderMap::new();
        bad.insert(
            "destination",
            HeaderValue::from_bytes(b"/dav/\xff").unwrap(),
        );
        assert_eq!(status(&s, bad), 400);
        // Under a path prefix the Destination carries it.
        std::sync::Arc::make_mut(&mut s.config).path_prefix = PathPrefix::parse("/files").unwrap();
        assert_eq!(ok(&s, "/files/dav/a/b"), "/a/b");
        assert_eq!(ok(&s, "http://serv.test:8080/files/dav/a"), "/a");
        assert_eq!(status(&s, h("/dav/a")), 502);
        assert_eq!(status(&s, h("/filesx/dav/a")), 502);
        assert_eq!(status(&s, h("/files")), 502);
    }

    #[test]
    fn depth_and_overwrite() {
        let d = |v: Option<&str>| depth(&v.map(|v| headers(&[("depth", v)])).unwrap_or_default());
        assert_eq!(d(None).unwrap(), None);
        assert_eq!(d(Some("0")).unwrap(), Some(Depth::Zero));
        assert_eq!(d(Some(" 1 ")).unwrap(), Some(Depth::One));
        assert_eq!(d(Some("Infinity")).unwrap(), Some(Depth::Infinity));
        for bad in ["2", "", "inf", "0,1"] {
            assert_eq!(d(Some(bad)).unwrap_err().status(), 400, "{bad:?}");
        }
        let o = |v: Option<&str>| {
            overwrite(&v.map(|v| headers(&[("overwrite", v)])).unwrap_or_default())
        };
        assert!(o(None).unwrap());
        assert!(o(Some("T")).unwrap());
        assert!(o(Some("t")).unwrap());
        assert!(!o(Some("F")).unwrap());
        assert!(!o(Some(" f ")).unwrap());
        for bad in ["", "yes", "TF", "1"] {
            assert_eq!(o(Some(bad)).unwrap_err().status(), 400, "{bad:?}");
        }
    }

    #[test]
    fn reserved_names_are_403_for_serv_and_its_temp_files() {
        assert!(refuse_reserved("/a/b.txt", "b.txt").is_ok());
        assert!(refuse_reserved("/dav-notes/x", "x").is_ok());
        for (rest, name) in [
            ("/__serv/x", "x"),
            ("/dav/x", "x"),
            ("/%64av/x", "x"),
            ("/dav", "dav"),
            ("/d/.serv-upload-abc.part", ".serv-upload-abc.part"),
        ] {
            assert_eq!(
                refuse_reserved(rest, name).unwrap_err().status(),
                403,
                "{rest}"
            );
        }
    }

    #[test]
    fn a_write_op_at_the_path_or_its_folder_counts() {
        // Alice may upload in `f1` only (rule 1); everywhere else she reads.
        let (s, _t) = state(vec![
            Grants::users(Ops::READ),
            Grants::users(Ops::READ.with(Op::Upload)),
        ]);
        let may = |path: &str, real: Option<&str>, real_parent: Option<&str>| {
            may_write_at(
                &s,
                &alice(),
                Path::new(path),
                real.map(Path::new),
                real_parent.map(Path::new),
            )
        };
        // The folder itself (the rule at the path), a name in it (the rule at its parent).
        assert!(may("f1", None, None));
        assert!(may("f1/a.txt", None, None));
        assert!(may("f1/sub/a.txt", None, None));
        // Next to it, and the root.
        assert!(!may("f2", None, None));
        assert!(!may("a.txt", None, None));
        assert!(!may("", None, None));
        // For real: a link in `f1` leading to a place she can't write is no way in.
        assert!(!may("f1/link", Some("elsewhere"), Some("elsewhere")));
        assert!(may("f1/a.txt", Some("f1/a.txt"), Some("f1")));
        // The root folder is held by the rule at the root alone.
        let (s, _t) = state(vec![Grants::users(Ops::READ.with(Op::Mkdir))]);
        assert!(may_write_at(&s, &alice(), Path::new(""), None, None));
        assert!(may_write_at(&s, &alice(), Path::new("a"), None, None));
    }

    #[test]
    fn lock_keys_are_decoded_and_root_relative() {
        assert_eq!(lock_key("/").unwrap(), Path::new(""));
        assert_eq!(lock_key("/a/b%20c/").unwrap(), Path::new("a/b c"));
        assert_eq!(lock_key("/a/./b").unwrap(), Path::new("a/b"));
        assert_eq!(lock_key("/a/../b").unwrap_err().status(), 400);
        // A hidden name can still be locked: the table doesn't filter names.
        assert_eq!(lock_key("/.git/x").unwrap(), Path::new(".git/x"));
    }

    /// Takes a lock for `caller` on `path` and gives its token.
    fn take(s: &AppState, caller: &Caller, path: &str, deep: bool) -> String {
        s.locks
            .lock(
                crate::dav::locks::Spot {
                    path: Path::new(path),
                    is_dir: deep,
                    deep,
                },
                None,
                caller,
                Duration::from_secs(60),
                Instant::now(),
            )
            .unwrap()
            .token
    }

    async fn gate(
        s: &AppState,
        caller: Caller,
        if_header: Option<&str>,
        touches: &[(Touch, &str)],
    ) -> Result<Vec<String>, u16> {
        let mut h = HeaderMap::new();
        if let Some(v) = if_header {
            h.insert("if", HeaderValue::from_str(v).unwrap());
        }
        h.insert("host", HeaderValue::from_static("serv.test"));
        lock_gate(s, &asker(caller), &h, "/d/a.txt", touches)
            .await
            .map_err(|r| r.status().as_u16())
    }

    #[tokio::test]
    async fn an_unlocked_path_passes_with_and_without_an_if_header() {
        let (s, _t) = state(vec![Grants::users(Ops::ALL)]);
        let t = [(Touch::Path, "/d/a.txt")];
        assert_eq!(
            gate(&s, alice(), None, &t).await.unwrap(),
            Vec::<String>::new()
        );
        // A token that names no lock: the list is false, so 412.
        assert_eq!(
            gate(&s, alice(), Some("(<opaquelocktoken:nope>)"), &t).await,
            Err(412)
        );
        // `Not` of a missing lock holds.
        let toks = gate(&s, alice(), Some("(Not <DAV:no-lock>)"), &t)
            .await
            .unwrap();
        assert!(toks.is_empty());
    }

    #[tokio::test]
    async fn a_lock_needs_its_token_and_its_owner() {
        let (s, _t) = state(vec![Grants::users(Ops::ALL)]);
        let token = take(&s, &alice(), "d/a.txt", false);
        let t = [(Touch::Path, "/d/a.txt")];
        // No token, an unknown token (the If header can't hold), and someone else's token.
        assert_eq!(gate(&s, alice(), None, &t).await, Err(423));
        assert_eq!(
            gate(&s, alice(), Some("(<opaquelocktoken:nope>)"), &t).await,
            Err(412)
        );
        assert_eq!(
            gate(&s, bob(), Some(&format!("(<{token}>)")), &t).await,
            Err(423),
            "another user's token never unlocks (D23)"
        );
        // Untagged, tagged by path and by absolute URL, and with a second list.
        for h in [
            format!("(<{token}>)"),
            format!("</dav/d/a.txt> (<{token}>)"),
            format!("<http://serv.test/dav/d/a.txt> (<{token}>)"),
            format!("(<opaquelocktoken:other>) (<{token}>)"),
            format!("(<{token}> Not <DAV:no-lock>)"),
        ] {
            assert_eq!(
                gate(&s, alice(), Some(&h), &t).await.unwrap(),
                if h.contains("other>") {
                    vec!["opaquelocktoken:other".to_owned(), token.clone()]
                } else {
                    vec![token.clone()]
                },
                "{h}"
            );
        }
        // A lock on another path, or a list about another resource, doesn't count.
        assert_eq!(
            gate(&s, alice(), Some(&format!("</dav/x> (<{token}>)")), &t).await,
            Err(412)
        );
        // Reads pass `Touch` nothing: an empty touch list never blocks.
        assert!(gate(&s, bob(), None, &[]).await.is_ok());
    }

    #[tokio::test]
    async fn lock_scopes_follow_the_verb() {
        let (s, _t) = state(vec![Grants::users(Ops::ALL)]);
        take(&s, &alice(), "d", false);
        // A shallow lock on the folder blocks adding a member, not editing a file inside.
        assert_eq!(
            gate(&s, bob(), None, &[(Touch::Member, "/d/a.txt")]).await,
            Err(423)
        );
        assert!(
            gate(&s, bob(), None, &[(Touch::Path, "/d/a.txt")])
                .await
                .is_ok()
        );
        assert_eq!(
            gate(&s, bob(), None, &[(Touch::Tree, "/d")]).await,
            Err(423)
        );
        // A lock below blocks removing the folder.
        let (s, _t) = state(vec![Grants::users(Ops::ALL)]);
        take(&s, &alice(), "d/a.txt", false);
        assert_eq!(
            gate(&s, bob(), None, &[(Touch::Tree, "/d")]).await,
            Err(423)
        );
        assert!(
            gate(&s, bob(), None, &[(Touch::Member, "/d")])
                .await
                .is_ok()
        );
        // Several touches: any one that is blocked refuses.
        assert_eq!(
            gate(
                &s,
                bob(),
                None,
                &[(Touch::Member, "/e/x"), (Touch::Path, "/d/a.txt")]
            )
            .await,
            Err(423)
        );
    }

    #[tokio::test]
    async fn a_malformed_if_header_is_400() {
        let (s, _t) = state(vec![Grants::users(Ops::ALL)]);
        let t = [(Touch::Path, "/d/a.txt")];
        for bad in ["", "garbage", "(<x>", "(<a>) <b>", "()"] {
            assert_eq!(gate(&s, alice(), Some(bad), &t).await, Err(400), "{bad:?}");
        }
        // Two If headers are refused rather than guessed at.
        let mut h = HeaderMap::new();
        h.append("if", HeaderValue::from_static("(<a>)"));
        h.append("if", HeaderValue::from_static("(<b>)"));
        let r = lock_gate(&s, &asker(alice()), &h, "/d/a.txt", &t).await;
        assert_eq!(r.unwrap_err().status(), 400);
    }

    #[tokio::test]
    async fn etag_conditions_stat_the_named_resource() {
        let (s, tmp) = state(vec![Grants::users(Ops::ALL)]);
        std::fs::create_dir(tmp.path().join("d")).unwrap();
        std::fs::write(tmp.path().join("d/a.txt"), "hi").unwrap();
        let meta = std::fs::metadata(tmp.path().join("d/a.txt")).unwrap();
        let etag = crate::files::etag(meta.len(), meta.modified().unwrap());
        let t = [(Touch::Path, "/d/a.txt")];
        assert!(
            gate(&s, alice(), Some(&format!("([{etag}])")), &t)
                .await
                .is_ok()
        );
        assert!(
            gate(&s, alice(), Some(&format!("([W/{etag}])")), &t)
                .await
                .is_ok()
        );
        assert_eq!(gate(&s, alice(), Some("([\"nope\"])"), &t).await, Err(412));
        assert!(
            gate(&s, alice(), Some("(Not [\"nope\"])"), &t)
                .await
                .is_ok()
        );
        // A missing resource has no etag, so the condition is false.
        let mut h = HeaderMap::new();
        h.insert("if", HeaderValue::from_str(&format!("([{etag}])")).unwrap());
        let r = lock_gate(&s, &asker(alice()), &h, "/d/missing", &[]).await;
        assert_eq!(r.unwrap_err().status(), 412);
    }

    #[test]
    fn own_lock_needs_a_token_of_this_caller() {
        let (s, _t) = state(vec![Grants::users(Ops::ALL)]);
        let token = take(&s, &alice(), "d", true);
        let toks = vec![token];
        assert!(own_lock(&s, &asker(alice()), "/d/a.txt", &toks));
        assert!(own_lock(&s, &asker(alice()), "/d", &toks));
        assert!(!own_lock(&s, &asker(bob()), "/d/a.txt", &toks));
        assert!(!own_lock(&s, &asker(alice()), "/e", &toks));
        assert!(!own_lock(&s, &asker(alice()), "/d/a.txt", &[]));
    }

    #[test]
    fn errors_are_remapped_per_verb() {
        let (s, _t) = state(vec![Grants::users(Ops::ALL)]);
        let a = asker(alice());
        let status = |e: WriteError, v: Verb| error(&s, &a, e, v).status().as_u16();
        let missing = || WriteError::Path(PathError::NotFound);
        let not_folder = || WriteError::BadRequest("path must be a folder");
        for v in [Verb::Put, Verb::Mkcol, Verb::Lock, Verb::Destination] {
            assert_eq!(status(missing(), v), 409, "{v:?}");
            assert_eq!(status(not_folder(), v), 409, "{v:?}");
        }
        assert_eq!(status(missing(), Verb::Other), 404);
        assert_eq!(status(not_folder(), Verb::Other), 400);
        let exists = || WriteError::Conflict("the name already exists");
        let r = error(&s, &a, exists(), Verb::Mkcol);
        assert_eq!(r.status(), 405);
        assert!(r.headers().contains_key(header::ALLOW));
        assert_eq!(status(exists(), Verb::Put), 409);
        // Everything else is the API's answer.
        assert_eq!(status(WriteError::TooLarge, Verb::Put), 413);
        assert_eq!(status(WriteError::Precondition, Verb::Put), 412);
        assert_eq!(status(WriteError::Forbidden("x"), Verb::Mkcol), 403);
        assert_eq!(
            status(
                WriteError::Denied {
                    op: Op::Upload,
                    folder: "/".into()
                },
                Verb::Put
            ),
            403
        );
    }

    #[test]
    fn response_helpers() {
        assert_eq!(empty(StatusCode::NO_CONTENT).status(), 204);
        let r = created("/files/dav/a%20b");
        assert_eq!(r.status(), 201);
        assert_eq!(r.headers()[header::LOCATION], "/files/dav/a%20b");
        let r = multistatus("<x/>");
        assert_eq!(r.status(), 207);
        assert_eq!(
            r.headers()[header::CONTENT_TYPE],
            "application/xml; charset=utf-8"
        );
        let (mut s, _t) = state(vec![Grants::users(Ops::ALL)]);
        assert_eq!(href(&s, "/a b/c", false), "/dav/a%20b/c");
        assert_eq!(href(&s, "/a/", true), "/dav/a/");
        std::sync::Arc::make_mut(&mut s.config).path_prefix = PathPrefix::parse("/files").unwrap();
        assert_eq!(href(&s, "/a", false), "/files/dav/a");
        assert_eq!(href(&s, "/", true), "/files/dav/");
    }
}
