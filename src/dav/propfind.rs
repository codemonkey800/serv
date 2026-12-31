//! PROPFIND for `Depth: 0` and `Depth: 1`.
//!
//! The request is checked in a fixed order (depth, body, probe filter, path), then answered
//! with a `207 Multi-Status`. A folder at Depth 1 is streamed: a blocking walker appends one
//! `<D:response>` per child to a buffer and hands it over a bounded channel in ~32 KiB
//! chunks, so memory follows the chunk size rather than the folder size. The folder is counted
//! first (`dir_limit::check`) and refused with a 507 when it has more children than the
//! bound, so the status is decided before the 207 starts.
//!
//! The virtual top level of several roots is no folder on disk: [`top`] answers for it, in one
//! piece, since it holds no more children than there are roots.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::Request;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use http_body_util::{BodyExt, LengthLimitError, Limited};
use tokio::sync::mpsc;

use super::locks::Lock;
use super::xml::{self, LockView, Owner, PropRequest, Resource};
use crate::access::{Access, Caller, Ops};
use crate::api::authz::{self, Asker, Target};
use crate::files::{etag, mime};
use crate::names::NameFilter;
use crate::roots::{Roots, TOP_NAME};
use crate::safe_path::{PathError, Resolved};
use crate::state::AppState;

/// Largest PROPFIND body accepted. Real ones are a few hundred bytes.
const MAX_BODY: usize = 64 * 1024;
/// The walker hands over its buffer once it passes this size.
const CHUNK: usize = 32 * 1024;
/// Chunks in flight between the walker and the response body.
const QUEUE: usize = 2;

const XML_TYPE: &str = "application/xml; charset=utf-8";

/// The 403 body RFC 4918 §9.1 asks for when `Depth: infinity` is refused.
const FINITE_DEPTH: &str = "<?xml version=\"1.0\" encoding=\"utf-8\"?><D:error xmlns:D=\"DAV:\"><D:propfind-finite-depth/></D:error>";

type Overrides = Arc<HashMap<String, String>>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Depth {
    Zero,
    One,
}

/// Answers a PROPFIND on `/dav/...`.
pub async fn handle(s: &AppState, req: Request) -> Response {
    let asker = Asker::of(&req);
    let depth = match parse_depth(req.headers()) {
        Ok(d) => d,
        Err(res) => return res,
    };
    let raw = req.uri().path().to_owned();
    let prop = match read_body(req).await {
        Ok(p) => p,
        Err(res) => return res,
    };
    let resolved = match super::resolve_request_target(s, &asker, &raw).await {
        Ok(Target::Path(r)) => r,
        Ok(Target::Top) => return top(s, &asker, &raw, depth, &prop).await,
        Err(res) => return res,
    };

    let is_dir = resolved.is_dir();
    let self_href = s.config.path_prefix.join(&xml::href(&resolved.rel, is_dir));
    let name = display_name(s, &resolved);

    // Everything that touches the disk before the 207 goes in one blocking call.
    let mimetypes = s.config.mimetypes.clone();
    let list = is_dir && depth == Depth::One;
    let fs_path = resolved.fs_path.clone();
    let limit = s.config.conn_limits.max_dir_children;
    let prepared = tokio::task::spawn_blocking(move || {
        let overrides = mimetypes.as_deref().map(mime::load_overrides);
        let dir = if list {
            Some(
                crate::dir_limit::check(&fs_path, limit)
                    .and_then(|()| crate::dir_limit::read_dir(&fs_path, limit)),
            )
        } else {
            None
        };
        (overrides, dir)
    })
    .await;
    let Ok((overrides, dir)) = prepared else {
        return crate::api::path_error(PathError::NotFound);
    };
    let dir = match dir.transpose() {
        Ok(d) => d,
        Err(e) if crate::dir_limit::too_many(&e).is_some() => {
            return crate::api::too_many_entries(limit);
        }
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            return crate::api::path_error(PathError::Forbidden);
        }
        Err(_) => return crate::api::path_error(PathError::NotFound),
    };

    let me = describe(&resolved.meta, &name, overrides.as_deref());
    let locking = Locking::snapshot(s, &asker.caller, &raw, list);
    let me_locks = locking.of(&s.access, &asker.caller, None, me.is_dir);
    let mut res = match dir {
        Some(dir) => {
            let walk = Walk {
                roots: s.roots.clone(),
                names: s.names.clone(),
                follow_external: s.config.follow_external_symlinks,
                access: s.access.clone(),
                caller: asker.caller.clone(),
                real_dir: s.roots.rel_of(&resolved.fs_path).map(Cow::into_owned),
                overrides,
                prop: prop.clone(),
                parent_href: self_href.clone(),
                locking: locking.clone(),
            };
            let head = {
                let mut head = String::from(xml::MULTISTATUS_OPEN);
                write(&mut head, &self_href, &me, &prop, &me_locks);
                head
            };
            multistatus(Body::from_stream(stream(dir, walk, head)))
        }
        None => {
            let mut body = String::from(xml::MULTISTATUS_OPEN);
            write(&mut body, &self_href, &me, &prop, &me_locks);
            body.push_str(xml::MULTISTATUS_CLOSE);
            multistatus(Body::from(body))
        }
    };
    if is_dir {
        slash_form(&mut res, &raw, &self_href);
    }
    res
}

/// A folder asked for without its slash is answered under the slash form; PROPFIND is never
/// redirected, because clients resend it as-is.
fn slash_form(res: &mut Response, raw: &str, self_href: &str) {
    if !raw.ends_with('/')
        && let Ok(v) = HeaderValue::from_str(self_href)
    {
        res.headers_mut().insert(header::CONTENT_LOCATION, v);
    }
}

/// `/dav/` with several roots: a collection called [`TOP_NAME`] which holds, at Depth 1, one
/// collection per root the caller can read, and is as new as the newest of those.
async fn top(s: &AppState, asker: &Asker, raw: &str, depth: Depth, prop: &PropRequest) -> Response {
    let roots = s.roots.clone();
    let names = s.names.clone();
    let filter = s.access.read_filter(&asker.caller);
    let children = tokio::task::spawn_blocking(move || {
        roots
            .readable_mounts(&names, &filter)
            .filter(|(mount, _)| !super::is_probe_name(&mount.name))
            .map(|(mount, meta)| describe(&meta, &mount.name, None))
            .collect::<Vec<_>>()
    })
    .await;
    let Ok(children) = children else {
        return crate::api::path_error(PathError::NotFound);
    };
    let newest = children.iter().map(|c| c.mtime).max().unwrap_or(UNIX_EPOCH);
    let me = Facts {
        name: TOP_NAME.to_owned(),
        is_dir: true,
        len: 0,
        mtime: newest,
        created: newest,
        content_type: String::new(),
        etag: String::new(),
    };
    let self_href = s.config.path_prefix.join(&xml::href("/", true));
    let locking = Locking::snapshot(s, &asker.caller, raw, depth == Depth::One);
    let mut body = String::from(xml::MULTISTATUS_OPEN);
    let me_locks = locking.of(&s.access, &asker.caller, None, true);
    write(&mut body, &self_href, &me, prop, &me_locks);
    if depth == Depth::One {
        for child in &children {
            let href = format!("{self_href}{}/", xml::encode_segment(&child.name));
            let locks = locking.of(&s.access, &asker.caller, Some(&child.name), true);
            write(&mut body, &href, child, prop, &locks);
        }
    }
    body.push_str(xml::MULTISTATUS_CLOSE);
    let mut res = multistatus(Body::from(body));
    slash_form(&mut res, raw, &self_href);
    res
}

/// `Depth` as the RFC reads it, except that a missing header means 1 (like miniserve, dufs
/// and SabreDAV) rather than infinity.
fn parse_depth(headers: &HeaderMap) -> Result<Depth, Response> {
    let Some(v) = headers.get("depth") else {
        return Ok(Depth::One);
    };
    match v.to_str().map(str::trim) {
        Ok("0") => Ok(Depth::Zero),
        Ok("1") => Ok(Depth::One),
        Ok(v) if v.eq_ignore_ascii_case("infinity") => {
            let mut res = (StatusCode::FORBIDDEN, FINITE_DEPTH).into_response();
            let h = res.headers_mut();
            h.insert(header::CONTENT_TYPE, HeaderValue::from_static(XML_TYPE));
            h.insert(
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            );
            Err(res)
        }
        _ => Err(crate::api::error(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "invalid Depth header",
        )),
    }
}

/// Reads at most [`MAX_BODY`] bytes of the request and parses them.
async fn read_body(req: Request) -> Result<PropRequest, Response> {
    let too_large = || {
        crate::api::error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_large",
            "the PROPFIND body is too large",
        )
    };
    let declared = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok());
    if declared.is_some_and(|n| n > MAX_BODY as u64) {
        return Err(too_large());
    }
    let bytes = match Limited::new(req.into_body(), MAX_BODY).collect().await {
        Ok(c) => c.to_bytes(),
        Err(e) if e.downcast_ref::<LengthLimitError>().is_some() => return Err(too_large()),
        Err(_) => return Err(bad_body(xml::BadXml::Malformed)),
    };
    xml::parse_propfind(&bytes).map_err(bad_body)
}

fn bad_body(error: xml::BadXml) -> Response {
    crate::api::error(StatusCode::BAD_REQUEST, "bad_request", error.to_string())
}

/// The root folder's name for `/`, else the last requested segment.
fn display_name(s: &AppState, r: &Resolved) -> String {
    match r.rel.trim_matches('/').rsplit('/').next() {
        Some(last) if !last.is_empty() => last.to_owned(),
        // Only with one root: the top level of several is never a `Resolved`.
        _ => crate::api::info::root_name(&s.roots.mounts()[0].root.canon),
    }
}

/// What the writer needs from a file or folder, computed the way GET computes it.
struct Facts {
    name: String,
    is_dir: bool,
    len: u64,
    mtime: SystemTime,
    created: SystemTime,
    content_type: String,
    etag: String,
}

fn describe(meta: &fs::Metadata, name: &str, overrides: Option<&HashMap<String, String>>) -> Facts {
    let is_dir = meta.is_dir();
    let len = meta.len();
    let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
    Facts {
        name: name.to_owned(),
        is_dir,
        len,
        mtime,
        created: creation_time(meta, mtime),
        content_type: if is_dir {
            String::new()
        } else {
            mime::content_type(name, overrides)
        },
        etag: if is_dir {
            String::new()
        } else {
            etag(len, mtime)
        },
    }
}

/// The birth time, or when the platform has none: the earlier of ctime and mtime on Unix
/// (ctime moves on every rename or chmod, so the minimum is the closest to a creation time),
/// the mtime elsewhere.
fn creation_time(meta: &fs::Metadata, mtime: SystemTime) -> SystemTime {
    meta.created()
        .unwrap_or_else(|_| fallback_created(meta, mtime))
}

#[cfg(unix)]
fn fallback_created(meta: &fs::Metadata, mtime: SystemTime) -> SystemTime {
    use std::os::unix::fs::MetadataExt;
    let ctime = match u64::try_from(meta.ctime()) {
        Ok(secs) => UNIX_EPOCH + std::time::Duration::new(secs, meta.ctime_nsec() as u32),
        Err(_) => UNIX_EPOCH,
    };
    ctime.min(mtime)
}

#[cfg(not(unix))]
fn fallback_created(_meta: &fs::Metadata, mtime: SystemTime) -> SystemTime {
    mtime
}

/// What `PROPFIND` says about locks for one resource: whether the caller could `LOCK` there
/// (`supportedlock`) and the live locks covering it (`lockdiscovery`).
struct LockFacts {
    lockable: bool,
    held: Vec<Held>,
}

/// One live lock, owned so it can be listed from the walker's thread.
#[derive(Clone)]
struct Held {
    token: String,
    owner: Option<Owner>,
    deep: bool,
    timeout_secs: u64,
    /// The href of the resource the lock was taken on.
    root_href: String,
    /// Where the lock sits, as the table keys it.
    path: PathBuf,
}

impl Held {
    fn of(s: &AppState, lock: &Lock, now: Instant) -> Held {
        let mut rel = String::new();
        for c in lock.path.components() {
            rel.push('/');
            rel.push_str(&c.as_os_str().to_string_lossy());
        }
        if rel.is_empty() {
            rel.push('/');
        }
        Held {
            token: lock.token.clone(),
            owner: lock.owner.clone(),
            deep: lock.deep,
            timeout_secs: lock.remaining_secs(now),
            root_href: super::door::href(s, &rel, lock.is_dir),
            path: lock.path.clone(),
        }
    }
}

/// The lock state a `PROPFIND` reads once, before it walks: no lock table access during the
/// walk, which runs on a blocking thread (D30).
#[derive(Clone)]
struct Locking {
    /// The requested folder or file as the lock table keys it, `None` when it can't be keyed.
    key: Option<PathBuf>,
    /// What the caller holds at the requested path's folder (for children) and its parent
    /// (for the path itself); `None` at the mount root.
    own_folder_ops: Option<Ops>,
    /// What the caller holds at the requested path, for its children.
    ops_here: Ops,
    /// Whether the write door is open to the caller at all.
    open: bool,
    /// Several roots are served, under a top level that takes no lock.
    has_top: bool,
    /// The locks covering the requested path, nearest first.
    covering: Vec<Held>,
    /// The locks strictly below it (Depth 1 only).
    below: Vec<Held>,
}

impl Locking {
    /// Reads the table once. `list`: a folder at Depth 1, whose children need the locks below.
    fn snapshot(s: &AppState, caller: &Caller, raw: &str, list: bool) -> Locking {
        let open = super::door::is_open(s, caller);
        let key = super::door::lock_key(super::door::rest(raw)).ok();
        let (mut ops_here, mut own_folder_ops) = (Ops::NONE, None);
        let (mut covering, mut below) = (Vec::new(), Vec::new());
        if let Some(key) = &key {
            let now = Instant::now();
            ops_here = s.access.ops(caller, key);
            own_folder_ops = key.parent().map(|p| s.access.ops(caller, p));
            covering = s
                .locks
                .covering(key, now)
                .iter()
                .map(|l| Held::of(s, l, now))
                .collect();
            if list {
                below = s
                    .locks
                    .below(key, now)
                    .iter()
                    .map(|l| Held::of(s, l, now))
                    .collect();
            }
        }
        Locking {
            key,
            own_folder_ops,
            ops_here,
            open,
            has_top: s.roots.has_top(),
            covering,
            below,
        }
    }

    /// Whether `path` is the virtual top level or a root in it, where `LOCK` is refused.
    fn fixed(&self, path: &Path) -> bool {
        self.has_top && path.components().nth(1).is_none()
    }

    /// The facts for the requested resource (`None`) or for its child `name`. A folder is
    /// lockable (a default, `Depth: infinity` lock) with a write operation in the folder itself;
    /// a file with one there or in the folder above it, as `LOCK` decides it.
    fn of(&self, access: &Access, caller: &Caller, child: Option<&str>, is_dir: bool) -> LockFacts {
        let Some(name) = child else {
            let lockable = self.open
                && !self.key.as_deref().is_some_and(|k| self.fixed(k))
                && if is_dir {
                    self.ops_here
                } else {
                    self.own_folder_ops
                        .map_or(self.ops_here, |f| self.ops_here.union(f))
                }
                .any_write();
            return LockFacts {
                lockable,
                held: self.covering.clone(),
            };
        };
        // A child is covered by the deep locks above it and by a lock taken on it.
        let Some(key) = &self.key else {
            return LockFacts {
                lockable: false,
                held: Vec::new(),
            };
        };
        let child_key = key.join(name);
        let mut held: Vec<Held> = self
            .below
            .iter()
            .filter(|h| h.path == child_key)
            .cloned()
            .collect();
        held.extend(self.covering.iter().filter(|h| h.deep).cloned());
        let own = access.ops(caller, &child_key);
        let lockable = self.open
            && !self.fixed(&child_key)
            && if is_dir {
                own
            } else {
                own.union(self.ops_here)
            }
            .any_write();
        LockFacts { lockable, held }
    }
}

fn write(out: &mut String, href: &str, f: &Facts, prop: &PropRequest, locks: &LockFacts) {
    let views: Vec<LockView<'_>> = locks
        .held
        .iter()
        .map(|h| LockView {
            token: &h.token,
            owner: h.owner.as_ref(),
            deep: h.deep,
            timeout_secs: h.timeout_secs,
            root_href: &h.root_href,
        })
        .collect();
    let res = Resource {
        href,
        displayname: &f.name,
        is_dir: f.is_dir,
        len: f.len,
        mtime: f.mtime,
        created: f.created,
        content_type: &f.content_type,
        etag: &f.etag,
        lockable: locks.lockable,
        locks: &views,
    };
    xml::write_response(out, &res, prop);
}

fn multistatus(body: Body) -> Response {
    let mut res = Response::new(body);
    *res.status_mut() = StatusCode::MULTI_STATUS;
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(XML_TYPE));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    res
}

/// What the walker needs, owned so it can move to the blocking thread.
struct Walk {
    roots: Arc<Roots>,
    names: Arc<NameFilter>,
    follow_external: bool,
    access: Arc<Access>,
    caller: Caller,
    /// The folder's real root-relative location, `None` when it is outside the root.
    real_dir: Option<PathBuf>,
    overrides: Option<Overrides>,
    prop: PropRequest,
    /// The folder's href, with its trailing slash.
    parent_href: String,
    /// The lock state read before the walk.
    locking: Locking,
}

/// The response body: `head` (the declaration and the folder itself) followed by every
/// listed child. The walker runs on a blocking thread and stops as soon as a send fails,
/// which is when the client has gone away.
fn stream(
    dir: crate::dir_limit::Bounded,
    walk: Walk,
    head: String,
) -> impl futures_util::Stream<Item = io::Result<Bytes>> {
    let (tx, rx) = mpsc::channel(QUEUE);
    tokio::task::spawn_blocking(move || walk_dir(dir, &walk, head, &tx));
    // Fused: the compression layer can poll once more after the end, and a bare
    // `unfold` panics if polled after it returned `None`.
    futures_util::StreamExt::fuse(futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    }))
}

fn walk_dir(
    dir: crate::dir_limit::Bounded,
    walk: &Walk,
    mut buf: String,
    tx: &mpsc::Sender<io::Result<Bytes>>,
) {
    let flush = |buf: &mut String| {
        let chunk = Bytes::from(std::mem::take(buf));
        tx.blocking_send(Ok(chunk)).is_ok()
    };
    for item in dir {
        let item = match item {
            Ok(i) => i,
            Err(e) => {
                // End the body with an error so a truncated listing is never taken for a
                // complete one. This is also where a folder that grew past the bound
                // since it was counted ends up.
                tracing::warn!("PROPFIND listing failed (or the folder passed its bound): {e}");
                let _ = tx.blocking_send(Err(e));
                return;
            }
        };
        let Some(name) = crate::api::list::visible_name(item.file_name(), &walk.names, true) else {
            continue;
        };
        if super::is_probe_name(&name) {
            continue;
        }
        let Ok(ftype) = item.file_type() else {
            continue;
        };
        let Some((meta, canon)) = crate::api::list::visible(
            &walk.roots,
            &item.path(),
            ftype.is_symlink(),
            walk.follow_external,
            &walk.names,
        ) else {
            continue;
        };
        let full = item.path();
        let judged = canon
            .as_deref()
            .or_else(|| walk.real_dir.is_none().then_some(full.as_path()));
        if !authz::child_readable(
            &walk.access,
            &walk.caller,
            &walk.roots,
            walk.real_dir.as_deref(),
            &name,
            judged,
        ) {
            continue;
        }
        let mut href = format!("{}{}", walk.parent_href, xml::encode_segment(&name));
        if meta.is_dir() {
            href.push('/');
        }
        let facts = describe(&meta, &name, walk.overrides.as_deref());
        let locks = walk
            .locking
            .of(&walk.access, &walk.caller, Some(&name), facts.is_dir);
        write(&mut buf, &href, &facts, &walk.prop, &locks);
        if buf.len() >= CHUNK && !flush(&mut buf) {
            return;
        }
    }
    buf.push_str(xml::MULTISTATUS_CLOSE);
    flush(&mut buf);
}
