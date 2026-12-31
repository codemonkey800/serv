//! Live reload: file watcher, SSE events and HTML injection.
//!
//! With `--live-reload`, a recursive notify watcher on the root feeds a debounce thread.
//! When the root is one file, the watcher is on its parent folder instead (non-recursive, so
//! an atomic save that renames over the file is still seen) and events for anything but the
//! file itself are dropped.
//! A batch is published after a quiet period, a maximum wait, or when its history fills.
//! Subscribers joining during a batch receive its readable changes. Each subscriber keeps only
//! the paths it may read and receives a `css` event for CSS-only changes, or a full `reload`
//! when any readable path is non-CSS or the subscriber's batch overflowed. Upload temp files
//! (`.serv-upload-*.part`) and paths excluded by the [`NameFilter`] are filtered before queueing.
//! The watcher queues paths without filesystem I/O. If the queue and its spill buffer fill, or
//! the backend reports a rescan, the worker reconciles the tree in slices and sends a pathless
//! reload to subscribers with a readable path in the affected tree.
//!
//! With several roots each has its own recursive watch on the one watcher, and every path
//! starts with the name of its root (`Videos/a.mp4`), as rules see it.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use bytes::Bytes;
use notify::event::ModifyKind;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::broadcast;

use crate::access::ReadFilter;
use crate::config::Config;
use crate::names::NameFilter;
use crate::prefix::PathPrefix;
use crate::roots::Roots;
use crate::state::AppState;

/// How long the watcher waits for quiet before publishing a batch.
pub const DEBOUNCE: Duration = Duration::from_millis(100);

/// Maximum time to collect a batch after its first eligible path.
const MAX_BATCH_WAIT: Duration = Duration::from_secs(1);

/// Maximum number of readable paths in a subscriber's batch before it needs a full reload.
const MAX_BATCH_PATHS: usize = 10_000;

/// Maximum number of pending watcher messages while the debounce worker catches up.
const MAX_PENDING_PATHS: usize = 10_000;

/// Maximum paths retained in the spill buffer before falling back to a rescan.
const MAX_SPILL_PATHS: usize = MAX_PENDING_PATHS;

/// Maximum filesystem entries reconciled between normal watcher batches.
const MAX_RESCAN_ENTRIES_PER_BATCH: usize = 256;

/// Maximum recorded paths retained for subscribers joining a pending batch.
const MAX_BATCH_HISTORY: usize = MAX_BATCH_PATHS + MAX_PENDING_PATHS;

/// Number of published changes buffered for a subscriber.
const SUBSCRIBER_BUFFER: usize = 64;

/// The tag inserted into served HTML. The script URL carries the path prefix, and the script
/// finds its event stream from that URL.
pub fn script_tag(prefix: &PathPrefix) -> String {
    format!(
        r#"<script src="{}"></script>"#,
        prefix.join("/__serv/livereload.js")
    )
}

/// One published change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// `"css"` or `"reload"`.
    pub event: &'static str,
    /// Root-relative path (virtual with a top level) with `/` separators and no leading slash,
    /// or empty after a rescan.
    pub path: String,
}

#[derive(Default)]
struct Subscribers(Mutex<Batch>);

#[derive(Default)]
struct Batch {
    subscribers: Vec<Subscriber>,
    history: Vec<RecordedPath>,
}

struct RecordedPath {
    // ReadFilter takes root-relative paths with a leading slash.
    requested: String,
    resolved: Option<String>,
}

impl RecordedPath {
    fn new(path: &str, real: Option<&str>) -> Self {
        Self {
            requested: format!("/{path}"),
            resolved: real.filter(|r| *r != path).map(|r| format!("/{r}")),
        }
    }

    fn readable_by(&self, filter: &ReadFilter) -> bool {
        filter.uniform().unwrap_or_else(|| {
            filter.allows(&self.requested)
                && self
                    .resolved
                    .as_deref()
                    .is_none_or(|real| filter.allows(real))
        })
    }
}

struct Subscriber {
    filter: ReadFilter,
    tx: broadcast::Sender<Change>,
    count: usize,
    last_rescan: u64,
    change: Option<Change>,
}

impl Subscriber {
    /// Count paths after both access checks. Keep only the event and its representative path.
    fn record(&mut self, path: &RecordedPath) {
        if !path.readable_by(&self.filter) {
            return;
        }
        let change = self.change.get_or_insert_with(|| Change {
            event: "css",
            path: String::new(),
        });
        if self.count == MAX_BATCH_PATHS {
            change.event = "reload";
            return;
        }
        self.count += 1;
        if !is_css(&path.requested) {
            change.event = "reload";
        }
        change.path.clear();
        change.path.push_str(&path.requested[1..]);
    }
}

impl Batch {
    fn publish(&mut self) {
        self.history.clear();
        self.subscribers.retain_mut(|subscriber| {
            subscriber.count = 0;
            match subscriber.change.take() {
                Some(change) => subscriber.tx.send(change).is_ok(),
                None => subscriber.tx.receiver_count() != 0,
            }
        });
    }
}

impl Subscribers {
    fn subscribe(&self, filter: ReadFilter) -> broadcast::Receiver<Change> {
        let (tx, rx) = broadcast::channel(SUBSCRIBER_BUFFER);
        let mut batch = self.0.lock().unwrap();
        batch.subscribers.retain(|s| s.tx.receiver_count() != 0);
        let mut subscriber = Subscriber {
            filter,
            tx,
            count: 0,
            last_rescan: 0,
            change: None,
        };
        for path in &batch.history {
            subscriber.record(path);
        }
        batch.subscribers.push(subscriber);
        rx
    }

    fn record_path<W: Watching + ?Sized>(&self, watching: &W, path: &Path, relative: &str) {
        let real = real_rel(path, watching);
        self.record(relative, real.as_deref());
    }

    fn record(&self, path: &str, real: Option<&str>) {
        let path = RecordedPath::new(path, real);
        let mut batch = self.0.lock().unwrap();
        for subscriber in &mut batch.subscribers {
            subscriber.record(&path);
        }
        batch.history.push(path);
        if batch.history.len() == MAX_BATCH_HISTORY {
            batch.publish();
        }
    }

    /// Returns true when every current subscriber has been covered or denies all reads.
    fn reconcile_path(&self, scan: u64, path: &RecordedPath) -> bool {
        let mut batch = self.0.lock().unwrap();
        let mut complete = true;
        for subscriber in &mut batch.subscribers {
            if subscriber.last_rescan == scan
                || subscriber.filter.uniform() == Some(false)
                || subscriber.tx.receiver_count() == 0
            {
                continue;
            }
            if path.readable_by(&subscriber.filter) {
                subscriber.last_rescan = scan;
                subscriber.change = Some(Change {
                    event: "reload",
                    path: String::new(),
                });
            } else {
                complete = false;
            }
        }
        complete
    }

    fn publish(&self) {
        self.0.lock().unwrap().publish();
    }
}

/// Live reload state. Inert (no watcher, no channel) without `--live-reload`.
pub struct Reload {
    inner: Option<Inner>,
}

struct Inner {
    subscribers: Arc<Subscribers>,
    /// Kept alive for the watch; dropping it stops the debounce thread too.
    _watcher: Option<RecommendedWatcher>,
}

impl std::fmt::Debug for Reload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reload")
            .field("enabled", &self.inner.is_some())
            .finish()
    }
}

impl Reload {
    pub fn new(config: &Config, roots: &Roots, names: Arc<NameFilter>) -> Reload {
        if !config.live_reload {
            return Reload { inner: None };
        }
        let subscribers = Arc::new(Subscribers::default());
        let watching = Layout::new(config, roots);
        let shown: Vec<_> = watching
            .roots()
            .map(|(_, canon)| canon.display().to_string())
            .collect();
        let watcher = match start_watcher(
            watching,
            config.follow_external_symlinks,
            names,
            subscribers.clone(),
        ) {
            Ok(w) => Some(w),
            Err(e) => {
                tracing::warn!("live reload: cannot watch {}: {e}", shown.join(", "));
                None
            }
        };
        Reload {
            inner: Some(Inner {
                subscribers,
                _watcher: watcher,
            }),
        }
    }

    pub fn enabled(&self) -> bool {
        self.inner.is_some()
    }

    /// A receiver for readable changes from the pending and future batches, or `None` when disabled.
    pub fn subscribe(&self, filter: ReadFilter) -> Option<broadcast::Receiver<Change>> {
        self.inner.as_ref().map(|i| i.subscribers.subscribe(filter))
    }
}

/// One watched root.
#[derive(Debug, Clone)]
struct Watched {
    /// Starts every path published for this root: its name with a top level, else empty.
    name: String,
    /// The spellings its event paths can have, the canonical one first.
    spellings: Vec<PathBuf>,
}

/// Everything watched: one root served at `/`, or those under a top level.
#[derive(Debug, Clone)]
struct Layout(Vec<Watched>);

/// The spellings of one root served at `/`.
impl From<Vec<PathBuf>> for Layout {
    fn from(spellings: Vec<PathBuf>) -> Layout {
        Layout(vec![Watched {
            name: String::new(),
            spellings,
        }])
    }
}

impl Layout {
    fn new(config: &Config, roots: &Roots) -> Layout {
        // In the order of the roots. `AppState::new` has read them already, so this works.
        let given = config.root_specs().unwrap_or_default();
        Layout(
            roots
                .mounts()
                .iter()
                .enumerate()
                .map(|(i, mount)| {
                    let canon = &mount.root.canon;
                    let given = given.get(i).map_or(canon, |spec| &spec.path);
                    Watched {
                        name: mount.name.clone(),
                        spellings: vec![canon.clone(), given.clone()],
                    }
                })
                .collect(),
        )
    }

    /// The root served at `/`; `None` with a top level.
    fn one(&self) -> Option<&Watched> {
        match self.0.as_slice() {
            [only] if only.name.is_empty() => Some(only),
            _ => None,
        }
    }
}

/// How filesystem paths become published ones. A lone path is one root served at `/`.
trait Watching {
    /// Each root: what starts its published paths, and its canonical folder.
    fn roots(&self) -> impl Iterator<Item = (&str, &Path)>;

    /// The path that an event or a scanned entry is published as, or `None` when it is ignored.
    fn admit(&self, path: &Path, file_root: bool, names: &NameFilter) -> Option<String>;
}

impl<P: AsRef<Path> + ?Sized> Watching for P {
    fn roots(&self) -> impl Iterator<Item = (&str, &Path)> {
        std::iter::once(("", self.as_ref()))
    }

    fn admit(&self, path: &Path, file_root: bool, names: &NameFilter) -> Option<String> {
        event_relative(path, &[self], file_root, names)
    }
}

impl Watching for Layout {
    fn roots(&self) -> impl Iterator<Item = (&str, &Path)> {
        self.0
            .iter()
            .map(|w| (w.name.as_str(), w.spellings[0].as_path()))
    }

    fn admit(&self, path: &Path, file_root: bool, names: &NameFilter) -> Option<String> {
        if let Some(only) = self.one() {
            return event_relative(path, &only.spellings, file_root, names);
        }
        let inside = |w: &'_ Watched, spellings: usize| {
            let rel = relative(path, &w.spellings[..spellings], false)?;
            Some((w.name.clone(), rel))
        };
        // Canonical spellings first: the path given for one root can lie inside another.
        let (name, rel) = (self.0.iter().find_map(|w| inside(w, 1)))
            .or_else(|| self.0.iter().find_map(|w| inside(w, w.spellings.len())))?;
        let excluded = rel.split('/').any(|seg| names.excludes(seg));
        let published = under(&name, rel);
        // The cache and the trash are reserved per root, so both looks need the root's name.
        let reserved = names.hides_real(Path::new(&published))
            || (names.has_hidden_cache()
                && real_rel(path, self).is_some_and(|real| names.hides_real(Path::new(&real))));
        (!ignored(&published) && !excluded && !reserved).then_some(published)
    }
}

/// `rel`, a path inside the root that publishes its paths under `name`.
fn under(name: &str, rel: String) -> String {
    match (name.is_empty(), rel.is_empty()) {
        (true, _) => rel,
        (false, true) => name.to_owned(),
        (false, false) => format!("{name}/{rel}"),
    }
}

fn start_watcher(
    watching: Layout,
    follow_external_symlinks: bool,
    names: Arc<NameFilter>,
    subscribers: Arc<Subscribers>,
) -> notify::Result<RecommendedWatcher> {
    let only_file = watching.one().is_some_and(|w| w.spellings[0].is_file());
    let (on_event, queue) = watcher_events(watching.clone(), only_file, names.clone());
    let config = notify::Config::default().with_follow_symlinks(follow_external_symlinks);
    let mut watcher = RecommendedWatcher::new(on_event, config)?;
    // A root that can't be watched doesn't stop the others.
    for (_, canon) in watching.roots() {
        let watched = match canon.parent().filter(|_| only_file) {
            Some(parent) => watcher.watch(parent, RecursiveMode::NonRecursive),
            None => watcher.watch(canon, RecursiveMode::Recursive),
        };
        if let Err(e) = watched {
            tracing::warn!("live reload: cannot watch {}: {e}", canon.display());
        }
    }
    std::thread::Builder::new()
        .name("serv-livereload".into())
        .spawn(move || {
            queue.run(
                &watching,
                &subscribers,
                &names,
                only_file,
                follow_external_symlinks,
            )
        })
        .map_err(|e| notify::Error::generic(&e.to_string()))?;
    Ok(watcher)
}

enum Pending {
    Path {
        absolute: PathBuf,
        relative: String,
        kind: EventKind,
    },
    Wake,
}

impl Pending {
    /// Returns whether this message should extend the quiet period.
    fn record<W: Watching + ?Sized>(self, watching: &W, subscribers: &Subscribers) -> bool {
        if let Self::Path {
            absolute,
            relative,
            kind,
        } = self
        {
            if is_folder_touch(&kind, || absolute.is_dir()) {
                return false;
            }
            subscribers.record_path(watching, &absolute, &relative);
        }
        true
    }
}

#[derive(Default)]
struct Overflow {
    paths: Vec<Pending>,
    rescan: bool,
}

struct WatchQueue {
    rx: mpsc::Receiver<Pending>,
    overflow: Arc<Mutex<Overflow>>,
}

impl WatchQueue {
    fn run<W: Watching>(
        self,
        watching: &W,
        subscribers: &Subscribers,
        names: &NameFilter,
        only_file: bool,
        follow_external_symlinks: bool,
    ) {
        let mut scan = 0;
        // The root a rescan is in, by index, and what is left of it.
        let mut walk: Option<(usize, walkdir::IntoIter)> = None;
        debounce_loop(self.rx, watching, subscribers, || {
            let (paths, rescan) = {
                let mut overflow = self.overflow.lock().unwrap();
                let paths = std::mem::take(&mut overflow.paths);
                // Keep requests received during a scan for a fresh pass.
                let rescan = walk.is_none() && std::mem::take(&mut overflow.rescan);
                (paths, rescan)
            };
            for path in paths {
                path.record(watching, subscribers);
            }
            if rescan {
                scan += 1;
                if only_file {
                    if let Some(name) = watching.roots().next().and_then(|(_, f)| f.file_name()) {
                        subscribers.reconcile_path(
                            scan,
                            &RecordedPath::new(&name.to_string_lossy(), None),
                        );
                    }
                } else if !watching.roots().any(|(name, _)| {
                    subscribers.reconcile_path(scan, &RecordedPath::new(name, None))
                }) {
                    walk = walk_root(watching, 0);
                }
            }
            if let Some((index, entries)) = &mut walk {
                let index = *index;
                match reconcile_tree(
                    entries,
                    index,
                    watching,
                    names,
                    follow_external_symlinks,
                    scan,
                    subscribers,
                ) {
                    Scan::More => {}
                    Scan::RootDone => walk = walk_root(watching, index + 1),
                    Scan::AllCovered => walk = None,
                }
            }
            walk.is_some() || self.overflow.lock().unwrap().rescan
        });
    }
}

/// A walk of the root at `index`, or `None` past the last one.
fn walk_root<W: Watching>(watching: &W, index: usize) -> Option<(usize, walkdir::IntoIter)> {
    let (_, canon) = watching.roots().nth(index)?;
    let entries = walkdir::WalkDir::new(canon)
        .min_depth(1)
        .follow_links(true)
        // Keep directories as iterators instead of buffering their remaining entries.
        .max_open(usize::MAX)
        .into_iter();
    Some((index, entries))
}

/// Where a rescan stands after a slice of it.
enum Scan {
    More,
    RootDone,
    AllCovered,
}

/// A scan treats each accessible path as potentially changed. A readable directory also
/// covers a lost deletion in that directory. No discovered names are sent in the reload.
fn reconcile_tree<W: Watching>(
    entries: &mut walkdir::IntoIter,
    index: usize,
    watching: &W,
    names: &NameFilter,
    follow_external_symlinks: bool,
    scan: u64,
    subscribers: &Subscribers,
) -> Scan {
    let Some((name, _)) = watching.roots().nth(index) else {
        return Scan::RootDone;
    };
    for _ in 0..MAX_RESCAN_ENTRIES_PER_BATCH {
        let Some(entry) = entries.next() else {
            return Scan::RootDone;
        };
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        let Some(relative) = watching.admit(path, false, names) else {
            if entry.file_type().is_dir() {
                entries.skip_current_dir();
            }
            continue;
        };
        let real = real_rel(path, watching);
        // A link out of the root being walked is external, into another root included.
        let inside = real
            .as_deref()
            .is_some_and(|real| Path::new(real).starts_with(name));
        if !inside && !follow_external_symlinks {
            if entry.file_type().is_dir() {
                entries.skip_current_dir();
            }
            continue;
        }
        if subscribers.reconcile_path(scan, &RecordedPath::new(&relative, real.as_deref())) {
            return Scan::AllCovered;
        }
    }
    Scan::More
}

fn watcher_events(
    watching: impl Into<Layout>,
    only_file: bool,
    names: Arc<NameFilter>,
) -> (impl notify::EventHandler, WatchQueue) {
    let watching = watching.into();
    let (raw_tx, rx) = mpsc::sync_channel(MAX_PENDING_PATHS);
    let overflow = Arc::new(Mutex::new(Overflow::default()));
    let producer_overflow = overflow.clone();
    let on_event = move |res: notify::Result<notify::Event>| {
        let Ok(ev) = res else { return };
        let request_rescan = || {
            producer_overflow.lock().unwrap().rescan = true;
            let _ = raw_tx.try_send(Pending::Wake);
        };
        if ev.need_rescan() {
            request_rescan();
        }
        if matches!(ev.kind, EventKind::Access(_)) {
            return;
        }
        for absolute in ev.paths {
            // A file root is watched through its parent. Siblings must not restart the timer.
            if only_file
                && !watching
                    .one()
                    .is_some_and(|w| is_one_of(&absolute, &w.spellings))
            {
                continue;
            }
            let Some(relative) = watching.admit(&absolute, only_file, &names) else {
                continue;
            };
            let pending = Pending::Path {
                absolute,
                relative,
                kind: ev.kind,
            };
            if let Err(mpsc::TrySendError::Full(pending)) = raw_tx.try_send(pending) {
                {
                    let mut overflow = producer_overflow.lock().unwrap();
                    if overflow.paths.len() < MAX_SPILL_PATHS {
                        overflow.paths.push(pending);
                    } else {
                        overflow.rescan = true;
                    }
                }
                // If the worker already drained the queue, wake it after storing spill work.
                let _ = raw_tx.try_send(Pending::Wake);
            }
        }
    };
    (on_event, WatchQueue { rx, overflow })
}

/// Whether an event only says that a folder's contents changed: a modify of a folder itself.
/// Windows reports one for the parent folder (or the root) next to every file written inside
/// it. The changed file has its own event, so this one carries nothing, and kept it would turn a
/// batch of only `.css` into a `reload`. A rename (`Modify(Name)`) is not dropped: it moves
/// every path below the folder. `is_dir` is only asked for a modify, so other kinds cost no
/// file system call.
fn is_folder_touch(kind: &EventKind, is_dir: impl FnOnce() -> bool) -> bool {
    matches!(kind, EventKind::Modify(k) if !matches!(k, ModifyKind::Name(_))) && is_dir()
}

/// Whether `p` is exactly one of `files`.
fn is_one_of(p: &Path, files: &[PathBuf]) -> bool {
    files.iter().any(|f| f == p)
}

/// Publishes after [`DEBOUNCE`] without eligible paths or after [`MAX_BATCH_WAIT`].
/// Flushes pending changes when the watcher drops its sender.
fn debounce_loop<W: Watching + ?Sized>(
    rx: mpsc::Receiver<Pending>,
    watching: &W,
    subscribers: &Subscribers,
    mut recover: impl FnMut() -> bool,
) {
    let mut recovering = false;
    loop {
        let first = if recovering {
            rx.try_recv().ok()
        } else {
            rx.recv().ok()
        };
        if let Some(first) = first {
            let start = Instant::now();
            let deadline = start + MAX_BATCH_WAIT;
            let mut quiet_until = start + DEBOUNCE;
            first.record(watching, subscribers);
            while let Some(wait) = deadline
                .min(quiet_until)
                .checked_duration_since(Instant::now())
            {
                let Ok(pending) = rx.recv_timeout(wait) else {
                    break;
                };
                if pending.record(watching, subscribers) {
                    quiet_until = Instant::now() + DEBOUNCE;
                }
            }
        } else if !recovering {
            break;
        }
        recovering = recover();
        subscribers.publish();
    }
}

/// The real location of `abs` below the root that holds it, as a published path. `abs` may be
/// gone, so the deepest existing ancestor is resolved and the missing names are put back.
/// `None` when it is outside every root, or when nothing on the way resolves.
fn real_rel<W: Watching + ?Sized>(abs: &Path, watching: &W) -> Option<String> {
    let mut missing = Vec::new();
    let mut cur = abs;
    let mut real = loop {
        match std::fs::canonicalize(cur) {
            Ok(c) => break c,
            Err(_) => {
                missing.push(cur.file_name()?);
                cur = cur.parent()?;
            }
        }
    };
    real.extend(missing.iter().rev());
    watching
        .roots()
        .find_map(|(name, canon)| Some(under(name, slashed(real.strip_prefix(canon).ok()?))))
}

/// `rel` with `/` separators.
fn slashed(rel: &Path) -> String {
    let parts: Vec<_> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    parts.join("/")
}

/// Turns a batch of absolute paths into one change, or `None` when every path is ignored.
/// See [`classify_paths`] for what is ignored.
pub fn classify(batch: &[PathBuf], roots: &[PathBuf], names: &NameFilter) -> Option<Change> {
    change_for(&classify_paths(batch, roots, names), |_| true)
}

/// The root-relative paths of a batch of absolute ones, without the ignored ones.
/// A path with a segment `names` excludes (a `--hide` match, or a dotfile with
/// `--no-dotfiles`) is ignored, so its name never reaches a client. A root that is the one
/// served file is never filtered: the operator named it, and startup refuses a served name the
/// filter excludes.
pub fn classify_paths(batch: &[PathBuf], roots: &[PathBuf], names: &NameFilter) -> Vec<String> {
    batch
        .iter()
        .filter_map(|p| eligible_relative(p, roots, names))
        .collect()
}

/// The path admitted to the batch, applying the same filters as [`classify_paths`].
fn eligible_relative(path: &Path, roots: &[PathBuf], names: &NameFilter) -> Option<String> {
    let file_root = roots.iter().any(|r| r == path && r.is_file());
    event_relative(path, roots, file_root, names)
}

fn event_relative(
    path: &Path,
    roots: &[impl AsRef<Path>],
    file_root: bool,
    names: &NameFilter,
) -> Option<String> {
    let rel = relative(path, roots, file_root)?;
    let hidden = !file_root
        && (rel.split('/').any(|seg| names.excludes(seg))
            || roots.iter().any(|root| {
                let root = root.as_ref();
                names.hides_path(root, path)
                    || (names.has_hidden_cache()
                        && real_rel(path, root)
                            .is_some_and(|real| names.hides_real(Path::new(&real))))
            }));
    (!ignored(&rel) && !hidden).then_some(rel)
}

/// The change one subscriber gets from a batch: only the paths `allow` accepts count. `None`
/// when none are left, `css` when every one left is a `.css`, else `reload`, with the last
/// path left. `allow` gets the path as published (no leading slash).
pub fn change_for(paths: &[String], allow: impl Fn(&str) -> bool) -> Option<Change> {
    let mut kept = paths.iter().filter(|p| allow(p)).peekable();
    kept.peek()?;
    let (mut last, mut all_css) = ("", true);
    for p in kept {
        last = p;
        all_css &= is_css(p);
    }
    Some(Change {
        event: if all_css { "css" } else { "reload" },
        path: last.to_string(),
    })
}

fn relative(p: &Path, roots: &[impl AsRef<Path>], file_root: bool) -> Option<String> {
    let (root, rel) = roots
        .iter()
        .find_map(|r| p.strip_prefix(r).ok().map(|rel| (r.as_ref(), rel)))?;
    if rel.as_os_str().is_empty() && file_root {
        // The root is the one served file: its path is its name.
        return Some(root.file_name()?.to_string_lossy().into_owned());
    }
    Some(slashed(rel))
}

/// Upload temp files: a last segment like `.serv-upload-<id>.part`.
fn ignored(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    name.starts_with(".serv-upload-") && name.ends_with(".part")
}

fn is_css(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel).as_bytes();
    name.len() > 4 && name[name.len() - 4..].eq_ignore_ascii_case(b".css")
}

/// Injects the live reload script into `html`. `None` when live reload is off.
pub fn maybe_inject(s: &AppState, html: Bytes) -> Option<Bytes> {
    if !s.config.live_reload {
        return None;
    }
    Some(inject(&html, &s.config.path_prefix))
}

/// Inserts [`script_tag`] before the last `</body>`, else the last `</html>`, else at the end.
/// Matching is ASCII case-insensitive.
pub fn inject(html: &[u8], prefix: &PathPrefix) -> Bytes {
    let tag = script_tag(prefix);
    let at = rfind_ci(html, b"</body>")
        .or_else(|| rfind_ci(html, b"</html>"))
        .unwrap_or(html.len());
    let mut out = Vec::with_capacity(html.len() + tag.len());
    out.extend_from_slice(&html[..at]);
    out.extend_from_slice(tag.as_bytes());
    out.extend_from_slice(&html[at..]);
    Bytes::from(out)
}

fn rfind_ci(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.len() > hay.len() {
        return None;
    }
    (0..=hay.len() - needle.len())
        .rev()
        .find(|&i| hay[i..i + needle.len()].eq_ignore_ascii_case(needle))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::access::{Access, Caller, Grants, Ops, Rule};

    fn anonymous_filter(rules: &[(&str, Ops)]) -> ReadFilter {
        Access::from_rules(
            rules
                .iter()
                .map(|(folder, ops)| Rule {
                    folder: PathBuf::from(folder),
                    grants: Grants::anyone(*ops),
                })
                .collect(),
        )
        .read_filter(&Caller::Anonymous)
    }

    fn pending_path(root: &Path, relative: String) -> Pending {
        Pending::Path {
            absolute: root.join(&relative),
            relative,
            kind: EventKind::Any,
        }
    }

    #[test]
    fn subscriber_joining_pending_batch_receives_readable_changes() {
        let subscribers = Subscribers::default();
        subscribers.record("pub/site.css", None);
        subscribers.record("private/index.html", None);
        subscribers.record("pub/link/index.html", Some("private/index.html"));

        let mut public =
            subscribers.subscribe(anonymous_filter(&[("", Ops::NONE), ("pub", Ops::READ)]));
        let mut denied = subscribers.subscribe(anonymous_filter(&[("", Ops::NONE)]));
        subscribers.publish();

        assert_eq!(
            public.try_recv().unwrap(),
            Change {
                event: "css",
                path: "pub/site.css".to_owned(),
            }
        );
        assert!(matches!(
            denied.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));

        let mut after_publish = subscribers.subscribe(ReadFilter::all());
        subscribers.publish();
        assert!(matches!(
            after_publish.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));
    }

    #[test]
    fn full_batch_history_is_published_before_recording_more_paths() {
        let subscribers = Subscribers::default();
        let public_filter = anonymous_filter(&[("", Ops::NONE), ("pub", Ops::READ)]);
        let mut public = subscribers.subscribe(public_filter.clone());
        subscribers.record("pub/first.css", None);
        for _ in 1..MAX_BATCH_HISTORY {
            subscribers.record("private/index.html", None);
        }
        assert_eq!(
            public.try_recv().unwrap(),
            Change {
                event: "css",
                path: "pub/first.css".to_owned(),
            }
        );

        subscribers.record("pub/second.css", None);
        let mut late = subscribers.subscribe(public_filter);
        subscribers.publish();
        assert_eq!(
            late.try_recv().unwrap(),
            Change {
                event: "css",
                path: "pub/second.css".to_owned(),
            }
        );
        assert!(matches!(
            late.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));
    }

    #[test]
    fn events_in_the_trash_are_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let names = NameFilter::default();
        let relative = |path: &str| event_relative(&root.join(path), &[&root], false, &names);
        assert_eq!(relative(".serv-trash/item/docs/a.html"), None);
        assert_eq!(relative("sub/.SERV-TRASH/a.css"), None);
        assert_eq!(relative(".serv-trash"), None);
        assert_eq!(relative("docs/a.html").as_deref(), Some("docs/a.html"));
    }

    #[test]
    fn watcher_queue_is_bounded_while_worker_is_busy() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("private")).unwrap();
        std::fs::create_dir(root.join("pub")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("../private", root.join("pub/link")).unwrap();
        let names = Arc::new(NameFilter::new(false, &["hidden".parse().unwrap()]).unwrap());
        let subscribers = Arc::new(Subscribers::default());
        let mut all = subscribers.subscribe(ReadFilter::all());
        let mut public =
            subscribers.subscribe(anonymous_filter(&[("", Ops::NONE), ("pub", Ops::READ)]));
        let mut denied = subscribers.subscribe(anonymous_filter(&[("", Ops::NONE)]));
        let (mut on_event, pending) = watcher_events(vec![root.clone()], false, names.clone());
        let mut emit = |path: &str| {
            notify::EventHandler::handle_event(
                &mut on_event,
                Ok(notify::Event::new(EventKind::Any).add_path(root.join(path))),
            );
        };

        // Leave the queue undrained, as when the worker is resolving an earlier batch.
        for path in [
            ".serv-upload-1.part",
            "hidden/index.html",
            ".dot/index.html",
        ] {
            emit(path);
        }
        assert!(matches!(
            pending.rx.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        for i in 0..=MAX_PENDING_PATHS {
            emit(&format!("private/{i}.css"));
        }
        #[cfg(unix)]
        emit("pub/link/index.html");
        // Off Unix there is no symlink, so a private page is the batch's non-CSS path.
        #[cfg(not(unix))]
        emit("private/index.html");
        emit("pub/site.css");
        drop(on_event);

        let queued: Vec<_> = pending.rx.try_iter().collect();
        assert_eq!(queued.len(), MAX_PENDING_PATHS);
        let (tx, rx) = mpsc::channel();
        for path in queued {
            tx.send(path).unwrap();
        }
        drop(tx);
        WatchQueue {
            rx,
            overflow: pending.overflow,
        }
        .run(&root, &subscribers, &names, false, false);

        // The spilled `index.html` makes the full-access event a reload however the queue
        // splits across debounce windows.
        assert_eq!(all.try_recv().unwrap().event, "reload");
        assert_eq!(
            public.try_recv().unwrap(),
            Change {
                event: "css",
                path: "pub/site.css".to_owned(),
            }
        );
        assert!(matches!(
            denied.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));
    }

    /// Roots `A` and `B` under a top level, and the folder holding them.
    fn two_roots(dir: &Path) -> (PathBuf, Layout) {
        let base = dir.canonicalize().unwrap();
        let watched = ["A", "B"].map(|name| {
            std::fs::create_dir_all(base.join(name).join("pub")).unwrap();
            Watched {
                name: name.to_owned(),
                spellings: vec![base.join(name)],
            }
        });
        (base, Layout(watched.to_vec()))
    }

    #[test]
    fn with_a_top_level_a_path_starts_with_its_roots_name() {
        let dir = tempfile::tempdir().unwrap();
        let (base, layout) = two_roots(dir.path());
        let names = NameFilter::default();
        let published = |path: &str| layout.admit(&base.join(path), false, &names);
        assert_eq!(published("A/pub/x.css").as_deref(), Some("A/pub/x.css"));
        assert_eq!(published("B").as_deref(), Some("B"));
        assert_eq!(published("B/.serv-trash/item/x"), None);
        // Outside every root.
        assert_eq!(published("C/x"), None);
        assert_eq!(
            real_rel(&base.join("B/pub/new"), &layout).as_deref(),
            Some("B/pub/new")
        );
        assert_eq!(real_rel(&base, &layout), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_rescan_of_a_root_skips_a_link_into_another_root() {
        let dir = tempfile::tempdir().unwrap();
        let (base, layout) = two_roots(dir.path());
        std::fs::remove_dir(base.join("A/pub")).unwrap();
        std::fs::write(base.join("B/pub/site.css"), "body {}").unwrap();
        std::os::unix::fs::symlink(base.join("B/pub"), base.join("A/to-b")).unwrap();
        let names = NameFilter::default();

        // `A` holds nothing but the link, so only following it can find a change there.
        for (follow, found) in [(false, false), (true, true)] {
            let subscribers = Subscribers::default();
            let rules = [("", Ops::NONE), ("A", Ops::READ), ("B", Ops::READ)];
            let mut rx = subscribers.subscribe(anonymous_filter(&rules));
            let (_, mut entries) = walk_root(&layout, 0).expect("the walk of A");
            let scan = reconcile_tree(&mut entries, 0, &layout, &names, follow, 1, &subscribers);
            assert!(matches!(scan, Scan::RootDone | Scan::AllCovered));
            subscribers.publish();
            assert_eq!(rx.try_recv().is_ok(), found, "follow {follow}");
        }
    }

    #[test]
    fn a_rescan_reaches_only_callers_who_read_something_in_a_root() {
        let dir = tempfile::tempdir().unwrap();
        let (base, layout) = two_roots(dir.path());
        std::fs::write(base.join("B/pub/site.css"), "body {}").unwrap();
        let names = Arc::new(NameFilter::default());
        let subscribers = Arc::new(Subscribers::default());
        let rules = |rules: &[(&str, Ops)]| subscribers.subscribe(anonymous_filter(rules));
        // One whole root, a folder deep in the last one, the top alone, and nothing.
        let mut one = rules(&[("", Ops::NONE), ("B", Ops::READ)]);
        let mut deep = rules(&[("", Ops::NONE), ("B/pub", Ops::READ)]);
        let mut top = rules(&[("", Ops::READ), ("A", Ops::NONE), ("B", Ops::NONE)]);
        let mut none = rules(&[("", Ops::NONE)]);
        let (mut on_event, pending) = watcher_events(layout.clone(), false, names.clone());
        notify::EventHandler::handle_event(
            &mut on_event,
            Ok(notify::Event::new(EventKind::Other).set_flag(notify::event::Flag::Rescan)),
        );
        drop(on_event);
        pending.run(&layout, &subscribers, &names, false, false);

        for readable in [&mut one, &mut deep] {
            assert_eq!(
                readable.try_recv().expect("rescan reload"),
                Change {
                    event: "reload",
                    path: String::new(),
                }
            );
        }
        for unreadable in [&mut top, &mut none] {
            assert!(matches!(
                unreadable.try_recv(),
                Err(broadcast::error::TryRecvError::Empty)
            ));
        }
    }

    #[test]
    fn pathless_rescan_recovers_readable_change_when_queue_is_full() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("private")).unwrap();
        std::fs::create_dir(root.join("pub")).unwrap();
        let names = Arc::new(NameFilter::new(true, &[]).unwrap());
        let subscribers = Arc::new(Subscribers::default());
        let mut public =
            subscribers.subscribe(anonymous_filter(&[("", Ops::NONE), ("pub", Ops::READ)]));
        let mut denied = subscribers.subscribe(anonymous_filter(&[("", Ops::NONE)]));
        let (mut on_event, pending) = watcher_events(vec![root.clone()], false, names.clone());

        for _ in 0..MAX_PENDING_PATHS {
            notify::EventHandler::handle_event(
                &mut on_event,
                Ok(notify::Event::new(EventKind::Any).add_path(root.join("private/build.css"))),
            );
        }
        // The backend lost the readable file's event and only delivered a rescan notice.
        std::fs::write(root.join("pub/site.css"), "body {}").unwrap();
        notify::EventHandler::handle_event(
            &mut on_event,
            Ok(notify::Event::new(EventKind::Other).set_flag(notify::event::Flag::Rescan)),
        );
        drop(on_event);
        pending.run(&root, &subscribers, &names, false, false);

        assert_eq!(
            public.try_recv().expect("rescan reload"),
            Change {
                event: "reload",
                path: String::new(),
            }
        );
        assert!(matches!(
            denied.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));
    }

    #[test]
    fn debounce_overflow_sends_one_full_reload() {
        let roots = [PathBuf::from("root")];
        let (raw_tx, raw_rx) = mpsc::channel();
        let subscribers = Subscribers::default();
        let mut rx = subscribers.subscribe(ReadFilter::all());
        let mut denied = subscribers.subscribe(anonymous_filter(&[("", Ops::NONE)]));
        for i in 0..10_001 {
            raw_tx
                .send(pending_path(&roots[0], format!("{i}.css")))
                .unwrap();
        }
        drop(raw_tx);

        debounce_loop(raw_rx, &roots[0], &subscribers, || false);

        let change = rx.try_recv().unwrap();
        assert_eq!(change.event, "reload");
        assert_eq!(change.path, format!("{}.css", MAX_BATCH_PATHS - 1));
        assert!(matches!(
            denied.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));
        assert!(matches!(
            rx.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));
    }

    #[test]
    fn private_changes_do_not_count_toward_public_overflow() {
        let root = tempfile::tempdir().unwrap();
        let roots = [root.path().canonicalize().unwrap()];
        let public = "pub/site.css";
        let expected = Some(Change {
            event: "css",
            path: public.to_owned(),
        });

        let changes = [true, false].map(|public_first| {
            let (raw_tx, raw_rx) = mpsc::channel();
            let subscribers = Subscribers::default();
            let mut rx =
                subscribers.subscribe(anonymous_filter(&[("", Ops::NONE), ("pub", Ops::READ)]));
            let private = (0..=MAX_BATCH_PATHS).map(|i| format!("private/{i}.css"));
            let mut paths: Vec<_> = private.collect();
            let public_index = if public_first { 0 } else { paths.len() };
            paths.insert(public_index, public.to_owned());
            for path in paths {
                raw_tx.send(pending_path(&roots[0], path)).unwrap();
            }
            drop(raw_tx);

            debounce_loop(raw_rx, &roots[0], &subscribers, || false);

            let change = rx.try_recv().ok();
            assert!(matches!(
                rx.try_recv(),
                Err(broadcast::error::TryRecvError::Empty)
            ));
            change
        });
        assert_eq!(changes, [expected.clone(), expected]);
    }

    #[test]
    fn ignored_paths_do_not_count_toward_the_batch_cap() {
        let roots = [PathBuf::from("root")];
        let names = Arc::new(NameFilter::new(false, &["hidden".parse().unwrap()]).unwrap());
        let subscribers = Arc::new(Subscribers::default());
        let mut rx = subscribers.subscribe(ReadFilter::all());
        let (mut on_event, raw_rx) = watcher_events(roots.to_vec(), false, names.clone());
        let mut emit = |path: &str| {
            notify::EventHandler::handle_event(
                &mut on_event,
                Ok(notify::Event::new(EventKind::Any).add_path(roots[0].join(path))),
            );
        };
        for i in 0..MAX_BATCH_PATHS {
            emit(&format!("{i}.css"));
        }
        for path in [".serv-upload-1.part", "hidden/page.html", ".dot/page.html"] {
            emit(path);
        }
        drop(on_event);

        raw_rx.run(&roots[0], &subscribers, &names, false, false);

        let change = rx.try_recv().unwrap();
        assert_eq!(change.path, format!("{}.css", MAX_BATCH_PATHS - 1));
        assert_eq!(change.event, "css");
    }

    #[tokio::test]
    async fn debounce_flushes_during_continuous_activity() {
        let roots = [PathBuf::from("root")];
        let (raw_tx, raw_rx) = mpsc::channel();
        let subscribers = Subscribers::default();
        let mut rx = subscribers.subscribe(ReadFilter::all());
        let path = || pending_path(Path::new("root"), "site.css".to_owned());
        raw_tx.send(path()).unwrap();
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let producer = std::thread::spawn(move || {
            while stop_rx
                .recv_timeout(Duration::from_millis(20))
                .is_err_and(|e| e == mpsc::RecvTimeoutError::Timeout)
            {
                if raw_tx.send(path()).is_err() {
                    break;
                }
            }
        });
        let worker = std::thread::spawn(move || {
            debounce_loop(raw_rx, &roots[0], &subscribers, || false);
        });

        let result = tokio::time::timeout(Duration::from_millis(1500), rx.recv()).await;
        drop(stop_tx);
        producer.join().unwrap();
        worker.join().unwrap();
        let change = result.expect("flush while writes continue").unwrap();
        assert_eq!(change.event, "css");
    }

    #[test]
    fn css_detection_handles_multibyte_names() {
        for name in ["été", "x/aé", "é.cs", ".css"] {
            assert!(!is_css(name), "{name}");
        }
        assert!(is_css("a.CSS"));
    }

    #[test]
    fn classify_batches() {
        let roots = vec![PathBuf::from("/r")];
        let names = NameFilter::default();
        let c = classify(&[PathBuf::from("/r/a/site.css")], &roots, &names).unwrap();
        assert_eq!(c.event, "css");
        assert_eq!(c.path, "a/site.css");
        let c = classify(
            &[PathBuf::from("/r/site.css"), PathBuf::from("/r/index.html")],
            &roots,
            &names,
        )
        .unwrap();
        assert_eq!(c.event, "reload");
        assert_eq!(c.path, "index.html");
        assert!(classify(&[PathBuf::from("/r/.serv-upload-abc.part")], &roots, &names).is_none());
        assert!(classify(&[PathBuf::from("/elsewhere/x.html")], &roots, &names).is_none());
        let c = classify(
            &[
                PathBuf::from("/r/.serv-upload-1.part"),
                PathBuf::from("/r/b.CSS"),
            ],
            &roots,
            &names,
        )
        .unwrap();
        assert_eq!(c.event, "css");
    }

    #[test]
    fn change_for_keeps_only_what_is_allowed() {
        let paths: Vec<String> = ["private/x.html", "pub/y.txt"].map(String::from).to_vec();
        let public = |p: &str| !p.starts_with("private");
        let c = change_for(&paths, public).unwrap();
        assert_eq!((c.event, c.path.as_str()), ("reload", "pub/y.txt"));
        assert!(change_for(&paths[..1], public).is_none());
        assert!(change_for(&[], |_| true).is_none());
        // A private `.html` next to a public `.css`: the subscriber only sees the css.
        let mixed: Vec<String> = ["pub/site.css", "private/x.html"]
            .map(String::from)
            .to_vec();
        let c = change_for(&mixed, public).unwrap();
        assert_eq!((c.event, c.path.as_str()), ("css", "pub/site.css"));
        // Everyone allowed: the last path, and `reload` as soon as one isn't css.
        let c = change_for(&mixed, |_| true).unwrap();
        assert_eq!((c.event, c.path.as_str()), ("reload", "private/x.html"));
    }

    #[test]
    fn a_modify_of_a_folder_is_not_a_change() {
        use notify::event::{CreateKind, DataChange, MetadataKind, RenameMode};
        let modify = |k| EventKind::Modify(k);
        for kind in [
            modify(ModifyKind::Any),
            modify(ModifyKind::Data(DataChange::Any)),
            modify(ModifyKind::Metadata(MetadataKind::Any)),
        ] {
            assert!(is_folder_touch(&kind, || true), "{kind:?}");
            assert!(!is_folder_touch(&kind, || false), "{kind:?}");
        }
        // A renamed folder moves its contents, and a created or removed one is a real change.
        assert!(!is_folder_touch(
            &modify(ModifyKind::Name(RenameMode::To)),
            || true
        ));
        assert!(!is_folder_touch(
            &EventKind::Create(CreateKind::Folder),
            || true
        ));
        assert!(!is_folder_touch(
            &EventKind::Remove(notify::event::RemoveKind::Folder),
            || true
        ));
        // Only a modify asks the file system.
        assert!(!is_folder_touch(
            &EventKind::Create(CreateKind::File),
            || unreachable!()
        ));
    }

    #[test]
    fn only_the_served_file_passes_the_watcher_filter() {
        let files = vec![
            PathBuf::from("/d/report.html"),
            PathBuf::from("rel/report.html"),
        ];
        assert!(is_one_of(Path::new("/d/report.html"), &files));
        assert!(is_one_of(Path::new("rel/report.html"), &files));
        assert!(!is_one_of(Path::new("/d/other.html"), &files));
        assert!(!is_one_of(Path::new("/d/report.html.swp"), &files));
        assert!(!is_one_of(Path::new("/d"), &files));
    }

    #[test]
    fn classify_with_a_file_root() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("report.html");
        std::fs::write(&file, "x").unwrap();
        let roots = vec![file.clone()];
        let names = NameFilter::default();
        let c = classify(std::slice::from_ref(&file), &roots, &names).unwrap();
        assert_eq!((c.event, c.path.as_str()), ("reload", "report.html"));
        assert!(classify(&[dir.path().join("other.html")], &roots, &names).is_none());
        assert!(classify(&[dir.path().join("report.html.bak")], &roots, &names).is_none());
        assert!(classify(&[dir.path().to_path_buf()], &roots, &names).is_none());

        let css = dir.path().join("site.css");
        std::fs::write(&css, "a{}").unwrap();
        let c = classify(
            std::slice::from_ref(&css),
            std::slice::from_ref(&css),
            &names,
        )
        .unwrap();
        assert_eq!((c.event, c.path.as_str()), ("css", "site.css"));
    }

    #[test]
    fn classify_never_filters_the_served_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".secret.html");
        std::fs::write(&file, "x").unwrap();
        let names = NameFilter::new(false, &[]).unwrap();
        let c = classify(
            std::slice::from_ref(&file),
            std::slice::from_ref(&file),
            &names,
        )
        .unwrap();
        assert_eq!(c.path, ".secret.html");
    }

    #[test]
    fn classify_drops_excluded_names() {
        use crate::names::Pattern;
        let roots = vec![PathBuf::from("/r")];
        let hide: Vec<Pattern> = vec!["*.key".parse().unwrap(), "node_modules".parse().unwrap()];
        let names = NameFilter::new(false, &hide).unwrap();
        let c = |p: &str| classify(&[PathBuf::from(p)], &roots, &names);
        assert!(c("/r/vis/secret.key").is_none());
        assert!(c("/r/vis/SECRET.KEY").is_none());
        assert!(c("/r/node_modules/pkg/a.js").is_none());
        assert!(c("/r/.git/HEAD").is_none());
        assert!(c("/r/a/.env").is_none());
        let both = classify(
            &[
                PathBuf::from("/r/vis/secret.key"),
                PathBuf::from("/r/vis/a.html"),
            ],
            &roots,
            &names,
        )
        .unwrap();
        assert_eq!(both.path, "vis/a.html");
        assert_eq!(c("/r/vis/a.html").unwrap().path, "vis/a.html");
    }
}
