//! `--trash`: a delete moves the entry into `<root>/.serv-trash/` instead of removing it, where
//! `<root>` is the served folder holding it: each of several roots has its own trash, as the move
//! is one rename.
//!
//! Each delete gets its own item folder, named after the time of the delete and 64 random bits
//! ([`item_name`]). Inside it the entry sits at its real path inside its root, so restoring it is
//! a copy back into the root. Every step acts through [`Folder`] handles, and the move is one
//! rename that never replaces anything. It never falls back to a copy or a permanent delete.
//! A folder that is or holds a folder on another device, such as a mount, is not moved.
//!
//! [`run_purger`] removes item folders for good once the time in their name is `--trash-expiry`
//! old. It removes nothing else from the trash, and empties no folder on another device than the
//! trash folder's.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::io;
use std::path::Path;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, SystemTime};

use time::macros::format_description;
use time::{Date, Month, OffsetDateTime, PrimitiveDateTime, Time};
use tracing::{debug, warn};

use super::folder::{Directory, Folder, PATH_CHANGED};
use super::partial::sweep_interval;
use super::{
    Ctx, DELETE_TREE_CONFLICT, Existing, MOVE_GATE, NOT_EMPTY, WriteError, WriteResult,
    check_delete_tree, remove,
};
use crate::names::TRASH_DIR;
use crate::roots::Roots;
use crate::safe_path::PathError;

/// The most levels below the root the folder of a deleted entry may be. The item recreates
/// those folders, and removing it for good holds one descriptor per level.
pub(crate) const MAX_TRASH_PARENT_DEPTH: usize = 128;

const TRASH_NOT_FOLDER: &str = "the trash folder (.serv-trash) is not a folder, so nothing can be \
                                deleted while --trash is on";
const TRASH_OTHER_FS: &str = "this is on a different filesystem than the trash folder, so it can't \
                              be deleted while --trash is on";
pub(super) const TRASH_HOLDS_OTHER_FS: &str = "this folder holds another filesystem, such as a \
                                               mount, so it can't be deleted while --trash is on";
const TRASH_BUSY: &str = "this is in use or is a mount point, so it can't be moved to the trash";
const TRASH_TOO_DEEP: &str = "this is nested too deeply to move to the trash";

/// Tries at an item folder name that isn't taken yet.
const ITEM_NAME_TRIES: usize = 8;

/// The item folder of a delete made at `now`: `<YYYYMMDD>T<HHMMSS>Z-<16 lowercase hex>`, UTC.
fn item_name(now: SystemTime, random: u64) -> String {
    let format = format_description!("[year][month][day]T[hour][minute][second]Z");
    let stamp = OffsetDateTime::from(now)
        .format(format)
        .expect("a UTC date and time has every field of the format");
    format!("{stamp}-{random:016x}")
}

/// When the item folder `name` was made, or `None` if serv didn't write that name.
fn item_time(name: &str) -> Option<SystemTime> {
    let bytes = name.as_bytes();
    if bytes.len() != 33 || bytes[8] != b'T' || &bytes[15..17] != b"Z-" {
        return None;
    }
    if !bytes[17..]
        .iter()
        .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return None;
    }
    let number = |from: usize, to: usize| -> Option<u16> {
        bytes[from..to].iter().try_fold(0, |sum, b| {
            b.is_ascii_digit().then(|| sum * 10 + u16::from(b - b'0'))
        })
    };
    let two = |from: usize| -> Option<u8> { number(from, from + 2)?.try_into().ok() };
    let month = Month::try_from(two(4)?).ok()?;
    let date = Date::from_calendar_date(number(0, 4)?.into(), month, two(6)?).ok()?;
    let time = Time::from_hms(two(9)?, two(11)?, two(13)?).ok()?;
    Some(PrimitiveDateTime::new(date, time).assume_utc().into())
}

/// The trash folder of `root`, made first when `create` is set and it is missing. A link or a
/// non-folder at its name is a conflict: it is neither followed nor replaced.
fn open(root: &Path, create: bool) -> WriteResult<Folder> {
    let path = root.join(TRASH_DIR);
    let opened = match Folder::open(root, &path) {
        Err(WriteError::Path(PathError::NotFound)) if create => {
            match Folder::open(root, root)?.mkdir_private(OsStr::new(TRASH_DIR)) {
                // Someone else made it first; opening it says whether it is a folder.
                Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e.into()),
                _ => Folder::open(root, &path),
            }
        }
        opened => opened,
    };
    opened.map_err(|e| match e {
        WriteError::Conflict(PATH_CHANGED) => WriteError::Conflict(TRASH_NOT_FOLDER),
        e => e,
    })
}

/// Startup: makes the trash folder of `root`, the canonical served folder, when it is missing.
/// An existing folder keeps its mode. Anything else at the name is an error.
pub(crate) fn ensure(root: &Path) -> io::Result<()> {
    let holder = Folder::open(root, root).map_err(|e| match e {
        WriteError::Io(e) => e,
        e => io::Error::other(format!("cannot open {}: {e:?}", root.display())),
    })?;
    let name = OsStr::new(TRASH_DIR);
    let found = match holder.lstat(name) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            match holder.mkdir_private(name) {
                Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
                _ => {}
            }
            holder.lstat(name)?
        }
        found => found?,
    };
    if found.is_dir() {
        return Ok(());
    }
    let what = if found.is_symlink() {
        "a symlink"
    } else if found.is_file() {
        "a file"
    } else {
        "not a folder"
    };
    Err(io::Error::other(format!(
        "{} is {what}; remove or rename it, or drop --trash",
        root.join(TRASH_DIR).display()
    )))
}

/// The delete of `src` with `--trash`: the same checks as a permanent delete, then a move into
/// a new item folder. The caller holds `MOVE_GATE` and has run `check_pinned`.
pub(super) fn discard(ctx: &Ctx, src: &Existing, recursive: bool) -> WriteResult<()> {
    let root = ctx.base(&src.path)?;
    // The item recreates the folders above the entry as they are inside its root.
    let parent = src
        .parent
        .fs_path
        .strip_prefix(root)
        .map_err(|_| PathError::Forbidden)?;
    if parent.components().count() > MAX_TRASH_PARENT_DEPTH {
        return Err(WriteError::Conflict(TRASH_TOO_DEEP));
    }
    let trash = open(root, true)?;
    if src.lmeta.is_dir() {
        check_folder(ctx, src, recursive, trash.fstat()?.dev())?;
    }
    let item = new_item(&trash)?;
    let moved = move_into(root, &trash, &item, parent, src);
    if moved.is_err() {
        remove_empty_item(root, &trash, &Path::new(&item).join(parent));
    }
    moved
}

/// Refuses a folder that can't be moved to a trash on `device`. The rename alone would take
/// along whatever is mounted further down, and the purge would delete the files there. A file
/// needs no check: the rename itself refuses one on another filesystem, and one that is a mount
/// point can't be unlinked.
fn check_folder(ctx: &Ctx, src: &Existing, recursive: bool, device: u64) -> WriteResult<()> {
    if src.lmeta.dev() != device {
        return Err(WriteError::Conflict(TRASH_OTHER_FS));
    }
    if recursive {
        check_delete_tree(&src.path, &ctx.names, Some(device))
    } else {
        check_empty(&src.dir, OsStr::new(&src.name))
    }
}

/// A delete without `recursive` takes an empty folder only.
fn check_empty(parent: &Folder, name: &OsStr) -> WriteResult<()> {
    let mut entries = Directory::new(parent.open_listing(name)?)?;
    while let Some(entry) = entries.next_name()? {
        if !matches!(entry.as_encoded_bytes(), b"." | b"..") {
            return Err(WriteError::Conflict(NOT_EMPTY));
        }
    }
    Ok(())
}

/// Makes a new item folder in `trash` and returns its name.
fn new_item(trash: &Folder) -> WriteResult<String> {
    for _ in 0..ITEM_NAME_TRIES {
        let name = item_name(SystemTime::now(), rand::random());
        match trash.mkdir_private(OsStr::new(&name)) {
            Ok(()) => return Ok(name),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
    }
    Err(WriteError::Io(io::ErrorKind::AlreadyExists.into()))
}

/// Recreates `parent`, the folders above `src`, inside `item`, then renames `src` into the last
/// one.
fn move_into(
    root: &Path,
    trash: &Folder,
    item: &str,
    parent: &Path,
    src: &Existing,
) -> WriteResult<()> {
    let dest = Folder::open_creating(
        root,
        &trash.path().join(item).join(parent),
        parent.components().count(),
    )?;
    let name = OsStr::new(&src.name);
    let now = src.dir.lstat(name)?;
    if !now.same_entry(&src.lmeta) || now.kind() != src.lmeta.kind() {
        return Err(WriteError::Conflict(DELETE_TREE_CONFLICT));
    }
    match src.dir.rename_no_replace(name, &dest, name) {
        Ok(true) => {
            dest.sync();
            src.dir.sync();
            Ok(())
        }
        // The item folder is new, so only something else writing into it can take the name.
        Ok(false) => Err(WriteError::Conflict(DELETE_TREE_CONFLICT)),
        Err(e) => Err(rename_error(e)),
    }
}

/// Why the move into the trash failed.
fn rename_error(error: io::Error) -> WriteError {
    match error.kind() {
        io::ErrorKind::CrossesDevices => WriteError::Conflict(TRASH_OTHER_FS),
        // A folder that is itself a mount point is busy rather than on another device.
        io::ErrorKind::ResourceBusy => WriteError::Conflict(TRASH_BUSY),
        _ => error.into(),
    }
}

/// Best effort: removes the folders a failed delete made in `trash`, `made` and each folder
/// above it, deepest first, and stops at the first that isn't empty. It only ever uses `rmdir`,
/// so nothing with content is lost, even if the move did land. What is left stays until the
/// item expires.
fn remove_empty_item(root: &Path, trash: &Folder, made: &Path) {
    for folder in made.ancestors().take_while(|f| !f.as_os_str().is_empty()) {
        let path = trash.path().join(folder);
        let removed =
            Folder::open_parent(root, &path).and_then(|(parent, name)| Ok(parent.rmdir(name)?));
        match removed {
            // A folder that was never made has nothing to remove.
            Ok(()) | Err(WriteError::Path(PathError::NotFound)) => {}
            Err(_) => break,
        }
    }
}

/// Removes the items of the trash of `root`, the canonical served folder, that are at least
/// `expiry` old at `now`, and returns how many went. Only a real folder with a name serv writes
/// is an item: everything else in the trash is left alone, as is an item from the future.
///
/// An item that can't be removed, such as one holding a mount or a folder without write
/// permission, is tried again on the next call. `stuck` holds the names of those already warned
/// about, so each is warned about once; names that are no longer listed leave it.
pub(crate) fn purge(
    root: &Path,
    now: SystemTime,
    expiry: Duration,
    stuck: &mut HashSet<String>,
) -> usize {
    let expired = |name: &str| {
        item_time(name)
            .and_then(|made| now.duration_since(made).ok())
            .is_some_and(|age| age >= expiry)
    };
    let (trash, names) = match list(root, expired) {
        Ok(listed) => listed,
        Err(WriteError::Path(PathError::NotFound)) => {
            stuck.clear();
            return 0;
        }
        Err(e) => {
            debug!("cannot read the trash folder: {e:?}");
            return 0;
        }
    };
    let device = match trash.folder().fstat() {
        Ok(found) => found.dev(),
        Err(e) => {
            debug!("cannot read the trash folder: {e}");
            return 0;
        }
    };
    let listed: HashSet<&str> = names.iter().map(String::as_str).collect();
    stuck.retain(|name| listed.contains(name.as_str()));
    // A delete holds the gate for writing from before it makes its item folder until the entry
    // is in it, so taking the gate once after the listing means every listed item is complete.
    // It is let go before anything is removed: nothing in an item is reachable through serv and
    // a new delete makes a new item folder, while holding it through the walks of a big item
    // would stall every delete and, behind a waiting delete, every other write.
    drop(MOVE_GATE.read().unwrap_or_else(PoisonError::into_inner));
    let mut removed = 0;
    for name in names {
        let is_folder = trash
            .folder()
            .lstat(OsStr::new(&name))
            .is_ok_and(|found| found.is_dir());
        if !is_folder {
            continue;
        }
        match remove::remove_trash_item(root, &Path::new(TRASH_DIR).join(&name), device) {
            Ok(()) => {
                debug!(item = %name, "removed an expired trash item");
                removed += 1;
            }
            Err(e) if stuck.contains(&name) => {
                debug!(item = %name, "cannot remove an expired trash item: {e:?}");
            }
            Err(e) => {
                let item = root.join(TRASH_DIR).join(&name);
                warn!(
                    item = %item.display(),
                    "cannot remove an expired trash item, so it stays until this is fixed or it \
                     is removed by hand: {e:?}"
                );
                stuck.insert(name);
            }
        }
    }
    removed
}

/// The trash of `root`, open for reading, and the names in it that `wanted` picks. A link or a
/// non-folder at the trash's name is an error.
fn list(root: &Path, wanted: impl Fn(&str) -> bool) -> WriteResult<(Directory, Vec<String>)> {
    let listing = Folder::open(root, root)?.open_listing(OsStr::new(TRASH_DIR))?;
    let mut trash = Directory::new(listing)?;
    let mut names = Vec::new();
    while let Some(entry) = trash.next_name()? {
        if let Some(name) = entry.to_str().filter(|name| wanted(name)) {
            names.push(name.to_owned());
        }
    }
    Ok((trash, names))
}

/// Purges the trash of every root at once, then every [`sweep_interval`] of `expiry`.
pub(crate) async fn run_purger(roots: Arc<Roots>, expiry: Duration) {
    let mut tick = tokio::time::interval(sweep_interval(expiry));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // One set for each trash: a purge forgets the names its own trash no longer lists.
    let none_stuck = vec![HashSet::new(); roots.mounts().len()];
    let mut stuck = none_stuck.clone();
    loop {
        // The first tick is immediate.
        tick.tick().await;
        let roots = roots.clone();
        let purged = tokio::task::spawn_blocking(move || {
            for (mount, stuck) in roots.mounts().iter().zip(&mut stuck) {
                purge(&mount.root.canon, SystemTime::now(), expiry, stuck);
            }
            stuck
        });
        stuck = purged.await.unwrap_or_else(|e| {
            debug!("trash purge failed: {e}");
            none_stuck.clone()
        });
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::fs;
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
    use std::path::PathBuf;
    use std::rc::Rc;
    use std::sync::{Arc, Mutex, mpsc};
    use std::thread;
    use std::time::UNIX_EPOCH;

    use super::super::{BEFORE_OPEN, locate};
    use super::*;
    use crate::access::{Access, Caller, Op, Ops};
    use crate::names::NameFilter;
    use crate::safe_path::Root;

    fn ctx_for(root: &Path) -> Ctx {
        Ctx {
            roots: Arc::new(Roots::single(Root::new(root).unwrap())),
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
            trash: true,
        }
    }

    /// A canonical temp folder.
    fn fixture() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        (dir, base)
    }

    fn entries(dir: &Path) -> usize {
        fs::read_dir(dir).unwrap().count()
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn is_conflict<T>(result: &WriteResult<T>, want: &str) -> bool {
        matches!(result, Err(WriteError::Conflict(message)) if *message == want)
    }

    #[test]
    fn item_names_round_trip() {
        let now = UNIX_EPOCH + Duration::from_secs(1_798_366_530);
        let name = item_name(now, 0x3f9a_1c2b);
        assert_eq!(name, "20261227T101530Z-000000003f9a1c2b");
        assert_eq!(item_time(&name), Some(now));
        assert_eq!(
            item_time(&item_name(UNIX_EPOCH, u64::MAX)),
            Some(UNIX_EPOCH)
        );
    }

    #[test]
    fn item_time_refuses_names_serv_does_not_write() {
        assert!(item_time("20261222T101530Z-3f9a1c2b5d6e7f80").is_some());
        for name in [
            "",
            "keep",
            "20261222T101530Z-3f9a1c2b5d6e7f8",
            "20261222T101530Z-3f9a1c2b5d6e7f800",
            "20261222T101530Z-3F9A1C2B5D6E7F80",
            "20261222T101530Z-3f9a1c2b5d6e7f8g",
            "20261322T101530Z-3f9a1c2b5d6e7f80",
            "20260230T101530Z-3f9a1c2b5d6e7f80",
            "20261222T241530Z-3f9a1c2b5d6e7f80",
            "2026122xT101530Z-3f9a1c2b5d6e7f80",
            "+0261222T101530Z-3f9a1c2b5d6e7f80",
            "20261222t101530Z-3f9a1c2b5d6e7f80",
            "20261222T101530z-3f9a1c2b5d6e7f80",
            "20261222T101530Z_3f9a1c2b5d6e7f80",
            "20261222T101530Z-3f9a1c2b5d6e7f8é",
        ] {
            assert_eq!(item_time(name), None, "{name}");
        }
    }

    #[test]
    fn rename_errors_that_mean_another_filesystem_or_busy_are_conflicts() {
        let mapped = |code| rename_error(io::Error::from_raw_os_error(code));
        let other_fs: WriteResult<()> = Err(mapped(libc::EXDEV));
        assert!(is_conflict(&other_fs, TRASH_OTHER_FS), "{other_fs:?}");
        let busy: WriteResult<()> = Err(mapped(libc::EBUSY));
        assert!(is_conflict(&busy, TRASH_BUSY), "{busy:?}");
        assert!(matches!(
            mapped(libc::EACCES),
            WriteError::Path(PathError::Forbidden)
        ));
        assert!(matches!(mapped(libc::EIO), WriteError::Io(_)));
    }

    #[test]
    fn open_makes_a_private_trash_only_when_asked() {
        let (_dir, root) = fixture();
        assert!(matches!(
            open(&root, false),
            Err(WriteError::Path(PathError::NotFound))
        ));
        assert!(!root.join(TRASH_DIR).exists());
        open(&root, true).unwrap();
        assert_eq!(mode(&root.join(TRASH_DIR)), 0o700);
    }

    #[test]
    fn open_follows_nothing_at_the_trash_name() {
        let (_dir, root) = fixture();
        let (_out, outside) = fixture();
        let trash = root.join(TRASH_DIR);
        symlink(&outside, &trash).unwrap();
        for create in [false, true] {
            let result = open(&root, create);
            assert!(is_conflict(&result, TRASH_NOT_FOLDER), "{result:?}");
        }
        assert_eq!(entries(&outside), 0);

        fs::remove_file(&trash).unwrap();
        fs::write(&trash, b"mine").unwrap();
        for create in [false, true] {
            let result = open(&root, create);
            assert!(is_conflict(&result, TRASH_NOT_FOLDER), "{result:?}");
        }
        assert_eq!(fs::read(&trash).unwrap(), b"mine");
    }

    #[test]
    fn ensure_makes_or_keeps_a_folder_and_refuses_the_rest() {
        let (_dir, root) = fixture();
        let (_out, outside) = fixture();
        let trash = root.join(TRASH_DIR);
        ensure(&root).unwrap();
        assert_eq!(mode(&trash), 0o700);

        fs::set_permissions(&trash, fs::Permissions::from_mode(0o750)).unwrap();
        ensure(&root).unwrap();
        assert_eq!(mode(&trash), 0o750);

        let refused = |what: &str| {
            let message = ensure(&root).unwrap_err().to_string();
            assert!(message.contains(&trash.display().to_string()), "{message}");
            assert!(message.contains(what), "{message}");
        };
        fs::remove_dir(&trash).unwrap();
        symlink(&outside, &trash).unwrap();
        refused("is a symlink");
        assert_eq!(entries(&outside), 0);

        fs::remove_file(&trash).unwrap();
        fs::write(&trash, b"mine").unwrap();
        refused("is a file");
        assert_eq!(fs::read(&trash).unwrap(), b"mine");
    }

    /// `root/sub/file` and the delete's view of it, taken before anything is swapped.
    fn located() -> (tempfile::TempDir, PathBuf, Ctx, Existing) {
        let (dir, root) = fixture();
        fs::create_dir(root.join("sub")).unwrap();
        fs::write(root.join("sub/file"), b"inside").unwrap();
        fs::create_dir(root.join(TRASH_DIR)).unwrap();
        let ctx = ctx_for(&root);
        let src = locate(&ctx, Op::Delete, "/sub/file").unwrap();
        (dir, root, ctx, src)
    }

    #[test]
    fn a_source_folder_swapped_for_a_link_moves_nothing_outside_the_root() {
        let (_dir, root, ctx, src) = located();
        let (_out, outside) = fixture();
        fs::write(outside.join("file"), b"outside").unwrap();
        let (sub, to) = (root.join("sub"), outside.clone());
        BEFORE_OPEN.set(Some(Box::new(move |_| {
            fs::remove_dir_all(&sub).unwrap();
            symlink(&to, &sub).unwrap();
        })));

        let result = discard(&ctx, &src, false);

        assert!(result.is_err(), "{result:?}");
        assert_eq!(fs::read(outside.join("file")).unwrap(), b"outside");
        // The item folder and the parent made inside it are gone again.
        assert_eq!(entries(&root.join(TRASH_DIR)), 0);
    }

    #[test]
    fn an_entry_replaced_before_the_move_stays_and_leaves_no_item() {
        let (_dir, root, ctx, src) = located();
        let (file, kept) = (root.join("sub/file"), root.join("kept"));
        let old = kept.clone();
        BEFORE_OPEN.set(Some(Box::new(move |_| {
            fs::rename(&file, &old).unwrap();
            fs::write(&file, b"newer").unwrap();
        })));

        let result = discard(&ctx, &src, false);

        assert!(is_conflict(&result, DELETE_TREE_CONFLICT), "{result:?}");
        assert_eq!(fs::read(root.join("sub/file")).unwrap(), b"newer");
        assert_eq!(fs::read(kept).unwrap(), b"inside");
        assert_eq!(entries(&root.join(TRASH_DIR)), 0);
    }

    #[test]
    fn a_folder_on_or_holding_another_device_is_refused() {
        let (_dir, root) = fixture();
        fs::create_dir_all(root.join("tree/sub")).unwrap();
        fs::write(root.join("tree/sub/file"), b"data").unwrap();
        fs::create_dir(root.join("empty")).unwrap();
        fs::create_dir(root.join("flat")).unwrap();
        fs::write(root.join("flat/file"), b"data").unwrap();
        symlink("file", root.join("flat/link")).unwrap();
        let ctx = ctx_for(&root);
        let here = fs::metadata(&root).unwrap().dev();
        let tree = locate(&ctx, Op::Delete, "/tree").unwrap();
        let empty = locate(&ctx, Op::Delete, "/empty").unwrap();
        let flat = locate(&ctx, Op::Delete, "/flat").unwrap();

        check_folder(&ctx, &tree, true, here).unwrap();
        check_folder(&ctx, &empty, false, here).unwrap();

        // The folder itself is elsewhere, as a mount point is.
        for (src, recursive) in [(&tree, true), (&empty, true), (&empty, false)] {
            let result = check_folder(&ctx, src, recursive, here + 1);
            assert!(is_conflict(&result, TRASH_OTHER_FS), "{result:?}");
        }
        // Files aren't compared: on an overlayfs one can report another device than its folder.
        check_delete_tree(&flat.path, &ctx.names, Some(here + 1)).unwrap();
        // A folder below it is, as with a mount further down.
        check_delete_tree(&tree.path, &ctx.names, Some(here)).unwrap();
        let result = check_delete_tree(&tree.path, &ctx.names, Some(here + 1));
        assert!(is_conflict(&result, TRASH_HOLDS_OTHER_FS), "{result:?}");
        // A permanent delete doesn't look at devices.
        check_delete_tree(&tree.path, &ctx.names, None).unwrap();
    }

    #[test]
    fn cleanup_removes_only_empty_folders() {
        let (_dir, root) = fixture();
        let trash = open(&root, true).unwrap();
        let at = |rel: &str| root.join(TRASH_DIR).join(rel);

        // Every folder that was made is empty; the deepest was never made.
        fs::create_dir_all(at("empty/a/b")).unwrap();
        remove_empty_item(&root, &trash, Path::new("empty/a/b/never"));
        assert!(!at("empty").exists());

        // Something sits beside the recreated parents: they go up to the folder holding it.
        fs::create_dir_all(at("part/a/b")).unwrap();
        fs::write(at("part/a/other"), b"data").unwrap();
        remove_empty_item(&root, &trash, Path::new("part/a/b"));
        assert!(!at("part/a/b").exists());
        assert_eq!(fs::read(at("part/a/other")).unwrap(), b"data");

        // The move did land: the item folder is left as it is.
        fs::create_dir_all(at("full/a/b")).unwrap();
        fs::write(at("full/a/b/moved"), b"data").unwrap();
        remove_empty_item(&root, &trash, Path::new("full/a/b"));
        assert_eq!(fs::read(at("full/a/b/moved")).unwrap(), b"data");

        // An entry straight in the item folder, as a delete at the root makes it.
        fs::create_dir(at("flat")).unwrap();
        fs::write(at("flat/moved"), b"data").unwrap();
        remove_empty_item(&root, &trash, &Path::new("flat").join(""));
        assert_eq!(fs::read(at("flat/moved")).unwrap(), b"data");
    }

    const DAY: Duration = Duration::from_secs(24 * 3600);

    /// The time the purge tests run at.
    fn purge_time() -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(1_798_366_530)
    }

    /// One purge at [`purge_time`] with nothing warned about yet.
    fn purge_once(root: &Path) -> usize {
        purge(root, purge_time(), DAY, &mut HashSet::new())
    }

    /// Collects what is logged while it is the subscriber.
    #[derive(Clone, Default)]
    struct Log(Arc<Mutex<Vec<u8>>>);

    impl io::Write for Log {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Log {
        /// Runs `f` and returns the lines it logged.
        fn during(f: impl FnOnce()) -> Vec<String> {
            let log = Self::default();
            let writer = log.clone();
            let subscriber = tracing_subscriber::fmt()
                .with_max_level(tracing::Level::DEBUG)
                .with_ansi(false)
                .with_writer(move || writer.clone())
                .finish();
            tracing::subscriber::with_default(subscriber, f);
            let bytes = log.0.lock().unwrap();
            String::from_utf8_lossy(&bytes)
                .lines()
                .map(str::to_owned)
                .collect()
        }
    }

    #[test]
    fn purge_waits_for_a_delete_in_flight() {
        let (_dir, root) = fixture();
        let item = root.join(TRASH_DIR).join(aged(2 * DAY, 1));
        fs::create_dir_all(&item).unwrap();
        let (sent, done) = mpsc::channel();

        // As `delete` holds it while the entry isn't in its item yet.
        let delete = MOVE_GATE.write().unwrap_or_else(PoisonError::into_inner);
        let purging = {
            let root = root.clone();
            thread::spawn(move || sent.send(purge_once(&root)).unwrap())
        };
        assert!(done.recv_timeout(Duration::from_millis(200)).is_err());
        assert!(item.is_dir());
        drop(delete);

        assert_eq!(done.recv_timeout(Duration::from_secs(30)), Ok(1));
        purging.join().unwrap();
    }

    /// Runs `check` at the start of the `n`th next folder open on this thread, 0 being the next.
    fn before_nth_open(n: usize, check: impl FnOnce() + 'static) {
        if n == 0 {
            BEFORE_OPEN.set(Some(Box::new(move |_| check())));
        } else {
            BEFORE_OPEN.set(Some(Box::new(move |_| before_nth_open(n - 1, check))));
        }
    }

    #[test]
    fn purge_does_not_hold_the_gate_while_it_removes() {
        let (_dir, root) = fixture();
        let item = root.join(TRASH_DIR).join(aged(2 * DAY, 1));
        fs::create_dir_all(item.join("docs")).unwrap();
        fs::write(item.join("docs/a.txt"), b"data").unwrap();
        let taken = Rc::new(Cell::new(None));
        let (seen, inside) = (taken.clone(), item.clone());
        // The opens are the root's for the listing, then two of the removal's: the second is
        // between its look for another device and the removing.
        before_nth_open(2, move || {
            assert!(inside.join("docs/a.txt").is_file());
            let (sent, got) = mpsc::channel();
            thread::spawn(move || {
                drop(MOVE_GATE.write().unwrap_or_else(PoisonError::into_inner));
                let _ = sent.send(());
            });
            // Other tests hold the gate for a moment only; a purge holding it never lets go.
            seen.set(Some(got.recv_timeout(Duration::from_secs(30)).is_ok()));
        });

        assert_eq!(purge_once(&root), 1);

        assert_eq!(taken.get(), Some(true));
        assert!(!item.exists());
    }

    #[test]
    fn purge_warns_once_about_an_item_it_cannot_remove() {
        let (_dir, root) = fixture();
        let name = aged(2 * DAY, 1);
        let item = root.join(TRASH_DIR).join(&name);
        let locked = item.join("docs/locked");
        fs::create_dir_all(&locked).unwrap();
        fs::write(locked.join("kept.txt"), b"data").unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();
        let unlock = || fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
        // Privileged runners write any folder, so no item gets stuck.
        if fs::write(locked.join("probe"), b"").is_ok() {
            unlock();
            return;
        }

        let mut stuck = HashSet::new();
        let mut removed = Vec::new();
        let ticks: Vec<Vec<String>> = (0..2)
            .map(|_| Log::during(|| removed.push(purge(&root, purge_time(), DAY, &mut stuck))))
            .collect();
        unlock();

        assert_eq!(removed, [0, 0]);
        for (tick, level) in ticks.iter().zip([" WARN ", "DEBUG "]) {
            let about: Vec<&String> = tick.iter().filter(|line| line.contains(&name)).collect();
            assert_eq!(about.len(), 1, "{tick:?}");
            assert!(about[0].contains(level), "{about:?}");
        }
        assert_eq!(stuck, HashSet::from([name]));

        // Removed by hand: the name is forgotten.
        fs::remove_dir_all(&item).unwrap();
        assert_eq!(purge(&root, purge_time(), DAY, &mut stuck), 0);
        assert!(stuck.is_empty());
    }

    /// The name of an item deleted `age` before [`purge_time`].
    fn aged(age: Duration, random: u64) -> String {
        item_name(purge_time() - age, random)
    }

    #[test]
    fn purge_removes_only_expired_items() {
        let (_dir, root) = fixture();
        let trash = root.join(TRASH_DIR);
        let expired = aged(2 * DAY, 1);
        let on_the_dot = aged(DAY, 2);
        let fresh = aged(DAY - Duration::from_secs(1), 3);
        let future = item_name(purge_time() + 2 * DAY, 4);
        for name in [&expired, &on_the_dot, &fresh, &future] {
            fs::create_dir_all(trash.join(name).join("docs")).unwrap();
            fs::write(trash.join(name).join("docs/a.txt"), b"data").unwrap();
        }

        assert_eq!(purge_once(&root), 2);

        assert!(!trash.join(&expired).exists());
        assert!(!trash.join(&on_the_dot).exists());
        assert!(trash.join(&fresh).join("docs/a.txt").is_file());
        assert!(trash.join(&future).join("docs/a.txt").is_file());
    }

    #[test]
    fn purge_leaves_what_serv_did_not_make() {
        let (_dir, root) = fixture();
        let (_out, outside) = fixture();
        fs::write(outside.join("keep.txt"), b"outside").unwrap();
        let trash = root.join(TRASH_DIR);
        fs::create_dir(&trash).unwrap();
        let file = aged(2 * DAY, 1);
        fs::write(trash.join(&file), b"mine").unwrap();
        let link = aged(2 * DAY, 2);
        symlink(&outside, trash.join(&link)).unwrap();
        fs::write(trash.join("notes.txt"), b"mine").unwrap();
        let upper = aged(2 * DAY, 0xabc).replace("abc", "ABC");
        for folder in ["keep", upper.as_str()] {
            fs::create_dir(trash.join(folder)).unwrap();
        }

        assert_eq!(purge_once(&root), 0);

        assert_eq!(entries(&trash), 5);
        assert_eq!(fs::read(trash.join(&file)).unwrap(), b"mine");
        assert!(
            fs::symlink_metadata(trash.join(&link))
                .unwrap()
                .is_symlink()
        );
        assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"outside");
    }

    #[test]
    fn purge_removes_a_link_in_an_item_and_not_its_target() {
        let (_dir, root) = fixture();
        let (_out, outside) = fixture();
        fs::write(outside.join("keep.txt"), b"outside").unwrap();
        let item = root.join(TRASH_DIR).join(aged(2 * DAY, 1));
        fs::create_dir_all(item.join("docs")).unwrap();
        symlink(&outside, item.join("docs/link")).unwrap();

        assert_eq!(purge_once(&root), 1);

        assert!(!item.exists());
        assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"outside");
    }

    #[test]
    fn purge_follows_nothing_at_the_trash_name() {
        let (_dir, root) = fixture();
        let (_out, outside) = fixture();
        assert_eq!(purge_once(&root), 0);

        let item = outside.join(aged(2 * DAY, 1));
        fs::create_dir(&item).unwrap();
        fs::write(item.join("keep.txt"), b"outside").unwrap();
        symlink(&outside, root.join(TRASH_DIR)).unwrap();

        assert_eq!(purge_once(&root), 0);

        assert_eq!(fs::read(item.join("keep.txt")).unwrap(), b"outside");
    }

    #[test]
    fn purge_removes_an_item_deeper_than_a_delete_accepts() {
        let (_dir, root) = fixture();
        let item = root.join(TRASH_DIR).join(aged(2 * DAY, 1));
        let mut deepest = item.clone();
        for _ in 0..300 {
            deepest.push("d");
        }
        fs::create_dir_all(&deepest).unwrap();
        fs::write(deepest.join("file.txt"), b"deep").unwrap();

        assert_eq!(purge_once(&root), 1);

        assert!(!item.exists());
    }
}
