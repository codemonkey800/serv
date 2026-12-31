//! Recursive fuzzy search index and folder sizes.
//!
//! The index is built lazily on the first query, in a blocking task, and rebuilt in the
//! background when a query arrives after it went stale. Queries score every entry with
//! `nucleo-matcher` on a blocking thread and keep the best `limit` with a bounded heap.
//! Size and date [`filter`]s in the query drop entries before they are scored, using the sizes
//! and times stored in the index, and order the results of a query with no words to match: no
//! name part, or only negated words.

pub mod filter;

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use lru::LruCache;
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Matcher, Utf32Str};
use serde::Serialize;
use tokio::sync::{Semaphore, watch};

use crate::access::{Access, Caller, Op, Ops, ReadFilter};
use crate::config::Config;
use crate::kind::{self, Kind};
use crate::names::NameFilter;
use crate::roots::Roots;
use crate::safe_path::{self, PathError, ResolveOpts, Root};
use filter::Resolved;

/// Most entries the index holds. Past this the index is cut short and reports `truncated`.
pub const MAX_ENTRIES: usize = 1_000_000;
/// Most UTF-8 bytes in a decoded fuzzy query.
const MAX_QUERY_BYTES: usize = 256;
/// Most atoms in a parsed fuzzy query.
const MAX_ATOMS: usize = 16;
/// Most fuzzy query scans running at once.
const MAX_QUERY_SCANS: usize = 4;
/// Number of index entries between cancellation checks in each scoring thread.
const QUERY_CANCEL_INTERVAL: usize = 2048;
/// Default and maximum `limit` for a query.
pub const DEFAULT_LIMIT: usize = 100;
pub const MAX_LIMIT: usize = 1000;
/// How long the first query waits for the initial build before answering `indexing: true`.
pub const FIRST_QUERY_WAIT: Duration = Duration::from_millis(300);
/// How long a folder size stays cached.
pub const SIZE_TTL: Duration = Duration::from_secs(30);
/// Most folder size walks running at once.
pub const MAX_SIZE_WALKS: usize = 2;
const SIZE_CACHE_ENTRIES: usize = 4096;
/// [`IndexEntry`]'s size and modified time when its metadata could not be read.
const SIZE_UNKNOWN: u64 = u64::MAX;
const MTIME_UNKNOWN: i64 = i64::MIN;

/// A cached size is per folder and per caller: who is asking changes what is counted.
type SizeKey = (PathBuf, Option<String>);

/// One indexed file or folder.
#[derive(Debug, Clone)]
pub struct IndexEntry {
    /// Root-relative path (virtual with a top level: `/<root>/…`) with a leading `/`, and a
    /// trailing `/` for folders.
    pub path: String,
    /// Byte range of the name within `path`.
    name_start: u32,
    name_end: u32,
    /// Char offset of the name within `path`, for match indices.
    name_char_start: u32,
    pub is_dir: bool,
    pub kind: Kind,
    /// True when any segment is a dotfile.
    pub hidden: bool,
    /// For a symlink whose target is inside a root: the target's root-relative path in
    /// [`ReadFilter`] form (leading `/`, trailing `/` for a folder). The index never descends
    /// into links, so every other entry's path is its real location.
    pub link_real: Option<String>,
    /// File size in bytes, 0 for a folder, [`SIZE_UNKNOWN`] when the metadata could not be
    /// read. A symlink has its target's.
    size: u64,
    /// Modified time in ms since the Unix epoch, negative before it, [`MTIME_UNKNOWN`] when
    /// unknown. A symlink has its target's.
    mtime_ms: i64,
}

impl IndexEntry {
    pub fn name(&self) -> &str {
        &self.path[self.name_start as usize..self.name_end as usize]
    }
}

/// A snapshot of every path served.
#[derive(Debug, Default)]
pub struct Index {
    pub entries: Vec<IndexEntry>,
    pub truncated: bool,
}

#[derive(Debug, Clone)]
pub struct IndexOpts {
    /// Names left out of the index: dotfiles with `--no-dotfiles`, and `--hide` matches.
    pub names: Arc<NameFilter>,
    pub follow_external_symlinks: bool,
    pub max_entries: usize,
}

/// Walks `root` (canonical) and collects every entry under it. Symlinks are never descended;
/// ones whose target leaves the root are dropped unless `follow_external_symlinks`, and
/// broken ones are dropped. Non-UTF-8 names are skipped.
pub fn build_index(root: &Path, opts: IndexOpts) -> Index {
    build_index_in(&single(root), opts)
}

/// [`build_index`] over everything served. With a top level each root is an entry, its own
/// entries come under its name, and the roots share the one cap. A link into another root
/// leaves its root like any other.
pub fn build_index_in(roots: &Roots, opts: IndexOpts) -> Index {
    let mut index = Index::default();
    if !roots.has_top() {
        for mount in roots.mounts() {
            index_folder(&mut index, roots, &mount.root.canon, None, &opts);
        }
        return index;
    }
    let everything = ReadFilter::all();
    let mounts: Vec<_> = roots.readable_mounts(&opts.names, &everything).collect();
    // The roots themselves first, so that a cut index still finds them.
    for (mount, meta) in &mounts {
        let canon = &mount.root.canon;
        if let Some(mut entry) = make_entry_in(Some(&mount.name), canon, canon, true) {
            set_meta(&mut entry, meta);
            push_entry(&mut index, entry, opts.max_entries);
        }
    }
    for (mount, _) in mounts {
        if index.truncated {
            break;
        }
        let name = Some(mount.name.as_str());
        index_folder(&mut index, roots, &mount.root.canon, name, &opts);
    }
    index
}

/// The one root at the canonical folder `root`, for the callers that have no [`Roots`].
fn single(root: &Path) -> Roots {
    Roots::single(Root {
        canon: root.to_path_buf(),
        file: None,
    })
}

/// Adds `entry`, or marks the index cut short when it is full.
fn push_entry(index: &mut Index, entry: IndexEntry, max_entries: usize) -> bool {
    if index.entries.len() >= max_entries {
        index.truncated = true;
        return false;
    }
    index.entries.push(entry);
    true
}

/// Adds what is under the canonical folder `root`, one of `roots` and called `mount` in the
/// paths, until the index is full.
fn index_folder(
    index: &mut Index,
    roots: &Roots,
    root: &Path,
    mount: Option<&str>,
    opts: &IndexOpts,
) {
    let mut walk = ignore::WalkBuilder::new(root);
    // `.hidden()` also skips files with the Windows hidden attribute, so it stays alongside
    // the predicate.
    let names = opts.names.clone();
    let canon_root = root.to_path_buf();
    walk.standard_filters(false)
        .hidden(!opts.names.dotfiles())
        .filter_entry(move |e| {
            e.depth() == 0
                || (!names.excludes(&e.file_name().to_string_lossy())
                    && !names.hides_path(&canon_root, e.path()))
        })
        .follow_links(false)
        .sort_by_file_name(|a, b| a.cmp(b));
    for result in walk.build() {
        let Ok(entry) = result else { continue };
        if entry.depth() == 0 {
            continue;
        }
        let Some(file_type) = entry.file_type() else {
            continue;
        };
        let mut link_canon = None;
        let (is_dir, meta) = if file_type.is_symlink() {
            let Ok(canon) = std::fs::canonicalize(entry.path()) else {
                continue;
            };
            if roots.hides(&opts.names, &canon)
                || (!canon.starts_with(root) && !opts.follow_external_symlinks)
            {
                continue;
            }
            let meta = match std::fs::metadata(&canon) {
                Ok(m) => m,
                Err(_) => continue,
            };
            link_canon = Some(canon);
            (meta.is_dir(), Some(meta))
        } else {
            (file_type.is_dir(), walked_metadata(&entry))
        };
        let Some(mut entry) = make_entry_in(mount, root, entry.path(), is_dir) else {
            continue;
        };
        if let Some(meta) = &meta {
            set_meta(&mut entry, meta);
        }
        entry.link_real =
            link_canon.and_then(|canon| roots.rel_of(&canon).map(|real| real_path(&real, is_dir)));
        if !push_entry(index, entry, opts.max_entries) {
            break;
        }
    }
}

/// The metadata of a walked entry that is not a link.
#[cfg(not(windows))]
fn walked_metadata(entry: &ignore::DirEntry) -> Option<std::fs::Metadata> {
    entry.metadata().ok()
}

/// The metadata of a walked entry that is not a link. The walker's own is what the folder scan
/// saw, which NTFS can leave stale for a file that is open for writing or was changed through
/// another hard link, so this reads the file's, as listings do.
#[cfg(windows)]
fn walked_metadata(entry: &ignore::DirEntry) -> Option<std::fs::Metadata> {
    std::fs::symlink_metadata(entry.path()).ok()
}

#[cfg(test)]
fn make_entry(root: &Path, path: &Path, is_dir: bool) -> Option<IndexEntry> {
    make_entry_in(None, root, path, is_dir)
}

/// The entry for `path`, under `root`. `mount` is the root's name with a top level, the first
/// segment of the entry's path; `path` may then be `root` itself.
fn make_entry_in(
    mount: Option<&str>,
    root: &Path,
    path: &Path,
    is_dir: bool,
) -> Option<IndexEntry> {
    let rel = path.strip_prefix(root).ok()?;
    let mut out = String::from("/");
    // A root's own name never hides it: it was named on purpose.
    let mut hidden = false;
    let mut name_start = 1;
    out.push_str(mount.unwrap_or_default());
    for comp in rel.components() {
        let seg = comp.as_os_str().to_str()?;
        if out.len() > 1 {
            out.push('/');
        }
        name_start = out.len();
        hidden |= seg.starts_with('.');
        out.push_str(seg);
    }
    let name_end = out.len();
    if name_end == name_start {
        return None;
    }
    let name = &out[name_start..name_end];
    let kind = kind::classify(name, is_dir);
    let name_char_start = out[..name_start].chars().count() as u32;
    if is_dir {
        out.push('/');
    }
    // A path is far shorter than 4 GiB, so the offsets fit.
    Some(IndexEntry {
        path: out,
        name_start: name_start as u32,
        name_end: name_end as u32,
        name_char_start,
        is_dir,
        kind,
        hidden,
        link_real: None,
        size: SIZE_UNKNOWN,
        mtime_ms: MTIME_UNKNOWN,
    })
}

/// A link target's root-relative location `rel` in [`ReadFilter`] form. A name that is not
/// UTF-8 is converted lossily rather than given up on: the target must still be judged where it
/// is.
fn real_path(rel: &Path, is_dir: bool) -> String {
    let mut out = String::from("/");
    for comp in rel.components() {
        out.push_str(&comp.as_os_str().to_string_lossy());
        out.push('/');
    }
    // The root itself is `/`.
    if !is_dir && out.len() > 1 {
        out.pop();
    }
    out
}

/// Fills an entry's size and modified time from `meta`, which follows symlinks for a link.
fn set_meta(entry: &mut IndexEntry, meta: &std::fs::Metadata) {
    entry.size = if entry.is_dir { 0 } else { meta.len() };
    let Ok(modified) = meta.modified() else {
        return;
    };
    entry.mtime_ms = match modified.duration_since(UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_millis()).unwrap_or(i64::MAX),
        // Clamped above `MTIME_UNKNOWN`.
        Err(before) => {
            i64::try_from(before.duration().as_millis()).map_or(MTIME_UNKNOWN + 1, |ms| -ms)
        }
    };
}

/// Query parameters, already decoded except `path`.
#[derive(Debug, Clone, Default)]
pub struct SearchQuery {
    pub q: String,
    /// Percent-encoded folder to scope results to, as accepted by [`Roots::resolve`]. The top
    /// level is everything, as no path is.
    pub path: Option<String>,
    pub limit: Option<usize>,
    pub hidden: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    pub path: String,
    pub name: String,
    pub kind: Kind,
    pub is_dir: bool,
    pub score: u32,
    /// Char positions within `path` that matched, sorted.
    pub indices: Vec<u32>,
    /// File size in bytes; 0 for a folder or when unknown.
    pub size: u64,
    /// Modified time in ms since the Unix epoch; 0 when unknown or before 1970.
    pub mtime: u64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SearchResponse {
    pub results: Vec<SearchHit>,
    pub truncated: bool,
    pub indexing: bool,
    /// The query's tokens that were taken as filters, lowercased, in query order.
    pub filters: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum QueryError {
    #[error("q is required")]
    EmptyQuery,
    #[error("q must be at most {MAX_QUERY_BYTES} bytes")]
    QueryTooLong,
    #[error("q must contain at most {MAX_ATOMS} atoms")]
    TooManyAtoms,
    #[error("path must be a folder")]
    NotAFolder,
    #[error(transparent)]
    Path(#[from] PathError),
    #[error("search failed")]
    Internal,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub struct SizeResponse {
    pub bytes: u64,
    pub files: u64,
    pub partial: bool,
}

impl SizeResponse {
    fn add_file(&mut self, bytes: u64) {
        self.bytes = self.bytes.saturating_add(bytes);
        self.files += 1;
    }
}

#[derive(Default)]
struct IndexState {
    index: Option<Arc<Index>>,
    built_at: Option<Instant>,
    /// Set while a build runs; flips to `true` when it finishes.
    building: Option<watch::Receiver<bool>>,
}

pub struct Search {
    index_opts: IndexOpts,
    names: Arc<NameFilter>,
    resolve_opts: ResolveOpts,
    stale_after: Duration,
    first_wait: Duration,
    size_deadline: Duration,
    state: Arc<Mutex<IndexState>>,
    sizes: Mutex<LruCache<SizeKey, (Instant, SizeResponse)>>,
    size_walks: Arc<Semaphore>,
    query_scans: Arc<Semaphore>,
}

/// Signals the blocking scan when its awaiting request is dropped.
struct CancelQuery(Arc<AtomicBool>);

impl Drop for CancelQuery {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl std::fmt::Debug for Search {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Search").finish_non_exhaustive()
    }
}

/// Rules under which every caller reads everything, for the wrappers that see all.
fn open_access() -> Access {
    Access::from_flags(Ops::ALL, &[], false)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Search {
    pub fn new(config: &Config, names: Arc<NameFilter>) -> Search {
        Search {
            index_opts: IndexOpts {
                names: names.clone(),
                follow_external_symlinks: config.follow_external_symlinks,
                max_entries: MAX_ENTRIES,
            },
            resolve_opts: ResolveOpts {
                names: names.clone(),
                follow_external_symlinks: config.follow_external_symlinks,
            },
            names,
            stale_after: config.search_stale_after,
            first_wait: FIRST_QUERY_WAIT,
            size_deadline: config.size_deadline,
            state: Arc::default(),
            sizes: Mutex::new(LruCache::new(
                NonZeroUsize::new(SIZE_CACHE_ENTRIES).unwrap_or(NonZeroUsize::MIN),
            )),
            size_walks: Arc::new(Semaphore::new(MAX_SIZE_WALKS)),
            query_scans: Arc::new(Semaphore::new(MAX_QUERY_SCANS)),
        }
    }

    /// Test hook: cap the index at `n` entries.
    pub fn with_max_entries(mut self, n: usize) -> Search {
        self.index_opts.max_entries = n;
        self
    }

    /// Test hook: how long a query with no index yet waits for the build.
    pub fn with_first_wait(mut self, wait: Duration) -> Search {
        self.first_wait = wait;
        self
    }

    /// Test hook: the folder size deadline.
    pub fn with_size_deadline(mut self, deadline: Duration) -> Search {
        self.size_deadline = deadline;
        self
    }

    /// Starts a build unless one is running. Call with the state locked.
    fn start_build(&self, st: &mut IndexState, roots: &Roots) {
        if st.building.is_some() {
            return;
        }
        let (tx, rx) = watch::channel(false);
        st.building = Some(rx);
        let state = Arc::clone(&self.state);
        let roots = roots.clone();
        let opts = self.index_opts.clone();
        tokio::spawn(async move {
            let built = tokio::task::spawn_blocking(move || build_index_in(&roots, opts)).await;
            {
                let mut st = lock(&state);
                match built {
                    Ok(index) => {
                        st.index = Some(Arc::new(index));
                        st.built_at = Some(Instant::now());
                    }
                    Err(e) => tracing::warn!("search index build failed: {e}"),
                }
                st.building = None;
            }
            tx.send_replace(true);
        });
    }

    /// The current index, starting a build when there is none or it went stale. Without an
    /// index, returns the receiver of the running build.
    fn current(&self, roots: &Roots) -> Result<Arc<Index>, watch::Receiver<bool>> {
        let mut st = lock(&self.state);
        if let Some(index) = st.index.clone() {
            let stale = st.built_at.is_none_or(|at| at.elapsed() > self.stale_after);
            if stale {
                self.start_build(&mut st, roots);
            }
            return Ok(index);
        }
        self.start_build(&mut st, roots);
        match &st.building {
            Some(rx) => Err(rx.clone()),
            None => Err(watch::channel(true).1),
        }
    }

    /// Runs a query that sees every entry. Concurrent first queries share one build.
    pub async fn query(&self, root: &Root, q: &SearchQuery) -> Result<SearchResponse, QueryError> {
        self.query_as(root, &open_access(), &Caller::Anonymous, q)
            .await
    }

    /// [`Search::query_in`] for one root.
    pub async fn query_as(
        &self,
        root: &Root,
        access: &Access,
        caller: &Caller,
        q: &SearchQuery,
    ) -> Result<SearchResponse, QueryError> {
        self.query_in(&Roots::single(root.clone()), access, caller, q)
            .await
    }

    /// Runs a query for `caller`: only entries the caller can read come back, a symlink judged
    /// at its target too. A scope the caller can't read is never looked up on disk: the answer
    /// comes from the rules and the path as asked, so a hidden folder shows nothing about itself.
    pub async fn query_in(
        &self,
        roots: &Roots,
        access: &Access,
        caller: &Caller,
        q: &SearchQuery,
    ) -> Result<SearchResponse, QueryError> {
        if q.q.len() > MAX_QUERY_BYTES {
            return Err(QueryError::QueryTooLong);
        }
        let parsed = filter::parse(&q.q);
        let pattern = Pattern::parse(&parsed.name, CaseMatching::Smart, Normalization::Smart);
        // `None` for a query of filters only. Blank text beside them is not a name: nucleo
        // splits on spaces alone, so it can make an atom of a lone tab.
        let pattern =
            (!parsed.name.trim().is_empty() && !pattern.atoms.is_empty()).then_some(pattern);
        if pattern.is_none() && parsed.filters.is_empty() {
            return Err(QueryError::EmptyQuery);
        }
        if pattern.as_ref().is_some_and(|p| p.atoms.len() > MAX_ATOMS) {
            return Err(QueryError::TooManyAtoms);
        }
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
        let resolved_filters = parsed.filters.resolve(now_ms);
        let filters = parsed.filters.tokens().to_vec();
        let prefix = match q.path.as_deref() {
            None | Some("") => None,
            Some(p) if roots.is_top(p) => None,
            Some(p) => {
                let asked = safe_path::asked(p, &self.names)?;
                let asked_prefix = || {
                    let mut out = String::from("/");
                    for part in asked.components() {
                        out.push_str(&part.as_os_str().to_string_lossy());
                        out.push('/');
                    }
                    (out != "/").then_some(out)
                };
                if !access.can(caller, &asked, Op::Read) {
                    asked_prefix()
                } else {
                    let (roots2, p2, opts) =
                        (roots.clone(), p.to_owned(), self.resolve_opts.clone());
                    let (access2, caller2, asked2) =
                        (access.clone(), caller.clone(), asked.clone());
                    let resolved = tokio::task::spawn_blocking(move || {
                        let found = roots2.resolve(&p2, &opts);
                        // A missing name under a link into a folder the caller can't read
                        // answers like an existing one there (an empty result), never 404.
                        let hide = matches!(found, Err(PathError::NotFound))
                            && crate::api::authz::denied_when_missing(
                                &access2, &caller2, &roots2, &asked2,
                            );
                        (!hide).then_some(found)
                    })
                    .await
                    .map_err(|_| QueryError::Internal)?;
                    match resolved {
                        None => asked_prefix(),
                        Some(found) => {
                            let resolved = found?;
                            let readable = roots
                                .rel_of(&resolved.fs_path)
                                .is_none_or(|real| access.can(caller, &real, Op::Read));
                            if !readable {
                                asked_prefix()
                            } else if !resolved.is_dir() {
                                return Err(QueryError::NotAFolder);
                            } else {
                                (resolved.rel != "/").then_some(resolved.rel)
                            }
                        }
                    }
                }
            }
        };
        let limit = q.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
        let hidden = q.hidden && self.names.dotfiles();

        let index = match self.current(roots) {
            Ok(index) => index,
            Err(mut rx) => {
                if !self.first_wait.is_zero() {
                    let _ = tokio::time::timeout(self.first_wait, rx.wait_for(|done| *done)).await;
                }
                match lock(&self.state).index.clone() {
                    Some(index) => index,
                    None => {
                        return Ok(SearchResponse {
                            results: Vec::new(),
                            truncated: false,
                            indexing: true,
                            filters,
                        });
                    }
                }
            }
        };
        let permit = self
            .query_scans
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| QueryError::Internal)?;
        let filter = access.read_filter(caller);
        let cancelled = Arc::new(AtomicBool::new(false));
        let _cancel_on_drop = CancelQuery(cancelled.clone());
        let truncated = index.truncated;
        let results = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            run_query(
                &index,
                pattern.as_ref(),
                resolved_filters,
                prefix.as_deref(),
                hidden,
                limit,
                &filter,
                &cancelled,
            )
        })
        .await
        .map_err(|_| QueryError::Internal)?;
        Ok(SearchResponse {
            results,
            truncated,
            indexing: false,
            filters,
        })
    }

    /// Recursive size of the folder at `path` (percent-encoded). Cached for [`SIZE_TTL`].
    pub async fn size(&self, root: &Root, path: &str) -> Result<SizeResponse, QueryError> {
        self.size_as(root, &open_access(), &Caller::Anonymous, path)
            .await
    }

    /// [`Search::size_in`] for one root.
    pub async fn size_as(
        &self,
        root: &Root,
        access: &Access,
        caller: &Caller,
        path: &str,
    ) -> Result<SizeResponse, QueryError> {
        self.size_in(&Roots::single(root.clone()), access, caller, path)
            .await
    }

    /// The size of the folder at `path` as `caller` sees it: folders the caller can't read are
    /// left out of the count, and the top level counts the roots the caller can read. The cache
    /// is per caller. The route has already checked that the caller can read `path` itself.
    pub async fn size_in(
        &self,
        roots: &Roots,
        access: &Access,
        caller: &Caller,
        path: &str,
    ) -> Result<SizeResponse, QueryError> {
        let dir = if roots.is_top(path) {
            // No folder is the top level: the empty path stands for it, as in the rules.
            PathBuf::new()
        } else {
            let (roots2, p, opts) = (roots.clone(), path.to_owned(), self.resolve_opts.clone());
            let resolved = tokio::task::spawn_blocking(move || roots2.resolve(&p, &opts))
                .await
                .map_err(|_| QueryError::Internal)??;
            if !resolved.is_dir() {
                return Err(QueryError::NotAFolder);
            }
            resolved.fs_path
        };
        let key = (dir, caller.name().map(str::to_owned));
        if let Some((at, hit)) = lock(&self.sizes).get(&key).copied()
            && at.elapsed() < SIZE_TTL
        {
            return Ok(hit);
        }
        let size = self
            .measure_size(key.0.clone(), access, caller, roots)
            .await?;
        lock(&self.sizes).put(key, (Instant::now(), size));
        Ok(size)
    }

    /// Counts the folder `dir`, or with an empty `dir` every root the caller can read, under
    /// one deadline.
    async fn measure_size(
        &self,
        dir: PathBuf,
        access: &Access,
        caller: &Caller,
        judged: impl Into<Judged>,
    ) -> Result<SizeResponse, QueryError> {
        let permit = self
            .size_walks
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| QueryError::Internal)?;
        let (deadline, names) = (self.size_deadline, self.names.clone());
        let (filter, Judged(roots)) = (access.read_filter(caller), judged.into());
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let dirs = if dir.as_os_str().is_empty() {
                roots
                    .readable_mounts(&names, &filter)
                    .map(|(mount, _)| mount.root.canon.clone())
                    .collect()
            } else {
                vec![dir]
            };
            dir_size(&dirs, deadline, &names, &filter, &roots)
        })
        .await
        .map_err(|_| QueryError::Internal)
    }
}

/// The roots a size walk is judged against. A canonical folder alone is the single root.
struct Judged(Roots);

impl From<&Roots> for Judged {
    fn from(roots: &Roots) -> Judged {
        Judged(roots.clone())
    }
}

impl From<&PathBuf> for Judged {
    fn from(root: &PathBuf) -> Judged {
        Judged(single(root))
    }
}

/// Sums regular file sizes under each of `dirs` without following symlinks, stopping at
/// `deadline`. A folder `filter` refuses (judged at its place in `roots`) is skipped with
/// everything in it. The walk never follows links, so every path is a real location.
pub fn dir_size(
    dirs: &[PathBuf],
    deadline: Duration,
    names: &NameFilter,
    filter: &ReadFilter,
    roots: &Roots,
) -> SizeResponse {
    let end = Instant::now() + deadline;
    let mut out = SizeResponse {
        bytes: 0,
        files: 0,
        partial: false,
    };
    for dir in dirs {
        let walk = walkdir::WalkDir::new(dir)
            .follow_links(false)
            .max_open(crate::WALK_MAX_OPEN)
            .into_iter()
            .filter_entry(|e| {
                if e.depth() == 0 {
                    return true;
                }
                if names.excludes(&e.file_name().to_string_lossy()) || roots.hides(names, e.path())
                {
                    return false;
                }
                if filter.uniform() == Some(true) || !e.file_type().is_dir() {
                    return true;
                }
                // A location outside every root (an external link's target) has no rule: it
                // counts as readable, as it does everywhere else.
                roots
                    .rel_of(e.path())
                    .is_none_or(|rel| filter.allows_path(&rel))
            });
        for entry in walk {
            if Instant::now() >= end {
                out.partial = true;
                return out;
            }
            let Ok(entry) = entry else { continue };
            if !entry.file_type().is_file() {
                continue;
            }
            if let Ok(meta) = entry.metadata() {
                out.add_file(meta.len());
            }
        }
    }
    out
}

/// Ordering key: higher rank first, then shorter path, then index order. The rank is the fuzzy
/// score, or [`Resolved::rank`] for filters with no words to match.
type Key = (u64, Reverse<usize>, Reverse<usize>);

/// Indexes with more entries than this are scanned on several threads.
const PARALLEL_QUERY_MIN: usize = 32_768;
/// Most threads one query uses.
const MAX_QUERY_THREADS: usize = 4;

/// The best `limit` hits. `pattern` is `None` for a query of filters only, whose hits have no
/// score or indices.
#[allow(clippy::too_many_arguments)]
fn run_query(
    index: &Index,
    pattern: Option<&Pattern>,
    filters: Option<Resolved>,
    prefix: Option<&str>,
    hidden: bool,
    limit: usize,
    filter: &ReadFilter,
    cancelled: &AtomicBool,
) -> Vec<SearchHit> {
    if filter.uniform() == Some(false) {
        return Vec::new();
    }
    let scan = QueryScan {
        pattern,
        filters,
        prefix,
        hidden,
        limit,
        filter,
        cancelled,
    };
    let n = index.entries.len();
    let threads = if n < PARALLEL_QUERY_MIN {
        1
    } else {
        std::thread::available_parallelism()
            .map_or(1, |t| t.get())
            .clamp(1, MAX_QUERY_THREADS)
    };
    // Each chunk keeps its own best `limit`; the overall best `limit` are among them, and
    // the key includes the entry's index, so the result is the same as one pass.
    let mut keys: Vec<Key> = if threads == 1 {
        top_keys(index, 0..n, &scan)
    } else {
        let per = n.div_ceil(threads);
        std::thread::scope(|scope| {
            let scan = &scan;
            let handles: Vec<_> = (0..threads)
                .map(|t| {
                    let range = (t * per).min(n)..((t + 1) * per).min(n);
                    scope.spawn(move || top_keys(index, range, scan))
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|h| h.join().unwrap_or_default())
                .collect()
        })
    };
    if cancelled.load(Ordering::Relaxed) {
        return Vec::new();
    }
    keys.sort_unstable_by(|a, b| b.cmp(a));
    keys.truncate(limit);
    let mut matcher = Matcher::new(nucleo_matcher::Config::DEFAULT.match_paths());
    let mut buf = Vec::new();
    keys.into_iter()
        .take_while(|_| !cancelled.load(Ordering::Relaxed))
        .filter_map(|(_, _, Reverse(i))| {
            let e = &index.entries[i];
            let mut indices = Vec::new();
            let score = match pattern {
                Some(pattern) => {
                    score_entry(e, pattern, &mut matcher, &mut buf, Some(&mut indices))?
                }
                None => 0,
            };
            Some(SearchHit {
                path: e.path.clone(),
                name: e.name().to_owned(),
                kind: e.kind,
                is_dir: e.is_dir,
                score,
                indices,
                size: if e.size == SIZE_UNKNOWN { 0 } else { e.size },
                // Both a time before 1970 and `MTIME_UNKNOWN` are negative.
                mtime: u64::try_from(e.mtime_ms).unwrap_or(0),
            })
        })
        .collect()
}

struct QueryScan<'a> {
    pattern: Option<&'a Pattern>,
    filters: Option<Resolved>,
    prefix: Option<&'a str>,
    hidden: bool,
    limit: usize,
    filter: &'a ReadFilter,
    cancelled: &'a AtomicBool,
}

/// The best keys among `index.entries[range]`, unordered.
fn top_keys(index: &Index, range: std::ops::Range<usize>, scan: &QueryScan<'_>) -> Vec<Key> {
    let QueryScan {
        pattern,
        filters,
        prefix,
        hidden,
        limit,
        filter,
        cancelled,
    } = *scan;
    let everything = filter.uniform() == Some(true);
    // A negated word only excludes and scores 0, so with no other word every hit would tie:
    // the filters order those, as they do a query of filters only.
    let filter_order =
        filters.filter(|_| pattern.is_none_or(|p| p.atoms.iter().all(|atom| atom.negative)));
    let mut matcher = Matcher::new(nucleo_matcher::Config::DEFAULT.match_paths());
    let mut buf = Vec::new();
    let mut heap: BinaryHeap<Reverse<Key>> = BinaryHeap::with_capacity(limit + 1);
    for (scanned, i) in range.enumerate() {
        if scanned.is_multiple_of(QUERY_CANCEL_INTERVAL) && cancelled.load(Ordering::Relaxed) {
            return Vec::new();
        }
        let e = &index.entries[i];
        if !hidden && e.hidden {
            continue;
        }
        if let Some(p) = prefix
            && !(e.path.starts_with(p) && e.path.len() > p.len())
        {
            continue;
        }
        if !everything
            && !(filter.allows(&e.path) && e.link_real.as_deref().is_none_or(|r| filter.allows(r)))
        {
            continue;
        }
        // Only now that the caller can read the entry do its size and time matter.
        if filters.is_some_and(|f| !f.matches(e.is_dir, e.size, e.mtime_ms)) {
            continue;
        }
        let score = match pattern {
            Some(pattern) => match score_entry(e, pattern, &mut matcher, &mut buf, None) {
                Some(score) => score,
                None => continue,
            },
            None => 0,
        };
        let rank = filter_order.map_or(u64::from(score), |f| f.rank(e.size, e.mtime_ms));
        let key = (rank, Reverse(e.path.len()), Reverse(i));
        if heap.len() < limit {
            heap.push(Reverse(key));
        } else if heap.peek().is_some_and(|min| key > min.0) {
            heap.pop();
            heap.push(Reverse(key));
        }
    }
    heap.into_iter().map(|r| r.0).collect()
}

/// Scores against the full path, plus a bonus when the whole pattern matches the name.
/// With `indices`, fills them from the name match when there is one, else the path match.
fn score_entry(
    e: &IndexEntry,
    pattern: &Pattern,
    matcher: &mut Matcher,
    buf: &mut Vec<char>,
    indices: Option<&mut Vec<u32>>,
) -> Option<u32> {
    let path_score = pattern.score(Utf32Str::new(&e.path, buf), matcher)?;
    let name = e.name();
    match indices {
        None => {
            let name_score = pattern.score(Utf32Str::new(name, buf), matcher);
            Some(path_score + name_score.unwrap_or(0))
        }
        Some(out) => {
            let name_score = pattern.indices(Utf32Str::new(name, buf), matcher, out);
            match name_score {
                Some(ns) => {
                    for i in out.iter_mut() {
                        *i += e.name_char_start;
                    }
                    out.sort_unstable();
                    out.dedup();
                    Some(path_score + ns)
                }
                None => {
                    out.clear();
                    pattern.indices(Utf32Str::new(&e.path, buf), matcher, out);
                    out.sort_unstable();
                    out.dedup();
                    Some(path_score)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_walk_keeps_its_permit_after_request_is_dropped() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        runtime.block_on(async {
            let root = tempfile::tempdir().unwrap();
            let search = Search::new(&Config::for_root(root.path()), Default::default());
            let dir = root.path().to_path_buf();

            // Keep the walk queued so it cannot finish before we drop the request.
            let (release, wait) = std::sync::mpsc::channel();
            let blocker = tokio::task::spawn_blocking(move || wait.recv());
            let access = open_access();
            let mut request =
                Box::pin(search.measure_size(dir.clone(), &access, &Caller::Anonymous, &dir));
            let pending = futures_util::poll!(&mut request).is_pending();
            drop(request);
            let permits = search.size_walks.available_permits();
            release.send(()).unwrap();
            blocker.await.unwrap().unwrap();

            assert!(pending);
            assert_eq!(permits, MAX_SIZE_WALKS - 1);
        });
    }

    #[test]
    fn size_bytes_saturate_at_u64_max() {
        let mut size = SizeResponse {
            bytes: u64::MAX - 1,
            files: 1,
            partial: false,
        };
        size.add_file(2);
        assert_eq!(size.bytes, u64::MAX);
        assert_eq!(size.files, 2);
    }

    #[test]
    fn cancelled_query_stops_without_returning_hits() {
        let root = Path::new("/r");
        let index = Index {
            entries: make_entry(root, Path::new("/r/hit.txt"), false)
                .into_iter()
                .collect(),
            truncated: false,
        };
        let pattern = Pattern::parse("hit", CaseMatching::Smart, Normalization::Smart);
        let cancelled = AtomicBool::new(true);
        let hits = run_query(
            &index,
            Some(&pattern),
            None,
            None,
            false,
            10,
            &ReadFilter::all(),
            &cancelled,
        );
        assert!(hits.is_empty(), "{hits:?}");
    }

    // The index holds up to `MAX_ENTRIES` (1,000,000) of them.
    #[cfg(target_pointer_width = "64")]
    #[test]
    fn index_entry_stays_small() {
        assert!(std::mem::size_of::<IndexEntry>() <= 80);
    }

    #[test]
    fn hit_without_metadata_has_zero_size_and_mtime() {
        let root = Path::new("/r");
        let index = Index {
            entries: make_entry(root, Path::new("/r/hit.txt"), false)
                .into_iter()
                .collect(),
            truncated: false,
        };
        let pattern = Pattern::parse("hit", CaseMatching::Smart, Normalization::Smart);
        let hits = run_query(
            &index,
            Some(&pattern),
            None,
            None,
            false,
            10,
            &ReadFilter::all(),
            &AtomicBool::new(false),
        );
        assert_eq!(hits.len(), 1);
        assert_eq!((hits[0].size, hits[0].mtime), (0, 0));
    }

    #[test]
    fn entry_without_metadata_matches_names_but_no_filter() {
        let root = Path::new("/r");
        let index = Index {
            entries: [("/r/hit.txt", false), ("/r/hits", true)]
                .into_iter()
                .filter_map(|(path, is_dir)| make_entry(root, Path::new(path), is_dir))
                .collect(),
            truncated: false,
        };
        assert_eq!(found(&index, "hit", None, 10).len(), 2);
        for filters in [
            "size:>=0",
            "size:<1tb",
            "newer:99999999999y",
            "older:0m",
            "older:99999999999y",
        ] {
            for q in [filters.to_owned(), format!("hit {filters}")] {
                let hits = found(&index, &q, None, 10);
                assert!(hits.is_empty(), "{q}: {hits:?}");
            }
        }
    }

    #[test]
    fn build_index_stores_size_and_modified_time() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("folder")).unwrap();
        let set = |name: &str, time| {
            let path = root.join(name);
            std::fs::write(&path, b"hello").unwrap();
            let file = std::fs::File::options().write(true).open(path).unwrap();
            file.set_modified(time).unwrap();
        };
        set(
            "new.txt",
            UNIX_EPOCH + Duration::from_millis(1_700_000_000_123),
        );
        set("old.txt", UNIX_EPOCH - Duration::from_secs(60));
        let index = build_index(
            &root,
            IndexOpts {
                names: Default::default(),
                follow_external_symlinks: false,
                max_entries: MAX_ENTRIES,
            },
        );
        let entry = |path: &str| index.entries.iter().find(|e| e.path == path).unwrap();
        let new = entry("/new.txt");
        assert_eq!((new.size, new.mtime_ms), (5, 1_700_000_000_123));
        assert_eq!(entry("/old.txt").mtime_ms, -60_000);
        let folder = entry("/folder/");
        assert_eq!(folder.size, 0);
        assert!(folder.mtime_ms > 0, "{}", folder.mtime_ms);
    }

    /// The pattern and filters of `q`, as `query_as` hands them on.
    fn split_query(q: &str) -> (Option<Pattern>, Option<Resolved>) {
        let parsed = filter::parse(q);
        let pattern = Pattern::parse(&parsed.name, CaseMatching::Smart, Normalization::Smart);
        let now_ms = 1_800_000_000_000;
        (
            (!pattern.atoms.is_empty()).then_some(pattern),
            parsed.filters.resolve(now_ms),
        )
    }

    /// The paths `run_query` returns for `q`, for a caller who reads everything.
    fn found(index: &Index, q: &str, prefix: Option<&str>, limit: usize) -> Vec<String> {
        let (pattern, filters) = split_query(q);
        run_query(
            index,
            pattern.as_ref(),
            filters,
            prefix,
            false,
            limit,
            &ReadFilter::all(),
            &AtomicBool::new(false),
        )
        .into_iter()
        .map(|h| h.path)
        .collect()
    }

    /// One pass over the whole index, the way queries ran before they were split.
    fn single_pass(index: &Index, q: &str, prefix: Option<&str>, limit: usize) -> Vec<String> {
        let (pattern, filters) = split_query(q);
        let mut keys = top_keys(
            index,
            0..index.entries.len(),
            &QueryScan {
                pattern: pattern.as_ref(),
                filters,
                prefix,
                hidden: false,
                limit,
                filter: &ReadFilter::all(),
                cancelled: &AtomicBool::new(false),
            },
        );
        keys.sort_unstable_by(|a, b| b.cmp(a));
        keys.into_iter()
            .map(|(_, _, Reverse(i))| index.entries[i].path.clone())
            .collect()
    }

    #[test]
    fn filters_order_a_query_of_only_negated_words() {
        let root = Path::new("/r");
        let now_ms: i64 = 1_800_000_000_000;
        let day_ms: i64 = 86_400_000;
        // The shorter the path, the older and smaller the file.
        let index = Index {
            entries: [
                ("/r/a.txt", 10, 3),
                ("/r/middle.txt", 20, 2),
                ("/r/the-longest.txt", 30, 1),
                ("/r/tmp.txt", 40, 0),
            ]
            .into_iter()
            .filter_map(|(path, size, days_old)| {
                let mut e = make_entry(root, Path::new(path), false)?;
                e.size = size;
                e.mtime_ms = now_ms - days_old * day_ms;
                Some(e)
            })
            .collect(),
            truncated: false,
        };
        let longest_first = ["/the-longest.txt", "/middle.txt", "/a.txt"];
        let shortest_first = ["/a.txt", "/middle.txt", "/the-longest.txt"];
        for (q, want) in [
            ("newer:7d !tmp", longest_first),
            ("newer:7d !tmp !zzz", longest_first),
            ("size:>0 !tmp", longest_first),
            ("size:<1kb !tmp", shortest_first),
            ("older:0m !tmp", shortest_first),
        ] {
            assert_eq!(found(&index, q, None, 10), want, "{q}");
            assert_eq!(found(&index, q, None, 1), want[..1], "{q}");
        }
        // A word to match keeps the score's order, and so does a query with no filter.
        assert_eq!(
            found(&index, "txt !tmp newer:7d", None, 10),
            found(&index, "txt !tmp", None, 10)
        );
        assert_eq!(found(&index, "!tmp", None, 10), shortest_first);
    }

    #[test]
    fn parallel_query_matches_single_pass() {
        let root = Path::new("/r");
        let mut index = Index::default();
        for i in 0..PARALLEL_QUERY_MIN * 2 + 123 {
            let p = format!(
                "/r/dir{}/sub{}/file_{i}_needle{}.txt",
                i % 97,
                i % 13,
                i % 5
            );
            index.entries.extend(make_entry(root, Path::new(&p), false));
            if i % 50 == 0 {
                let d = format!("/r/dir{}/hidden.{i}", i % 97);
                index.entries.extend(make_entry(root, Path::new(&d), true));
            }
        }
        assert!(index.entries.len() > PARALLEL_QUERY_MIN);
        // Sizes and times that repeat, so a filter-only order has ties across chunks.
        for (i, e) in index.entries.iter_mut().enumerate() {
            e.size = (i % 1009) as u64;
            e.mtime_ms = (i % 997) as i64;
        }
        for (q, prefix, limit) in [
            ("needle3", None, 100),
            ("file 7", None, 1),
            ("sub1 txt", Some("/dir4/"), 1000),
            ("zzzz", None, 100),
            ("d", None, 1000),
            ("size:>500", None, 100),
            ("size:<3", Some("/dir4/"), 1000),
            ("older:1d", None, 1000),
            ("needle3 size:>1000", None, 100),
            ("size:>500 !needle3", None, 100),
            ("older:1d !sub1", Some("/dir4/"), 1),
        ] {
            let got = found(&index, q, prefix, limit);
            assert_eq!(got, single_pass(&index, q, prefix, limit), "{q}");
            assert!(got.len() <= limit);
        }
    }
}
