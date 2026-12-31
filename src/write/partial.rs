//! The store behind resumable uploads: hidden partial files that grow by `PATCH` and become the
//! real file only when every byte is there.
//!
//! A partial is `<target folder>/.serv-upload-<32 hex>.part`, next to where the file will land,
//! so completion is one atomic move on the same filesystem. The name is a hash of the caller, the
//! file name and the optional `Upload-Token`, so each caller's upload of one name is its own
//! file. [`crate::names::is_upload_temp`] hides these names everywhere.
//!
//! Everything here is blocking; the handlers call it from `spawn_blocking`.
//!
//! Writes are compare-and-append: a chunk is stored only when the offset the client names is the
//! number of bytes held, checked and written under one lock per partial. A zombie handler whose
//! connection died holds nothing between chunks, so at most one writer advances a partial and the
//! loser learns the real offset ([`AppendError::Offset`]) and re-syncs.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use sha2::{Digest, Sha256};
use tracing::debug;
use walkdir::WalkDir;

use super::{
    Ctx, Folder, MOVE_GATE, Placed, Stat, UploadTarget, WriteError, WriteResult,
    finish_upload_locked,
};
use crate::access::{Caller, Op};
use crate::names::{is_trash, is_upload_temp};
use crate::roots::Roots;
use crate::safe_path::{self, PathError};

/// How long a finished upload with a token is remembered.
pub const DONE_TTL: Duration = Duration::from_secs(600);
/// The most finished uploads remembered at once.
pub const DONE_CAP: usize = 1024;
/// The most entries the startup scan looks at in each root.
pub const SCAN_CAP: usize = 1_000_000;
/// The slot limit shared by partial uploads and displaced folders on Unix,
/// and applied to each separately where folder cleanup is unavailable.
pub const MAX_SLOTS: usize = 4096;
/// Seconds a client should wait before retrying when the registry is full.
pub const SLOT_RETRY_AFTER: &str = "1";

/// Why a [`Writer`] call didn't do its work.
#[derive(Debug)]
pub enum AppendError {
    /// The offset the client named is not what the server holds. Carries the bytes held.
    Offset(u64),
    Write(WriteError),
}

impl From<WriteError> for AppendError {
    fn from(e: WriteError) -> Self {
        AppendError::Write(e)
    }
}

impl From<io::Error> for AppendError {
    fn from(e: io::Error) -> Self {
        AppendError::Write(e.into())
    }
}

impl From<PathError> for AppendError {
    fn from(e: PathError) -> Self {
        AppendError::Write(e.into())
    }
}

/// Whether `token` is a valid `Upload-Token`: `[A-Za-z0-9._-]{1,64}`.
pub fn valid_token(token: &str) -> bool {
    (1..=64).contains(&token.len())
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// The partial's file name for this caller, final file name and token. Stable across restarts, so
/// a resumed upload finds its bytes.
pub fn part_name(caller: &Caller, file_name: &str, token: Option<&str>) -> String {
    let mut h = Sha256::new();
    h.update(b"serv-partial-v1\0");
    match caller.name() {
        None => h.update(b"a"),
        Some(user) => {
            h.update(b"u:");
            h.update(user.as_bytes());
        }
    }
    h.update(b"\0");
    h.update(file_name.as_bytes());
    h.update(b"\0");
    h.update(token.unwrap_or("").as_bytes());
    let digest: [u8; 32] = h.finalize().into();
    let mut name = String::from(".serv-upload-");
    for b in &digest[..16] {
        let _ = write!(name, "{b:02x}");
    }
    name.push_str(".part");
    name
}

/// The path of the partial for an upload prepared by [`super::prepare_upload`]: in the same
/// (canonical) folder as the target. Use it in place of `up.part`.
pub fn part_path(ctx: &Ctx, up: &UploadTarget, token: Option<&str>) -> PathBuf {
    let name = part_name(&ctx.caller, &up.file_name, token);
    match up.target.parent() {
        Some(dir) => dir.join(name),
        None => PathBuf::from(name),
    }
}

/// The bytes held at `path`: 0 when there is no partial. Anything but a regular file (a symlink,
/// a folder) is refused, so a partial is never read or written through a link.
pub fn held(path: &Path) -> WriteResult<u64> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => Ok(m.len()),
        Ok(_) => Err(WriteError::Path(PathError::Forbidden)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(0),
        Err(e) => Err(e.into()),
    }
}

/// Where the partial of an upload is, for `HEAD` and `DELETE`, which create nothing.
///
/// Runs the checks of [`super::prepare_upload`] in the same order, up to the real-location check:
/// the names, the folder rule as asked, the folder, the real location and its rule. `None` when
/// the target folder doesn't exist yet (so there is no partial). An invalid `token` is a 400.
pub fn locate(
    ctx: &Ctx,
    path: &str,
    rel_name: &str,
    token: Option<&str>,
) -> WriteResult<Option<PathBuf>> {
    if token.is_some_and(|t| !valid_token(t)) {
        return Err(WriteError::BadRequest("Upload-Token is not valid"));
    }
    safe_path::validate_rel_name(rel_name)?;
    ctx.check_new_name(rel_name)?;
    let (path, rel_name) = ctx.rebase(path, rel_name)?;
    let path = path.as_ref();
    let (subdirs, file_name) = rel_name.rsplit_once('/').unwrap_or(("", rel_name));
    let subdirs: Vec<&str> = subdirs.split('/').filter(|n| !n.is_empty()).collect();

    let asked_base = safe_path::asked(path, &ctx.names)?;
    ctx.check_reserved(&asked_base, rel_name)?;
    let mut asked_dir = asked_base;
    asked_dir.extend(&subdirs);
    ctx.check_asked(Op::Upload, &asked_dir)?;

    match ctx.folder(path, Op::Upload, &asked_dir) {
        Ok(_) => {}
        Err(WriteError::Path(PathError::NotFound)) => return Ok(None),
        Err(e) => return Err(e),
    }
    let target = ctx.roots.resolve_new(path, rel_name)?;
    ctx.roots.check_cache_target(&ctx.names, &target)?;
    let Some(target_dir) = target.parent() else {
        return Err(WriteError::BadRequest("invalid name"));
    };
    let real_dir = ctx.real_of_new(&asked_dir, target_dir)?;
    ctx.check_real(Op::Upload, &asked_dir, &real_dir)?;

    // No folder is created here: a folder that isn't there has no partial.
    let canon = match fs::canonicalize(target_dir) {
        Ok(c) => c,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if ctx.roots.rel_of(&canon).as_deref() != Some(real_dir.as_path()) {
        return Err(WriteError::Path(PathError::Forbidden));
    }
    Ok(Some(canon.join(part_name(&ctx.caller, file_name, token))))
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One partial's write lock. `closed` is set under the lock once the partial is placed, deleted
/// or expired; a [`Writer`] still holding the slot then refuses to write.
#[derive(Debug, Default)]
pub(super) struct Slot {
    folder: bool,
    state: Mutex<State>,
    closed: AtomicBool,
}

#[derive(Debug, Default)]
struct State {
    /// The open append handle, from the first write.
    file: Option<File>,
}

impl Slot {
    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    fn close(&self) {
        self.closed.store(true, Ordering::Release);
    }
}

/// What a finished upload answered, kept briefly so a client that missed the answer can ask
/// again.
#[derive(Debug, Clone)]
pub struct Done {
    pub total: u64,
    pub placed: Placed,
}

#[derive(Debug)]
struct Memo {
    at: Instant,
    done: Done,
}

/// What [`Partials::scan`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scan {
    /// Partial files and folders registered.
    pub registered: usize,
    /// The scan or a registry reached its cap.
    pub capped: bool,
}

/// How often the sweeper looks: a quarter of the expiry, between 250 ms and 60 s.
pub fn sweep_interval(expiry: Duration) -> Duration {
    (expiry / 4).clamp(Duration::from_millis(250), Duration::from_secs(60))
}

/// The background task that deletes abandoned partials: one scan of every root, each capped
/// (blocking, on the blocking pool), one sweep of what it found, and, with `periodic`, a cheap tick every
/// [`sweep_interval`] over the registered paths after that. With no writes allowed, it returns
/// after the first sweep. Errors, including read-only mounts, are ignored. With `periodic` it
/// runs until the runtime drops it.
pub async fn run_sweeper(
    partials: Arc<Partials>,
    roots: Arc<Roots>,
    expiry: Duration,
    periodic: bool,
) {
    let scanner = partials.clone();
    let scanned = roots.clone();
    let scan = tokio::task::spawn_blocking(move || scanner.scan_roots(&scanned, SCAN_CAP)).await;
    match scan {
        Ok(scan) => {
            if scan.capped {
                debug!(
                    registered = scan.registered,
                    "upload scan hit the scan or registry cap"
                );
            }
        }
        Err(e) => debug!("upload scan failed: {e}"),
    }
    let sweep = |partials: Arc<Partials>| {
        let roots = roots.clone();
        tokio::task::spawn_blocking(move || partials.sweep_roots(&roots, SystemTime::now(), expiry))
    };
    if !periodic {
        let _ = sweep(partials).await;
        return;
    }
    let mut tick = tokio::time::interval(sweep_interval(expiry));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        let _ = sweep(partials.clone()).await;
    }
}

#[derive(Debug, Default)]
struct Registry {
    entries: HashMap<PathBuf, Arc<Slot>>,
    folders: usize,
}

impl Registry {
    fn insert(&mut self, path: PathBuf, slot: Arc<Slot>) -> Option<Arc<Slot>> {
        self.folders += usize::from(slot.folder);
        let previous = self.entries.insert(path, slot);
        self.folders -= usize::from(previous.as_ref().is_some_and(|slot| slot.folder));
        previous
    }

    fn remove(&mut self, path: &Path) -> Option<Arc<Slot>> {
        let slot = self.entries.remove(path)?;
        self.folders -= usize::from(slot.folder);
        Some(slot)
    }
}

/// Every partial the server knows about, with its write lock, and the memo of finished uploads.
#[derive(Debug)]
pub struct Partials {
    max_slots: usize,
    folder_cleanup: bool,
    slots: Mutex<Registry>,
    done: Mutex<HashMap<PathBuf, Memo>>,
}

impl Default for Partials {
    fn default() -> Self {
        Self::new(MAX_SLOTS)
    }
}

impl Partials {
    pub(crate) fn new(max_slots: usize) -> Self {
        Self {
            max_slots,
            folder_cleanup: cfg!(unix),
            slots: Mutex::default(),
            done: Mutex::default(),
        }
    }

    /// Gets an existing slot or reserves one under the same registry lock as the capacity check.
    pub(super) fn slot(&self, path: &Path, folder: bool) -> WriteResult<Arc<Slot>> {
        let mut slots = lock(&self.slots);
        let previous = slots.entries.get(path);
        if let Some(slot) = previous
            && !slot.is_closed()
        {
            return Ok(slot.clone());
        }
        // Where cleanup is unavailable, retained folders need their own bounded capacity.
        let used = if self.folder_cleanup {
            slots.entries.len()
        } else if folder {
            slots.folders
        } else {
            slots.entries.len() - slots.folders
        };
        let needs_slot = previous.is_none_or(|slot| !self.folder_cleanup && slot.folder != folder);
        if needs_slot && used >= self.max_slots {
            return Err(WriteError::Busy);
        }
        let slot = Arc::new(Slot {
            folder,
            ..Slot::default()
        });
        slots.insert(path.to_path_buf(), slot.clone());
        Ok(slot)
    }

    /// Re-key descendants of a folder that moved under the exclusive move gate. A file writer
    /// retains the old path, so close its slot and let a new writer resume at the new location.
    /// A displaced folder keeps its slot so deferred cleanup can recognize the original entry.
    pub(super) fn rekey(&self, from: &Path, to: &Path) {
        let mut slots = lock(&self.slots);
        let retained = !self.folder_cleanup && slots.entries.get(to).is_some_and(|s| s.folder);
        let moved: Vec<_> = slots
            .entries
            .keys()
            .filter_map(|path| {
                let relative = path.strip_prefix(from).ok()?;
                Some((path.clone(), to.join(relative)))
            })
            .collect();
        for (old, new) in moved {
            if let Some(slot) = slots.remove(&old) {
                let new_slot = if slot.folder {
                    slot
                } else {
                    slot.close();
                    // Files inside a retained, hidden folder can no longer be resumed.
                    if retained {
                        continue;
                    }
                    Arc::default()
                };
                if let Some(previous) = slots.insert(new, new_slot) {
                    previous.close();
                }
            }
        }
    }

    pub(super) fn is_registered(&self, path: &Path, slot: &Arc<Slot>) -> bool {
        lock(&self.slots)
            .entries
            .get(path)
            .is_some_and(|s| Arc::ptr_eq(s, slot))
    }

    /// Drops the registry entry of `path` if it is still `slot`.
    pub(super) fn forget(&self, path: &Path, slot: &Arc<Slot>) {
        let mut slots = lock(&self.slots);
        if slots
            .entries
            .get(path)
            .is_some_and(|s| Arc::ptr_eq(s, slot))
        {
            slots.remove(path);
        }
    }

    /// Closes and forgets `slot` unless a [`Writer`] holds it. The check runs under the
    /// registry lock, which [`Partials::slot`] also takes to hand the slot out, so a writer
    /// can't pick it up between the check and the removal. The count is the registry's
    /// reference plus the caller's.
    fn forget_if_idle(&self, path: &Path, slot: &Arc<Slot>) -> bool {
        let mut slots = lock(&self.slots);
        let ours = slots
            .entries
            .get(path)
            .is_some_and(|s| Arc::ptr_eq(s, slot));
        if ours && Arc::strong_count(slot) == 2 {
            slot.close();
            slots.remove(path);
            true
        } else {
            false
        }
    }

    /// A writer for the partial at `path` (from [`part_path`] or [`locate`]), a canonical path
    /// below `root`, the canonical served root. Every open and removal of the partial goes
    /// through its folder, opened from `root` without following a link. `private` creates the
    /// file 0600 on Unix, for when an upload mode is set.
    pub fn writer(
        self: &Arc<Self>,
        root: &Path,
        path: PathBuf,
        private: bool,
    ) -> WriteResult<Writer> {
        Ok(Writer {
            partials: self.clone(),
            slot: self.slot(&path, false)?,
            root: root.to_path_buf(),
            path,
            private,
        })
    }

    /// Deletes the partial at `path` if it is a regular file, and closes its slot so a writer
    /// still holding it can't write again. Nothing else is touched: a link or a folder stays.
    /// `path` is a canonical path below `root`; the file is removed through its folder.
    pub fn discard(&self, root: &Path, path: &Path) -> WriteResult<()> {
        // Discard also works when the registry is full and this file never had a slot.
        let _mutation = MOVE_GATE.write().unwrap_or_else(PoisonError::into_inner);
        let slot = lock(&self.slots)
            .entries
            .get(path)
            .filter(|slot| !slot.folder)
            .cloned();
        if let Some(slot) = &slot {
            lock(&slot.state).file = None;
            slot.close();
        }
        let removed = remove_partial(root, path);
        if let Some(slot) = slot {
            self.forget(path, &slot);
        }
        lock(&self.done).remove(path);
        removed
    }

    /// Registers every leftover partial under `root`, found with one walk that follows no link
    /// and looks at no more than `max_entries` entries.
    pub fn scan(&self, root: &Path, max_entries: usize) -> Scan {
        self.scan_folders([root], max_entries)
    }

    /// [`Partials::scan`] of every root. Each has its own cap, so a large one can't keep the
    /// ones after it from being scanned.
    pub fn scan_roots(&self, roots: &Roots, max_entries: usize) -> Scan {
        let folders = roots.mounts().iter().map(|m| m.root.canon.as_path());
        self.scan_folders(folders, max_entries)
    }

    fn scan_folders<'a>(
        &self,
        folders: impl IntoIterator<Item = &'a Path>,
        max_entries: usize,
    ) -> Scan {
        let mut scan = Scan {
            registered: 0,
            capped: false,
        };
        let _mutation = MOVE_GATE.read().unwrap_or_else(PoisonError::into_inner);
        'folders: for folder in folders {
            let mut seen = 0usize;
            let mut entries = WalkDir::new(folder)
                .follow_links(false)
                .follow_root_links(false)
                .max_open(crate::WALK_MAX_OPEN)
                .into_iter();
            while let Some(entry) = entries.next() {
                let Ok(entry) = entry else { continue };
                seen += 1;
                if seen > max_entries {
                    scan.capped = true;
                    break;
                }
                if entry.depth() == 0 {
                    continue;
                }
                let kind = entry.file_type();
                // What is in the trash is not an upload in progress, and doesn't count.
                if kind.is_dir() && entry.file_name().to_str().is_some_and(is_trash) {
                    entries.skip_current_dir();
                    continue;
                }
                if (kind.is_file() || kind.is_dir())
                    && entry.file_name().to_str().is_some_and(is_upload_temp)
                {
                    if self.slot(entry.path(), kind.is_dir()).is_err() {
                        scan.capped = true;
                        if self.folder_cleanup || !kind.is_dir() {
                            break 'folders;
                        }
                    } else {
                        scan.registered += 1;
                    }
                    if kind.is_dir() {
                        entries.skip_current_dir();
                    }
                }
            }
        }
        scan
    }

    /// Deletes the registered partials last written `expiry` or more before `now`, and returns
    /// how many it removed. A partial that is being written (its lock is taken) is skipped. A
    /// registered path that is gone or changed kind is forgotten. Symlinks are left alone.
    pub fn sweep(&self, root: &Path, now: SystemTime, expiry: Duration) -> usize {
        self.sweep_in(|_| Some(root), now, expiry)
    }

    /// [`Partials::sweep`] over several roots: each partial is removed from the root holding it.
    pub fn sweep_roots(&self, roots: &Roots, now: SystemTime, expiry: Duration) -> usize {
        self.sweep_in(|path| roots.base_of(path), now, expiry)
    }

    fn sweep_in<'a>(
        &self,
        root_of: impl Fn(&Path) -> Option<&'a Path>,
        now: SystemTime,
        expiry: Duration,
    ) -> usize {
        let slots: Vec<(PathBuf, Arc<Slot>)> = lock(&self.slots)
            .entries
            .iter()
            .map(|(p, s)| (p.clone(), s.clone()))
            .collect();
        let mut removed = 0;
        for (path, slot) in slots {
            // Every partial was found or made inside a root.
            let Some(root) = root_of(&path) else { continue };
            let _mutation = MOVE_GATE.read().unwrap_or_else(PoisonError::into_inner);
            if !self.is_registered(&path, &slot) {
                continue;
            }
            // While the replacement request attempts cleanup it holds an extra reference.
            if slot.folder && Arc::strong_count(&slot) > 2 {
                continue;
            }
            let mut st = match slot.state.try_lock() {
                Ok(st) => st,
                Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) => continue,
            };
            // What the name-based look found, so the removal can require the same file.
            let (expired, seen) = match fs::symlink_metadata(&path) {
                Ok(m) if (!slot.folder && m.is_file()) || (slot.folder && m.is_dir()) => (
                    m.modified()
                        .ok()
                        .and_then(|t| now.duration_since(t).ok())
                        .is_some_and(|age| age >= expiry),
                    Stat::from(&m),
                ),
                Err(e)
                    if slot.folder
                        && !matches!(
                            e.kind(),
                            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                        ) =>
                {
                    // A temporary filesystem error must not lose a deferred cleanup.
                    continue;
                }
                // Gone, or not ours to touch: forget it. A writer that has not made its first
                // write yet holds a slot with no file; closing that slot would refuse its
                // first chunk, so it stays until the writer is dropped. A slot with an open
                // handle whose path vanished is closed regardless: what it wrote is lost.
                _ => {
                    if st.file.is_none() {
                        self.forget_if_idle(&path, &slot);
                    } else {
                        st.file = None;
                        slot.close();
                        drop(st);
                        self.forget(&path, &slot);
                    }
                    continue;
                }
            };
            if !expired || (slot.folder && !self.folder_cleanup) {
                continue;
            }
            st.file = None;
            let removal = if slot.folder {
                remove_folder(root, &path)
            } else {
                remove_swept(root, &path, &seen)
            };
            if removal.is_ok()
                || (!slot.folder && removal.is_err_and(|e| e.kind() == io::ErrorKind::NotFound))
            {
                slot.close();
                drop(st);
                self.forget(&path, &slot);
                lock(&self.done).remove(&path);
                debug!(path = %path.display(), "removed an abandoned partial upload");
                removed += 1;
            }
        }
        removed
    }

    /// Waits for whatever is writing or completing the partial at `path` right now. Registers
    /// nothing: a path with no slot has no one to wait for.
    pub fn settle(&self, path: &Path) {
        let slot = lock(&self.slots).entries.get(path).cloned();
        if let Some(slot) = slot {
            drop(lock(&slot.state));
        }
    }

    /// Remembers that the upload at `path` finished with `total` bytes and answered `placed`.
    pub fn remember(&self, path: &Path, total: u64, placed: Placed) {
        self.remember_at(path, total, placed, Instant::now());
    }

    fn remember_at(&self, path: &Path, total: u64, placed: Placed, now: Instant) {
        let mut done = lock(&self.done);
        done.retain(|_, m| now.saturating_duration_since(m.at) < DONE_TTL);
        if done.len() >= DONE_CAP && !done.contains_key(path) {
            let oldest = done
                .iter()
                .min_by_key(|(_, m)| m.at)
                .map(|(p, _)| p.clone());
            if let Some(oldest) = oldest {
                done.remove(&oldest);
            }
        }
        done.insert(
            path.to_path_buf(),
            Memo {
                at: now,
                done: Done { total, placed },
            },
        );
    }

    /// The remembered answer of a finished upload at `path`, if it is still fresh.
    pub fn recall(&self, path: &Path) -> Option<Done> {
        self.recall_at(path, Instant::now())
    }

    /// [`Partials::recall`], only while the file it answered for is still there: a regular file
    /// of that size under the name it was placed at (a numbered one after Keep both), in the
    /// partial's folder, opened from `root` without following a link. Otherwise the file was
    /// deleted or changed since, and the answer is forgotten. `root` is the canonical served
    /// root.
    pub fn recall_placed(&self, root: &Path, path: &Path) -> Option<Done> {
        let done = self.recall(path)?;
        let there = Folder::open_parent(root, path)
            .ok()
            .and_then(|(dir, _)| dir.lstat(done.placed.entry.name.as_ref()).ok())
            .is_some_and(|m| m.is_file() && m.len() == done.total);
        if there {
            return Some(done);
        }
        let mut memos = lock(&self.done);
        // Unless another upload has finished here meanwhile.
        if memos
            .get(path)
            .is_some_and(|m| m.done.placed.etag == done.placed.etag)
        {
            memos.remove(path);
        }
        None
    }

    fn recall_at(&self, path: &Path, now: Instant) -> Option<Done> {
        let done = lock(&self.done);
        let memo = done.get(path)?;
        (now.saturating_duration_since(memo.at) < DONE_TTL).then(|| memo.done.clone())
    }
}

/// Remove a displaced folder using directory handles rooted at the canonical served path.
#[cfg(unix)]
pub(super) fn remove_folder(root: &Path, path: &Path) -> io::Result<()> {
    let rel = path
        .strip_prefix(root)
        .map_err(|_| io::ErrorKind::InvalidInput)?;
    super::remove::remove_tree_below(root, rel)
        .map_err(|error| io::Error::other(format!("folder cleanup failed: {error:?}")))
}

#[cfg(not(unix))]
pub(super) fn remove_folder(_root: &Path, _path: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Both describe the same file. Off Unix the identity is not known, so this holds.
fn same_file(a: &Stat, b: &Stat) -> bool {
    !cfg!(unix) || a.same_entry(b)
}

/// Removes the partial at `path` through its folder if it is a regular file. A folder that is
/// gone, a missing file, a link and a folder at the name all leave nothing to do. A folder that
/// is no longer the one reached at `path` is a 409.
fn remove_partial(root: &Path, path: &Path) -> WriteResult<()> {
    let (dir, name) = match Folder::open_parent(root, path) {
        Ok(opened) => opened,
        Err(WriteError::Path(PathError::NotFound)) => return Ok(()),
        Err(e) => return Err(e),
    };
    match dir.lstat(name) {
        Ok(m) if m.is_file() => match dir.unlink(name) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(WriteError::from(e)),
        },
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(WriteError::from(e)),
    }
}

/// The sweep's file removal: through the folder, and only the file the sweep looked at (`seen`).
/// Missing gives `NotFound`, which the sweep treats as done; anything else leaves the partial for
/// the next sweep.
fn remove_swept(root: &Path, path: &Path, seen: &Stat) -> io::Result<()> {
    let (dir, name) = match Folder::open_parent(root, path) {
        Ok(opened) => opened,
        Err(WriteError::Path(PathError::NotFound)) => {
            return Err(io::ErrorKind::NotFound.into());
        }
        Err(e) => return Err(io::Error::other(format!("partial cleanup failed: {e:?}"))),
    };
    let now = dir.lstat(name)?;
    if !now.is_file() || !same_file(&now, seen) {
        return Err(io::Error::other("the partial changed before its removal"));
    }
    dir.unlink(name)
}

/// Appends to one partial. Cheap to clone; clones share the lock and the file handle.
#[derive(Clone)]
pub struct Writer {
    partials: Arc<Partials>,
    slot: Arc<Slot>,
    /// The canonical served root the partial's folder is opened from.
    root: PathBuf,
    path: PathBuf,
    private: bool,
}

impl Writer {
    /// The partial's path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The bytes held now.
    pub fn held(&self) -> WriteResult<u64> {
        let st = lock(&self.slot.state);
        match self.held_in(&st) {
            Ok(n) => Ok(n),
            Err(AppendError::Write(e)) => Err(e),
            Err(AppendError::Offset(n)) => Ok(n),
        }
    }

    fn held_in(&self, st: &State) -> Result<u64, AppendError> {
        match &st.file {
            Some(f) => Ok(f.metadata()?.len()),
            None => Ok(held(&self.path)?),
        }
    }

    /// Lets go of the open append handle, so a partial that waits for its next chunk holds no file
    /// descriptor. The next [`Writer::append`] opens it again. Takes the partial's lock, so it
    /// waits for a write or a completion in flight.
    pub fn release(&self) {
        lock(&self.slot.state).file = None;
    }

    /// Whether a chunk at `offset` would be stored, before the body is read. Creates nothing.
    pub fn check(&self, offset: u64) -> Result<(), AppendError> {
        let st = lock(&self.slot.state);
        let have = self.held_in(&st)?;
        if self.slot.is_closed() || have != offset {
            return Err(AppendError::Offset(have));
        }
        Ok(())
    }

    /// Stores `data` when `offset` is the number of bytes held, and returns the bytes held after.
    /// The check and the write are one step under the lock. An empty `data` stores nothing and
    /// creates nothing.
    pub fn append(&self, offset: u64, data: &[u8]) -> Result<u64, AppendError> {
        let _mutation = MOVE_GATE.read().unwrap_or_else(PoisonError::into_inner);
        let mut st = lock(&self.slot.state);
        let have = self.held_in(&st)?;
        if self.slot.is_closed() || have != offset {
            return Err(AppendError::Offset(have));
        }
        if data.is_empty() {
            return Ok(have);
        }
        if st.file.is_none() {
            let file = open_append(&self.root, &self.path, self.private)?;
            let len = file.metadata()?.len();
            if len != offset {
                return Err(AppendError::Offset(len));
            }
            st.file = Some(file);
        }
        let Some(file) = st.file.as_mut() else {
            return Ok(have);
        };
        if let Err(e) = file.write_all(data) {
            // How much of the chunk landed is unknown: the next call reads the length afresh.
            st.file = None;
            return Err(e.into());
        }
        drop(st);
        lock(&self.partials.done).remove(&self.path);
        Ok(offset + data.len() as u64)
    }

    /// Completes the upload: when exactly `total` bytes are held, and the path still is the file
    /// written (same device and inode on Unix), moves it into place with [`finish_upload`]. `up`
    /// must be the target of this partial, with `up.part` set to [`Writer::path`]. On success the
    /// slot is closed and forgotten and, with `remember`, the answer is kept for
    /// [`Partials::recall`]. A failed placement precondition discards the partial. A name
    /// conflict leaves the partial available to retry.
    pub fn finish(
        &self,
        ctx: &Ctx,
        up: &UploadTarget,
        total: u64,
        remember: bool,
    ) -> Result<Placed, AppendError> {
        let mutation = MOVE_GATE.read().unwrap_or_else(PoisonError::into_inner);
        if up.part != self.path {
            return Err(WriteError::Forbidden("the upload names another partial").into());
        }
        let mut st = lock(&self.slot.state);
        let have = self.held_in(&st)?;
        if self.slot.is_closed() || have != total {
            return Err(AppendError::Offset(have));
        }
        let file = match st.file.take() {
            Some(f) => f,
            // Nothing was written in this process (a restart, or a zero-byte file).
            None => open_append(&self.root, &self.path, self.private)?,
        };
        check_same_file(&self.root, &self.path, &file, total)?;
        if ctx.upload_mode.is_none() {
            file.sync_all()?;
        }
        let placed = match finish_upload_locked(ctx, up, file, &mutation) {
            Err(WriteError::Precondition) => {
                remove_partial(&self.root, &self.path)?;
                self.slot.close();
                drop(st);
                self.partials.forget(&self.path, &self.slot);
                return Err(WriteError::Precondition.into());
            }
            result => result?,
        };
        // The answer is kept before the slot closes, and under the lock, so a request that
        // finds the slot closed or the lock free also finds the answer.
        if remember {
            self.partials.remember(&self.path, total, placed.clone());
        }
        self.slot.close();
        drop(st);
        self.partials.forget(&self.path, &self.slot);
        Ok(placed)
    }
}

/// Opens the partial for appending, creating it when it isn't there, in its folder opened from
/// `root` without following a link. An existing file is opened without `create` and without
/// following a final symlink; a missing file is created new. The handle must be the very file
/// the folder holds at the name.
fn open_append(root: &Path, path: &Path, private: bool) -> Result<File, AppendError> {
    let (dir, name) = Folder::open_parent(root, path)?;
    match dir.open_append(name) {
        Ok(file) => {
            let meta = dir.lstat(name)?;
            if !meta.is_file() || !same_file(&meta, &Stat::from(&file.metadata()?)) {
                return Err(WriteError::Path(PathError::Forbidden).into());
            }
            Ok(file)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => match dir.create_append(name, private) {
            Ok(file) => Ok(file),
            // Something appeared meanwhile: report what is held now.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                Err(AppendError::Offset(held(path)?))
            }
            Err(e) => Err(e.into()),
        },
        #[cfg(unix)]
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => {
            Err(WriteError::Path(PathError::Forbidden).into())
        }
        Err(e) => Err(e.into()),
    }
}

/// Fails unless the folder holds a regular file of `total` bytes at `path` that is `file` itself.
fn check_same_file(root: &Path, path: &Path, file: &File, total: u64) -> Result<(), AppendError> {
    let (dir, name) = Folder::open_parent(root, path)?;
    let meta = dir.lstat(name)?;
    if !meta.is_file() || meta.len() != total || !same_file(&meta, &Stat::from(&file.metadata()?)) {
        return Err(WriteError::Conflict("the partial upload changed on disk").into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::access::{Access, Ops};
    use crate::names::NameFilter;
    use crate::roots::Mount;
    use crate::safe_path::Root;
    use crate::write::{OnConflict, Preconditions, prepare_upload};

    fn ctx_for(root: &Path, caller: Caller) -> Ctx {
        Ctx {
            roots: Arc::new(Roots::single(Root::new(root).unwrap())),
            target_locks: Arc::default(),
            partials: Arc::default(),
            body_idle_timeout: crate::server::BODY_IDLE_TIMEOUT,
            access: Arc::new(Access::from_flags(Ops::ALL, &[], false)),
            caller,
            names: Arc::new(NameFilter::default()),
            show_dir: true,
            follow_external: false,
            mimetypes: None,
            upload_mode: None,
            sibling_exts: Vec::new(),
            webdav: false,
            trash: false,
        }
    }

    fn ctx(root: &Path) -> Ctx {
        ctx_for(root, Caller::Anonymous)
    }

    fn user(name: &str) -> Caller {
        Caller::User(Arc::from(name))
    }

    fn target(ctx: &Ctx, name: &str, on_conflict: OnConflict) -> UploadTarget {
        let mut up = prepare_upload(ctx, "/", name, on_conflict, Preconditions::default()).unwrap();
        up.part = part_path(ctx, &up, Some("t"));
        up
    }

    fn partials() -> Arc<Partials> {
        Arc::new(Partials::default())
    }

    /// A scratch folder at its canonical path, which the folder handles require as the root.
    fn tempdir() -> tempfile::TempDir {
        tempfile::Builder::new()
            .tempdir_in(fs::canonicalize(std::env::temp_dir()).unwrap())
            .unwrap()
    }

    impl Partials {
        /// A writer whose root is the folder holding `path`.
        fn writer_here(self: &Arc<Self>, path: PathBuf, private: bool) -> WriteResult<Writer> {
            let root = path.parent().unwrap().to_path_buf();
            self.writer(&root, path, private)
        }

        fn discard_here(&self, path: &Path) -> WriteResult<()> {
            self.discard(path.parent().unwrap(), path)
        }
    }

    fn registered(p: &Partials, path: &Path) -> bool {
        lock(&p.slots).entries.contains_key(path)
    }

    fn placed(ctx: &Ctx, dir: &Path) -> Placed {
        let file = dir.join("memo.txt");
        fs::write(&file, "x").unwrap();
        let entry = ctx.entry("/", "memo.txt", &file).unwrap();
        Placed {
            entry,
            replaced: false,
            etag: "\"x\"".into(),
        }
    }

    #[test]
    fn name_is_stable_and_differs_by_caller_name_and_token() {
        let anon = Caller::Anonymous;
        let a = part_name(&anon, "f.bin", None);
        assert_eq!(a, part_name(&anon, "f.bin", None));
        assert!(crate::names::is_upload_temp(&a));
        assert_eq!(a.len(), ".serv-upload-".len() + 32 + ".part".len());
        assert_ne!(a, part_name(&user("a"), "f.bin", None));
        assert_ne!(
            part_name(&user("a"), "f.bin", None),
            part_name(&user("b"), "f.bin", None)
        );
        assert_ne!(a, part_name(&anon, "g.bin", None));
        assert_ne!(a, part_name(&anon, "f.bin", Some("t")));
        assert_ne!(
            part_name(&anon, "f.bin", Some("t")),
            part_name(&anon, "f.bin", Some("u"))
        );
        // A user called `a` is not the anonymous caller.
        assert_ne!(a, part_name(&user(""), "f.bin", None));
    }

    #[test]
    fn tokens() {
        assert!(valid_token("abc-DEF_1.2"));
        assert!(valid_token(&"a".repeat(64)));
        assert!(!valid_token(""));
        assert!(!valid_token(&"a".repeat(65)));
        assert!(!valid_token("a b"));
        assert!(!valid_token("a/b"));
        assert!(!valid_token("é"));
    }

    #[test]
    fn append_refuses_a_wrong_offset_and_reports_the_length() {
        let dir = tempdir();
        let path = dir.path().join(".serv-upload-a.part");
        let w = partials().writer_here(path.clone(), false).unwrap();
        assert!(matches!(w.append(5, b"x"), Err(AppendError::Offset(0))));
        assert!(!path.exists(), "a refused chunk creates nothing");
        assert_eq!(w.append(0, b"hello").unwrap(), 5);
        assert!(matches!(w.append(0, b"x"), Err(AppendError::Offset(5))));
        assert!(matches!(w.append(9, b"x"), Err(AppendError::Offset(5))));
        assert!(matches!(w.check(4), Err(AppendError::Offset(5))));
        w.check(5).unwrap();
        assert_eq!(w.append(5, b" world").unwrap(), 11);
        assert_eq!(fs::read(&path).unwrap(), b"hello world");
        assert_eq!(w.held().unwrap(), 11);
    }

    #[test]
    fn release_drops_the_handle_and_the_next_chunk_continues() {
        let dir = tempdir();
        let path = dir.path().join(".serv-upload-a.part");
        let w = partials().writer_here(path.clone(), false).unwrap();
        w.append(0, b"hello").unwrap();
        assert!(lock(&w.slot.state).file.is_some());
        w.release();
        assert!(lock(&w.slot.state).file.is_none());
        // The length still comes from the file, and the partial still grows.
        assert_eq!(w.held().unwrap(), 5);
        w.check(5).unwrap();
        assert_eq!(w.append(5, b" world").unwrap(), 11);
        assert_eq!(fs::read(&path).unwrap(), b"hello world");
    }

    #[test]
    fn finish_keeps_its_answer_before_the_slot_closes() {
        // `settle` waits for the lock `finish` holds, so what it sees afterwards is the memo.
        let dir = tempdir();
        let root = fs::canonicalize(dir.path()).unwrap();
        let ctx = ctx(&root);
        let up = target(&ctx, "big.bin", OnConflict::Fail);
        let p = partials();
        let w = p.writer_here(up.part.clone(), false).unwrap();
        w.append(0, b"hello").unwrap();
        let (p2, part) = (p.clone(), up.part.clone());
        let waiter = std::thread::spawn(move || {
            p2.settle(&part);
            p2.recall(&part).map(|d| d.total)
        });
        w.finish(&ctx, &up, 5, true).unwrap();
        let seen = waiter.join().unwrap();
        // Either the waiter ran before `finish` took the lock (no memo yet) or after (memo).
        assert!(seen.is_none() || seen == Some(5));
        p.settle(&up.part);
        assert_eq!(p.recall(&up.part).map(|d| d.total), Some(5));
    }

    #[test]
    fn an_empty_chunk_stores_and_creates_nothing() {
        let dir = tempdir();
        let path = dir.path().join(".serv-upload-a.part");
        let w = partials().writer_here(path.clone(), false).unwrap();
        assert_eq!(w.append(0, b"").unwrap(), 0);
        assert!(!path.exists());
    }

    #[test]
    fn a_new_writer_continues_a_partial_from_disk() {
        let dir = tempdir();
        let path = dir.path().join(".serv-upload-a.part");
        fs::write(&path, "abc").unwrap();
        let w = partials().writer_here(path.clone(), false).unwrap();
        assert!(matches!(w.append(0, b"x"), Err(AppendError::Offset(3))));
        assert_eq!(w.append(3, b"def").unwrap(), 6);
        assert_eq!(fs::read(&path).unwrap(), b"abcdef");
    }

    #[test]
    fn two_writers_on_one_partial_never_interleave() {
        let dir = tempdir();
        let path = dir.path().join(".serv-upload-a.part");
        let p = partials();
        let mut threads = Vec::new();
        for letter in *b"ABCD" {
            let w = p.writer_here(path.clone(), false).unwrap();
            threads.push(std::thread::spawn(move || {
                let chunk = [letter; 16];
                let mut stored = 0;
                while stored < 20 {
                    let at = w.held().unwrap();
                    match w.append(at, &chunk) {
                        Ok(_) => stored += 1,
                        Err(AppendError::Offset(_)) => {}
                        Err(AppendError::Write(e)) => panic!("{e:?}"),
                    }
                }
            }));
        }
        for t in threads {
            t.join().unwrap();
        }
        let bytes = fs::read(&path).unwrap();
        assert_eq!(bytes.len(), 4 * 20 * 16);
        for block in bytes.chunks(16) {
            assert!(
                block.iter().all(|b| *b == block[0]),
                "interleaved: {block:?}"
            );
        }
    }

    #[test]
    fn two_writers_at_one_offset_store_one_chunk() {
        let dir = tempdir();
        let path = dir.path().join(".serv-upload-a.part");
        let p = partials();
        let (a, b) = (
            p.writer_here(path.clone(), false).unwrap(),
            p.writer_here(path.clone(), false).unwrap(),
        );
        let ra = a.append(0, b"AAAA");
        let rb = b.append(0, b"BBBB");
        assert!(matches!(ra, Ok(4)));
        assert!(matches!(rb, Err(AppendError::Offset(4))));
        assert_eq!(fs::read(&path).unwrap(), b"AAAA");
    }

    #[test]
    fn a_closed_slot_refuses() {
        let dir = tempdir();
        let path = dir.path().join(".serv-upload-a.part");
        let p = partials();
        let w = p.writer_here(path.clone(), false).unwrap();
        w.append(0, b"abc").unwrap();
        p.discard_here(&path).unwrap();
        assert!(!path.exists());
        assert!(matches!(w.append(0, b"x"), Err(AppendError::Offset(0))));
        assert!(matches!(w.check(0), Err(AppendError::Offset(0))));
        assert!(!path.exists());
        // A writer made after the discard starts a new partial.
        let w2 = p.writer_here(path.clone(), false).unwrap();
        assert_eq!(w2.append(0, b"new").unwrap(), 3);
        assert_eq!(fs::read(&path).unwrap(), b"new");
    }

    #[test]
    fn discard_removes_only_a_regular_file() {
        let dir = tempdir();
        let p = partials();
        let missing = dir.path().join(".serv-upload-none.part");
        p.discard_here(&missing).unwrap();
        p.discard_here(&missing).unwrap();

        let folder = dir.path().join(".serv-upload-dir.part");
        fs::create_dir(&folder).unwrap();
        p.discard_here(&folder).unwrap();
        assert!(folder.is_dir());

        #[cfg(unix)]
        {
            let victim = dir.path().join("victim.txt");
            fs::write(&victim, "keep").unwrap();
            let link = dir.path().join(".serv-upload-link.part");
            std::os::unix::fs::symlink(&victim, &link).unwrap();
            p.discard_here(&link).unwrap();
            assert_eq!(fs::read_to_string(&victim).unwrap(), "keep");
            assert!(fs::symlink_metadata(&link).is_ok());
        }
    }

    #[test]
    fn finish_places_the_file_and_forgets_the_slot() {
        let dir = tempdir();
        let root = fs::canonicalize(dir.path()).unwrap();
        let ctx = ctx(&root);
        let up = target(&ctx, "big.bin", OnConflict::Fail);
        let p = partials();
        let w = p.writer_here(up.part.clone(), false).unwrap();
        w.append(0, b"hello ").unwrap();
        // Not all there yet.
        assert!(matches!(
            w.finish(&ctx, &up, 11, true),
            Err(AppendError::Offset(6))
        ));
        assert!(!root.join("big.bin").exists());
        w.append(6, b"world").unwrap();
        let placed = w.finish(&ctx, &up, 11, true).unwrap();
        assert_eq!(placed.entry.name, "big.bin");
        assert_eq!(fs::read(root.join("big.bin")).unwrap(), b"hello world");
        assert!(!up.part.exists());
        assert!(!registered(&p, &up.part));
        // The slot is closed for the writer still holding it.
        assert!(matches!(w.append(11, b"x"), Err(AppendError::Offset(0))));
        // With `remember`, the answer is kept.
        let done = p.recall(&up.part).unwrap();
        assert_eq!(done.total, 11);
        assert_eq!(done.placed.entry.name, "big.bin");
    }

    #[test]
    fn finish_without_remember_keeps_no_memo() {
        let dir = tempdir();
        let root = fs::canonicalize(dir.path()).unwrap();
        let ctx = ctx(&root);
        let up = target(&ctx, "f.txt", OnConflict::Fail);
        let p = partials();
        let w = p.writer_here(up.part.clone(), false).unwrap();
        w.append(0, b"abc").unwrap();
        w.finish(&ctx, &up, 3, false).unwrap();
        assert!(p.recall(&up.part).is_none());
    }

    #[test]
    fn finish_makes_a_zero_byte_file() {
        let dir = tempdir();
        let root = fs::canonicalize(dir.path()).unwrap();
        let ctx = ctx(&root);
        let up = target(&ctx, "empty", OnConflict::Fail);
        let w = partials().writer_here(up.part.clone(), false).unwrap();
        w.finish(&ctx, &up, 0, false).unwrap();
        assert_eq!(fs::read(root.join("empty")).unwrap(), b"");
        assert!(!up.part.exists());
    }

    #[test]
    fn finish_after_a_restart_uses_the_file_on_disk() {
        let dir = tempdir();
        let root = fs::canonicalize(dir.path()).unwrap();
        let ctx = ctx(&root);
        let up = target(&ctx, "f.txt", OnConflict::Fail);
        fs::write(&up.part, "stored before").unwrap();
        let w = partials().writer_here(up.part.clone(), false).unwrap();
        w.finish(&ctx, &up, 13, false).unwrap();
        assert_eq!(fs::read(root.join("f.txt")).unwrap(), b"stored before");
    }

    #[test]
    fn a_name_conflict_at_finish_keeps_the_partial() {
        let dir = tempdir();
        let root = fs::canonicalize(dir.path()).unwrap();
        let ctx = ctx(&root);
        let up = target(&ctx, "f.txt", OnConflict::Fail);
        let w = partials().writer_here(up.part.clone(), false).unwrap();
        w.append(0, b"new").unwrap();
        fs::write(root.join("f.txt"), "old").unwrap();
        let err = w.finish(&ctx, &up, 3, true).unwrap_err();
        assert!(matches!(err, AppendError::Write(WriteError::Conflict(_))));
        assert_eq!(fs::read(root.join("f.txt")).unwrap(), b"old");
        assert_eq!(fs::read(&up.part).unwrap(), b"new");
        // Still usable: the same bytes complete under another name.
        let mut again = target(&ctx, "f.txt", OnConflict::Rename);
        again.part = up.part.clone();
        let placed = w.finish(&ctx, &again, 3, true).unwrap();
        assert_eq!(placed.entry.name, "f (1).txt");
        assert_eq!(fs::read(root.join("f (1).txt")).unwrap(), b"new");
        assert!(!up.part.exists());
    }

    #[test]
    fn a_failed_precondition_at_finish_discards_the_partial() {
        let dir = tempdir();
        let ctx = ctx(dir.path());
        let target = dir.path().join("f.txt");
        fs::write(&target, "old").unwrap();
        let preconditions = Preconditions {
            if_match: Some(super::super::Current::at(&target).unwrap().etag),
            ..Default::default()
        };
        let mut up =
            prepare_upload(&ctx, "/", "f.txt", OnConflict::Overwrite, preconditions).unwrap();
        up.part = part_path(&ctx, &up, None);
        let w = partials().writer_here(up.part.clone(), false).unwrap();
        w.append(0, b"new").unwrap();
        fs::write(&target, "changed").unwrap();
        let err = w.finish(&ctx, &up, 3, true).unwrap_err();
        assert!(matches!(err, AppendError::Write(WriteError::Precondition)));
        assert_eq!(fs::read(target).unwrap(), b"changed");
        assert!(!up.part.exists());
        assert!(w.slot.is_closed());
    }

    #[cfg(unix)]
    #[test]
    fn finish_refuses_when_the_path_is_another_file_than_the_handle() {
        let dir = tempdir();
        let root = fs::canonicalize(dir.path()).unwrap();
        let ctx = ctx(&root);
        let up = target(&ctx, "f.txt", OnConflict::Fail);
        let w = partials().writer_here(up.part.clone(), false).unwrap();
        w.append(0, b"abc").unwrap();
        // Another file with the same name and size takes the path.
        fs::remove_file(&up.part).unwrap();
        fs::write(&up.part, "xyz").unwrap();
        let err = w.finish(&ctx, &up, 3, false).unwrap_err();
        assert!(
            matches!(err, AppendError::Write(WriteError::Conflict(_))),
            "{err:?}"
        );
        assert!(!root.join("f.txt").exists());
        assert_eq!(fs::read(&up.part).unwrap(), b"xyz");
    }

    #[test]
    fn finish_refuses_the_wrong_partial() {
        let dir = tempdir();
        let root = fs::canonicalize(dir.path()).unwrap();
        let ctx = ctx(&root);
        let up = target(&ctx, "f.txt", OnConflict::Fail);
        let w = partials()
            .writer_here(root.join(".serv-upload-other.part"), false)
            .unwrap();
        assert!(matches!(
            w.finish(&ctx, &up, 0, false),
            Err(AppendError::Write(WriteError::Forbidden(_)))
        ));
        assert!(!root.join("f.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn held_refuses_a_symlink_and_a_folder() {
        let dir = tempdir();
        let outside = dir.path().join("outside.txt");
        fs::write(&outside, "secret").unwrap();
        let link = dir.path().join(".serv-upload-l.part");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        assert!(matches!(
            held(&link),
            Err(WriteError::Path(PathError::Forbidden))
        ));
        let folder = dir.path().join(".serv-upload-d.part");
        fs::create_dir(&folder).unwrap();
        assert!(matches!(
            held(&folder),
            Err(WriteError::Path(PathError::Forbidden))
        ));
        assert_eq!(held(&dir.path().join(".serv-upload-none.part")).unwrap(), 0);

        // A writer never writes through the link.
        let w = partials().writer_here(link.clone(), false).unwrap();
        assert!(matches!(
            w.append(0, b"x"),
            Err(AppendError::Write(WriteError::Path(PathError::Forbidden)))
        ));
        assert_eq!(fs::read_to_string(&outside).unwrap(), "secret");
    }

    #[cfg(unix)]
    #[test]
    fn open_append_refuses_a_replaced_partial() {
        let root = tempdir();
        let outside = tempdir();
        let file = outside.path().join("file.txt");
        fs::write(&file, "unchanged").unwrap();
        let path = root.path().join(".serv-upload-a.part");

        // Following a directory link would fail at open time with IsADirectory.
        for target in [&file, outside.path()] {
            fs::write(&path, "partial").unwrap();
            fs::remove_file(&path).unwrap();
            std::os::unix::fs::symlink(target, &path).unwrap();
            let err = open_append(root.path(), &path, false).unwrap_err();
            assert!(
                matches!(
                    err,
                    AppendError::Write(WriteError::Path(PathError::Forbidden))
                ),
                "{err:?}"
            );
            assert_eq!(fs::read_to_string(&file).unwrap(), "unchanged");
            fs::remove_file(&path).unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_dangling_link_at_the_partial_creates_nothing() {
        let dir = tempdir();
        let outside = dir.path().join("created-by-attack");
        let link = dir.path().join(".serv-upload-l.part");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        // The race the check in `held` can't see: the link appears after it.
        let err = open_append(dir.path(), &link, false).unwrap_err();
        assert!(
            matches!(
                err,
                AppendError::Write(WriteError::Path(PathError::Forbidden))
            ),
            "{err:?}"
        );
        assert!(!outside.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_private_partial_is_created_0600() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempdir();
        let path = dir.path().join(".serv-upload-a.part");
        partials()
            .writer_here(path.clone(), true)
            .unwrap()
            .append(0, b"x")
            .unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn folder_cleanup_refuses_a_folder_outside_the_root() {
        let dir = tempdir();
        let base = fs::canonicalize(dir.path()).unwrap();
        let root = base.join("root");
        let outside = base.join("outside/.serv-upload-aside.part");
        fs::create_dir(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        let file = outside.join("keep.txt");
        fs::write(&file, "keep").unwrap();

        let result = remove_folder(&root, &outside);

        assert!(
            result.is_err(),
            "cleanup accepted a folder outside the root"
        );
        assert_eq!(fs::read_to_string(file).unwrap(), "keep");
    }

    #[cfg(unix)]
    #[test]
    fn folder_cleanup_refuses_an_ancestor_symlink_and_keeps_the_slot() {
        let dir = tempdir();
        let base = fs::canonicalize(dir.path()).unwrap();
        let root = base.join("root");
        let parent = root.join("parent");
        let outside = base.join("outside");
        let aside_name = ".serv-upload-aside.part";
        let aside = parent.join(aside_name);
        let saved = outside.join(aside_name).join("keep.txt");
        fs::create_dir_all(&aside).unwrap();
        fs::create_dir_all(saved.parent().unwrap()).unwrap();
        fs::write(&saved, "keep").unwrap();
        let p = partials();
        p.slot(&aside, true).unwrap();
        fs::rename(&parent, root.join("renamed")).unwrap();
        std::os::unix::fs::symlink(&outside, &parent).unwrap();

        assert!(remove_folder(&root, &aside).is_err());
        let far = SystemTime::now() + Duration::from_secs(60);
        assert_eq!(p.sweep(&root, far, Duration::from_secs(1)), 0);
        assert!(registered(&p, &aside));
        assert_eq!(fs::read_to_string(saved).unwrap(), "keep");
    }

    #[test]
    fn sweep_cleans_up_an_aside_with_excluded_names_on_unix() {
        let dir = tempdir();
        let root = fs::canonicalize(dir.path()).unwrap();
        let aside = root.join("parent/.serv-upload-aside.part");
        fs::create_dir_all(aside.join(".hidden")).unwrap();
        fs::write(aside.join(".hidden/excluded.txt"), "old").unwrap();
        fs::write(aside.join("excluded.txt"), "old").unwrap();
        let p = partials();
        p.slot(&aside, true).unwrap();

        let far = SystemTime::now() + Duration::from_secs(60);
        assert_eq!(
            p.sweep(&root, far, Duration::from_secs(1)),
            usize::from(cfg!(unix))
        );
        assert_eq!(aside.exists(), !cfg!(unix));
        assert_eq!(registered(&p, &aside), !cfg!(unix));
    }

    #[test]
    fn retained_folders_leave_room_for_uploads_after_expiry_and_restart() {
        let dir = tempdir();
        let root = fs::canonicalize(dir.path()).unwrap();
        let target = root.join("target");
        let aside = root.join(".serv-upload-aside.part");
        let saved = aside.join("saved.txt");
        let nested_name = ".serv-upload-nested.part";
        fs::create_dir(&target).unwrap();
        fs::write(target.join("saved.txt"), "old").unwrap();
        let upload = root.join(".serv-upload-new.part");
        let expiry = Duration::from_secs(1);
        let far = SystemTime::now() + Duration::from_secs(60);
        let registry = || {
            Arc::new(Partials {
                folder_cleanup: false,
                ..Partials::new(1)
            })
        };

        let running = registry();
        let nested = running
            .writer_here(target.join(nested_name), false)
            .unwrap();
        nested.append(0, b"nested").unwrap();
        nested.release();
        {
            let _mutation = MOVE_GATE.write().unwrap_or_else(PoisonError::into_inner);
            running.slot(&aside, true).unwrap();
            fs::rename(&target, &aside).unwrap();
            running.rekey(&target, &aside);
        }
        assert!(nested.slot.is_closed());
        assert_eq!(fs::read(aside.join(nested_name)).unwrap(), b"nested");
        assert_eq!(running.sweep(&root, far, expiry), 0);
        assert!(registered(&running, &aside));

        // Startup should find the unfinished upload even if it encounters more retained
        // folders than it can register.
        let writer = running.writer_here(upload.clone(), false).unwrap();
        assert_eq!(writer.append(0, b"new").unwrap(), 3);
        writer.release();
        let extra_aside = root.join(".serv-upload-extra.part");
        fs::create_dir(&extra_aside).unwrap();
        assert!(matches!(
            running.slot(&extra_aside, true),
            Err(WriteError::Busy)
        ));

        let restarted = registry();
        let scan = restarted.scan(&root, SCAN_CAP);
        assert!(scan.capped);
        assert_eq!(scan.registered, 2);
        assert!(registered(&restarted, &upload));
        assert_eq!(restarted.sweep(&root, far, expiry), 1);
        assert_eq!(fs::read_to_string(&saved).unwrap(), "old");
        assert!(extra_aside.is_dir());
        let writer = restarted.writer_here(upload, false).unwrap();
        assert_eq!(writer.append(0, b"new").unwrap(), 3);
        assert!(matches!(
            restarted.writer_here(root.join(".serv-upload-other.part"), false),
            Err(WriteError::Busy)
        ));
    }

    #[test]
    fn sweep_removes_only_expired_regular_files() {
        let dir = tempdir();
        let p = partials();
        let old = dir.path().join(".serv-upload-old.part");
        let gone = dir.path().join(".serv-upload-gone.part");
        let folder = dir.path().join(".serv-upload-dir.part");
        let other = dir.path().join("plain.txt");
        fs::write(&old, "x").unwrap();
        fs::write(&other, "keep").unwrap();
        fs::create_dir(&folder).unwrap();
        for path in [&old, &gone, &folder] {
            p.writer_here(path.clone(), false).unwrap();
        }
        let hour = Duration::from_secs(3600);
        let now = SystemTime::now();
        // Not old enough.
        assert_eq!(p.sweep(dir.path(), now, hour), 0);
        assert!(old.exists());
        assert!(registered(&p, &old));
        // Gone and non-regular paths are forgotten at once, and the folder is left alone.
        assert!(!registered(&p, &gone));
        assert!(!registered(&p, &folder));
        assert!(folder.is_dir());
        // Old enough.
        assert_eq!(p.sweep(dir.path(), now + 2 * hour, hour), 1);
        assert!(!old.exists());
        assert!(!registered(&p, &old));
        assert_eq!(fs::read_to_string(&other).unwrap(), "keep");
        assert_eq!(p.sweep(dir.path(), now + 2 * hour, hour), 0);
    }

    #[test]
    fn sweep_uses_the_age_at_the_boundary() {
        let dir = tempdir();
        let p = partials();
        let path = dir.path().join(".serv-upload-a.part");
        fs::write(&path, "x").unwrap();
        let mtime = fs::metadata(&path).unwrap().modified().unwrap();
        p.writer_here(path.clone(), false).unwrap();
        let hour = Duration::from_secs(3600);
        assert_eq!(
            p.sweep(dir.path(), mtime + hour - Duration::from_secs(1), hour),
            0
        );
        assert_eq!(p.sweep(dir.path(), mtime + hour, hour), 1);
    }

    #[test]
    fn sweep_skips_a_busy_slot() {
        let dir = tempdir();
        let p = partials();
        let path = dir.path().join(".serv-upload-a.part");
        let w = p.writer_here(path.clone(), false).unwrap();
        w.append(0, b"abc").unwrap();
        let far = SystemTime::now() + Duration::from_secs(10 * 3600);
        let guard = lock(&w.slot.state);
        assert_eq!(p.sweep(dir.path(), far, Duration::from_secs(1)), 0);
        assert!(path.exists());
        drop(guard);
        assert_eq!(p.sweep(dir.path(), far, Duration::from_secs(1)), 1);
        assert!(!path.exists());
        // The writer holding the removed partial's slot can't recreate it.
        assert!(matches!(w.append(3, b"x"), Err(AppendError::Offset(0))));
        assert!(!path.exists());
    }

    #[test]
    fn sweep_keeps_the_slot_of_a_writer_that_has_not_written_yet() {
        let dir = tempdir();
        let p = partials();
        let path = dir.path().join(".serv-upload-n.part");
        let w = p.writer_here(path.clone(), false).unwrap();
        let far = SystemTime::now() + Duration::from_secs(10 * 3600);
        assert_eq!(p.sweep(dir.path(), far, Duration::from_secs(1)), 0);
        assert!(registered(&p, &path));
        // The first chunk still lands at offset 0.
        assert_eq!(w.append(0, b"abc").unwrap(), 3);
        assert_eq!(fs::read(&path).unwrap(), b"abc");
        // A clone of the writer keeps the slot too, and a sweep with no file leaves it.
        let p = partials();
        let other = dir.path().join(".serv-upload-m.part");
        let w = p.writer_here(other.clone(), false).unwrap();
        let w2 = w.clone();
        drop(w);
        assert_eq!(p.sweep(dir.path(), far, Duration::from_secs(1)), 0);
        assert!(registered(&p, &other));
        drop(w2);
        // No writer holds it any more: now it is forgotten.
        assert_eq!(p.sweep(dir.path(), far, Duration::from_secs(1)), 0);
        assert!(!registered(&p, &other));
    }

    #[cfg(unix)]
    #[test]
    fn sweep_leaves_a_link_and_its_target_alone() {
        let dir = tempdir();
        let p = partials();
        let victim = dir.path().join("victim.txt");
        fs::write(&victim, "keep").unwrap();
        let link = dir.path().join(".serv-upload-l.part");
        std::os::unix::fs::symlink(&victim, &link).unwrap();
        p.writer_here(link.clone(), false).unwrap();
        let far = SystemTime::now() + Duration::from_secs(10 * 3600);
        assert_eq!(p.sweep(dir.path(), far, Duration::from_secs(1)), 0);
        assert_eq!(fs::read_to_string(&victim).unwrap(), "keep");
        assert!(fs::symlink_metadata(&link).is_ok());
        assert!(!registered(&p, &link));
    }

    #[cfg(unix)]
    #[test]
    fn a_partial_folder_swapped_for_a_link_is_never_written_or_removed() {
        let dir = tempdir();
        let root = dir.path().join("root");
        let outside = dir.path().join("outside");
        fs::create_dir_all(root.join("inbox")).unwrap();
        fs::create_dir(&outside).unwrap();
        let name = ".serv-upload-x.part";
        let path = root.join("inbox").join(name);
        let p = partials();
        let w = p.writer(&root, path.clone(), false).unwrap();
        assert_eq!(w.append(0, b"abc").unwrap(), 3);
        w.release();

        // The folder is moved away and a link to another folder holding a same-named file
        // (as long as the partial, so the offset checks pass) takes its place.
        let kept = outside.join(name);
        fs::write(&kept, "abc").unwrap();
        fs::rename(root.join("inbox"), dir.path().join("aside")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("inbox")).unwrap();

        let err = w.append(3, b"more").unwrap_err();
        assert!(
            matches!(err, AppendError::Write(WriteError::Conflict(_))),
            "{err:?}"
        );
        assert_eq!(fs::read(&kept).unwrap(), b"abc");

        let err = p.discard(&root, &path).unwrap_err();
        assert!(matches!(err, WriteError::Conflict(_)), "{err:?}");
        assert_eq!(fs::read(&kept).unwrap(), b"abc");

        let far = SystemTime::now() + Duration::from_secs(7200);
        assert_eq!(p.sweep(&root, far, Duration::from_secs(1)), 0);
        assert_eq!(fs::read(&kept).unwrap(), b"abc");
        assert_eq!(
            fs::read(dir.path().join("aside").join(name)).unwrap(),
            b"abc"
        );
    }

    #[test]
    fn scan_registers_matching_files_and_folders() {
        let dir = tempdir();
        let root = dir.path();
        fs::create_dir_all(root.join("a/b")).unwrap();
        let deep = root.join("a/b/.serv-upload-0123456789abcdef.part");
        let top = root.join(".serv-upload-0123456789abcdef0123456789abcdef.part");
        let plain = root.join("a/notes.part");
        let wrong_ext = root.join(".serv-upload-x.tmp");
        let folder = root.join(".serv-upload-folder.part");
        for f in [&deep, &top, &plain, &wrong_ext] {
            fs::write(f, "x").unwrap();
        }
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join(".serv-upload-inner.part"), "x").unwrap();
        #[cfg(unix)]
        {
            let victim = root.join("victim.txt");
            fs::write(&victim, "keep").unwrap();
            std::os::unix::fs::symlink(&victim, root.join(".serv-upload-link.part")).unwrap();
            // A link to a folder holding a partial isn't walked.
            let elsewhere = tempdir();
            fs::write(elsewhere.path().join(".serv-upload-out.part"), "x").unwrap();
            std::os::unix::fs::symlink(elsewhere.path(), root.join("out")).unwrap();
            let p = partials();
            let scan = p.scan(root, SCAN_CAP);
            assert!(!scan.capped);
            assert_eq!(scan.registered, 3);
            assert!(!registered(&p, &root.join(".serv-upload-link.part")));
            assert!(!registered(
                &p,
                &elsewhere.path().join(".serv-upload-out.part")
            ));
            assert!(!registered(&p, &root.join("out/.serv-upload-out.part")));
        }
        #[cfg(not(unix))]
        {
            let p = partials();
            assert_eq!(p.scan(root, SCAN_CAP).registered, 3);
        }
        let p = partials();
        p.scan(root, SCAN_CAP);
        assert!(registered(&p, &deep));
        assert!(registered(&p, &top));
        assert!(!registered(&p, &folder.join(".serv-upload-inner.part")));
        assert!(!registered(&p, &plain));
        assert!(!registered(&p, &wrong_ext));
        assert!(registered(&p, &folder));
    }

    #[test]
    fn scan_skips_the_trash() {
        let dir = tempdir();
        let root = dir.path();
        fs::create_dir_all(root.join(".serv-trash/x")).unwrap();
        fs::create_dir(root.join("sub")).unwrap();
        let kept = root.join("sub/.serv-upload-a.part");
        let trashed = root.join(".serv-trash/x/.serv-upload-b.part");
        fs::write(&kept, "x").unwrap();
        fs::write(&trashed, "x").unwrap();
        for i in 0..20 {
            fs::write(root.join(format!(".serv-trash/x/{i}.txt")), "x").unwrap();
        }
        let p = partials();
        // The root, `sub`, its partial and the trash folder: nothing below the trash.
        let scan = p.scan(root, 4);
        assert!(!scan.capped);
        assert_eq!(scan.registered, 1);
        assert!(registered(&p, &kept));
        assert!(!registered(&p, &trashed));
    }

    #[test]
    fn each_root_of_a_scan_has_its_own_cap() {
        let dir = tempdir();
        let base = fs::canonicalize(dir.path()).unwrap();
        let mounts = ["A", "B"].map(|name| {
            fs::create_dir(base.join(name)).unwrap();
            Mount {
                name: name.to_string(),
                root: Root::new(base.join(name)).unwrap(),
            }
        });
        // `A` holds more than the cap, and `B` one leftover partial.
        for i in 0..20 {
            fs::write(base.join(format!("A/{i}.txt")), b"x").unwrap();
        }
        let leftover = base.join("B/.serv-upload-a.part");
        fs::write(&leftover, b"x").unwrap();
        let roots = Roots::with_top(mounts.to_vec());

        let p = partials();
        let scan = p.scan_roots(&roots, 5);
        assert_eq!((scan.registered, scan.capped), (1, true));
        assert!(registered(&p, &leftover));
    }

    #[test]
    fn scan_stops_at_its_cap() {
        let dir = tempdir();
        for i in 0..20 {
            fs::write(dir.path().join(format!(".serv-upload-{i}.part")), "x").unwrap();
        }
        let p = partials();
        let scan = p.scan(dir.path(), 5);
        assert!(scan.capped);
        assert!(scan.registered < 5);
        let all = partials().scan(dir.path(), 100);
        assert!(!all.capped);
        assert_eq!(all.registered, 20);
    }

    #[test]
    fn a_scanned_partial_expires() {
        let dir = tempdir();
        let path = dir.path().join(".serv-upload-0123456789abcdef.part");
        fs::write(&path, "x").unwrap();
        let p = partials();
        p.scan(dir.path(), SCAN_CAP);
        let far = SystemTime::now() + Duration::from_secs(10 * 3600);
        assert_eq!(p.sweep(dir.path(), far, Duration::from_secs(3600)), 1);
        assert!(!path.exists());
    }

    #[test]
    fn the_memo_expires_and_is_capped() {
        let dir = tempdir();
        let root = fs::canonicalize(dir.path()).unwrap();
        let ctx = ctx(&root);
        let p = partials();
        let pl = placed(&ctx, &root);
        let start = Instant::now();
        let key = |i: usize| PathBuf::from(format!("/x/.serv-upload-{i}.part"));

        p.remember_at(&key(0), 7, pl.clone(), start);
        assert_eq!(p.recall_at(&key(0), start).unwrap().total, 7);
        assert!(
            p.recall_at(&key(0), start + DONE_TTL - Duration::from_secs(1))
                .is_some()
        );
        assert!(p.recall_at(&key(0), start + DONE_TTL).is_none());
        assert!(p.recall_at(&key(1), start).is_none());

        // Expired entries go when another is added.
        p.remember_at(&key(1), 1, pl.clone(), start + DONE_TTL);
        assert_eq!(lock(&p.done).len(), 1);

        // At the cap the oldest goes.
        let p = partials();
        for i in 0..DONE_CAP + 10 {
            p.remember_at(
                &key(i),
                1,
                pl.clone(),
                start + Duration::from_millis(i as u64),
            );
        }
        assert_eq!(lock(&p.done).len(), DONE_CAP);
        assert!(p.recall_at(&key(0), start).is_none());
        assert!(p.recall_at(&key(DONE_CAP + 9), start).is_some());
    }

    #[test]
    fn writing_again_forgets_the_memo() {
        let dir = tempdir();
        let root = fs::canonicalize(dir.path()).unwrap();
        let ctx = ctx(&root);
        let p = partials();
        let path = root.join(".serv-upload-a.part");
        p.remember(&path, 3, placed(&ctx, &root));
        assert!(p.recall(&path).is_some());
        p.writer_here(path.clone(), false)
            .unwrap()
            .append(0, b"new")
            .unwrap();
        assert!(p.recall(&path).is_none());
    }

    #[test]
    fn locate_finds_the_partial_next_to_the_target() {
        let dir = tempdir();
        let root = fs::canonicalize(dir.path()).unwrap();
        fs::create_dir_all(root.join("inbox/sub")).unwrap();
        let ctx = ctx(&root);
        let at = |path, name, token| locate(&ctx, path, name, token);

        let p = at("/inbox", "f.bin", Some("tok")).unwrap().unwrap();
        assert_eq!(
            p,
            root.join("inbox")
                .join(part_name(&Caller::Anonymous, "f.bin", Some("tok")))
        );
        // The same place `prepare_upload` and `part_path` give.
        let up = prepare_upload(
            &ctx,
            "/inbox",
            "f.bin",
            OnConflict::Fail,
            Preconditions::default(),
        )
        .unwrap();
        assert_eq!(part_path(&ctx, &up, Some("tok")), p);

        let nested = at("/inbox", "sub/f.bin", None).unwrap().unwrap();
        assert_eq!(nested.parent().unwrap(), root.join("inbox/sub"));
        assert_ne!(nested.file_name(), p.file_name());

        // A folder that isn't there has no partial, and nothing is created for the question.
        assert!(at("/inbox", "new/deeper/f.bin", None).unwrap().is_none());
        assert!(at("/nope", "f.bin", None).unwrap().is_none());
        assert!(!root.join("inbox/new").exists());
        assert!(!root.join("nope").exists());
    }

    #[test]
    fn locate_applies_the_upload_checks() {
        let dir = tempdir();
        let root = fs::canonicalize(dir.path()).unwrap();
        fs::create_dir(root.join("inbox")).unwrap();
        fs::write(root.join("file.txt"), "x").unwrap();
        let ctx = ctx(&root);
        let at = |path: &str, name: &str, token| locate(&ctx, path, name, token);
        assert!(at("/", "../x", None).is_err());
        assert!(at("/", "a/../x", None).is_err());
        assert!(at("/..", "x", None).is_err());
        assert!(at("/", "/x", None).is_err());
        assert!(at("/", "", None).is_err());
        assert!(at("/", ".serv-upload-abc.part", None).is_err());
        assert!(matches!(
            at("/__serv", "x", None),
            Err(WriteError::Forbidden(_))
        ));
        assert!(matches!(
            at("/", "f", Some("bad token")),
            Err(WriteError::BadRequest(_))
        ));
        assert!(matches!(
            at("/file.txt", "x", None),
            Err(WriteError::BadRequest(_))
        ));

        // A folder without `upload` is refused, and an unreadable name leaks nothing.
        let mut denied = ctx.clone();
        denied.access = Arc::new(Access::from_flags(Ops::READ, &[], false));
        assert!(matches!(
            locate(&denied, "/inbox", "f", None),
            Err(WriteError::Denied { op: Op::Upload, .. })
        ));
        assert!(matches!(
            locate(&denied, "/missing", "f", None),
            Err(WriteError::Denied { op: Op::Upload, .. })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn locate_refuses_a_folder_link_leaving_the_root() {
        let dir = tempdir();
        let root = fs::canonicalize(dir.path()).unwrap();
        let outside = tempdir();
        std::os::unix::fs::symlink(outside.path(), root.join("out")).unwrap();
        let ctx = ctx(&root);
        assert!(locate(&ctx, "/out", "f", None).is_err());
        assert!(locate(&ctx, "/", "out/f", None).is_err());
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    }
}
