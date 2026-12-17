//! Write mode: upload, edit, mkdir, rename, move, delete.
//!
//! [`crate::api::fs`] checks that the caller holds an operation in some rule. The per-path
//! checks live here, because the path is only known once the request is read: each write is
//! checked against the rule of the folder as asked (before the disk is touched), then against
//! the rule of its real location, and a rename or delete of a folder that has its own rule, or
//! holds one, is refused. An upload may need `mkdir` and `delete` too.
//!
//! The filesystem side of the `/__serv/api/fs/*` routes. Everything here is blocking; the
//! handlers in [`crate::api::fs`] call it from `spawn_blocking`. Every path is resolved with
//! the follow flag off, so writes never leave the root through a symlink.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, RwLock, Weak};
use std::time::SystemTime;

use percent_encoding::percent_decode_str;

use crate::access::{Access, Caller, Op};
use crate::api::list::{Entry, link_target};
use crate::files::mime;
use crate::names::{Excluded, NameFilter};
use crate::safe_path::{self, PathError, ResolveOpts, Resolved, Root};

mod folder;
mod mode;
pub(crate) mod mv;
pub mod partial;
pub mod precond;
#[cfg(unix)]
mod remove;

// TODO(#111): the unused-import allowance is lifted in task 10.
#[allow(unused_imports)]
pub(crate) use folder::{Folder, Stat};
// Tests in other modules swap a folder for a link as it is opened.
#[cfg(test)]
pub(crate) use folder::BEFORE_OPEN;
pub use mode::{ModeError, UploadMode};
pub use mv::move_entry;
pub use partial::{AppendError, Partials, Writer};
pub use precond::{Current, Preconditions};

/// Why a write failed. [`crate::api::fs`] maps each variant to the JSON error shape.
#[derive(Debug)]
pub enum WriteError {
    Path(PathError),
    BadRequest(&'static str),
    Forbidden(&'static str),
    /// A folder's rule doesn't allow `op`. `folder` is the folder as asked, ending in `/`.
    Denied {
        op: Op,
        folder: String,
    },
    Conflict(&'static str),
    /// An `If-Match`, `If-None-Match` or `If-Unmodified-Since` of an upload doesn't hold: 412.
    Precondition,
    TooLarge,
    BodyIdle,
    Busy,
    Io(io::Error),
}

impl WriteError {
    fn hide_target_details(self, can_read: bool) -> Self {
        if !can_read && matches!(self, Self::Conflict(_) | Self::Precondition) {
            Self::Conflict(TARGET_CONFLICT)
        } else {
            self
        }
    }
}

impl From<PathError> for WriteError {
    fn from(e: PathError) -> Self {
        WriteError::Path(e)
    }
}

impl From<io::Error> for WriteError {
    fn from(e: io::Error) -> Self {
        match e.kind() {
            io::ErrorKind::AlreadyExists => WriteError::Conflict("the target already exists"),
            io::ErrorKind::NotFound => WriteError::Path(PathError::NotFound),
            io::ErrorKind::PermissionDenied => WriteError::Path(PathError::Forbidden),
            _ => WriteError::Io(e),
        }
    }
}

pub type WriteResult<T> = Result<T, WriteError>;

/// Moves, renames and deletes hold this exclusively from source lookup through mutation.
/// Sharing the gate across paths covers aliases and mutations of ancestor folders.
static MOVE_GATE: RwLock<()> = RwLock::new(());

/// Serializes placement at a name in its canonical parent folder.
#[derive(Debug, Default)]
pub struct TargetLocks(Mutex<HashMap<PathBuf, Weak<Mutex<()>>>>);

impl TargetLocks {
    fn with_lock<T>(&self, target: &Path, place: impl FnOnce() -> T) -> T {
        // Drop the mutex and its last strong reference before cleaning up the entry.
        let _cleanup = TargetLockCleanup {
            locks: self,
            target,
        };
        let lock = {
            let mut locks = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            let entry = locks.entry(target.to_owned()).or_default();
            entry.upgrade().unwrap_or_else(|| {
                let lock = Arc::new(Mutex::new(()));
                *entry = Arc::downgrade(&lock);
                lock
            })
        };
        let _guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
        place()
    }
}

struct TargetLockCleanup<'a> {
    locks: &'a TargetLocks,
    target: &'a Path,
}

impl Drop for TargetLockCleanup<'_> {
    fn drop(&mut self) {
        let mut locks = self.locks.0.lock().unwrap_or_else(PoisonError::into_inner);
        // A waiter or a new placement may already have a strong reference.
        if locks
            .get(self.target)
            .is_some_and(|lock| lock.strong_count() == 0)
        {
            locks.remove(self.target);
        }
    }
}

/// What every write op needs from the app state.
#[derive(Debug, Clone)]
pub struct Ctx {
    pub root: Arc<Root>,
    pub target_locks: Arc<TargetLocks>,
    pub partials: Arc<Partials>,
    pub body_idle_timeout: std::time::Duration,
    /// The folder rules, checked against every write path.
    pub access: Arc<Access>,
    pub caller: Caller,
    /// Dotfiles (with `--no-dotfiles`) and `--hide` names: refused as new names and parents.
    pub names: Arc<NameFilter>,
    /// False with `-d false`: a response never names another path, so no `linkTarget`.
    pub show_dir: bool,
    /// `--follow-external-symlinks`: a link leaving the root reports its target's metadata,
    /// as a listing does. The target is still never named.
    pub follow_external: bool,
    pub mimetypes: Option<PathBuf>,
    /// `--upload-mode`: the mode every uploaded file gets. `None` leaves it to the umask.
    pub upload_mode: Option<UploadMode>,
    /// The sibling extensions `GET` may serve in place of a file (`br` with `--brotli`, `gz`
    /// with `--gzip`). A conditional upload accepts those files' tags as well as the file's own.
    pub sibling_exts: Vec<&'static str>,
    /// `--webdav`: `dav` is a route too, so no write may create an entry under it.
    pub webdav: bool,
}

impl Ctx {
    /// What is at `target` now, as `GET` would describe it, with the tags of the precompressed
    /// siblings `GET` could send instead (see [`crate::files::sibling_etags`]).
    fn current(&self, target: &Path) -> Option<Current> {
        let mut cur = Current::at(target)?;
        cur.alt_etags = crate::files::sibling_etags(
            &self.root,
            &self.names,
            &self.access,
            &self.caller,
            self.follow_external,
            target,
            &self.sibling_exts,
        );
        Some(cur)
    }

    /// Parents resolve with the name filter applied and the follow flag always off.
    fn opts(&self) -> ResolveOpts {
        ResolveOpts {
            names: self.names.clone(),
            follow_external_symlinks: false,
        }
    }

    /// The folder as asked, for a message: `/` or `/a/b/`.
    fn label(asked: &Path) -> String {
        let mut s = String::from("/");
        for part in asked.components() {
            s.push_str(&part.as_os_str().to_string_lossy());
            s.push('/');
        }
        s
    }

    /// The first check, with no disk access: the rule of the folder as asked allows `op`.
    fn check_asked(&self, op: Op, asked: &Path) -> WriteResult<()> {
        if self.access.can(&self.caller, asked, op) {
            return Ok(());
        }
        Err(WriteError::Denied {
            op,
            folder: Self::label(asked),
        })
    }

    /// The second check: the rule of the real location allows `op` too. The refusal names the
    /// folder as asked, never the real one.
    fn check_real(&self, op: Op, asked: &Path, real: &Path) -> WriteResult<()> {
        if self.access.can(&self.caller, real, op) {
            return Ok(());
        }
        Err(WriteError::Denied {
            op,
            folder: Self::label(asked),
        })
    }

    /// Whether `op` holds both at the folder as asked and at its real location.
    fn holds(&self, op: Op, asked: &Path, real: &Path) -> bool {
        self.access.can(&self.caller, asked, op) && self.access.can(&self.caller, real, op)
    }

    /// The root-relative real location of a resolved (canonical) path.
    fn real_of(&self, resolved: &Resolved) -> WriteResult<PathBuf> {
        self.root
            .rel_of(&resolved.fs_path)
            .map(Path::to_path_buf)
            .ok_or(WriteError::Path(PathError::Forbidden))
    }

    /// A real folder with a rule of its own, or one below it, can't be renamed or deleted, by
    /// anyone. A symlink is the entry itself, so it never is pinned.
    fn check_pinned(&self, src: &Existing) -> WriteResult<()> {
        if !src.lmeta.is_dir() {
            return Ok(());
        }
        let asked = src.asked_parent.join(&src.name);
        let real = src.real_parent.join(&src.name);
        if self.names.has_hidden_cache()
            && (self.names.contains_cache(&real)
                || safe_path::real_of_new(&self.root, &src.path)
                    .is_ok_and(|real| self.names.contains_cache(&real)))
        {
            return Err(WriteError::Forbidden(
                "this folder holds the thumbnail cache",
            ));
        }
        if self.access.has_rule_within(&asked)
            || self.access.has_rule_within(&real)
            || is_rule_folder_or_ancestor(&self.root, &self.access, &src.path, &src.lmeta)
        {
            return Err(WriteError::Forbidden(PINNED));
        }
        Ok(())
    }

    /// As for reads, a missing path can still have a real rule through an existing ancestor.
    fn real_when_missing(&self, asked: &Path) -> Option<PathBuf> {
        if self.access.rule_count() < 2 || self.root.file.is_some() {
            return None;
        }
        safe_path::real_of_new(&self.root, &self.root.canon.join(asked)).ok()
    }

    /// The caller has already checked the operation at its requested location.
    fn resolve(&self, path: &str, op: Op, asked: &Path) -> WriteResult<Resolved> {
        match safe_path::resolve(&self.root, path, &self.opts()) {
            Ok(resolved) => Ok(resolved),
            Err(e) => {
                if e == PathError::NotFound
                    && let Some(real) = self.real_when_missing(asked)
                {
                    self.check_real(op, asked, &real)?;
                }
                Err(e.into())
            }
        }
    }

    /// Resolves an existing folder that a new entry goes into.
    fn folder(&self, path: &str, op: Op, asked: &Path) -> WriteResult<Resolved> {
        let dir = self.resolve(path, op, asked)?;
        if !dir.is_dir() {
            return Err(WriteError::BadRequest("path must be a folder"));
        }
        Ok(dir)
    }

    /// Refuses a path whose first segment is one serv answers itself: `__serv`, and `dav` with
    /// `--webdav`. The router shadows those, so a file saved there could never be read back. An
    /// encoded `%5F%5Fserv` slips past the router and decodes to the same name, so this compares
    /// the decoded path without regard to ASCII case. `asked_base` is the folder as asked,
    /// `rel_name` the new name under it.
    pub(crate) fn check_reserved(&self, asked_base: &Path, rel_name: &str) -> WriteResult<()> {
        let first = match asked_base.components().next() {
            Some(c) => c.as_os_str().to_string_lossy(),
            None => rel_name.split('/').next().unwrap_or_default().into(),
        };
        if first.eq_ignore_ascii_case("__serv")
            || (self.webdav && first.eq_ignore_ascii_case("dav"))
        {
            return Err(WriteError::Forbidden("that name is reserved for serv"));
        }
        Ok(())
    }

    /// Refuses new names with a segment that is a dotfile under `--no-dotfiles`, or matches
    /// a `--hide` pattern.
    fn check_new_name(&self, rel_name: &str) -> WriteResult<()> {
        for seg in rel_name.split('/') {
            match self.names.why(seg) {
                Some(Excluded::Reserved) => {
                    return Err(WriteError::Forbidden("that name is reserved for serv"));
                }
                Some(Excluded::Dotfile) => {
                    return Err(WriteError::Forbidden("dotfiles are disabled"));
                }
                Some(Excluded::Hidden) => {
                    return Err(WriteError::Forbidden("the name matches a --hide pattern"));
                }
                None => {}
            }
        }
        Ok(())
    }

    /// Builds the response Entry for `name` inside the folder `dir_rel`.
    fn entry(&self, dir_rel: &str, name: &str, path: &Path) -> WriteResult<Entry> {
        let lmeta = fs::symlink_metadata(path)?;
        let is_symlink = lmeta.file_type().is_symlink();
        // Resolve a link once: a broken link or loop has no canonical path. Its metadata
        // follows the link only where a listing would, so an outside target's size, mtime
        // and type never reach the response.
        let canon = if is_symlink {
            fs::canonicalize(path).ok()
        } else {
            None
        };
        let meta = match &canon {
            Some(c)
                if !self.names.hides_path(&self.root.canon, c)
                    && (self.follow_external || c.starts_with(&self.root.canon)) =>
            {
                fs::metadata(path).unwrap_or(lmeta)
            }
            _ => lmeta,
        };
        // A broken link, or one that can't be shown, gets no target.
        let target = canon
            .filter(|_| self.show_dir)
            .filter(|c| {
                // A target outside the root has no folder rule.
                self.root
                    .rel_of(c)
                    .is_none_or(|real| self.access.can(&self.caller, real, Op::Read))
            })
            .and_then(|c| link_target(&self.root, &c, meta.is_dir(), &self.names));
        let overrides = self.mimetypes.as_deref().map(mime::load_overrides);
        Ok(Entry::new(
            dir_rel,
            name,
            &meta,
            is_symlink,
            target,
            overrides.as_deref(),
        ))
    }
}

/// Why a folder with its own access rule, or one holding such a folder, is kept.
const PINNED: &str =
    "this folder has its own access rule, or holds one, so it can't be renamed or deleted";

/// An existing entry found without following its final component, so a symlink is the
/// link itself.
struct Existing {
    parent: Resolved,
    /// The folder holding the entry, opened without following a link once the path was checked.
    /// Everything done to the entry goes through it, so the folder can't be swapped meanwhile.
    dir: Folder,
    /// The folder holding the entry as asked, and where it really is (both root-relative).
    asked_parent: PathBuf,
    real_parent: PathBuf,
    name: String,
    path: PathBuf,
    /// What the entry is, read through `dir` without following a link in its name.
    lmeta: Stat,
}

/// Locates an existing entry from a percent-encoded request path, after checking that the
/// caller may do `op` in the folder holding it, as asked and for real. The root gives 400.
fn locate(ctx: &Ctx, op: Op, url_path: &str) -> WriteResult<Existing> {
    let trimmed = url_path.trim_end_matches('/');
    let (parent_raw, last_raw) = trimmed.rsplit_once('/').unwrap_or(("", trimmed));
    let name = percent_decode_str(last_raw)
        .decode_utf8()
        .map_err(|_| WriteError::Path(PathError::BadRequest))?
        .into_owned();
    if name.is_empty() {
        return Err(WriteError::BadRequest("the root can't be changed"));
    }
    safe_path::validate_name(&name)?;
    if ctx.names.excludes(&name) {
        return Err(WriteError::Path(PathError::NotFound));
    }
    let parent_raw = if parent_raw.is_empty() {
        "/"
    } else {
        parent_raw
    };
    let asked_parent = safe_path::asked(parent_raw, &ctx.names)?;
    ctx.check_asked(op, &asked_parent)?;
    let parent = ctx.resolve(parent_raw, op, &asked_parent)?;
    let real_parent = ctx.real_of(&parent)?;
    ctx.check_real(op, &asked_parent, &real_parent)?;
    if !parent.is_dir() {
        return Err(WriteError::Path(PathError::NotFound));
    }
    let path = parent.fs_path.join(&name);
    safe_path::check_cache_target(&ctx.root, &ctx.names, &path)?;
    let dir = Folder::open(&ctx.root.canon, &parent.fs_path)?;
    let lmeta = dir.lstat(OsStr::new(&name))?;
    Ok(Existing {
        parent,
        dir,
        asked_parent,
        real_parent,
        name,
        path,
        lmeta,
    })
}

/// `POST mkdir {path, name}`.
pub fn mkdir(ctx: &Ctx, path: &str, name: &str) -> WriteResult<Entry> {
    safe_path::validate_name(name)?;
    ctx.check_new_name(name)?;
    let _mutation = MOVE_GATE.read().unwrap_or_else(PoisonError::into_inner);
    let asked = safe_path::asked(path, &ctx.names)?;
    ctx.check_reserved(&asked, name)?;
    ctx.check_asked(Op::Mkdir, &asked)?;
    let dir = ctx.folder(path, Op::Mkdir, &asked)?;
    ctx.check_real(Op::Mkdir, &asked, &ctx.real_of(&dir)?)?;
    // Windows treats colons in a name as drive or stream syntax.
    if cfg!(windows) && name.contains(':') {
        return Err(PathError::BadRequest.into());
    }
    let target = dir.fs_path.join(name);
    // Act in the folder as it is now, reached without following a link.
    let holder = Folder::open(&ctx.root.canon, &dir.fs_path)?;
    let name_os = OsStr::new(name);
    // Keep the existing refusal for a dangling or out-of-root link at the new name.
    match holder.lstat(name_os) {
        Ok(meta) if meta.is_symlink() => {
            let dest = fs::canonicalize(&target).map_err(|_| PathError::Forbidden)?;
            if ctx.root.rel_of(&dest).is_none() {
                return Err(PathError::Forbidden.into());
            }
        }
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(PathError::Forbidden.into()),
        _ => {}
    }
    safe_path::check_cache_target(&ctx.root, &ctx.names, &target)?;
    holder.mkdir(name_os).map_err(|e| match e.kind() {
        io::ErrorKind::AlreadyExists => WriteError::Conflict("the name already exists"),
        _ => e.into(),
    })?;
    ctx.entry(&dir.rel, name, &target)
}

/// `POST rename {path, newName}`: within the same folder, never replacing anything.
pub fn rename(ctx: &Ctx, path: &str, new_name: &str) -> WriteResult<Entry> {
    safe_path::validate_name(new_name)?;
    ctx.check_new_name(new_name)?;
    let _mutation = MOVE_GATE.write().unwrap_or_else(PoisonError::into_inner);
    let src = locate(ctx, Op::Rename, path)?;
    ctx.check_reserved(&src.asked_parent, new_name)?;
    ctx.check_pinned(&src)?;
    let dst = src.parent.fs_path.join(new_name);
    safe_path::check_cache_target(&ctx.root, &ctx.names, &dst)?;
    let (from, to) = (OsStr::new(&src.name), OsStr::new(new_name));
    match src.dir.lstat(to) {
        // A case-only rename on a case-insensitive filesystem sees the source itself.
        Ok(m) if is_the_source(&src, new_name, &m) => {
            src.dir.rename(from, &src.dir, to)?;
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if !src.dir.rename_no_replace(from, &src.dir, to)? {
                return Err(WriteError::Conflict("the new name already exists"));
            }
        }
        Ok(_) => return Err(WriteError::Conflict("the new name already exists")),
        Err(e) => return Err(e.into()),
    }
    if src.lmeta.is_dir() {
        ctx.partials.rekey(&src.path, &dst);
    }
    ctx.entry(&src.parent.rel, new_name, &dst)
}

/// Maximum number of descendants checked before refusing a recursive delete.
#[cfg(unix)]
const MAX_DELETE_ENTRIES: usize = 1_000_000;
/// Maximum depth relative to the folder being deleted.
#[cfg(unix)]
const MAX_DELETE_DEPTH: usize = 256;
#[cfg(unix)]
const DELETE_TREE_CONFLICT: &str = "the folder holds entries that can't be deleted here";

#[cfg(unix)]
fn check_delete_limits(index: usize, depth: usize) -> WriteResult<()> {
    if index >= MAX_DELETE_ENTRIES || depth > MAX_DELETE_DEPTH {
        return Err(WriteError::Conflict(
            "the folder exceeds the inspection limits for recursive delete",
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn check_delete_name(name: &OsStr, names: &NameFilter) -> WriteResult<()> {
    if name.to_str().is_none_or(|name| names.excludes(name)) {
        return Err(WriteError::Conflict(DELETE_TREE_CONFLICT));
    }
    Ok(())
}

#[cfg(unix)]
fn check_delete_tree(path: &Path, names: &NameFilter) -> WriteResult<()> {
    let entries = walkdir::WalkDir::new(path)
        .follow_links(false)
        .follow_root_links(false)
        .min_depth(1)
        .max_depth(MAX_DELETE_DEPTH + 1)
        .max_open(crate::WALK_MAX_OPEN);
    for (index, entry) in entries.into_iter().enumerate() {
        let entry = entry.map_err(io::Error::from)?;
        check_delete_limits(index, entry.depth())?;
        check_delete_name(entry.file_name(), names)?;
    }
    Ok(())
}

#[cfg(unix)]
fn remove_delete_tree(
    parent: &Folder,
    name: &OsStr,
    expect: &Stat,
    names: &NameFilter,
) -> WriteResult<()> {
    remove::remove_tree(parent, name, expect, names)
}

#[cfg(not(unix))]
fn remove_delete_tree(_: &Folder, _: &OsStr, _: &Stat, _: &NameFilter) -> WriteResult<()> {
    // Removing descendants safely requires holding their ancestor directories open.
    Err(WriteError::Conflict(
        "recursive folder deletion is unavailable on this platform",
    ))
}

/// `POST delete {path, recursive}`: permanent. A symlink loses the link only.
pub fn delete(ctx: &Ctx, path: &str, recursive: bool) -> WriteResult<()> {
    let _mutation = MOVE_GATE.write().unwrap_or_else(PoisonError::into_inner);
    let src = locate(ctx, Op::Delete, path)?;
    ctx.check_pinned(&src)?;
    if src.lmeta.is_dir() {
        if recursive {
            #[cfg(unix)]
            check_delete_tree(&src.path, &ctx.names)?;
            remove_delete_tree(&src.dir, OsStr::new(&src.name), &src.lmeta, &ctx.names)?;
        } else {
            src.dir
                .rmdir(OsStr::new(&src.name))
                .map_err(|e| match e.kind() {
                    io::ErrorKind::DirectoryNotEmpty => {
                        WriteError::Conflict("the folder isn't empty; pass recursive")
                    }
                    _ => e.into(),
                })?;
        }
        return Ok(());
    }
    let name = OsStr::new(&src.name);
    match src.dir.unlink(name) {
        Ok(()) => Ok(()),
        // Windows folder symlinks are removed like folders.
        Err(_) if cfg!(windows) && src.lmeta.is_symlink() => Ok(src.dir.rmdir(name)?),
        Err(e) => Err(e.into()),
    }
}

/// Whether the folder at `path` is a rule's folder or one above it, judged by what is on disk
/// and not by the names typed: on a case-insensitive filesystem `/INBOX` is the folder `inbox`.
/// Each rule folder, and each of its ancestors below the root, is compared by file identity
/// (device and inode on Unix, canonical path elsewhere). `folder` is the entry at `path`, as read
/// without following a link.
fn is_rule_folder_or_ancestor(root: &Root, access: &Access, path: &Path, folder: &Stat) -> bool {
    let canon = if cfg!(unix) {
        None
    } else {
        fs::canonicalize(path).ok()
    };
    let mut seen: Vec<PathBuf> = Vec::new();
    for rule in access.rules() {
        let mut cur = PathBuf::new();
        for part in rule.folder.components() {
            cur.push(part);
            if seen.contains(&cur) {
                continue;
            }
            seen.push(cur.clone());
            let full = root.canon.join(&cur);
            let same = match &canon {
                Some(c) => fs::canonicalize(&full).is_ok_and(|f| &f == c),
                None => fs::metadata(&full).is_ok_and(|m| folder.same_entry(&Stat::from(&m))),
            };
            if same {
                return true;
            }
        }
    }
    false
}

/// Whether the destination lookup in the same parent found the source under another spelling.
#[cfg(unix)]
fn is_the_source(src: &Existing, name: &str, found: &Stat) -> bool {
    // With multiple hard links, confirm the destination spelling has no entry of its own.
    src.name != name
        && src.lmeta.same_entry(found)
        && (src.lmeta.is_dir()
            || (src.lmeta.nlink() == 1 && found.nlink() == 1)
            || has_case_alias(&src.parent.fs_path, &src.name, name))
}

#[cfg(not(unix))]
fn is_the_source(src: &Existing, name: &str, _found: &Stat) -> bool {
    has_case_alias(&src.parent.fs_path, &src.name, name)
}

/// Check that a successful destination lookup uses a case variant of the listed source name
/// and that the destination spelling has no entry of its own.
fn has_case_alias(dir: &Path, src_name: &str, name: &str) -> bool {
    if src_name.to_lowercase() != name.to_lowercase() {
        return false;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    let (mut has_src, mut has_name) = (false, false);
    for entry in entries {
        let Ok(entry) = entry else {
            return false;
        };
        let listed = entry.file_name();
        has_src |= listed == src_name;
        has_name |= listed == name;
    }
    has_src && !has_name
}

/// What an upload does when its name is already taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnConflict {
    /// Refuse with 409 and leave the existing entry alone.
    Fail,
    /// Replace an existing file. Needs `delete`; without it this acts like `Fail`.
    Overwrite,
    /// Keep both: save under `name (1).ext`, `name (2).ext`, ... and never touch what's there.
    Rename,
}

/// The most numbered copies of one name an upload will look through.
const MAX_COPIES: u32 = 9999;

/// The largest text file `edit` writes or replaces: the size of the code viewer's highlighting
/// limit, so "small enough to highlight" and "small enough to edit" are one rule.
pub const EDIT_MAX_BYTES: u64 = 1024 * 1024;

/// Where an upload lands, worked out before the body is read.
#[derive(Debug)]
pub struct UploadTarget {
    /// Root-relative folder of the new file, ending in `/`.
    pub dir_rel: String,
    pub file_name: String,
    pub target: PathBuf,
    /// The `.serv-upload-<random>.part` file the body streams into.
    pub part: PathBuf,
    pub on_conflict: OnConflict,
    /// Checked again by [`finish_upload`], just before the move.
    pub preconditions: Preconditions,
    /// Whether conflicts can describe the target, checked at both locations.
    can_read: bool,
    /// The target an edit was approved to replace, or the absence of one.
    edit_target: Option<EditTarget>,
    /// The permission bits of the file an edit replaces. [`finish_upload`] gives them to the part
    /// file in place of `--upload-mode`, so a saved script stays executable. Unix only.
    pub permissions: Option<fs::Permissions>,
    /// The `(uid, gid)` of the file an edit replaces. [`finish_upload`] tries to give them to the
    /// part file, and drops the group permission bits when it can't give the group, so a mode like
    /// `0660` never reaches a group it wasn't meant for. Unix only.
    pub owner: Option<(u32, u32)>,
    /// Set when `Overwrite` stands only because the target was an empty regular file (see
    /// [`prepare_dav_put`]), not because the caller holds `delete`: which file that was.
    /// [`finish_upload`] replaces nothing else, so a file that gained content meanwhile is kept.
    pub replaces_empty: Option<FileId>,
}

#[derive(Debug, PartialEq, Eq)]
enum EditTarget {
    Absent,
    File {
        id: FileId,
        len: u64,
        modified: SystemTime,
    },
}

impl EditTarget {
    fn file(m: &fs::Metadata) -> io::Result<Self> {
        Ok(Self::File {
            id: file_id(m),
            len: m.len(),
            modified: m.modified()?,
        })
    }

    /// Checks that the target in `dir` is still what the edit was approved against: the same
    /// file, still editable, or still absent.
    fn recheck(&self, dir: &Folder, name: &OsStr, current: Option<&Current>) -> WriteResult<()> {
        match dir.lstat(name) {
            Err(e) if e.kind() == io::ErrorKind::NotFound && *self == Self::Absent => Ok(()),
            Ok(stat) if stat.is_file() => {
                let (file, meta) = open_editable(dir, name, &stat, current)?;
                if Self::file(&meta)? != *self {
                    return Err(WriteError::Conflict("the file changed during the edit"));
                }
                read_editable(file)?;
                Ok(())
            }
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e.into()),
            _ => Err(WriteError::Conflict("the file changed during the edit")),
        }
    }
}

/// Which file a path was: device and inode on Unix, nothing to tell apart elsewhere.
pub type FileId = (u64, u64);

#[cfg(unix)]
fn file_id(m: &fs::Metadata) -> FileId {
    use std::os::unix::fs::MetadataExt;
    (m.dev(), m.ino())
}

#[cfg(not(unix))]
fn file_id(_m: &fs::Metadata) -> FileId {
    (0, 0)
}

/// The permission bits an edit keeps (the low nine, so setuid, setgid and sticky are dropped).
/// When the file's group could not be kept (`group_kept` false) the group bits are cleared too:
/// they would otherwise apply to serv's group, a different one from the group the original's
/// bits were meant for. The owner and other bits stay.
pub fn kept_mode(mode: u32, group_kept: bool) -> u32 {
    let bits = mode & 0o777;
    if group_kept { bits } else { bits & !0o070 }
}

/// Checks an upload against the folder rules, before the body is read.
///
/// The target folder (`path` plus the folders in `rel_name`) needs `upload`, as asked and for
/// real. Each missing folder is created with `mkdir`, checked in its parent the same way, and
/// refused (creating nothing) without it. `Overwrite` is treated as `Fail` unless `delete`
/// holds on the target folder, so an existing file is a conflict and keeps its content.
/// `Rename` needs nothing beyond `upload`.
///
/// `preconditions` are evaluated against the target after the conflict checks, so a request that
/// is a 409 anyway stays a 409 (RFC 9110 section 13.2.1), and before any folder is created or
/// the body is read.
pub fn prepare_upload(
    ctx: &Ctx,
    path: &str,
    rel_name: &str,
    on_conflict: OnConflict,
    preconditions: Preconditions,
) -> WriteResult<UploadTarget> {
    prepare(
        ctx,
        Op::Upload,
        path,
        rel_name,
        on_conflict,
        preconditions,
        false,
    )
}

/// What a `PUT` under `/dav/` needs from the write code: [`prepare_upload`] first, then, when
/// that refuses for want of `upload` or because the file exists and `delete` isn't held,
/// [`prepare_edit`] for a caller who holds `edit` there. `name` is one name, as the edit code
/// has it, so a `PUT` never creates a folder. The op that was prepared comes back with the
/// target: `Upload` streams the body, `Edit` has it buffered and checked as UTF-8 text first.
///
/// With `own_lock` (the request carries a token of the caller's own lock on the path), a
/// zero-byte regular file is replaced with `upload` alone, as Finder and Windows need: both
/// create an empty file before they write the content.
///
/// When the edit is refused for want of `edit` as well, the upload's refusal is the answer. Any
/// other edit refusal (not UTF-8, too big, a symlink) is the answer when the upload failed only
/// for lack of a permission, since the caller can't do better than that.
pub fn prepare_dav_put(
    ctx: &Ctx,
    path: &str,
    name: &str,
    on_conflict: OnConflict,
    preconditions: Preconditions,
    own_lock: bool,
) -> WriteResult<(Op, UploadTarget)> {
    let upload = prepare(
        ctx,
        Op::Upload,
        path,
        name,
        on_conflict,
        preconditions.clone(),
        own_lock,
    );
    let first = match upload {
        Ok(up) => return Ok((Op::Upload, up)),
        Err(e) => e,
    };
    let refused = matches!(&first, WriteError::Denied { op: Op::Upload, .. })
        || matches!(&first, WriteError::Conflict(FILE_EXISTS | TARGET_CONFLICT));
    if !refused || on_conflict == OnConflict::Rename || name.contains('/') {
        return Err(first);
    }
    match prepare_edit(ctx, path, name, on_conflict, preconditions) {
        Ok(up) => Ok((Op::Edit, up)),
        Err(WriteError::Denied { op: Op::Edit, .. }) => Err(first),
        Err(e) => Err(e),
    }
}

/// Checks an edit (`PUT /__serv/api/fs/edit`) the way [`prepare_upload`] checks an upload, with
/// the folder rules asking for `edit` instead of `upload`, and narrower:
///
/// - `name` is one name, no `/`, so an edit never creates a folder (`mkdir` never comes up).
/// - `Overwrite` needs only `edit`, not `delete`. `Rename` is a bad request.
/// - An existing target must be a regular file, at most [`EDIT_MAX_BYTES`], holding UTF-8 text,
///   with no precompressed sibling `GET` could serve in its place: else a conflict, before the
///   preconditions are looked at. The target's permission bits are kept (see
///   [`UploadTarget::permissions`]).
pub fn prepare_edit(
    ctx: &Ctx,
    path: &str,
    name: &str,
    on_conflict: OnConflict,
    preconditions: Preconditions,
) -> WriteResult<UploadTarget> {
    if name.contains('/') {
        return Err(WriteError::BadRequest("name must be a single file name"));
    }
    if on_conflict == OnConflict::Rename {
        return Err(WriteError::BadRequest("an edit can't be renamed"));
    }
    prepare(ctx, Op::Edit, path, name, on_conflict, preconditions, false)
}

/// The error for an upload onto a name that is taken and may not be replaced.
const FILE_EXISTS: &str = "the file already exists";

/// The upload or edit refusal when the caller can't read the destination folder.
const TARGET_CONFLICT: &str = "the target can't be written";

/// The one body of [`prepare_upload`], [`prepare_edit`] and [`prepare_dav_put`]. `op` is `Upload`
/// or `Edit`. With `over_empty`, an upload's `Overwrite` stands without `delete` when the target
/// is a zero-byte regular file (nothing is lost by replacing it).
fn prepare(
    ctx: &Ctx,
    op: Op,
    path: &str,
    rel_name: &str,
    on_conflict: OnConflict,
    preconditions: Preconditions,
    over_empty: bool,
) -> WriteResult<UploadTarget> {
    let editing = op == Op::Edit;
    // The names are checked first, so a `..` never reaches the rule lookup.
    safe_path::validate_rel_name(rel_name)?;
    ctx.check_new_name(rel_name)?;
    let (subdirs, file_name) = rel_name.rsplit_once('/').unwrap_or(("", rel_name));
    let subdirs: Vec<&str> = subdirs.split('/').filter(|n| !n.is_empty()).collect();

    let asked_base = safe_path::asked(path, &ctx.names)?;
    ctx.check_reserved(&asked_base, rel_name)?;
    let mut asked_dir = asked_base.clone();
    asked_dir.extend(&subdirs);
    ctx.check_asked(op, &asked_dir)?;

    // Upload preparation can itself create missing ancestor folders.
    let _mutation = MOVE_GATE.read().unwrap_or_else(PoisonError::into_inner);
    let dir = ctx.folder(path, op, &asked_dir)?;
    let target = safe_path::resolve_new(&ctx.root, path, rel_name)?;
    safe_path::check_cache_target(&ctx.root, &ctx.names, &target)?;
    let Some(target_dir) = target.parent() else {
        return Err(WriteError::BadRequest("invalid name"));
    };
    let real_dir = safe_path::real_of_new(&ctx.root, target_dir)?;
    ctx.check_real(op, &asked_dir, &real_dir)?;

    // Every folder the upload has to create needs `mkdir` in its parent. `missing` counts the
    // trailing folders of the target folder that don't exist yet.
    let mut missing = 0;
    let mut cur_fs = dir.fs_path.clone();
    let mut cur_asked = asked_base;
    for (index, name) in subdirs.iter().enumerate() {
        if missing == 0
            && matches!(fs::symlink_metadata(cur_fs.join(name)),
                Err(e) if e.kind() == io::ErrorKind::NotFound)
        {
            missing = subdirs.len() - index;
        }
        if missing > 0 {
            let cur_real = safe_path::real_of_new(&ctx.root, &cur_fs)?;
            if !ctx.holds(Op::Mkdir, &cur_asked, &cur_real) {
                return Err(mkdir_refused(ctx, &cur_asked));
            }
        }
        cur_fs.push(name);
        cur_asked.push(name);
    }

    // The folder the file goes in, as it really is, opened without following a link on the way.
    // The target is looked at through this handle, so it is the entry in the folder that was
    // checked above. A folder still to be made has no target yet.
    let target_dir = ctx.root.canon.join(&real_dir);
    let held = if missing == 0 {
        Some(Folder::open(&ctx.root.canon, &target_dir)?)
    } else {
        None
    };
    let target_name = OsStr::new(file_name);
    let found = match &held {
        Some(held) => held.lstat(target_name).map(|stat| (held, stat)),
        None => Err(io::ErrorKind::NotFound.into()),
    };

    // An edit replaces with `edit` alone; an upload needs `delete` to replace, bar the empty file
    // the caller's own lock covers (`over_empty`). That file is remembered, so the move can check
    // it is still the same empty file.
    let empty_file = if over_empty {
        found
            .as_ref()
            .ok()
            .map(|(_, stat)| stat)
            .filter(|stat| stat.is_file() && stat.len() == 0)
    } else {
        None
    };
    let mut replaces_empty = None;
    let on_conflict = match on_conflict {
        OnConflict::Overwrite if !editing && !ctx.holds(Op::Delete, &asked_dir, &real_dir) => {
            match &empty_file {
                Some(stat) => {
                    replaces_empty = Some((stat.dev(), stat.ino()));
                    OnConflict::Overwrite
                }
                None => OnConflict::Fail,
            }
        }
        other => other,
    };
    let can_read = ctx.holds(Op::Read, &asked_dir, &real_dir);
    let public_error = |e: WriteError| e.hide_target_details(can_read);
    let file_name = file_name.to_string();
    let current = ctx.current(&target);
    let mut edit_target = None;
    let mut permissions = None;
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut owner: Option<(u32, u32)> = None;
    match found {
        Ok(_) if on_conflict == OnConflict::Rename => {
            check_numbered_name(&file_name, 1)?;
        }
        Ok((_, stat)) if stat.is_dir() => {
            return Err(public_error(WriteError::Conflict("a folder has that name")));
        }
        Ok(_) if on_conflict != OnConflict::Overwrite => {
            return Err(public_error(WriteError::Conflict(FILE_EXISTS)));
        }
        Ok((held, stat)) if editing => {
            let editable =
                check_editable(held, target_name, &stat, current.as_ref()).map_err(public_error)?;
            permissions = editable.permissions;
            edit_target = Some(EditTarget::file(&editable.meta)?);
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                owner = Some((editable.meta.uid(), editable.meta.gid()));
            }
        }
        Err(e) if editing && e.kind() == io::ErrorKind::NotFound => {
            edit_target = Some(EditTarget::Absent);
        }
        Err(e) if editing => return Err(e.into()),
        _ => {}
    }
    if !preconditions.holds(current.as_ref()) {
        return Err(public_error(WriteError::Precondition));
    }
    if missing > 0 {
        // The missing folders are made inside the folder that was checked, one `mkdirat` at a
        // time, and the walk refuses a link anywhere on the way: a folder swapped for a link
        // since the check is a conflict, and nothing is made outside.
        Folder::open_creating(&ctx.root.canon, &target_dir, missing)?;
    }
    let mut dir_rel = dir.rel;
    if !subdirs.is_empty() {
        dir_rel.push_str(&subdirs.join("/"));
        dir_rel.push('/');
    }
    Ok(UploadTarget {
        dir_rel,
        target: target_dir.join(&file_name),
        part: target_dir.join(format!(".serv-upload-{:016x}.part", rand::random::<u64>())),
        file_name,
        on_conflict,
        preconditions,
        can_read,
        edit_target,
        permissions,
        owner,
        replaces_empty,
    })
}

/// What [`check_editable`] found: the permission bits to keep and the opened file's metadata.
#[derive(Debug)]
struct Editable {
    /// Unix only; `None` elsewhere.
    permissions: Option<fs::Permissions>,
    meta: fs::Metadata,
}

/// Whether the existing file `name` in `dir` (with `stat` from `dir.lstat`) may be replaced by an
/// edit: a regular file, no larger than [`EDIT_MAX_BYTES`], holding UTF-8 text, with no
/// precompressed sibling. The file is opened through `dir` and must be the one `stat` saw, so a
/// file swapped for a link or another file since is a conflict. The permissions and the
/// metadata to compare later come from the opened file.
fn check_editable(
    dir: &Folder,
    name: &OsStr,
    stat: &Stat,
    current: Option<&Current>,
) -> WriteResult<Editable> {
    let (file, meta) = open_editable(dir, name, stat, current)?;
    read_editable(file)?;
    Ok(Editable {
        permissions: kept_permissions(&meta),
        meta,
    })
}

const EDIT_SYMLINK: &str = "the file is a symlink, which can't be edited";
const EDIT_TOO_BIG: &str = "the file is over 1 MiB, too big to edit";

/// The checks of [`check_editable`] that need no content, then the open. Gives the file and its
/// metadata, read from the handle.
fn open_editable(
    dir: &Folder,
    name: &OsStr,
    stat: &Stat,
    current: Option<&Current>,
) -> WriteResult<(fs::File, fs::Metadata)> {
    if stat.is_symlink() {
        return Err(WriteError::Conflict(EDIT_SYMLINK));
    }
    if !stat.is_file() {
        return Err(WriteError::Conflict("the target isn't a regular file"));
    }
    if stat.len() > EDIT_MAX_BYTES {
        return Err(WriteError::Conflict(EDIT_TOO_BIG));
    }
    if current.is_some_and(|c| !c.alt_etags.is_empty()) {
        return Err(WriteError::Conflict(
            "a precompressed copy of the file is served in its place, so it can't be edited",
        ));
    }
    let file = dir.open_read(name).map_err(|e| -> WriteError {
        #[cfg(unix)]
        if e.raw_os_error() == Some(libc::ELOOP) {
            return WriteError::Conflict(EDIT_SYMLINK);
        }
        e.into()
    })?;
    let meta = file.metadata()?;
    // What was opened must be the file that was looked at: a swap since the stat is a conflict.
    if !meta.is_file() || (cfg!(unix) && !Stat::from(&meta).same_entry(stat)) {
        return Err(WriteError::Conflict("the file changed during the edit"));
    }
    Ok((file, meta))
}

/// Reads the opened file (at most [`EDIT_MAX_BYTES`] + 1 bytes) and requires UTF-8 text.
fn read_editable(file: fs::File) -> WriteResult<()> {
    use io::Read;
    let mut bytes = Vec::new();
    file.take(EDIT_MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > EDIT_MAX_BYTES {
        return Err(WriteError::Conflict(EDIT_TOO_BIG));
    }
    if std::str::from_utf8(&bytes).is_err() {
        return Err(WriteError::Conflict("the file isn't UTF-8 text"));
    }
    Ok(())
}

/// The permission bits an edit keeps: only the low nine, so setuid, setgid and sticky are not
/// carried over. `None` off Unix.
fn kept_permissions(meta: &fs::Metadata) -> Option<fs::Permissions> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Some(fs::Permissions::from_mode(
            meta.permissions().mode() & 0o777,
        ))
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        None
    }
}

/// The refusal for an upload that needs a new folder in `parent` (as asked). Without `mkdir`
/// anywhere the message says so; otherwise it names the folder.
fn mkdir_refused(ctx: &Ctx, parent: &Path) -> WriteError {
    if ctx.access.ops_anywhere(&ctx.caller).contains(Op::Mkdir) {
        WriteError::Denied {
            op: Op::Mkdir,
            folder: Ctx::label(parent),
        }
    } else {
        WriteError::Forbidden("this upload needs a new folder, and mkdir is not allowed")
    }
}

/// `name` with ` (n)` before the extension: `photo.jpg` -> `photo (1).jpg`. The extension starts
/// at the last `.` unless that is the first character, so `.env` -> `.env (1)`. Takes a single
/// path segment.
fn numbered_name(name: &str, n: u32) -> String {
    match name.rfind('.') {
        Some(i) if i > 0 => format!("{} ({n}){}", &name[..i], &name[i..]),
        _ => format!("{name} ({n})"),
    }
}

/// A numbered name must still be a valid name (at most 255 bytes).
fn check_numbered_name(name: &str, n: u32) -> WriteResult<String> {
    let numbered = numbered_name(name, n);
    safe_path::validate_name(&numbered)
        .map_err(|_| WriteError::BadRequest("the numbered name is too long"))?;
    Ok(numbered)
}

/// Renames `from` to `to` unless `to` exists. `Ok(false)` means the name is taken.
// TODO(#111): on Unix only the tests call this now; it is removed in task 10.
#[cfg_attr(unix, allow(dead_code))]
#[cfg(not(windows))]
fn rename_no_replace(from: &Path, to: &Path) -> io::Result<bool> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    match rename_no_replace_platform(from, to) {
        Ok(()) => return Ok(true),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(false),
        Err(e)
            if matches!(
                e.raw_os_error(),
                Some(libc::ENOSYS | libc::EINVAL | libc::ENOTSUP)
            ) => {}
        Err(e) => return Err(e),
    }

    // The upload placement fallback applies to regular files. Keep check-then-rename
    // for other entry types on filesystems without native support.
    if fs::symlink_metadata(from)?.is_file() {
        return place_no_replace(from, to);
    }
    match fs::symlink_metadata(to) {
        Ok(_) => Ok(false),
        Err(e) if e.kind() == io::ErrorKind::NotFound => fs::rename(from, to).map(|()| true),
        Err(e) => Err(e),
    }
}

/// Renames `from` to `to` unless `to` exists. `Ok(false)` means the name is taken.
#[cfg(windows)]
fn rename_no_replace(from: &Path, to: &Path) -> io::Result<bool> {
    match rename_no_replace_platform(from, to) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e),
    }
}

#[cfg(windows)]
fn rename_no_replace_platform(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    }

    let wide_path = |path: &Path| -> io::Result<Vec<u16>> {
        // The write paths are built from canonical parent directories, which already
        // carry the extended-length prefix on Windows.
        let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        if wide.contains(&0) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "NUL in path"));
        }
        wide.push(0);
        Ok(wide)
    };
    let from = wide_path(from)?;
    let to = wide_path(to)?;
    // SAFETY: Both buffers are NUL-terminated and live throughout the call.
    // Zero flags forbid both destination replacement and a cross-volume copy.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

// TODO(#111): on Unix only the tests call this now; it is removed in task 10.
#[cfg_attr(unix, allow(dead_code))]
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn rename_no_replace_platform(from: &Path, to: &Path) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let from = CString::new(from.as_os_str().as_bytes()).map_err(io::Error::other)?;
    let to = CString::new(to.as_os_str().as_bytes()).map_err(io::Error::other)?;
    // Both pointers remain valid NUL-terminated paths throughout the call.
    #[cfg(target_os = "linux")]
    let result = unsafe {
        // Use the syscall directly so older C libraries need no renameat2 symbol.
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    #[cfg(target_os = "macos")]
    let result = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Moves `part` to `target` without ever replacing something already there. `Ok(true)` means
/// it was placed (and `part` is gone); `Ok(false)` means the name is taken and `part` is still
/// there. A hard link is atomic no-replace; filesystems without them use
/// [`reserve_then_rename`].
// TODO(#111): on Unix only the tests and `rename_no_replace` call this now; task 10 moves it.
#[cfg_attr(unix, allow(dead_code))]
fn place_no_replace(part: &Path, target: &Path) -> io::Result<bool> {
    match fs::hard_link(part, target) {
        Ok(()) => {
            let _ = fs::remove_file(part);
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        // The part file is gone (a client disconnect dropped its guard): nothing to place, and
        // the fallback must not create anything in the folder.
        Err(e) if e.kind() == io::ErrorKind::NotFound => Err(e),
        Err(_) => reserve_then_rename(part, target),
    }
}

/// Fallback for filesystems without hard links: `create_new` atomically claims the name (and
/// never follows a symlink), then the part file is renamed over the empty placeholder.
// TODO(#111): on Unix only the tests call this now; task 10 moves it.
#[cfg_attr(unix, allow(dead_code))]
fn reserve_then_rename(part: &Path, target: &Path) -> io::Result<bool> {
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)
    {
        Ok(placeholder) => drop(placeholder),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(false),
        Err(e) => return Err(e),
    }
    if let Err(e) = fs::rename(part, target) {
        // Only undo our own placeholder: an empty regular file. Anything else was put there by
        // someone else after we claimed the name.
        if fs::symlink_metadata(target).is_ok_and(|m| m.is_file() && m.len() == 0) {
            let _ = fs::remove_file(target);
        }
        return Err(e);
    }
    Ok(true)
}

/// Places the file `part` as `name` in `dir`, or as the first free `name (n)` up to `max`.
/// Returns the name that was used. `TargetLocks` and `reserved` are keyed by path, so they
/// get the folder's canonical path joined with the name.
fn place_numbered(
    locks: &TargetLocks,
    dir: &Folder,
    part: &OsStr,
    name: &str,
    max: u32,
    reserved: impl Fn(&Path) -> bool,
) -> WriteResult<String> {
    if dir.place_no_replace(part, OsStr::new(name))? {
        return Ok(name.to_string());
    }
    for n in 1..=max {
        let candidate = check_numbered_name(name, n)?;
        let target = dir.path().join(&candidate);
        if reserved(&target) {
            continue;
        }
        // The original name is already locked. Numbering always lengthens the name, so
        // another placement can never acquire these locks in reverse order.
        if locks.with_lock(&target, || {
            dir.place_no_replace(part, OsStr::new(&candidate))
        })? {
            return Ok(candidate);
        }
    }
    Err(WriteError::Conflict("too many copies of that name"))
}

/// What [`finish_upload`] placed.
#[derive(Debug, Clone)]
pub struct Placed {
    /// The new file, under its final name (which differs from the asked one after `Rename`).
    pub entry: Entry,
    /// An existing file was replaced. Only `Overwrite` can set this: `Fail` and `Rename` never
    /// touch what is already there.
    pub replaced: bool,
    /// `files::etag` of the placed file, so it equals what a `GET` of it sends.
    pub etag: String,
}

/// Moves a fully written, fsynced part file into place. `Overwrite` replaces an existing file.
/// `Fail` and `Rename` are atomic no-replace, so of two concurrent uploads of one name exactly
/// one wins (`Fail`) or each gets its own name (`Rename`). The returned entry has the final
/// name.
///
/// `part` is the handle the part file was created with, not a reopened path. This is the one
/// place `--upload-mode` is set, on that handle before the move, so a `PUT` or a resumable
/// upload gets the mode by calling this function. A mode that can't be set fails the upload.
///
/// The preconditions are checked again here, just before the move. `If-None-Match: *` is then
/// decided by the atomic no-replace move itself, whatever `on_conflict` is, so of two racing
/// uploads exactly one wins and the other is a [`WriteError::Precondition`]. The target lock
/// covers both the checks and placement across serv uploads. Local filesystem changes can
/// still occur between a stat and the rename.
pub fn finish_upload(ctx: &Ctx, up: &UploadTarget, part: fs::File) -> WriteResult<Placed> {
    let mutation = MOVE_GATE.read().unwrap_or_else(PoisonError::into_inner);
    finish_upload_locked(ctx, up, part, &mutation)
}

fn finish_upload_locked(
    ctx: &Ctx,
    up: &UploadTarget,
    part: fs::File,
    _mutation: &std::sync::RwLockReadGuard<'_, ()>,
) -> WriteResult<Placed> {
    if let Some(perms) = &up.permissions {
        // An edit keeps the replaced file's owner and group where it can, and its mode, whatever
        // `--upload-mode` says. A group it can't keep loses its permission bits.
        #[allow(unused_mut)]
        let mut perms = perms.clone();
        #[cfg(unix)]
        if let Some((uid, gid)) = up.owner {
            use std::os::unix::fs::{MetadataExt, PermissionsExt, fchown};
            if fchown(&part, Some(uid), Some(gid)).is_err() {
                // Not allowed to give the owner away: keep at least the group, if it is ours to give.
                let _ = fchown(&part, None, Some(gid));
            }
            let group_kept = part.metadata().is_ok_and(|m| m.gid() == gid);
            perms = fs::Permissions::from_mode(kept_mode(perms.mode(), group_kept));
        }
        part.set_permissions(perms)?;
        part.sync_all()?;
    } else if let Some(mode) = ctx.upload_mode {
        mode.apply(&part).map_err(WriteError::Io)?;
    }
    // Closed before the move, as before.
    drop(part);
    ctx.target_locks
        .with_lock(&up.target, || place_upload(ctx, up))
        .map_err(|e| e.hide_target_details(up.can_read))
}

fn place_upload(ctx: &Ctx, up: &UploadTarget) -> WriteResult<Placed> {
    safe_path::check_cache_target(&ctx.root, &ctx.names, &up.target)?;
    let current = if up.edit_target.is_some() || !up.preconditions.is_empty() {
        ctx.current(&up.target)
    } else {
        None
    };
    if !up.preconditions.holds(current.as_ref()) {
        return Err(WriteError::Precondition);
    }
    // The folder is opened once, without following a link, and everything below acts in it: a
    // folder swapped or renamed since the check can't redirect the placement. The part file
    // lives in the same folder, so one that was moved away takes the part with it (404).
    let (dir, file_name) = Folder::open_parent(&ctx.root.canon, &up.target)?;
    let part_name = up
        .part
        .file_name()
        .ok_or(WriteError::BadRequest("invalid name"))?;
    if let Some(edit_target) = &up.edit_target {
        edit_target.recheck(&dir, file_name, current.as_ref())?;
    }

    let mut name = up.file_name.clone();
    let mut target = up.target.clone();
    let mut replaced = false;
    if up.preconditions.requires_absent() {
        if !dir.place_no_replace(part_name, file_name)? {
            return Err(WriteError::Precondition);
        }
    } else if up.edit_target == Some(EditTarget::Absent) {
        if !dir.place_no_replace(part_name, file_name)? {
            return Err(WriteError::Conflict(FILE_EXISTS));
        }
    } else {
        match up.on_conflict {
            OnConflict::Overwrite => {
                // The folder check already looked at the target, so this is the same stat.
                match dir.lstat(file_name) {
                    Ok(m) if m.is_dir() => {
                        return Err(WriteError::Conflict("a folder has that name"));
                    }
                    // Without `delete`, only the empty file that was seen may go: the `fs/*`
                    // and raw `PUT`/`PATCH` calls ignore DAV locks and may have filled it.
                    Ok(m)
                        if up.replaces_empty.is_some_and(|id| {
                            !(m.is_file() && m.len() == 0 && (m.dev(), m.ino()) == id)
                        }) =>
                    {
                        return Err(WriteError::Conflict(FILE_EXISTS));
                    }
                    Ok(_) => replaced = true,
                    Err(_) => {}
                }
                dir.rename(part_name, &dir, file_name)?;
            }
            OnConflict::Fail => {
                if !dir.place_no_replace(part_name, file_name)? {
                    return Err(WriteError::Conflict(FILE_EXISTS));
                }
            }
            OnConflict::Rename => {
                name = place_numbered(
                    &ctx.target_locks,
                    &dir,
                    part_name,
                    &up.file_name,
                    MAX_COPIES,
                    |target| safe_path::check_cache_target(&ctx.root, &ctx.names, target).is_err(),
                )?;
                target = dir.path().join(&name);
            }
        }
    }
    dir.sync();
    let meta = fs::metadata(&target)?;
    let etag = crate::files::etag(meta.len(), meta.modified()?);
    let entry = ctx.entry(&up.dir_rel, &name, &target)?;
    Ok(Placed {
        entry,
        replaced,
        etag,
    })
}

/// Creates the part file of a prepared upload, in the folder it will be placed in. The folder is
/// opened from the root without following a link, so a folder swapped for a link since
/// [`prepare_upload`] is a `409`, and nothing is created outside. With `private` set (an upload
/// mode is configured) it starts at `0600` on Unix, so no other local user can open it before
/// [`finish_upload`] sets the final mode. Off Unix there are no file modes, so `private` does
/// nothing.
pub fn open_part(ctx: &Ctx, up: &UploadTarget, private: bool) -> WriteResult<fs::File> {
    let (dir, name) = Folder::open_parent(&ctx.root.canon, &up.part)?;
    Ok(dir.create_new(name, private)?)
}

/// Deletes the part file when dropped, so errors, 413s and client disconnects (which drop
/// the handler future) leave nothing behind.
///
/// The folder is opened again from the root without following a link. If that fails (the folder
/// moved or was swapped) the part is left, hidden, for the next startup scan: it is never
/// removed through a path that changed.
pub struct PartGuard {
    root: PathBuf,
    part: PathBuf,
}

impl PartGuard {
    pub fn new(ctx: &Ctx, up: &UploadTarget) -> Self {
        Self {
            root: ctx.root.canon.clone(),
            part: up.part.clone(),
        }
    }
}

impl Drop for PartGuard {
    fn drop(&mut self) {
        if let Ok((dir, name)) = Folder::open_parent(&self.root, &self.part) {
            let _ = dir.unlink(name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(unix))]
    #[test]
    fn recursive_removal_refuses_nonempty_tree_without_safe_traversal() {
        let names = NameFilter::new(true, &[]).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let tree = dir.path().join("tree");
        fs::create_dir_all(tree.join("sub")).unwrap();
        let child = tree.join("sub/visible.txt");
        fs::write(&child, b"keep").unwrap();
        let expect = Stat::from(&fs::symlink_metadata(&tree).unwrap());

        let parent = Folder::at(dir.path()).unwrap();
        let result = remove_delete_tree(&parent, OsStr::new("tree"), &expect, &names);

        assert!(matches!(result, Err(WriteError::Conflict(_))), "{result:?}");
        assert_eq!(fs::read(child).unwrap(), b"keep");
    }

    #[cfg(unix)]
    #[test]
    fn recursive_removal_preserves_excluded_entries() {
        let upload = "sub/.serv-upload-0123abcd.part";
        for (dotfiles, paths) in [
            (false, &["sub/.secret", upload][..]),
            (false, &["sub/.secret"]),
            (true, &[upload]),
            (false, &["sub/.hidden/visible.txt"]),
        ] {
            let names = NameFilter::new(dotfiles, &[]).unwrap();
            let dir = tempfile::tempdir().unwrap();
            let tree = dir.path().join("tree");
            for path in paths {
                let file = tree.join(path);
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(file, b"protected").unwrap();
            }

            let expect = Stat::from(&fs::symlink_metadata(&tree).unwrap());
            let parent = Folder::at(dir.path()).unwrap();
            let result = remove_delete_tree(&parent, OsStr::new("tree"), &expect, &names);
            assert!(
                matches!(
                    result,
                    Err(WriteError::Conflict(
                        "the folder holds entries that can't be deleted here"
                    ))
                ),
                "removal of {paths:?} returned {result:?}"
            );
            for path in paths {
                assert_eq!(fs::read(tree.join(path)).unwrap(), b"protected", "{path}");
            }
        }
    }

    /// `check_editable` on `name` in `dir` as it was seen (`stat`), whatever it is now.
    #[cfg(unix)]
    fn editable_as_seen(dir: &Path, name: &str, stat: &Stat) -> WriteResult<Editable> {
        check_editable(&Folder::at(dir).unwrap(), OsStr::new(name), stat, None)
    }

    #[cfg(unix)]
    #[test]
    fn check_editable_refuses_a_replaced_file() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let file = outside.path().join("file.txt");
        fs::write(&file, "unchanged").unwrap();
        let path = root.path().join("edit.txt");
        fs::write(&path, "original").unwrap();
        let stat = Folder::at(root.path())
            .unwrap()
            .lstat(OsStr::new("edit.txt"))
            .unwrap();
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&file, &path).unwrap();

        let result = editable_as_seen(root.path(), "edit.txt", &stat);
        assert!(matches!(result, Err(WriteError::Conflict(_))), "{result:?}");
        assert_eq!(fs::read_to_string(&file).unwrap(), "unchanged");
    }

    #[cfg(unix)]
    #[test]
    fn check_editable_refuses_a_file_swapped_for_another() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("edit.txt");
        fs::write(&path, "original").unwrap();
        let stat = Folder::at(root.path())
            .unwrap()
            .lstat(OsStr::new("edit.txt"))
            .unwrap();
        // The other file exists while the first does, so it can't share its inode.
        fs::write(root.path().join("other.txt"), "other").unwrap();
        fs::rename(root.path().join("other.txt"), &path).unwrap();

        let result = editable_as_seen(root.path(), "edit.txt", &stat);
        assert!(
            matches!(result, Err(WriteError::Conflict(_))),
            "{:?}",
            result.map(|_| ())
        );
    }

    #[cfg(unix)]
    #[test]
    fn check_editable_reads_the_file_it_opened() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("edit.txt"), "text").unwrap();
        let dir = Folder::at(root.path()).unwrap();
        let stat = dir.lstat(OsStr::new("edit.txt")).unwrap();

        let editable = check_editable(&dir, OsStr::new("edit.txt"), &stat, None).unwrap();

        assert_eq!(editable.meta.len(), 4);
        assert!(editable.permissions.is_some());
    }

    /// A write context over `dir` with the usual policy, for the race tests.
    #[cfg(unix)]
    fn race_ctx(dir: &Path) -> Ctx {
        use crate::access::Ops;
        Ctx {
            root: Arc::new(Root::new(dir).unwrap()),
            target_locks: Arc::default(),
            partials: Arc::default(),
            body_idle_timeout: crate::server::BODY_IDLE_TIMEOUT,
            access: Arc::new(Access::from_flags(Ops::WRITE, &[], false)),
            caller: Caller::Anonymous,
            names: Arc::new(NameFilter::new(true, &[]).unwrap()),
            show_dir: true,
            follow_external: false,
            mimetypes: None,
            upload_mode: None,
            sibling_exts: Vec::new(),
            webdav: false,
        }
    }

    /// Runs `swap` when the next folder is opened for a write, which is after the path was
    /// resolved and checked.
    #[cfg(unix)]
    fn before_open(swap: impl FnOnce() + 'static) {
        folder::BEFORE_OPEN.set(Some(Box::new(move |_| swap())));
    }

    /// `root/sub` replaced by a link to a folder outside, which holds a `file`.
    #[cfg(unix)]
    fn swap_for_link(root: &Path, outside: &Path) -> impl FnOnce() + 'static {
        let (sub, outside) = (root.join("sub"), outside.to_path_buf());
        move || {
            fs::remove_dir_all(&sub).unwrap();
            std::os::unix::fs::symlink(&outside, &sub).unwrap();
        }
    }

    /// `root/sub` moved to `root/old` and an empty folder put at its path.
    #[cfg(unix)]
    fn swap_for_new_folder(root: &Path) -> impl FnOnce() + 'static {
        let (sub, old) = (root.join("sub"), root.join("old"));
        move || {
            fs::rename(&sub, &old).unwrap();
            fs::create_dir(&sub).unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn mkdir_refuses_a_parent_swapped_for_a_link() {
        let (dir, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let ctx = race_ctx(dir.path());
        let root = ctx.root.canon.clone();
        fs::create_dir(root.join("sub")).unwrap();
        before_open(swap_for_link(&root, outside.path()));

        let result = mkdir(&ctx, "/sub", "made");

        assert!(
            matches!(result, Err(WriteError::Conflict(folder::PATH_CHANGED))),
            "{result:?}"
        );
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn mkdir_acts_in_the_folder_now_at_the_path() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = race_ctx(dir.path());
        let root = ctx.root.canon.clone();
        fs::create_dir(root.join("sub")).unwrap();
        fs::write(root.join("sub/kept.txt"), "kept").unwrap();
        before_open(swap_for_new_folder(&root));

        mkdir(&ctx, "/sub", "made").unwrap();

        assert!(root.join("sub/made").is_dir());
        assert!(!root.join("old/made").exists());
        assert_eq!(
            fs::read_to_string(root.join("old/kept.txt")).unwrap(),
            "kept"
        );
    }

    /// What `prepare_upload` refused with when a folder it was about to use was swapped for a link
    /// to `outside`: a conflict, and nothing made or written there.
    #[cfg(unix)]
    fn assert_path_changed<T: std::fmt::Debug>(result: &WriteResult<T>, outside: &Path) {
        assert!(
            matches!(result, Err(WriteError::Conflict(folder::PATH_CHANGED))),
            "{result:?}"
        );
        assert_eq!(fs::read_dir(outside).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn upload_refuses_a_folder_swapped_for_a_link_before_it_is_opened() {
        let (dir, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let ctx = race_ctx(dir.path());
        let root = ctx.root.canon.clone();
        fs::create_dir(root.join("sub")).unwrap();
        before_open(swap_for_link(&root, outside.path()));

        let result = prepare_upload(
            &ctx,
            "/sub",
            "file.txt",
            OnConflict::Fail,
            Preconditions::default(),
        );

        assert_path_changed(&result, outside.path());
    }

    #[cfg(unix)]
    #[test]
    fn upload_creates_no_folder_through_a_link_swapped_in_after_the_check() {
        let (dir, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let ctx = race_ctx(dir.path());
        let root = ctx.root.canon.clone();
        fs::create_dir(root.join("sub")).unwrap();
        before_open(swap_for_link(&root, outside.path()));

        let result = prepare_upload(
            &ctx,
            "/",
            "sub/new/file.txt",
            OnConflict::Fail,
            Preconditions::default(),
        );

        assert_path_changed(&result, outside.path());
    }

    #[cfg(unix)]
    #[test]
    fn edit_refuses_a_folder_swapped_for_a_link_to_a_same_named_file() {
        let (dir, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let ctx = race_ctx(dir.path());
        let root = ctx.root.canon.clone();
        fs::create_dir(root.join("sub")).unwrap();
        fs::write(root.join("sub/file.txt"), "inside").unwrap();
        // Swapped for a folder that has the file too, so only the link check can refuse.
        let outside_file = outside.path().join("file.txt");
        fs::write(&outside_file, "outside").unwrap();
        before_open(swap_for_link(&root, outside.path()));

        let result = prepare_edit(
            &ctx,
            "/sub",
            "file.txt",
            OnConflict::Overwrite,
            Preconditions::default(),
        );

        assert!(
            matches!(result, Err(WriteError::Conflict(folder::PATH_CHANGED))),
            "{result:?}"
        );
        assert_eq!(fs::read_to_string(&outside_file).unwrap(), "outside");
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 1);
    }

    /// Prepares `file.txt` in `/sub` (the file exists there first for an edit), opens and fills
    /// its part file, then moves the folder aside and plants a link to `outside` (which holds a
    /// `file.txt` of its own) at its path. Returns the prepared target.
    #[cfg(unix)]
    fn upload_with_swapped_folder(
        ctx: &Ctx,
        outside: &Path,
        on_conflict: OnConflict,
        edit: bool,
    ) -> (UploadTarget, fs::File) {
        use std::io::Write;

        let root = ctx.root.canon.clone();
        fs::create_dir(root.join("sub")).unwrap();
        fs::write(outside.join("file.txt"), "outside").unwrap();
        let up = if edit {
            fs::write(root.join("sub/file.txt"), "inside").unwrap();
            prepare_edit(
                ctx,
                "/sub",
                "file.txt",
                on_conflict,
                Preconditions::default(),
            )
        } else {
            prepare_upload(
                ctx,
                "/sub",
                "file.txt",
                on_conflict,
                Preconditions::default(),
            )
        }
        .unwrap();
        let mut part = open_part(ctx, &up, false).unwrap();
        part.write_all(b"new").unwrap();
        fs::rename(root.join("sub"), root.join("old")).unwrap();
        std::os::unix::fs::symlink(outside, root.join("sub")).unwrap();
        (up, part)
    }

    /// The outside folder is as it was: only its own `file.txt`, unchanged.
    #[cfg(unix)]
    fn assert_outside_untouched(outside: &Path) {
        assert_eq!(fs::read_dir(outside).unwrap().count(), 1);
        assert_eq!(
            fs::read_to_string(outside.join("file.txt")).unwrap(),
            "outside"
        );
    }

    #[cfg(unix)]
    #[test]
    fn open_part_refuses_a_folder_swapped_for_a_link() {
        let (dir, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let ctx = race_ctx(dir.path());
        let root = ctx.root.canon.clone();
        fs::create_dir(root.join("sub")).unwrap();
        let up = prepare_upload(
            &ctx,
            "/sub",
            "file.txt",
            OnConflict::Fail,
            Preconditions::default(),
        )
        .unwrap();
        swap_for_link(&root, outside.path())();

        let result = open_part(&ctx, &up, false);

        assert!(
            matches!(result, Err(WriteError::Conflict(folder::PATH_CHANGED))),
            "{result:?}"
        );
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn open_part_makes_a_private_part_file_0600() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let ctx = race_ctx(dir.path());
        let up = prepare_upload(
            &ctx,
            "/",
            "file.txt",
            OnConflict::Fail,
            Preconditions::default(),
        )
        .unwrap();

        let private = open_part(&ctx, &up, true).unwrap();
        assert_eq!(
            private.metadata().unwrap().permissions().mode() & 0o777,
            0o600
        );
        // The part file is `create_new`: a second one with the same name is refused.
        assert!(open_part(&ctx, &up, false).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn finish_upload_places_nothing_through_a_swapped_folder() {
        for (on_conflict, edit) in [
            (OnConflict::Fail, false),
            (OnConflict::Overwrite, false),
            (OnConflict::Rename, false),
            (OnConflict::Overwrite, true),
        ] {
            let (dir, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
            let ctx = race_ctx(dir.path());
            let root = ctx.root.canon.clone();
            let (up, part) = upload_with_swapped_folder(&ctx, outside.path(), on_conflict, edit);

            let result = finish_upload(&ctx, &up, part);

            // A name-based policy check may refuse first, so no exact status is asserted.
            assert!(result.is_err(), "{on_conflict:?} edit={edit}: {result:?}");
            assert_outside_untouched(outside.path());
            // The moved folder keeps the part (the guard removes it) and gets nothing placed.
            if edit {
                let kept = fs::read_to_string(root.join("old/file.txt")).unwrap();
                assert_eq!(kept, "inside");
            } else {
                assert!(!root.join("old/file.txt").exists(), "{on_conflict:?}");
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn finish_upload_refuses_a_swapped_folder_with_a_conflict_without_a_policy_catch() {
        // The link is planted after the policy pass inside `finish_upload`: the first open of the
        // placement sees a link where the folder was.
        let (dir, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let ctx = race_ctx(dir.path());
        let root = ctx.root.canon.clone();
        fs::create_dir(root.join("sub")).unwrap();
        fs::write(outside.path().join("file.txt"), "outside").unwrap();
        let up = prepare_upload(
            &ctx,
            "/sub",
            "file.txt",
            OnConflict::Overwrite,
            Preconditions::default(),
        )
        .unwrap();
        let part = open_part(&ctx, &up, false).unwrap();
        folder::BEFORE_OPEN.set(Some(Box::new({
            let (root, outside) = (root.clone(), outside.path().to_path_buf());
            move |_| {
                fs::rename(root.join("sub"), root.join("old")).unwrap();
                std::os::unix::fs::symlink(&outside, root.join("sub")).unwrap();
            }
        })));

        let result = finish_upload(&ctx, &up, part);

        assert!(
            matches!(result, Err(WriteError::Conflict(folder::PATH_CHANGED))),
            "{result:?}"
        );
        assert_outside_untouched(outside.path());
        assert!(!root.join("old/file.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn dropping_a_part_guard_after_a_swap_removes_nothing_outside() {
        let (dir, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let ctx = race_ctx(dir.path());
        let root = ctx.root.canon.clone();
        let (up, part) = upload_with_swapped_folder(&ctx, outside.path(), OnConflict::Fail, false);
        // A file of the part's name outside, which a path-based removal would hit.
        let same_name = outside.path().join(up.part.file_name().unwrap());
        fs::write(&same_name, "keep").unwrap();
        let guard = PartGuard::new(&ctx, &up);
        drop(part);

        drop(guard);

        assert_eq!(fs::read_to_string(&same_name).unwrap(), "keep");
        // The part stays in the folder that was moved: hidden, for the next startup scan.
        assert!(root.join("old").join(up.part.file_name().unwrap()).exists());
    }

    #[cfg(unix)]
    #[test]
    fn dropping_a_part_guard_removes_the_part_file() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = race_ctx(dir.path());
        let up = prepare_upload(
            &ctx,
            "/",
            "file.txt",
            OnConflict::Fail,
            Preconditions::default(),
        )
        .unwrap();
        let part = open_part(&ctx, &up, false).unwrap();
        let guard = PartGuard::new(&ctx, &up);
        assert!(up.part.exists());
        drop(part);

        drop(guard);

        assert!(!up.part.exists());
    }

    #[cfg(unix)]
    #[test]
    fn upload_accepts_a_folder_another_upload_made_first() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = race_ctx(dir.path());
        let root = ctx.root.canon.clone();
        let made = root.join("a/b");
        folder::BEFORE_OPEN.set(Some(Box::new(move |_| fs::create_dir_all(made).unwrap())));

        let up = prepare_upload(
            &ctx,
            "/",
            "a/b/file.txt",
            OnConflict::Fail,
            Preconditions::default(),
        )
        .unwrap();

        assert!(root.join("a/b").is_dir());
        assert_eq!(up.target, root.join("a/b/file.txt"));
        assert_eq!(up.dir_rel, "/a/b/");
    }

    #[cfg(unix)]
    #[test]
    fn upload_fails_closed_when_a_folder_it_expected_vanished() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = race_ctx(dir.path());
        let root = ctx.root.canon.clone();
        fs::create_dir(root.join("sub")).unwrap();
        let sub = root.join("sub");
        folder::BEFORE_OPEN.set(Some(Box::new(move |_| fs::remove_dir(sub).unwrap())));

        let result = prepare_upload(
            &ctx,
            "/",
            "sub/new/file.txt",
            OnConflict::Fail,
            Preconditions::default(),
        );

        assert!(result.is_err(), "{result:?}");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn upload_into_an_existing_folder_looks_at_the_target_through_the_handle() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = race_ctx(dir.path());
        let root = ctx.root.canon.clone();
        fs::create_dir(root.join("sub")).unwrap();
        fs::write(root.join("sub/file.txt"), "kept").unwrap();

        let result = prepare_upload(
            &ctx,
            "/sub",
            "file.txt",
            OnConflict::Fail,
            Preconditions::default(),
        );

        assert!(
            matches!(result, Err(WriteError::Conflict(FILE_EXISTS))),
            "{result:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn rename_refuses_a_parent_swapped_for_a_link() {
        let (dir, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let ctx = race_ctx(dir.path());
        let root = ctx.root.canon.clone();
        fs::create_dir(root.join("sub")).unwrap();
        fs::write(root.join("sub/file"), "inside").unwrap();
        fs::write(outside.path().join("file"), "outside").unwrap();
        before_open(swap_for_link(&root, outside.path()));

        let result = rename(&ctx, "/sub/file", "renamed");

        assert!(
            matches!(result, Err(WriteError::Conflict(folder::PATH_CHANGED))),
            "{result:?}"
        );
        assert_eq!(
            fs::read_to_string(outside.path().join("file")).unwrap(),
            "outside"
        );
        assert!(!outside.path().join("renamed").exists());
    }

    #[cfg(unix)]
    #[test]
    fn delete_refuses_a_parent_swapped_for_a_link() {
        let (dir, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let ctx = race_ctx(dir.path());
        let root = ctx.root.canon.clone();
        fs::create_dir(root.join("sub")).unwrap();
        fs::write(root.join("sub/file"), "inside").unwrap();
        fs::write(outside.path().join("file"), "outside").unwrap();
        before_open(swap_for_link(&root, outside.path()));

        let result = delete(&ctx, "/sub/file", false);

        assert!(
            matches!(result, Err(WriteError::Conflict(folder::PATH_CHANGED))),
            "{result:?}"
        );
        assert_eq!(
            fs::read_to_string(outside.path().join("file")).unwrap(),
            "outside"
        );
    }

    #[cfg(unix)]
    #[test]
    fn delete_removes_from_the_folder_now_at_the_path_only() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = race_ctx(dir.path());
        let root = ctx.root.canon.clone();
        fs::create_dir_all(root.join("sub/tree")).unwrap();
        fs::write(root.join("sub/tree/file"), "old").unwrap();
        before_open(swap_for_new_folder(&root));

        // The folder at `/sub` is now a new, empty one: the tree went with the old folder.
        let result = delete(&ctx, "/sub/tree", true);

        assert!(
            matches!(result, Err(WriteError::Path(PathError::NotFound))),
            "{result:?}"
        );
        assert_eq!(
            fs::read_to_string(root.join("old/tree/file")).unwrap(),
            "old"
        );
    }

    #[cfg(unix)]
    #[test]
    fn rename_reports_not_found_when_the_folder_was_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = race_ctx(dir.path());
        let root = ctx.root.canon.clone();
        fs::create_dir(root.join("sub")).unwrap();
        fs::write(root.join("sub/file"), "inside").unwrap();
        before_open(swap_for_new_folder(&root));

        let result = rename(&ctx, "/sub/file", "renamed");

        assert!(
            matches!(result, Err(WriteError::Path(PathError::NotFound))),
            "{result:?}"
        );
        assert_eq!(fs::read_to_string(root.join("old/file")).unwrap(), "inside");
        assert!(!root.join("old/renamed").exists());
        assert!(!root.join("sub/renamed").exists());
    }

    #[test]
    fn target_locks_drop_unused_entries() {
        let locks = TargetLocks::default();
        let target = Path::new("target");
        let other = Path::new("other");
        locks.with_lock(target, || {
            let result: Result<(), ()> = locks.with_lock(other, || {
                assert_eq!(locks.0.lock().unwrap().len(), 2);
                Err(())
            });
            assert_eq!(result, Err(()));
            assert_eq!(locks.0.lock().unwrap().len(), 1);
        });
        assert!(locks.0.lock().unwrap().is_empty());
    }

    /// A folder is judged by what it is on disk, not by how its path is spelled.
    #[test]
    fn pinned_folders_are_found_by_identity() {
        use crate::access::Ops;
        let dir = tempfile::tempdir().unwrap();
        let root = Root::new(dir.path()).unwrap();
        fs::create_dir_all(root.canon.join("a/b")).unwrap();
        fs::create_dir_all(root.canon.join("a/other")).unwrap();
        fs::create_dir(root.canon.join("plain")).unwrap();
        let access = Access::from_flags(
            Ops::NONE,
            &[(PathBuf::from("a/b"), Ops::of(Op::Upload))],
            false,
        );
        let pinned = |p: &str| {
            let path = root.canon.join(p);
            fs::metadata(&path)
                .is_ok_and(|m| is_rule_folder_or_ancestor(&root, &access, &path, &Stat::from(&m)))
        };
        assert!(pinned("a/b"));
        assert!(pinned("a"));
        assert!(pinned("plain/../a/b"));
        assert!(pinned("./a/./b"));
        assert!(pinned("plain/../a"));
        assert!(!pinned("a/other"));
        assert!(!pinned("plain"));
        assert!(!pinned("a/b/missing"));
        assert!(!pinned("nope"));
    }

    #[test]
    fn numbered_names() {
        for (name, n, want) in [
            ("photo.jpg", 1, "photo (1).jpg"),
            ("a.tar.gz", 1, "a.tar (1).gz"),
            (".env", 1, ".env (1)"),
            ("Makefile", 1, "Makefile (1)"),
            ("foo.", 1, "foo (1)."),
            ("photo.jpg", 12, "photo (12).jpg"),
            (".env.local", 2, ".env (2).local"),
        ] {
            assert_eq!(numbered_name(name, n), want, "{name} {n}");
        }
    }

    fn part(dir: &Path, body: &str) -> PathBuf {
        let p = dir.join(".serv-upload-test.part");
        fs::write(&p, body).unwrap();
        p
    }

    #[test]
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    fn rename_placement_preserves_a_late_destination() {
        let dir = tempfile::tempdir().unwrap();
        let parent = fs::canonicalize(dir.path()).unwrap();
        let from = parent.join("from");
        let to = parent.join("to");
        fs::write(&from, "source").unwrap();
        assert_eq!(
            fs::symlink_metadata(&to).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        fs::write(&to, "destination").unwrap();

        let result = rename_no_replace_platform(&from, &to);
        assert_eq!(fs::read_to_string(&to).unwrap(), "destination");
        assert_eq!(fs::read_to_string(&from).unwrap(), "source");
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    }

    #[test]
    fn rename_no_replace_refuses_an_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("from");
        let to = dir.path().join("to");
        fs::write(&from, "source").unwrap();
        fs::write(&to, "destination").unwrap();

        #[cfg(any(target_os = "linux", target_os = "macos"))]
        assert_eq!(
            rename_no_replace_platform(&from, &to).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert!(!rename_no_replace(&from, &to).unwrap());
        assert_eq!(fs::read_to_string(&from).unwrap(), "source");
        assert_eq!(fs::read_to_string(&to).unwrap(), "destination");
    }

    #[test]
    fn rename_no_replace_refuses_an_existing_folder() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("from");
        let to = dir.path().join("to");
        fs::create_dir(&from).unwrap();
        fs::create_dir(&to).unwrap();
        fs::write(from.join("file"), "source").unwrap();

        assert!(!rename_no_replace(&from, &to).unwrap());
        assert_eq!(fs::read_to_string(from.join("file")).unwrap(), "source");
        assert_eq!(fs::read_dir(&to).unwrap().count(), 0);
    }

    #[test]
    fn rename_no_replace_places_on_a_free_name() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("from");
        let to = dir.path().join("to");
        fs::write(&from, "source").unwrap();

        assert!(rename_no_replace(&from, &to).unwrap());
        assert!(!from.exists());
        assert_eq!(fs::read_to_string(&to).unwrap(), "source");
    }

    #[test]
    fn reserve_then_rename_places_on_a_free_name() {
        let dir = tempfile::tempdir().unwrap();
        let part = part(dir.path(), "new");
        let target = dir.path().join("f.txt");
        assert!(reserve_then_rename(&part, &target).unwrap());
        assert_eq!(fs::read_to_string(&target).unwrap(), "new");
        assert!(!part.exists());
    }

    #[test]
    fn reserve_then_rename_leaves_a_taken_name_alone() {
        let dir = tempfile::tempdir().unwrap();
        let part = part(dir.path(), "new");
        let target = dir.path().join("f.txt");
        fs::write(&target, "old").unwrap();
        assert!(!reserve_then_rename(&part, &target).unwrap());
        assert_eq!(fs::read_to_string(&target).unwrap(), "old");
        assert_eq!(fs::read_to_string(&part).unwrap(), "new");
    }

    #[test]
    fn place_no_replace_with_a_missing_part_leaves_the_folder_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join(".serv-upload-gone.part");
        let target = dir.path().join("f.txt");
        let err = place_no_replace(&part, &target).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        assert!(!target.exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);

        // A taken name is also left alone.
        fs::write(&target, "old").unwrap();
        assert!(place_no_replace(&part, &target).is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), "old");
    }

    #[test]
    fn place_numbered_uses_the_first_free_number() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("f.txt"), "0").unwrap();
        fs::write(dir.path().join("f (2).txt"), "2").unwrap();
        let part = part(dir.path(), "new");
        let name = place_numbered(
            &TargetLocks::default(),
            &Folder::at(dir.path()).unwrap(),
            part.file_name().unwrap(),
            "f.txt",
            2,
            |_| false,
        )
        .unwrap();
        assert_eq!(name, "f (1).txt");
        assert_eq!(
            fs::read_to_string(dir.path().join("f (1).txt")).unwrap(),
            "new"
        );
        assert_eq!(fs::read_to_string(dir.path().join("f.txt")).unwrap(), "0");
        assert!(!part.exists());
    }

    #[test]
    fn place_numbered_keeps_a_free_name() {
        let dir = tempfile::tempdir().unwrap();
        let part = part(dir.path(), "new");
        let name = place_numbered(
            &TargetLocks::default(),
            &Folder::at(dir.path()).unwrap(),
            part.file_name().unwrap(),
            "f.txt",
            2,
            |_| false,
        )
        .unwrap();
        assert_eq!(name, "f.txt");
    }

    #[test]
    fn place_numbered_gives_up_after_max() {
        let dir = tempfile::tempdir().unwrap();
        for n in ["f.txt", "f (1).txt", "f (2).txt"] {
            fs::write(dir.path().join(n), n).unwrap();
        }
        let part = part(dir.path(), "new");
        let err = place_numbered(
            &TargetLocks::default(),
            &Folder::at(dir.path()).unwrap(),
            part.file_name().unwrap(),
            "f.txt",
            2,
            |_| false,
        )
        .unwrap_err();
        assert!(matches!(
            err,
            WriteError::Conflict("too many copies of that name")
        ));
        assert!(part.exists());
    }

    #[test]
    fn place_numbered_steps_around_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("d")).unwrap();
        let part = part(dir.path(), "new");
        let name = place_numbered(
            &TargetLocks::default(),
            &Folder::at(dir.path()).unwrap(),
            part.file_name().unwrap(),
            "d",
            2,
            |_| false,
        )
        .unwrap();
        assert_eq!(name, "d (1)");
        assert!(dir.path().join("d").is_dir());
        assert_eq!(fs::read_to_string(dir.path().join("d (1)")).unwrap(), "new");
    }

    #[test]
    fn place_numbered_rejects_an_overlong_numbered_name() {
        let dir = tempfile::tempdir().unwrap();
        let name = format!("{}.txt", "x".repeat(251));
        fs::write(dir.path().join(&name), "old").unwrap();
        let part = part(dir.path(), "new");
        let err = place_numbered(
            &TargetLocks::default(),
            &Folder::at(dir.path()).unwrap(),
            part.file_name().unwrap(),
            &name,
            2,
            |_| false,
        )
        .unwrap_err();
        assert!(matches!(
            err,
            WriteError::BadRequest("the numbered name is too long")
        ));
    }

    fn upload_ctx(root: &Path) -> Ctx {
        Ctx {
            root: Arc::new(Root::new(root).unwrap()),
            target_locks: Arc::default(),
            partials: Arc::default(),
            body_idle_timeout: crate::server::BODY_IDLE_TIMEOUT,
            access: Arc::new(Access::from_flags(crate::access::Ops::NONE, &[], false)),
            caller: Caller::Anonymous,
            names: Arc::new(NameFilter::default()),
            show_dir: true,
            follow_external: false,
            mimetypes: None,
            upload_mode: None,
            sibling_exts: Vec::new(),
            webdav: false,
        }
    }

    /// Runs `finish_upload` for a file called `name` in `dir`, with `body` as the new bytes.
    fn finish(ctx: &Ctx, dir: &Path, name: &str, body: &str, on_conflict: OnConflict) -> Placed {
        let part_path = part(dir, body);
        let up = UploadTarget {
            dir_rel: "/".into(),
            file_name: name.into(),
            target: dir.join(name),
            part: part_path.clone(),
            on_conflict,
            preconditions: Preconditions::default(),
            can_read: true,
            edit_target: None,
            permissions: None,
            owner: None,
            replaces_empty: None,
        };
        finish_upload(ctx, &up, fs::File::open(&part_path).unwrap()).unwrap()
    }

    /// A context for `prepare_dav_put`: the caller holds `ops` everywhere in `root`.
    fn dav_ctx(root: &Path, ops: crate::access::Ops) -> Ctx {
        let mut ctx = upload_ctx(root);
        ctx.access = Arc::new(Access::from_flags(ops, &[], false));
        ctx
    }

    fn put(
        ctx: &Ctx,
        name: &str,
        on_conflict: OnConflict,
        own_lock: bool,
    ) -> WriteResult<(Op, UploadTarget)> {
        prepare_dav_put(
            ctx,
            "/",
            name,
            on_conflict,
            Preconditions::default(),
            own_lock,
        )
    }

    #[test]
    fn dav_put_prefers_upload_when_it_is_allowed() {
        use crate::access::Ops;
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("old.txt"), "old").unwrap();
        let ctx = dav_ctx(
            dir.path(),
            Ops::READ.with(Op::Upload).with(Op::Delete).with(Op::Edit),
        );
        let (op, up) = put(&ctx, "new.txt", OnConflict::Overwrite, false).unwrap();
        assert_eq!(op, Op::Upload);
        assert_eq!(up.file_name, "new.txt");
        let (op, _) = put(&ctx, "old.txt", OnConflict::Overwrite, false).unwrap();
        assert_eq!(op, Op::Upload, "upload + delete replaces as an upload");
    }

    #[test]
    fn dav_put_upload_without_delete_falls_back_to_edit() {
        use crate::access::Ops;
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("old.txt"), "old").unwrap();
        fs::write(dir.path().join("bin.dat"), [0xff, 0xfe, 0x00]).unwrap();
        // Upload + edit, no delete: a new file is an upload, a replacement is an edit.
        let ctx = dav_ctx(dir.path(), Ops::READ.with(Op::Upload).with(Op::Edit));
        assert_eq!(
            put(&ctx, "new.txt", OnConflict::Overwrite, false)
                .unwrap()
                .0,
            Op::Upload
        );
        assert_eq!(
            put(&ctx, "old.txt", OnConflict::Overwrite, false)
                .unwrap()
                .0,
            Op::Edit
        );
        // The edit's own checks stand: a binary file can't be saved over.
        assert!(matches!(
            put(&ctx, "bin.dat", OnConflict::Overwrite, false),
            Err(WriteError::Conflict("the file isn't UTF-8 text"))
        ));
        // Upload without delete or edit: the plain 409.
        let ctx = dav_ctx(dir.path(), Ops::READ.with(Op::Upload));
        assert!(matches!(
            put(&ctx, "old.txt", OnConflict::Overwrite, false),
            Err(WriteError::Conflict(FILE_EXISTS))
        ));
        // `Fail` is never an edit of an existing file either.
        let ctx = dav_ctx(dir.path(), Ops::READ.with(Op::Upload).with(Op::Edit));
        assert!(matches!(
            put(&ctx, "old.txt", OnConflict::Fail, false),
            Err(WriteError::Conflict(FILE_EXISTS))
        ));
    }

    #[test]
    fn dav_put_edit_only() {
        use crate::access::Ops;
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("old.txt"), "old").unwrap();
        let ctx = dav_ctx(dir.path(), Ops::READ.with(Op::Edit));
        let (op, up) = put(&ctx, "old.txt", OnConflict::Overwrite, false).unwrap();
        assert_eq!(op, Op::Edit);
        assert_eq!(up.on_conflict, OnConflict::Overwrite);
        // An edit may create a text file too.
        assert_eq!(
            put(&ctx, "fresh.txt", OnConflict::Overwrite, false)
                .unwrap()
                .0,
            Op::Edit
        );
        // `Rename` is never an edit.
        assert!(matches!(
            put(&ctx, "old.txt", OnConflict::Rename, false),
            Err(WriteError::Denied { op: Op::Upload, .. })
        ));
        // A name with a folder in it is never an edit.
        assert!(matches!(
            put(&ctx, "sub/x.txt", OnConflict::Overwrite, false),
            Err(WriteError::Denied { op: Op::Upload, .. })
        ));
    }

    #[test]
    fn dav_put_with_neither_is_the_uploads_refusal() {
        use crate::access::Ops;
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("old.txt"), "old").unwrap();
        let ctx = dav_ctx(dir.path(), Ops::READ.with(Op::Mkdir).with(Op::Rename));
        for name in ["old.txt", "new.txt"] {
            assert!(
                matches!(
                    put(&ctx, name, OnConflict::Overwrite, false),
                    Err(WriteError::Denied { op: Op::Upload, .. })
                ),
                "{name}"
            );
        }
    }

    #[test]
    fn dav_put_under_the_callers_own_lock_replaces_an_empty_file_with_upload_alone() {
        use crate::access::Ops;
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("empty.txt"), "").unwrap();
        fs::write(dir.path().join("full.txt"), "x").unwrap();
        fs::create_dir(dir.path().join("folder")).unwrap();
        let ctx = dav_ctx(dir.path(), Ops::READ.with(Op::Upload));
        // Without the lock, an upload-only caller can't replace even an empty file.
        assert!(matches!(
            put(&ctx, "empty.txt", OnConflict::Overwrite, false),
            Err(WriteError::Conflict(FILE_EXISTS))
        ));
        let (op, up) = put(&ctx, "empty.txt", OnConflict::Overwrite, true).unwrap();
        assert_eq!((op, up.on_conflict), (Op::Upload, OnConflict::Overwrite));
        // A file with content, or a folder, is not covered.
        assert!(matches!(
            put(&ctx, "full.txt", OnConflict::Overwrite, true),
            Err(WriteError::Conflict(FILE_EXISTS))
        ));
        assert!(matches!(
            put(&ctx, "folder", OnConflict::Overwrite, true),
            Err(WriteError::Conflict("a folder has that name"))
        ));
        // A missing name needs nothing from the lock.
        assert_eq!(
            put(&ctx, "new.txt", OnConflict::Overwrite, true).unwrap().0,
            Op::Upload
        );
    }

    #[test]
    fn the_empty_file_exception_is_checked_again_just_before_the_move() {
        use crate::access::Ops;
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("empty.txt"), "").unwrap();
        let ctx = dav_ctx(dir.path(), Ops::READ.with(Op::Upload));
        let (_, up) = put(&ctx, "empty.txt", OnConflict::Overwrite, true).unwrap();
        assert!(up.replaces_empty.is_some());
        // Someone else saves content into the file between the check and the move.
        fs::write(dir.path().join("empty.txt"), "theirs").unwrap();
        fs::write(&up.part, "mine").unwrap();
        let err = finish_upload(&ctx, &up, fs::File::open(&up.part).unwrap()).unwrap_err();
        assert!(matches!(err, WriteError::Conflict(FILE_EXISTS)), "{err:?}");
        assert_eq!(
            fs::read_to_string(dir.path().join("empty.txt")).unwrap(),
            "theirs"
        );
        // Swapped for another empty file: not the one that was seen either.
        fs::write(dir.path().join("empty.txt"), "").unwrap();
        let (_, up) = put(&ctx, "empty.txt", OnConflict::Overwrite, true).unwrap();
        // Made before the old file goes, so the inode number can't be reused.
        fs::write(dir.path().join("other"), "").unwrap();
        fs::remove_file(dir.path().join("empty.txt")).unwrap();
        fs::rename(dir.path().join("other"), dir.path().join("empty.txt")).unwrap();
        fs::write(&up.part, "mine").unwrap();
        #[cfg(unix)]
        {
            let err = finish_upload(&ctx, &up, fs::File::open(&up.part).unwrap()).unwrap_err();
            assert!(matches!(err, WriteError::Conflict(FILE_EXISTS)), "{err:?}");
        }
        // Untouched, it is replaced as before.
        fs::write(dir.path().join("empty.txt"), "").unwrap();
        let (_, up) = put(&ctx, "empty.txt", OnConflict::Overwrite, true).unwrap();
        fs::write(&up.part, "mine").unwrap();
        let placed = finish_upload(&ctx, &up, fs::File::open(&up.part).unwrap()).unwrap();
        assert!(placed.replaced);
        assert_eq!(
            fs::read_to_string(dir.path().join("empty.txt")).unwrap(),
            "mine"
        );
    }

    #[cfg(unix)]
    #[test]
    fn dav_put_under_a_lock_never_replaces_a_symlink_to_an_empty_file() {
        use crate::access::Ops;
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("empty.txt"), "").unwrap();
        std::os::unix::fs::symlink("empty.txt", dir.path().join("link.txt")).unwrap();
        let ctx = dav_ctx(dir.path(), Ops::READ.with(Op::Upload));
        assert!(matches!(
            put(&ctx, "link.txt", OnConflict::Overwrite, true),
            Err(WriteError::Conflict(FILE_EXISTS))
        ));
    }

    #[test]
    fn dav_put_precondition_failures_stay_precondition_failures() {
        use crate::access::Ops;
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("old.txt"), "old").unwrap();
        let ctx = dav_ctx(dir.path(), Ops::READ.with(Op::Upload).with(Op::Delete));
        let pre = Preconditions {
            if_match: Some("\"nope\"".into()),
            ..Preconditions::default()
        };
        assert!(matches!(
            prepare_dav_put(&ctx, "/", "old.txt", OnConflict::Overwrite, pre, false),
            Err(WriteError::Precondition)
        ));
    }

    #[test]
    fn placed_overwrite_on_a_free_name_is_not_a_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = upload_ctx(dir.path());
        let placed = finish(&ctx, &ctx.root.canon, "f.txt", "new", OnConflict::Overwrite);
        assert!(!placed.replaced);
        assert_eq!(placed.entry.name, "f.txt");
        assert_eq!(fs::read_to_string(dir.path().join("f.txt")).unwrap(), "new");
    }

    #[test]
    fn placed_overwrite_on_a_taken_name_is_a_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = upload_ctx(dir.path());
        fs::write(dir.path().join("f.txt"), "old").unwrap();
        let placed = finish(
            &ctx,
            &ctx.root.canon,
            "f.txt",
            "newer",
            OnConflict::Overwrite,
        );
        assert!(placed.replaced);
        assert_eq!(
            fs::read_to_string(dir.path().join("f.txt")).unwrap(),
            "newer"
        );
    }

    #[test]
    fn placed_fail_and_rename_never_report_a_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = upload_ctx(dir.path());
        let fail = finish(&ctx, &ctx.root.canon, "f.txt", "one", OnConflict::Fail);
        assert!(!fail.replaced);
        // The name is taken now, so `Rename` numbers the copy and leaves `f.txt` alone.
        let renamed = finish(&ctx, &ctx.root.canon, "f.txt", "two", OnConflict::Rename);
        assert!(!renamed.replaced);
        assert_eq!(renamed.entry.name, "f (1).txt");
        assert_eq!(fs::read_to_string(dir.path().join("f.txt")).unwrap(), "one");
    }

    #[test]
    fn placed_etag_is_the_one_a_get_sends() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = upload_ctx(dir.path());
        for on_conflict in [OnConflict::Overwrite, OnConflict::Fail, OnConflict::Rename] {
            let name = format!("{on_conflict:?}.txt");
            let placed = finish(&ctx, &ctx.root.canon, &name, "etag body", on_conflict);
            let meta = fs::metadata(dir.path().join(&placed.entry.name)).unwrap();
            assert_eq!(
                placed.etag,
                crate::files::etag(meta.len(), meta.modified().unwrap()),
                "{on_conflict:?}"
            );
        }
    }

    /// `finish_upload` with preconditions, for a file called `name` that may already exist.
    fn finish_if(
        ctx: &Ctx,
        name: &str,
        on_conflict: OnConflict,
        preconditions: Preconditions,
    ) -> WriteResult<Placed> {
        let dir = &ctx.root.canon;
        let part_path = part(dir, "new");
        let up = UploadTarget {
            dir_rel: "/".into(),
            file_name: name.into(),
            target: dir.join(name),
            part: part_path.clone(),
            on_conflict,
            preconditions,
            can_read: true,
            edit_target: None,
            permissions: None,
            owner: None,
            replaces_empty: None,
        };
        finish_upload(ctx, &up, fs::File::open(&part_path).unwrap())
    }

    #[test]
    fn finish_upload_star_loses_a_race_for_the_name_for_any_on_conflict() {
        for on_conflict in [OnConflict::Overwrite, OnConflict::Fail, OnConflict::Rename] {
            let dir = tempfile::tempdir().unwrap();
            let ctx = upload_ctx(dir.path());
            // The name was free when the request was checked, and taken since.
            fs::write(dir.path().join("f.txt"), "theirs").unwrap();
            let star = Preconditions {
                if_none_match: Some("*".into()),
                ..Default::default()
            };
            let err = finish_if(&ctx, "f.txt", on_conflict, star).unwrap_err();
            assert!(matches!(err, WriteError::Precondition), "{on_conflict:?}");
            assert_eq!(
                fs::read_to_string(dir.path().join("f.txt")).unwrap(),
                "theirs"
            );
        }
    }

    #[test]
    fn finish_upload_star_on_a_free_name_places_it() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = upload_ctx(dir.path());
        let star = Preconditions {
            if_none_match: Some("*".into()),
            ..Default::default()
        };
        let placed = finish_if(&ctx, "f.txt", OnConflict::Overwrite, star).unwrap();
        assert!(!placed.replaced);
        assert_eq!(fs::read_to_string(dir.path().join("f.txt")).unwrap(), "new");
    }

    #[test]
    fn finish_upload_rechecks_if_match_before_replacing() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = upload_ctx(dir.path());
        fs::write(dir.path().join("f.txt"), "old").unwrap();
        let tag = Current::at(&dir.path().join("f.txt")).unwrap().etag;
        // The file changed after the request was checked.
        fs::write(dir.path().join("f.txt"), "changed under us").unwrap();
        let stale = Preconditions {
            if_match: Some(tag),
            ..Default::default()
        };
        let err = finish_if(&ctx, "f.txt", OnConflict::Overwrite, stale).unwrap_err();
        assert!(matches!(err, WriteError::Precondition));
        assert_eq!(
            fs::read_to_string(dir.path().join("f.txt")).unwrap(),
            "changed under us"
        );
    }

    #[test]
    fn kept_mode_keeps_the_group_bits_only_when_the_group_is_kept() {
        assert_eq!(kept_mode(0o660, true), 0o660);
        assert_eq!(kept_mode(0o4755, true), 0o755);
        assert_eq!(kept_mode(0o660, false), 0o600);
        assert_eq!(kept_mode(0o2775, false), 0o705);
        assert_eq!(kept_mode(0o070, false), 0);
    }
}
