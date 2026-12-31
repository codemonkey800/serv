//! `GET /__serv/api/list` and folder listings as JSON.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde::Serialize;

use super::authz;
use super::search::{raw_params, raw_path};
use crate::access::{Access, Caller, Op, Ops};
use crate::files::mime;
use crate::kind;
use crate::names::NameFilter;
use crate::roots::Roots;
use crate::safe_path::{PathError, Resolved};
use crate::state::AppState;

/// One file or folder, as described under "Entry" in `docs/api.md`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub kind: kind::Kind,
    pub mime: Cow<'static, str>,
    pub size: u64,
    pub mtime: u64,
    pub is_dir: bool,
    pub is_symlink: bool,
    /// For a symlink that resolves inside the root: its final target as a root-relative
    /// path. Omitted when there is no target to show (see [`link_target`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link_target: Option<String>,
    pub hidden: bool,
}

/// A folder listing, as described under "Listing" in `docs/api.md`.
#[derive(Debug, Clone, Serialize)]
pub struct Listing {
    pub path: String,
    pub parent: Option<String>,
    pub can: Ops,
    pub writable: bool,
    pub entries: Vec<Entry>,
}

impl Entry {
    /// Builds an entry for `name` inside the folder `dir_rel` (root-relative, ending in `/`).
    /// `meta` follows symlinks. `link_target` is the shown target of a symlink, if any.
    /// `overrides` are the `--mimetypes` overrides, if any.
    pub fn new(
        dir_rel: &str,
        name: &str,
        meta: &fs::Metadata,
        is_symlink: bool,
        link_target: Option<String>,
        overrides: Option<&std::collections::HashMap<String, String>>,
    ) -> Entry {
        let is_dir = meta.is_dir();
        let mut path = String::with_capacity(dir_rel.len() + name.len() + 1);
        path.push_str(dir_rel);
        if !path.ends_with('/') {
            path.push('/');
        }
        path.push_str(name);
        if is_dir {
            path.push('/');
        }
        let mime = if is_dir {
            Cow::Borrowed("inode/directory")
        } else {
            mime::essence_for(name, overrides)
        };
        Entry {
            name: name.to_string(),
            path,
            kind: kind::classify(name, is_dir),
            mime,
            size: if is_dir { 0 } else { meta.len() },
            mtime: meta.modified().map(epoch_ms).unwrap_or(0),
            is_dir,
            is_symlink,
            link_target,
            hidden: name.starts_with('.'),
        }
    }
}

/// Milliseconds since the Unix epoch, 0 for times before it.
pub fn epoch_ms(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub async fn handler(State(s): State<AppState>, req: Request) -> Response {
    // `-d false` and a single served file hide folder contents; match the raw folder route's 404.
    if !s.listings_on() {
        return super::path_error(PathError::NotFound);
    }
    let mut path = String::from("/");
    let mut hidden = false;
    for (key, raw) in raw_params(req.uri().query()) {
        match key.as_str() {
            "path" => path = raw_path(raw),
            "hidden" => hidden = raw == "1",
            _ => {}
        }
    }
    let asker = authz::Asker::of(&req);
    match authz::resolve_target(&s, &asker, &path).await {
        Ok(authz::Target::Top) => top_json(&s, &asker.caller).await,
        Ok(authz::Target::Path(dir)) if dir.is_dir() => {
            listing_json(&s, &dir, hidden, &asker.caller).await
        }
        Ok(_) => super::error(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "path must be a folder",
        ),
        Err(e) => e.into_response(),
    }
}

/// The operations `caller` holds in `dir`, both as asked and at its real location.
fn folder_ops(s: &AppState, caller: &Caller, dir: &Resolved) -> Ops {
    let asked = dir.rel.trim_matches('/');
    let real = s.roots.rel_of(&dir.fs_path);
    let ops = s.access.ops_at(caller, Path::new(asked), real.as_deref());
    // A folder outside the root (an external link followed) has no rule of its own, and writes
    // there are refused, so only `read` is on offer.
    match real {
        Some(_) => ops,
        None => ops.intersect(Ops::READ),
    }
}

/// The folder listing JSON for `dir`, shared with `GET /<dir>/` + `Accept: application/json`.
pub async fn listing_json(
    s: &AppState,
    dir: &Resolved,
    include_hidden: bool,
    caller: &Caller,
) -> Response {
    let roots = s.roots.clone();
    let fs_path = dir.fs_path.clone();
    let rel = dir.rel.clone();
    let opts = list_opts(s, dir, include_hidden, caller);
    // Serializing a big listing is real work too, so it stays on the blocking thread.
    let res = tokio::task::spawn_blocking(move || {
        read_listing(&roots, &fs_path, &rel, &opts).map(|l| listing_body(&l))
    })
    .await;
    listing_response(res)
}

/// The listing of the virtual top level as JSON.
pub(crate) async fn top_json(s: &AppState, caller: &Caller) -> Response {
    let work = top_listing(s, caller);
    let res = tokio::task::spawn_blocking(move || Ok(listing_body(&work()))).await;
    listing_response(res)
}

/// The virtual top level: one read-only folder entry per root `caller` may read. A closure for
/// a blocking thread, since it stats every root.
fn top_listing(s: &AppState, caller: &Caller) -> impl FnOnce() -> Listing + Send + 'static {
    let roots = s.roots.clone();
    let names = s.names.clone();
    let access = s.access.clone();
    let caller = caller.clone();
    move || {
        let filter = access.read_filter(&caller);
        // A root that is itself the reserved cache answers 404, like anything in it, and one
        // swapped for a link since startup, or under a folder that was, is left out.
        let mut entries: Vec<Entry> = roots
            .readable_mounts(&names, &filter)
            .map(|(mount, meta)| {
                let mut entry = Entry::new("/", &mount.name, &meta, false, None, None);
                // A root named with a dot was named on purpose.
                entry.hidden = false;
                entry
            })
            .collect();
        entries.sort_by(listing_order);
        Listing {
            path: "/".to_string(),
            parent: None,
            can: Ops::READ,
            writable: false,
            entries,
        }
    }
}

/// The answer for a listing serialized on a blocking thread.
fn listing_response(
    res: Result<io::Result<serde_json::Result<Vec<u8>>>, tokio::task::JoinError>,
) -> Response {
    match res {
        Ok(Ok(Ok(body))) => super::json_bytes(body),
        Ok(Ok(Err(e))) => super::serialization_failed(e),
        Ok(Err(e)) => io_error(&e),
        Err(_) => super::error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "listing failed",
        ),
    }
}

/// The answer for a listing that failed to read: 507 over the entry bound, 403 when the
/// folder can't be read, 404 for anything else.
fn io_error(e: &io::Error) -> Response {
    if let Some(limit) = crate::dir_limit::too_many(e) {
        super::too_many_entries(limit)
    } else if e.kind() == io::ErrorKind::PermissionDenied {
        super::path_error(PathError::Forbidden)
    } else {
        super::path_error(PathError::NotFound)
    }
}

/// Listings with more entries than this serialize their entries on several threads.
const PARALLEL_JSON_MIN: usize = 4096;

/// The listing's JSON, byte for byte what [`super::json_ok`] writes. Large listings
/// serialize chunks of entries in parallel and splice them into the `entries` array.
fn listing_body(listing: &Listing) -> serde_json::Result<Vec<u8>> {
    // About 175 bytes per entry; sizing up front avoids regrowing a multi-MB buffer.
    let capacity = 256 + listing.entries.len() * 192;
    let n = listing.entries.len();
    let threads = if n < PARALLEL_JSON_MIN {
        1
    } else {
        std::thread::available_parallelism()
            .map_or(1, |t| t.get())
            .clamp(1, MAX_STAT_THREADS)
    };
    if threads == 1 {
        return super::json_vec(listing, capacity);
    }
    // The shell: the same fields with an empty `entries`, which serializes last as `[]}`.
    let shell = Listing {
        path: listing.path.clone(),
        parent: listing.parent.clone(),
        can: listing.can,
        writable: listing.writable,
        entries: Vec::new(),
    };
    let mut buf = super::json_vec(&shell, capacity)?;
    if !buf.ends_with(b"[]}") {
        return super::json_vec(listing, capacity);
    }
    buf.truncate(buf.len() - 2);
    let per = n.div_ceil(threads);
    let parts = std::thread::scope(|scope| {
        let handles: Vec<_> = listing
            .entries
            .chunks(per)
            .map(|chunk| {
                scope.spawn(move || -> serde_json::Result<Vec<u8>> {
                    let mut part = Vec::with_capacity(chunk.len() * 192);
                    for (i, e) in chunk.iter().enumerate() {
                        if i > 0 {
                            part.push(b',');
                        }
                        super::json_into(&mut part, e)?;
                    }
                    Ok(part)
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| {
                h.join()
                    .unwrap_or_else(|_| Err(serde::ser::Error::custom("panic")))
            })
            .collect::<serde_json::Result<Vec<_>>>()
    })?;
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            buf.push(b',');
        }
        buf.extend_from_slice(part);
    }
    buf.extend_from_slice(b"]}");
    Ok(buf)
}

struct ListOpts {
    hidden: bool,
    follow_external_symlinks: bool,
    /// Names left out of the listing, and withheld from link targets.
    names: Arc<NameFilter>,
    can: Ops,
    mimetypes: Option<std::path::PathBuf>,
    /// The rules and the caller, to leave out what the caller can't read.
    access: Arc<Access>,
    caller: Caller,
    /// The folder's real root-relative location, `None` when it is outside the root.
    real_dir: Option<PathBuf>,
    /// Most children read from the folder (see `crate::dir_limit`).
    max_children: usize,
}

fn list_opts(s: &AppState, dir: &Resolved, include_hidden: bool, caller: &Caller) -> ListOpts {
    ListOpts {
        hidden: include_hidden && s.config.dotfiles,
        follow_external_symlinks: s.config.follow_external_symlinks,
        names: s.names.clone(),
        can: folder_ops(s, caller, dir),
        mimetypes: s.config.mimetypes.clone(),
        access: s.access.clone(),
        caller: caller.clone(),
        real_dir: s.roots.rel_of(&dir.fs_path).map(Cow::into_owned),
        max_children: s.config.conn_limits.max_dir_children,
    }
}

/// The parent of the folder `rel` as asked, or `None` at the root and when the caller can't
/// read the parent, either as asked or at its real location. With a top level the parent of a
/// root is `/`, which has no real location. Blocking (it canonicalizes).
fn readable_parent(roots: &Roots, rel: &str, opts: &ListOpts) -> Option<String> {
    let parent = parent_of(rel)?;
    if opts.access.rule_count() < 2 {
        return Some(parent);
    }
    let asked = Path::new(parent.trim_matches('/'));
    let real = roots.fs_path(asked).and_then(|p| fs::canonicalize(p).ok());
    let real = real.as_deref().and_then(|c| roots.rel_of(c));
    let ops = opts.access.ops_at(&opts.caller, asked, real.as_deref());
    ops.contains(Op::Read).then_some(parent)
}

/// Folders with more entries than this stat their entries on several threads.
const PARALLEL_STAT_MIN: usize = 2048;
/// Most threads used to stat one folder.
const MAX_STAT_THREADS: usize = 4;

/// The entry's name when it may be listed: valid UTF-8, not excluded by `names`, and not a
/// dotfile unless `show_dotfiles` is true. Names that aren't UTF-8 can't round-trip through a
/// URL path.
pub(crate) fn visible_name(
    name: std::ffi::OsString,
    names: &NameFilter,
    show_dotfiles: bool,
) -> Option<String> {
    let name = name.into_string().ok()?;
    if names.excludes(&name) || (name.starts_with('.') && !show_dotfiles) {
        return None;
    }
    Some(name)
}

/// Metadata of a listed entry, following symlinks, or `None` when it must be
/// skipped: a broken link or loop, a link whose target leaves the root that holds it while
/// `follow_external_symlinks` is false, or a failed stat.
#[cfg(all(test, unix))]
pub(crate) fn visible_meta(
    roots: &Roots,
    full: &Path,
    is_symlink: bool,
    follow_external_symlinks: bool,
) -> Option<fs::Metadata> {
    visible(
        roots,
        full,
        is_symlink,
        follow_external_symlinks,
        &NameFilter::default(),
    )
    .map(|(meta, _)| meta)
}

/// Like [`visible_meta`], and for a symlink also the canonical path of its target, which
/// the listing reuses for `linkTarget` instead of reading the link again.
pub(crate) fn visible(
    roots: &Roots,
    full: &Path,
    is_symlink: bool,
    follow_external_symlinks: bool,
    names: &NameFilter,
) -> Option<(fs::Metadata, Option<PathBuf>)> {
    if roots.hides(names, full) {
        return None;
    }
    let mut canon = None;
    if is_symlink {
        // Broken links and loops fail to canonicalize.
        let target = fs::canonicalize(full).ok()?;
        if roots.hides(names, &target)
            || (!follow_external_symlinks && !roots.stays_in_root(full, &target))
        {
            return None;
        }
        canon = Some(target);
    }
    Some((fs::metadata(full).ok()?, canon))
}

/// The root-relative form of a symlink's canonical target `canon`, or `None` when it must
/// not be shown: it is outside every root, a part isn't valid UTF-8, or `names` excludes a
/// part. Folders end in `/`; a link to the root itself is `/`. With a top level the form is
/// virtual (`/<root>/…`), in whichever root holds the target.
pub(crate) fn link_target(
    roots: &Roots,
    canon: &Path,
    is_dir: bool,
    names: &NameFilter,
) -> Option<String> {
    let rel = roots.rel_of(canon)?;
    if names.hides_real(&rel) {
        return None;
    }
    let mut out = String::new();
    for part in rel.components() {
        let Component::Normal(seg) = part else {
            return None;
        };
        let seg = seg.to_str()?;
        if names.excludes(seg) {
            return None;
        }
        out.push('/');
        out.push_str(seg);
    }
    if out.is_empty() || is_dir {
        out.push('/');
    }
    Some(out)
}

/// Reads `fs_path` once and builds the sorted listing. Blocking.
fn read_listing(roots: &Roots, fs_path: &Path, rel: &str, opts: &ListOpts) -> io::Result<Listing> {
    let overrides = opts.mimetypes.as_deref().map(mime::load_overrides);
    let overrides = overrides.as_deref();
    // Pass 1: names and types straight from the directory stream, no stat yet.
    let mut items: Vec<(String, bool)> = Vec::new();
    for item in crate::dir_limit::read_dir(fs_path, opts.max_children)? {
        let item = match item {
            Ok(item) => item,
            Err(e) if crate::dir_limit::too_many(&e).is_some() => return Err(e),
            Err(_) => continue,
        };
        let Some(name) = visible_name(item.file_name(), &opts.names, opts.hidden) else {
            continue;
        };
        let Ok(ftype) = item.file_type() else {
            continue;
        };
        items.push((name, ftype.is_symlink()));
    }
    // Pass 2: one stat per entry (plus a canonicalize per symlink). This is most of the
    // cost of a big folder, so large folders split it, and sorting, across threads.
    let build = |chunk: &[(String, bool)]| -> Vec<Entry> {
        let mut out: Vec<Entry> = chunk
            .iter()
            .filter_map(|(name, is_symlink)| {
                let full = fs_path.join(name);
                let (meta, canon) = visible(
                    roots,
                    &full,
                    *is_symlink,
                    opts.follow_external_symlinks,
                    &opts.names,
                )?;
                // Outside every root the folder's own path is canonical, and an entry that
                // isn't a link is judged by it (see [`authz::child_readable`]).
                let judged = canon
                    .as_deref()
                    .or_else(|| opts.real_dir.is_none().then_some(full.as_path()));
                if !authz::child_readable(
                    &opts.access,
                    &opts.caller,
                    roots,
                    opts.real_dir.as_deref(),
                    name,
                    judged,
                ) {
                    return None;
                }
                let target = canon.and_then(|c| link_target(roots, &c, meta.is_dir(), &opts.names));
                Some(Entry::new(rel, name, &meta, *is_symlink, target, overrides))
            })
            .collect();
        out.sort_unstable_by(listing_order);
        out
    };
    let threads = if items.len() < PARALLEL_STAT_MIN {
        1
    } else {
        std::thread::available_parallelism()
            .map_or(1, |n| n.get())
            .clamp(1, MAX_STAT_THREADS)
    };
    let mut entries = if threads == 1 {
        build(&items)
    } else {
        let per = items.len().div_ceil(threads);
        std::thread::scope(|scope| {
            let handles: Vec<_> = items
                .chunks(per)
                .map(|chunk| scope.spawn(move || build(chunk)))
                .collect();
            let mut out = Vec::with_capacity(items.len());
            for h in handles {
                // A panicking chunk drops its entries rather than the whole listing.
                if let Ok(part) = h.join() {
                    out.extend(part);
                }
            }
            out
        })
    };
    // Each chunk came back sorted; the stable sort finds those runs and merges them.
    if threads > 1 {
        entries.sort_by(listing_order);
    }
    Ok(Listing {
        path: rel.to_string(),
        parent: readable_parent(roots, rel, opts),
        can: opts.can,
        writable: opts.can.any_write(),
        entries,
    })
}

/// Folders first, then natural name order.
fn listing_order(a: &Entry, b: &Entry) -> Ordering {
    b.is_dir
        .cmp(&a.is_dir)
        .then_with(|| natural_cmp(&a.name, &b.name))
}

/// The parent folder of a root-relative folder path, `None` at the root.
fn parent_of(rel: &str) -> Option<String> {
    let trimmed = rel.trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let cut = trimmed.rfind('/').map_or(0, |i| i + 1);
    Some(if cut == 0 {
        "/".to_string()
    } else {
        trimmed[..cut].to_string()
    })
}

/// A folder listing answered by `render`, for the listings serv renders itself
/// (`files::plain`). One folder read, with the rules and errors of [`listing_json`].
/// `render` runs on the blocking thread, since building a big page is real work too.
pub(crate) async fn listing_with<F>(
    s: &AppState,
    dir: &Resolved,
    include_hidden: bool,
    caller: &Caller,
    render: F,
) -> Response
where
    F: FnOnce(&Listing) -> Response + Send + 'static,
{
    let roots = s.roots.clone();
    let fs_path = dir.fs_path.clone();
    let rel = dir.rel.clone();
    let opts = list_opts(s, dir, include_hidden, caller);
    let res = tokio::task::spawn_blocking(move || {
        read_listing(&roots, &fs_path, &rel, &opts).map(|l| render(&l))
    })
    .await;
    rendered(res)
}

/// [`listing_with`] for the virtual top level.
pub(crate) async fn top_with<F>(s: &AppState, caller: &Caller, render: F) -> Response
where
    F: FnOnce(&Listing) -> Response + Send + 'static,
{
    let work = top_listing(s, caller);
    rendered(tokio::task::spawn_blocking(move || Ok(render(&work()))).await)
}

fn rendered(res: Result<io::Result<Response>, tokio::task::JoinError>) -> Response {
    match res {
        Ok(Ok(res)) => res,
        Ok(Err(e)) => io_error(&e),
        Err(_) => super::error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "listing failed",
        ),
    }
}

/// Natural, case-insensitive order: digit runs compare by value, so `img2` < `img10`.
/// Ties fall back to fewer leading zeros, then the exact name, so the order is total.
///
/// Allocation-free: this runs `n log n` times when sorting a listing, so it walks bytes
/// with an ASCII fast path and only decodes chars for non-ASCII text.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (x, y) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0, 0);
    let mut zeros = Ordering::Equal;
    loop {
        match (x.get(i).copied(), y.get(j).copied()) {
            (None, None) => break,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let (na, za, ei) = digit_run(x, i);
                let (nb, zb, ej) = digit_run(y, j);
                let ord = na.len().cmp(&nb.len()).then_with(|| na.cmp(nb));
                if ord != Ordering::Equal {
                    return ord;
                }
                if zeros == Ordering::Equal {
                    zeros = za.cmp(&zb);
                }
                (i, j) = (ei, ej);
            }
            (Some(c), Some(d)) if c.is_ascii() && d.is_ascii() => {
                let ord = c.to_ascii_lowercase().cmp(&d.to_ascii_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
                (i, j) = (i + 1, j + 1);
            }
            _ => {
                // `i` and `j` always sit on char boundaries: every other arm steps over
                // whole ASCII bytes, and this one over a whole char.
                let (Some(c), Some(d)) = (a[i..].chars().next(), b[j..].chars().next()) else {
                    break;
                };
                let ord = c.to_lowercase().cmp(d.to_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
                (i, j) = (i + c.len_utf8(), j + d.len_utf8());
            }
        }
    }
    zeros.then_with(|| a.cmp(b))
}

/// The ASCII digit run starting at `start`: its digits without leading zeros, the zero
/// count, and the index just past the run.
fn digit_run(s: &[u8], start: usize) -> (&[u8], usize, usize) {
    let end = s[start..]
        .iter()
        .position(|c| !c.is_ascii_digit())
        .map_or(s.len(), |n| start + n);
    let run = &s[start..end];
    let zeros = run.iter().take_while(|&&c| c == b'0').count();
    (&run[zeros..], zeros, end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::access::Op;
    use crate::safe_path::Root;

    #[test]
    fn natural_order() {
        let mut names = vec![
            "img10", "Img2", "img1", "b", "A", "img02", "img2", "a10b", "a2b", "x",
        ];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            names,
            [
                "A", "a2b", "a10b", "b", "img1", "Img2", "img2", "img02", "img10", "x"
            ]
        );
    }

    /// The original char-by-char implementation, kept to pin the fast one's order.
    fn natural_cmp_reference(a: &str, b: &str) -> Ordering {
        fn run(it: &mut std::iter::Peekable<std::str::Chars<'_>>) -> (String, usize) {
            let mut digits = String::new();
            let mut zeros = 0;
            while let Some(&c) = it.peek() {
                if !c.is_ascii_digit() {
                    break;
                }
                it.next();
                if c == '0' && digits.is_empty() {
                    zeros += 1;
                } else {
                    digits.push(c);
                }
            }
            (digits, zeros)
        }
        let mut x = a.chars().peekable();
        let mut y = b.chars().peekable();
        let mut zeros = Ordering::Equal;
        loop {
            match (x.peek().copied(), y.peek().copied()) {
                (None, None) => break,
                (None, Some(_)) => return Ordering::Less,
                (Some(_), None) => return Ordering::Greater,
                (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                    let (na, za) = run(&mut x);
                    let (nb, zb) = run(&mut y);
                    let ord = na.len().cmp(&nb.len()).then_with(|| na.cmp(&nb));
                    if ord != Ordering::Equal {
                        return ord;
                    }
                    if zeros == Ordering::Equal {
                        zeros = za.cmp(&zb);
                    }
                }
                (Some(c), Some(d)) => {
                    x.next();
                    y.next();
                    let ord = c.to_lowercase().cmp(d.to_lowercase());
                    if ord != Ordering::Equal {
                        return ord;
                    }
                }
            }
        }
        zeros.then_with(|| a.cmp(b))
    }

    #[test]
    fn natural_order_matches_reference() {
        // A small xorshift so the test is deterministic without a dependency.
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let alphabet: Vec<char> = "aAbB0019_.-zZéÉßİ日🙂 ".chars().collect();
        let mut names: Vec<String> = (0..400)
            .map(|_| {
                let len = (next() % 8) as usize;
                (0..len)
                    .map(|_| alphabet[(next() % alphabet.len() as u64) as usize])
                    .collect()
            })
            .collect();
        names.extend(["", "0", "00", "007", "7", "a007b", "a7b", "A7B"].map(String::from));
        for a in &names {
            for b in &names {
                assert_eq!(
                    natural_cmp(a, b),
                    natural_cmp_reference(a, b),
                    "{a:?} vs {b:?}"
                );
            }
        }
    }

    fn sample_listing(n: usize) -> Listing {
        let entries = (0..n)
            .map(|i| Entry {
                name: format!("f<{i}>&\"é"),
                path: format!("/d/f<{i}>&\"é"),
                kind: kind::Kind::Other,
                mime: Cow::Borrowed("application/octet-stream"),
                size: i as u64,
                mtime: 1_700_000_000_000 + i as u64,
                is_dir: i % 7 == 0,
                is_symlink: i % 11 == 0,
                link_target: (i % 22 == 0).then(|| format!("/t<{i}>&\"é/")),
                hidden: false,
            })
            .collect();
        Listing {
            path: "/d/".into(),
            parent: Some("/".into()),
            can: Ops::READ.union(Ops::of(Op::Upload)),
            writable: true,
            entries,
        }
    }

    #[test]
    fn parallel_listing_body_matches_plain_serialization() {
        for n in [
            0,
            1,
            5,
            PARALLEL_JSON_MIN - 1,
            PARALLEL_JSON_MIN,
            PARALLEL_JSON_MIN * 3 + 7,
        ] {
            let listing = sample_listing(n);
            let plain = super::super::json_vec(&listing, 0).unwrap();
            assert_eq!(listing_body(&listing).unwrap(), plain, "n = {n}");
        }
    }

    #[test]
    fn parents() {
        assert_eq!(parent_of("/"), None);
        assert_eq!(parent_of("/a/"), Some("/".into()));
        assert_eq!(parent_of("/a/b c/"), Some("/a/".into()));
    }

    #[test]
    fn visible_name_filters_dotfiles() {
        let name = |s: &str| std::ffi::OsString::from(s);
        let names = NameFilter::default();
        assert_eq!(
            visible_name(name("a.txt"), &names, false),
            Some("a.txt".into())
        );
        assert_eq!(visible_name(name(".env"), &names, false), None);
        assert_eq!(
            visible_name(name(".env"), &names, true),
            Some(".env".into())
        );
    }

    #[test]
    fn visible_name_filters_hidden_names() {
        let name = |s: &str| std::ffi::OsString::from(s);
        let hide = ["*.log".parse().unwrap(), "node_modules".parse().unwrap()];
        let names = NameFilter::new(true, &hide).unwrap();
        assert_eq!(
            visible_name(name("a.txt"), &names, false),
            Some("a.txt".into())
        );
        for show in [false, true] {
            assert_eq!(visible_name(name("a.log"), &names, show), None);
            assert_eq!(visible_name(name("Node_Modules"), &names, show), None);
        }
        // `hidden=1` shows dotfiles, never a `--hide` name.
        assert_eq!(visible_name(name(".x.log"), &names, true), None);
        assert_eq!(
            visible_name(name(".env"), &names, true),
            Some(".env".into())
        );
    }

    #[cfg(unix)]
    #[test]
    fn visible_name_skips_non_utf8() {
        use std::os::unix::ffi::OsStringExt;
        let bad = std::ffi::OsString::from_vec(vec![b'a', 0xff, b'b']);
        let names = NameFilter::default();
        assert_eq!(visible_name(bad.clone(), &names, false), None);
        assert_eq!(visible_name(bad, &names, true), None);
    }

    #[cfg(unix)]
    #[test]
    fn visible_meta_follows_symlinks_inside_the_root() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("root");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("a.txt"), "hello").unwrap();
        symlink(dir.join("a.txt"), dir.join("inner")).unwrap();
        symlink(dir.join("missing"), dir.join("broken")).unwrap();
        let root = Roots::single(Root::new(&dir).unwrap());

        let file = visible_meta(&root, &dir.join("a.txt"), false, false).unwrap();
        assert_eq!(file.len(), 5);
        let link = visible_meta(&root, &dir.join("inner"), true, false).unwrap();
        assert!(link.is_file());
        assert_eq!(link.len(), 5);
        assert!(visible_meta(&root, &dir.join("broken"), true, false).is_none());
        assert!(visible_meta(&root, &dir.join("broken"), true, true).is_none());
    }

    #[test]
    fn link_target_is_root_relative() {
        let root = Roots::single(Root {
            canon: PathBuf::from("/tmp/root"),
            file: None,
        });
        let names = NameFilter::default();
        let t = |p: &str, dir| link_target(&root, Path::new(p), dir, &names);
        assert_eq!(t("/tmp/root/a/b.txt", false), Some("/a/b.txt".into()));
        assert_eq!(t("/tmp/root/a", true), Some("/a/".into()));
        assert_eq!(t("/tmp/root", true), Some("/".into()));
        assert_eq!(t("/tmp/other/a.txt", false), None);
        assert_eq!(t("/tmp/root2/a.txt", false), None);
        assert_eq!(t("/tmp", true), None);
    }

    #[test]
    fn link_target_withholds_dot_parts_without_dotfiles() {
        let root = Roots::single(Root {
            canon: PathBuf::from("/tmp/root"),
            file: None,
        });
        let off = NameFilter::new(false, &[]).unwrap();
        let on = NameFilter::default();
        let p = Path::new("/tmp/root/.secret/key.txt");
        assert_eq!(link_target(&root, p, false, &off), None);
        assert_eq!(
            link_target(&root, p, false, &on),
            Some("/.secret/key.txt".into())
        );
        let p = Path::new("/tmp/root/a/.hidden");
        assert_eq!(link_target(&root, p, true, &off), None);
    }

    #[test]
    fn link_target_withholds_hidden_names() {
        let root = Roots::single(Root {
            canon: PathBuf::from("/tmp/root"),
            file: None,
        });
        let names = NameFilter::new(
            true,
            &["*.log".parse().unwrap(), "private".parse().unwrap()],
        )
        .unwrap();
        let t = |p: &str| link_target(&root, Path::new(p), false, &names);
        assert_eq!(t("/tmp/root/a/b.txt"), Some("/a/b.txt".into()));
        assert_eq!(t("/tmp/root/a/b.log"), None);
        assert_eq!(t("/tmp/root/Private/b.txt"), None);
        // Dotfiles are still shown while `--no-dotfiles` is off.
        assert_eq!(t("/tmp/root/.cfg/b.txt"), Some("/.cfg/b.txt".into()));
    }

    #[cfg(unix)]
    #[test]
    fn visible_returns_the_canonical_target_of_links_only() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("root");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("a.txt"), "hello").unwrap();
        symlink("a.txt", dir.join("inner")).unwrap();
        let root = Root::new(&dir).unwrap();
        let roots = Roots::single(root.clone());

        let (_, canon) = visible(
            &roots,
            &dir.join("a.txt"),
            false,
            false,
            &NameFilter::default(),
        )
        .unwrap();
        assert_eq!(canon, None);
        let (meta, canon) = visible(
            &roots,
            &dir.join("inner"),
            true,
            false,
            &NameFilter::default(),
        )
        .unwrap();
        assert_eq!(meta.len(), 5);
        assert_eq!(canon, Some(root.canon.join("a.txt")));
    }

    #[cfg(unix)]
    #[test]
    fn visible_meta_gates_links_that_leave_the_root() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("root");
        fs::create_dir(&dir).unwrap();
        fs::write(tmp.path().join("outside.txt"), "secret").unwrap();
        symlink(tmp.path().join("outside.txt"), dir.join("out")).unwrap();
        let root = Roots::single(Root::new(&dir).unwrap());

        assert!(visible_meta(&root, &dir.join("out"), true, false).is_none());
        let meta = visible_meta(&root, &dir.join("out"), true, true).unwrap();
        assert_eq!(meta.len(), 6);
    }
}
