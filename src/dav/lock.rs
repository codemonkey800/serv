//! `LOCK` and `UNLOCK` under `/dav/`: exclusive write locks (D18 to D27).
//!
//! `LOCK` takes a lock on an existing file or folder, refreshes one (no body, the token in `If`),
//! or, on a path that doesn't exist, prepares an empty file through the `PUT` code
//! (`OnConflict::Fail`, so it needs `upload` or `edit`) before taking the lock and placing the
//! file. The answer is the `lockdiscovery` of the new lock and a `Lock-Token` header. `UNLOCK`
//! releases the caller's own lock. The table is in memory (see [`super::locks`]).
//!
//! The write door, name checks, write checks for taking a lock, and lock gate all run before
//! reading a body. The body is limited to 64 KiB.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use axum::body::{Body, HttpBody};
use axum::extract::Request;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;
use http_body_util::{BodyExt, LengthLimitError, Limited};

use super::door::{self, Depth, Touch, Verb};
use super::locks::{self, LockError, Spot, UnlockError};
use super::xml::{self, LockInfo, LockScope, LockView, Owner};
use crate::api::authz::{self, Asker};
use crate::api::error as json_error;
use crate::api::fs as api_fs;
use crate::safe_path::ResolveOpts;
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
    if let Err(r) = door::refuse_top(s, &rest) {
        return r;
    }
    let target = match target_of(&rest) {
        Ok(target) => target,
        Err(r) => return r,
    };
    if let Some((_, name)) = &target
        && let Err(r) = door::refuse_reserved(&rest, name)
    {
        return r;
    }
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
    if req.body().is_end_stream() && api_fs::content_length(req.headers()).unwrap_or(0) == 0 {
        if let Err(r) = guard_at(s, &asker, &rest, &key, target).await {
            return r;
        }
        // A bodyless refresh evaluates the If header without applying write lock scopes.
        let tokens = match door::lock_gate(s, &asker, req.headers(), &rest, &[]).await {
            Ok(t) => t,
            Err(r) => return r,
        };
        return refresh(s, &asker, &key, timeout, &tokens);
    }
    let at = Lockable {
        rest: &rest,
        key,
        target,
    };
    take(s, &asker, req, at, deep, timeout).await
}

/// Reads and parses the body: `None` for an empty one (a refresh). Over 64 KiB is a 413, a body
/// that isn't a `lockinfo` a 400, and so is a `shared` scope (D18).
async fn read_lockinfo(req: Request) -> Result<Option<LockInfo>, Response> {
    let too_large = || {
        json_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_large",
            "the LOCK body is too large",
        )
    };
    if api_fs::content_length(req.headers()).is_some_and(|n| n > MAX_BODY as u64) {
        return Err(too_large());
    }
    let bad = || {
        json_error(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "invalid LOCK request body",
        )
    };
    let bytes = match Limited::new(req.into_body(), MAX_BODY).collect().await {
        Ok(body) => body.to_bytes(),
        Err(e) if e.downcast_ref::<LengthLimitError>().is_some() => return Err(too_large()),
        Err(_) => return Err(bad()),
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
fn refresh(
    s: &AppState,
    asker: &Asker,
    key: &Path,
    timeout: Duration,
    tokens: &[String],
) -> Response {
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

/// The mount has no name. Other paths identify a parent folder and a name in it.
fn target_of(rest: &str) -> Result<Option<(String, String)>, Response> {
    if rest.trim_end_matches('/').is_empty() {
        Ok(None)
    } else {
        door::split(rest).map(Some)
    }
}

/// Checks the current write rule at the request path before refreshing or releasing a lock.
async fn guard_at(
    s: &AppState,
    asker: &Asker,
    rest: &str,
    key: &Path,
    target: Option<(String, String)>,
) -> Result<(), Response> {
    let place = look(s, rest, target).await;
    if place.may_lock(s, asker, key) {
        Ok(())
    } else {
        Err(authz::refuse(
            s,
            asker,
            "locking is not allowed here".into(),
        ))
    }
}

/// A `LOCK` with a `lockinfo`: a new lock on an existing path, or on a missing one, which then
/// gets an empty file. No `read` is needed: whoever may write in the folder may lock there, as an
/// upload-only caller must to finish a save (D6).
async fn take(
    s: &AppState,
    asker: &Asker,
    req: Request,
    at: Lockable<'_>,
    deep: bool,
    timeout: Duration,
) -> Response {
    let Lockable { rest, key, target } = at;
    let refuse = || authz::refuse(s, asker, "locking is not allowed here".into());
    // Check the requested path before looking it up. The lookup then supplies the real paths
    // and identifies folders requested without a trailing slash.
    if !door::may_lock_at(
        s,
        &asker.caller,
        &key,
        None,
        None,
        deep && rest.ends_with('/'),
    ) {
        return refuse();
    }
    let place = look(s, rest, target.clone()).await;
    let deep = deep && place.is_dir;
    if place.exists && !place.may_lock(s, asker, &key) {
        return refuse();
    }
    let new_file = match (target, place.exists) {
        (Some((parent, name)), false) => {
            if rest.ends_with('/') {
                return json_error(
                    StatusCode::BAD_REQUEST,
                    "bad_request",
                    "a lock on a new file needs a file name, not a folder URL",
                );
            }
            match prepare_empty(s, asker, parent, name).await {
                Ok(prepared) => Some(prepared),
                Err(r) => return r,
            }
        }
        _ => None,
    };
    let scope = if place.exists {
        Touch::Path
    } else {
        Touch::Member
    };
    let tokens = match door::lock_gate(s, asker, req.headers(), rest, &[(scope, rest)]).await {
        Ok(t) => t,
        Err(r) => return r,
    };
    let info = match read_lockinfo(req).await {
        Ok(Some(info)) => info,
        Ok(None) => return refresh(s, asker, &key, timeout, &tokens),
        Err(r) => return r,
    };
    let now = Instant::now();
    // Taking the lock checks overlap again. Creating a member can also be blocked by a
    // shallow parent lock acquired while the body was arriving.
    if new_file.is_some() && s.locks.blocked(scope, &key, &asker.caller, &tokens, now) {
        return door::locked();
    }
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
    let Some((ctx, up)) = new_file else {
        return answer(s, &lock, &key, StatusCode::OK, true, now);
    };
    let mut pending = PendingLock {
        locks: &s.locks,
        lock: Some(&lock),
    };
    match api_fs::stream_into_place(ctx, up, s.config.max_upload_bytes(), Body::empty()).await {
        Ok(_) => {
            pending.lock = None;
            answer(s, &lock, &key, StatusCode::CREATED, true, now)
        }
        Err(e) => door::error(s, asker, e, Verb::Lock),
    }
}

/// Releases a new lock if the empty upload fails or its request is dropped during placement.
struct PendingLock<'a> {
    locks: &'a locks::Locks,
    lock: Option<&'a locks::Lock>,
}

impl Drop for PendingLock<'_> {
    fn drop(&mut self) {
        if let Some(lock) = self.lock {
            let _ = self
                .locks
                .unlock(&lock.token, &lock.path, &lock.caller, Instant::now());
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
    fn may_lock(&self, s: &AppState, asker: &Asker, key: &Path) -> bool {
        door::may_lock_at(
            s,
            &asker.caller,
            key,
            self.real.as_deref(),
            self.real_parent.as_deref(),
            self.is_dir,
        )
    }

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
    let roots = s.roots.clone();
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
        let Ok(dir) = roots.resolve(parent, &opts) else {
            return Place::missing();
        };
        let real_parent = roots.rel_of(&dir.fs_path).map(Cow::into_owned);
        let exists = match name {
            None => dir.is_dir(),
            Some(n) => {
                // A hidden name is as good as missing: the create then refuses it.
                dir.is_dir()
                    && !opts.names.excludes(n)
                    && roots
                        .check_cache_target(&opts.names, &dir.fs_path.join(n))
                        .is_ok()
                    && roots
                        .resolve_new(parent, n)
                        .is_ok_and(|p| std::fs::symlink_metadata(p).is_ok())
            }
        };
        // The path itself, links followed, for the rule that holds there.
        let (real, is_dir) = if !exists {
            (None, false)
        } else if name.is_none() {
            (real_parent.clone(), true)
        } else {
            match roots.resolve(&rest, &opts) {
                Ok(r) => (roots.rel_of(&r.fs_path).map(Cow::into_owned), r.is_dir()),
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

/// Checks permission to create a file using the same preparation as `PUT`. With `Fail`,
/// placement leaves a name that was taken in the meantime alone.
async fn prepare_empty(
    s: &AppState,
    asker: &Asker,
    parent: String,
    name: String,
) -> Result<(write::Ctx, write::UploadTarget), Response> {
    let ctx = api_fs::ctx(s, asker.caller.clone());
    let prepare_ctx = ctx.clone();
    let (_, up) = api_fs::blocking(move || {
        write::prepare_dav_put(
            &prepare_ctx,
            &parent,
            &name,
            OnConflict::Fail,
            Preconditions::default(),
            false,
        )
    })
    .await
    .map_err(|e| door::error(s, asker, e, Verb::Lock))?;
    Ok((ctx, up))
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
    if let Err(r) = door::refuse_top(s, &rest) {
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
    // Resolve permissions for the same normalized path used to look up the lock.
    let rest = crate::media::encode_path(&rel_of(&key));
    let target = match target_of(&rest) {
        Ok(target) => target,
        Err(r) => return r,
    };
    if let Err(r) = guard_at(s, &asker, &rest, &key, target).await {
        return r;
    }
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
