//! `LOCK` and `UNLOCK` under `/dav/`: exclusive write locks (D18 to D27).
//!
//! `LOCK` takes a lock on an existing file or folder, refreshes one (no body, the token in `If`),
//! or, on a path that doesn't exist, takes the lock and then creates an empty file there through
//! the `PUT` code (`OnConflict::Fail`, so it needs `upload`, or `edit`), the way Finder starts a
//! save. The answer is the `lockdiscovery` of the new lock and a `Lock-Token` header. `UNLOCK`
//! releases the caller's own lock. The table is in memory (see [`super::locks`]).
//!
//! The refusals come first, as for every write verb: [`door::guard_any`], the probe names, the
//! body size, then the lock gate. Only a body of at most 64 KiB is ever read.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use axum::body::{Body, to_bytes};
use axum::extract::Request;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;

use super::door::{self, Depth, Touch, Verb};
use super::locks::{self, LockError, Spot, UnlockError};
use super::xml::{self, LockInfo, LockScope, LockView, Owner};
use crate::api::authz::{self, Asker};
use crate::api::error as json_error;
use crate::api::fs as api_fs;
use crate::safe_path::{self, ResolveOpts};
use crate::state::AppState;
use crate::write::{self, OnConflict, Preconditions};

/// The largest `LOCK` body read (D21).
const MAX_BODY: usize = 64 * 1024;

/// Answers `LOCK` and `UNLOCK` for a caller the write door is open to (see [`super::door::is_open`]).
pub async fn handle(s: &AppState, req: Request) -> Response {
    if req.method().as_str() == "UNLOCK" {
        unlock(s, req).await
    } else {
        lock(s, req).await
    }
}

async fn lock(s: &AppState, req: Request) -> Response {
    let asker = Asker::of(&req);
    if let Err(r) = door::guard_any(s, &asker, req.headers(), req.uri()) {
        return r;
    }
    let rest = door::rest(req.uri().path()).to_owned();
    // A lock on a missing path creates the file, so the creating rule applies (D10).
    if let Err(r) = door::refuse_probe(&rest, true) {
        return r;
    }
    // The mount itself has no name; any other path is checked for the names serv keeps (before
    // the key, whose name filter would answer a 404 for a `.part` name).
    let target = if rest.trim_end_matches('/').is_empty() {
        None
    } else {
        let (parent, name) = match door::split(&rest) {
            Ok(p) => p,
            Err(r) => return r,
        };
        if let Err(r) = door::refuse_reserved(&rest, &name) {
            return r;
        }
        Some((parent, name))
    };
    let key = match door::lock_key(&rest) {
        Ok(k) => k,
        Err(r) => return r,
    };
    let deep = match door::depth(req.headers()) {
        Ok(None | Some(Depth::Infinity)) => true,
        Ok(Some(Depth::Zero)) => false,
        Ok(Some(Depth::One)) => {
            return json_error(
                StatusCode::BAD_REQUEST,
                "bad_request",
                "a lock takes Depth 0 or infinity",
            );
        }
        Err(r) => return r,
    };
    let timeout = locks::parse_timeout(req.headers().get("timeout").and_then(|v| v.to_str().ok()));
    let headers = req.headers().clone();
    let info = match read_lockinfo(req.into_body(), &headers).await {
        Ok(i) => i,
        Err(r) => return r,
    };
    match info {
        None => refresh(s, &asker, &headers, &rest, &key, timeout).await,
        Some(info) => {
            let at = Lockable {
                rest: &rest,
                key,
                target,
            };
            take(s, &asker, &headers, at, deep, timeout, info).await
        }
    }
}

/// Reads and parses the body: `None` for an empty one (a refresh). Over 64 KiB is a 413, a body
/// that isn't a `lockinfo` a 400, and so is a `shared` scope (D18).
async fn read_lockinfo(body: Body, headers: &HeaderMap) -> Result<Option<LockInfo>, Response> {
    let too_large = || {
        json_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_large",
            "the LOCK body is too large",
        )
    };
    if api_fs::content_length(headers).is_some_and(|n| n > MAX_BODY as u64) {
        return Err(too_large());
    }
    let bytes = to_bytes(body, MAX_BODY).await.map_err(|_| too_large())?;
    let bad = || {
        json_error(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "invalid LOCK request body",
        )
    };
    let info = xml::parse_lockinfo(&bytes).map_err(|_| bad())?;
    match info {
        Some(LockInfo {
            scope: LockScope::Shared,
            ..
        }) => Err(json_error(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "only exclusive locks are supported",
        )),
        Some(LockInfo {
            owner: Some(Owner::Href(t) | Owner::Text(t)),
            ..
        }) if t.len() > locks::MAX_OWNER => Err(json_error(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "the lock owner is too long",
        )),
        other => Ok(other),
    }
}

/// A `LOCK` with no body: restarts the clock on the caller's own lock named in `If` (D26).
async fn refresh(
    s: &AppState,
    asker: &Asker,
    headers: &HeaderMap,
    rest: &str,
    key: &Path,
    timeout: Duration,
) -> Response {
    // No touches: only the `If` header is evaluated (400 malformed, 412 when no list holds).
    let tokens = match door::lock_gate(s, asker, headers, rest, &[]).await {
        Ok(t) => t,
        Err(r) => return r,
    };
    let now = Instant::now();
    let lock = tokens
        .iter()
        .find_map(|t| s.locks.refresh(t, key, &asker.caller, timeout, now));
    match lock {
        Some(lock) => answer(s, &lock, key, StatusCode::OK, false, now),
        None if tokens.is_empty() => json_error(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "a LOCK without a body refreshes a lock: name its token in the If header",
        ),
        None => json_error(
            StatusCode::PRECONDITION_FAILED,
            "conflict",
            "no lock of yours with that token covers this path",
        ),
    }
}

/// The path a `LOCK` is about.
struct Lockable<'a> {
    /// As asked: percent-encoded, after `/dav`.
    rest: &'a str,
    /// The lock table's key.
    key: PathBuf,
    /// The percent-encoded parent folder and the decoded name; `None` for the mount.
    target: Option<(String, String)>,
}

/// A `LOCK` with a `lockinfo`: a new lock on an existing path, or on a missing one, which then
/// gets an empty file. No `read` is needed: whoever may write in the folder may lock there, as an
/// upload-only caller must to finish a save (D6).
async fn take(
    s: &AppState,
    asker: &Asker,
    headers: &HeaderMap,
    at: Lockable<'_>,
    deep: bool,
    timeout: Duration,
    info: LockInfo,
) -> Response {
    let Lockable { rest, key, target } = at;
    let place = look(s, rest, target.clone()).await;
    // Any write operation in the folder holding the path, as asked and for real (D4).
    if place.exists
        && !door::may_lock_at(
            s,
            &asker.caller,
            &key,
            place.real.as_deref(),
            place.real_parent.as_deref(),
            deep && place.is_dir,
        )
    {
        return authz::refuse(
            s,
            asker,
            format!("locking is not allowed at {}", rel_of(&key)),
        );
    }
    let new_file = match (&target, place.exists) {
        (Some(t), false) => {
            if rest.ends_with('/') {
                return json_error(
                    StatusCode::BAD_REQUEST,
                    "bad_request",
                    "a lock on a new file needs a file name, not a folder URL",
                );
            }
            Some(t.clone())
        }
        _ => None,
    };
    let scope = if place.exists {
        Touch::Path
    } else {
        Touch::Member
    };
    if let Err(r) = door::lock_gate(s, asker, headers, rest, &[(scope, rest)]).await {
        return r;
    }
    let now = Instant::now();
    let spot = Spot {
        path: &key,
        is_dir: place.is_dir,
        deep,
    };
    let lock = match s.locks.lock(spot, info.owner, &asker.caller, timeout, now) {
        Ok(l) => l,
        Err(LockError::Locked) => return door::locked(),
        Err(LockError::Full) => {
            return json_error(
                StatusCode::INSUFFICIENT_STORAGE,
                "too_many_locks",
                "too many locks are held",
            );
        }
    };
    let Some((parent, name)) = new_file else {
        return answer(s, &lock, &key, StatusCode::OK, true, now);
    };
    match create_empty(s, asker, &parent, &name).await {
        Ok(()) => answer(s, &lock, &key, StatusCode::CREATED, true, now),
        Err(r) => {
            // Nothing was made, so nothing stays locked.
            let _ = s.locks.unlock(&lock.token, &key, &asker.caller, now);
            r
        }
    }
}

/// What is at the path, looked at without a read check.
struct Place {
    /// Something is there (a link counts as itself), or it is the mount.
    exists: bool,
    /// What is there is a folder, links followed.
    is_dir: bool,
    /// Root-relative real location of the folder holding it (`None`: not found or outside).
    real_parent: Option<PathBuf>,
    /// Root-relative real location of the path itself once links are followed (`None`: it isn't
    /// there, or leads outside the root).
    real: Option<PathBuf>,
}

impl Place {
    fn missing() -> Place {
        Place {
            exists: false,
            is_dir: false,
            real_parent: None,
            real: None,
        }
    }
}

/// Looks at the path as a write does: the parent folder resolved with the name filter, then the
/// name by `lstat`. Hidden or unresolvable parents count as not existing.
async fn look(s: &AppState, rest: &str, target: Option<(String, String)>) -> Place {
    let root = s.root.clone();
    let names = s.names.clone();
    let rest = rest.to_owned();
    tokio::task::spawn_blocking(move || {
        let opts = ResolveOpts {
            names,
            follow_external_symlinks: false,
        };
        let (parent, name) = match &target {
            Some((p, n)) => (p.as_str(), Some(n.as_str())),
            None => (rest.as_str(), None),
        };
        let Ok(dir) = safe_path::resolve(&root, parent, &opts) else {
            return Place::missing();
        };
        let real_parent = root.rel_of(&dir.fs_path).map(Path::to_path_buf);
        let exists = match name {
            None => dir.is_dir(),
            Some(n) => {
                // A hidden name is as good as missing: the create then refuses it.
                dir.is_dir()
                    && !opts.names.excludes(n)
                    && safe_path::resolve_new(&root, parent, n)
                        .is_ok_and(|p| std::fs::symlink_metadata(p).is_ok())
            }
        };
        // The path itself, links followed, for the rule that holds there.
        let (real, is_dir) = if !exists {
            (None, false)
        } else if name.is_none() {
            (real_parent.clone(), true)
        } else {
            match safe_path::resolve(&root, &rest, &opts) {
                Ok(r) => (root.rel_of(&r.fs_path).map(Path::to_path_buf), r.is_dir()),
                Err(_) => (None, false),
            }
        };
        Place {
            exists,
            is_dir,
            real_parent,
            real,
        }
    })
    .await
    .unwrap_or_else(|_| Place::missing())
}

/// Makes the empty file a `LOCK` on a missing path stands for: [`write::prepare_dav_put`] with
/// `Fail` (so an existing name is a conflict and a replace never happens), then an empty body
/// through the same part-file path as `PUT`.
async fn create_empty(
    s: &AppState,
    asker: &Asker,
    parent: &str,
    name: &str,
) -> Result<(), Response> {
    let ctx = api_fs::ctx(s, asker.caller.clone());
    let up = {
        let (c, parent, name) = (ctx.clone(), parent.to_owned(), name.to_owned());
        api_fs::blocking(move || {
            write::prepare_dav_put(
                &c,
                &parent,
                &name,
                OnConflict::Fail,
                Preconditions::default(),
                true,
            )
        })
        .await
        .map_err(|e| door::error(s, asker, e, Verb::Lock))?
        .1
    };
    api_fs::stream_into_place(ctx, up, s.config.max_upload_bytes(), Body::empty())
        .await
        .map(|_| ())
        .map_err(|e| door::error(s, asker, e, Verb::Lock))
}

/// The answer to a taken or refreshed lock: the `lockdiscovery` of it, and its token for a new
/// one.
fn answer(
    s: &AppState,
    lock: &locks::Lock,
    key: &Path,
    status: StatusCode,
    with_token: bool,
    now: Instant,
) -> Response {
    let root_href = door::href(s, &rel_of(key), lock.is_dir);
    let view = LockView {
        token: &lock.token,
        owner: lock.owner.as_ref(),
        deep: lock.deep,
        timeout_secs: lock.remaining_secs(now),
        root_href: &root_href,
    };
    let mut res = Response::new(Body::from(xml::lock_response_body(&[view])));
    *res.status_mut() = status;
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/xml; charset=utf-8"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if with_token && let Ok(v) = HeaderValue::from_str(&format!("<{}>", lock.token)) {
        h.insert("lock-token", v);
    }
    res
}

/// `UNLOCK`: releases the lock named by `Lock-Token` (D27). 204; a missing or malformed header
/// is a 400, no such lock on the path a 409, another caller's lock a 403.
async fn unlock(s: &AppState, req: Request) -> Response {
    let asker = Asker::of(&req);
    if let Err(r) = door::guard_any(s, &asker, req.headers(), req.uri()) {
        return r;
    }
    let rest = door::rest(req.uri().path()).to_owned();
    if let Err(r) = door::refuse_probe(&rest, false) {
        return r;
    }
    let key = match door::lock_key(&rest) {
        Ok(k) => k,
        Err(r) => return r,
    };
    let Some(token) = lock_token(req.headers()) else {
        return json_error(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "UNLOCK needs a Lock-Token header like <opaquelocktoken:...>",
        );
    };
    match s.locks.unlock(&token, &key, &asker.caller, Instant::now()) {
        Ok(()) => door::empty(StatusCode::NO_CONTENT),
        Err(UnlockError::NoSuchLock) => json_error(
            StatusCode::CONFLICT,
            "conflict",
            "no lock with that token covers this path",
        ),
        Err(UnlockError::NotOwner) => json_error(
            StatusCode::FORBIDDEN,
            "forbidden",
            "that lock belongs to someone else",
        ),
    }
}

/// The token in `Lock-Token: <token>`, `None` for no header, several, or no angle brackets.
fn lock_token(headers: &HeaderMap) -> Option<String> {
    let mut all = headers.get_all("lock-token").iter();
    let value = all.next()?;
    if all.next().is_some() {
        return None;
    }
    let token = value
        .to_str()
        .ok()?
        .trim()
        .strip_prefix('<')?
        .strip_suffix('>')?;
    (!token.is_empty() && !token.contains(['<', '>'])).then(|| token.to_owned())
}

/// The root-relative path of a lock key, with a leading `/` (`/` for the mount).
fn rel_of(key: &Path) -> String {
    let mut out = String::new();
    for c in key.components() {
        out.push('/');
        out.push_str(&c.as_os_str().to_string_lossy());
    }
    if out.is_empty() { "/".into() } else { out }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(v: &[&str]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for x in v {
            h.append("lock-token", HeaderValue::from_str(x).unwrap());
        }
        h
    }

    #[test]
    fn the_lock_token_header_is_one_bracketed_token() {
        let t = |v: &[&str]| lock_token(&headers(v));
        assert_eq!(
            t(&["<opaquelocktoken:abc>"]).as_deref(),
            Some("opaquelocktoken:abc")
        );
        assert_eq!(t(&[" <urn:x> "]).as_deref(), Some("urn:x"));
        for bad in [
            &[][..],
            &["opaquelocktoken:abc"],
            &["<>"],
            &["<a><b>"],
            &["<a"],
            &["<a>", "<b>"],
        ] {
            assert_eq!(t(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn keys_turn_back_into_rooted_paths() {
        assert_eq!(rel_of(Path::new("")), "/");
        assert_eq!(rel_of(Path::new("a/b c")), "/a/b c");
    }
}
