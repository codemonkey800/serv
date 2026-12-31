//! `POST move {path, dest}`: an entry goes into another folder, keeping its name and never
//! replacing anything. WebDAV `MOVE` uses [`prepare_move`], which can also rename and replace.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLockWriteGuard};

use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};

use super::folder::Kind;
use super::partial::{Slot, remove_folder};
use super::{
    Ctx, Existing, Folder, MOVE_GATE, Stat, WriteError, WriteResult, is_the_source, locate,
};
use crate::access::Op;
use crate::api::list::Entry;
use crate::safe_path::{self, PathError};

pub(crate) const CLASH: &str = "the destination already has that name";
const INTO_ITSELF: &str = "a folder can't be moved into itself";
const ONTO_ANCESTOR: &str = "a folder can't replace the folder it is in, or one above it";
const THROUGH_ITSELF: &str = "dest can't be the entry being moved, or inside it";
/// The entry at the source path is no longer the one the move checked.
const SOURCE_CHANGED: &str = "the source changed during the move";
/// The destination resolves to a different path after WebDAV lock checking.
const DEST_CHANGED: &str = "the destination changed during the move";

type SourceId = (u64, u128);

#[cfg(windows)]
fn source_snapshot(path: &Path) -> io::Result<(fs::Metadata, SourceId)> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::{AsRawHandle, RawHandle};

    const FILE_READ_ATTRIBUTES: u32 = 0x80;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x02000000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x00200000;
    const FILE_ID_INFO_CLASS: i32 = 18;

    #[repr(C)]
    #[derive(Default)]
    struct FileIdInfo {
        volume: u64,
        id: [u8; 16],
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandleEx(
            file: RawHandle,
            class: i32,
            info: *mut FileIdInfo,
            size: u32,
        ) -> i32;
    }

    // Query the entry itself, including folders and symlinks, using an attribute-only handle.
    let file = fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let mut info = FileIdInfo::default();
    // SAFETY: the file owns the live handle, and info is a writable FILE_ID_INFO buffer.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FILE_ID_INFO_CLASS,
            &mut info,
            std::mem::size_of::<FileIdInfo>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((
        file.metadata()?,
        (info.volume, u128::from_ne_bytes(info.id)),
    ))
}

#[cfg(not(any(unix, windows)))]
fn source_snapshot(_path: &Path) -> io::Result<(fs::Metadata, SourceId)> {
    Err(io::ErrorKind::Unsupported.into())
}

/// The request path as decoded, non-empty segments. `.` and `..` stay, so they never match.
fn segments(url_path: &str) -> Option<Vec<String>> {
    url_path
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|s| {
            percent_decode_str(s)
                .decode_utf8()
                .ok()
                .map(|c| c.into_owned())
        })
        .collect()
}

/// Whether the folder at `dest` is `path` itself or somewhere below it, going by the requested
/// names alone. This catches a `dest` that reaches the source through the symlink being moved,
/// which would name a path that no longer exists once the link has moved.
fn dest_passes_through(path: &str, dest: &str) -> bool {
    match (segments(path), segments(dest)) {
        (Some(p), Some(d)) => !p.is_empty() && d.starts_with(&p),
        _ => false,
    }
}

/// Whether a relative link `target`, placed in the folder `dir` (a path below the canonical
/// root), would leave the root. Purely lexical: it counts `..` against the depth of `dir`
/// and ignores links met along the way. An absolute target isn't judged here.
fn escapes_root(root: &Path, dir: &Path, target: &Path) -> bool {
    let Ok(below) = dir.strip_prefix(root) else {
        return true;
    };
    let mut depth = below.components().count();
    for c in target.components() {
        match c {
            Component::ParentDir => match depth.checked_sub(1) {
                Some(d) => depth = d,
                None => return true,
            },
            Component::Normal(_) => depth += 1,
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
        }
    }
    false
}

/// Locate the source with either set of permissions before looking up the destination.
fn move_source(ctx: &Ctx, path: &str) -> WriteResult<(Existing, SourceId)> {
    let src = match locate(ctx, Op::Rename, path) {
        Err(WriteError::Denied { .. }) => {
            let src = locate(ctx, Op::Read, path)?;
            ctx.check_asked(Op::Delete, &src.asked_parent)?;
            ctx.check_real(Op::Delete, &src.asked_parent, &src.real_parent)?;
            Ok(src)
        }
        result => result,
    }?;
    // The entry was read through the held parent, so its identity comes from there. Off Unix the
    // snapshot is what names the entry.
    #[cfg(unix)]
    let id = (src.lmeta.dev(), u128::from(src.lmeta.ino()));
    #[cfg(not(unix))]
    let (src, id) = {
        let (meta, id) = source_snapshot(&src.path).map_err(source_error)?;
        (
            Existing {
                lmeta: Stat::from(&meta),
                ..src
            },
            id,
        )
    };
    Ok((src, id))
}

/// Moves `path` into the folder `dest`. Like [`super::rename`] it treats a taken name as a
/// conflict. A symlink moves as the link itself. The destination is resolved with the follow
/// flag off, so it can't lead out of the root it names.
///
/// With several roots `dest` may be in another root than `path`. The move is the same single
/// rename, so it is refused between filesystems: nothing is ever copied and then deleted.
pub fn move_entry(ctx: &Ctx, path: &str, dest: &str) -> WriteResult<Entry> {
    move_to(ctx, path, dest, None, false).map(|(entry, _)| entry)
}

/// [`move_entry`] with the two things a WebDAV `MOVE` adds. With `new_name` the entry arrives
/// under that name, so one call renames, moves, or both; in its own folder that is a plain
/// rename (a case-only change included). With `overwrite`, an existing destination is replaced
/// when the caller holds `delete` there, as asked and for real, and it isn't a pinned folder;
/// without it a taken name is a [`CLASH`] conflict. Returns the entry at its new place and
/// whether something was replaced.
pub fn move_to(
    ctx: &Ctx,
    path: &str,
    dest: &str,
    new_name: Option<&str>,
    overwrite: bool,
) -> WriteResult<(Entry, bool)> {
    let mutation = MOVE_GATE.write().unwrap_or_else(PoisonError::into_inner);
    check_move(ctx, path, dest, new_name, overwrite)?.commit(ctx, mutation)
}

/// A WebDAV move authorized before the asynchronous lock check.
pub(crate) struct PreparedMove {
    path: String,
    dest: String,
    new_name: Option<String>,
    overwrite: bool,
    seen: Seen,
}

/// What a prepared move saw, as plain data. No descriptor is kept between `prepare_move` and
/// `execute` (the WebDAV lock check runs between them); `execute` walks the paths again and
/// compares.
struct Seen {
    source: PathBuf,
    id: SourceId,
    kind: Kind,
    target: PathBuf,
}

/// A move that passed every check, holding the folders it acts in: the source's parent (from
/// `source`) and the destination. Only lives inside one blocking call.
struct CheckedMove {
    source: Existing,
    id: SourceId,
    dest: Folder,
    target: PathBuf,
    dest_rel: String,
    name: String,
    replaced: Option<Stat>,
    case_only: bool,
}

/// Validate a move, including authorization for both ends and any replacement.
pub(crate) fn prepare_move(
    ctx: &Ctx,
    path: &str,
    dest: &str,
    new_name: Option<&str>,
    overwrite: bool,
) -> WriteResult<PreparedMove> {
    let _mutation = MOVE_GATE.write().unwrap_or_else(PoisonError::into_inner);
    let checked = check_move(ctx, path, dest, new_name, overwrite)?;
    Ok(PreparedMove {
        path: path.to_owned(),
        dest: dest.to_owned(),
        new_name: new_name.map(str::to_owned),
        overwrite,
        seen: Seen {
            source: checked.source.path.clone(),
            id: checked.id,
            kind: checked.source.lmeta.kind(),
            target: checked.target.clone(),
        },
    })
}

fn check_move(
    ctx: &Ctx,
    path: &str,
    dest: &str,
    new_name: Option<&str>,
    overwrite: bool,
) -> WriteResult<CheckedMove> {
    if let Some(name) = new_name {
        safe_path::validate_name(name)?;
        ctx.check_new_name(name)?;
    }
    let (src, id) = move_source(ctx, path)?;
    ctx.check_pinned(&src)?;
    let asked_dest = safe_path::asked(dest, &ctx.names)?;
    ctx.check_not_top(&asked_dest)?;
    let different_rules = |src: &Path, dest: &Path| {
        !std::ptr::eq(ctx.access.rule_for(src), ctx.access.rule_for(dest))
    };
    let crosses_as_asked = different_rules(&src.asked_parent.join(&src.name), &asked_dest);
    let check_permissions = |crosses_rules, real_dest: Option<&Path>| -> WriteResult<()> {
        let (source_ops, dest_ops): (&[Op], &[Op]) = if crosses_rules {
            let dest_ops: &[Op] = if src.lmeta.is_dir() {
                &[Op::Upload, Op::Mkdir]
            } else {
                &[Op::Upload]
            };
            (&[Op::Read, Op::Delete], dest_ops)
        } else {
            (&[Op::Rename], &[Op::Rename])
        };
        for &op in source_ops {
            ctx.check_asked(op, &src.asked_parent)?;
            ctx.check_real(op, &src.asked_parent, &src.real_parent)?;
        }
        for &op in dest_ops {
            ctx.check_asked(op, &asked_dest)?;
            if let Some(real) = real_dest {
                ctx.check_real(op, &asked_dest, real)?;
            }
        }
        Ok(())
    };

    // A destination under the same requested rule can still resolve into another rule.
    // Only look it up when one of the possible permission sets holds on the known paths.
    let asked_check = match check_permissions(crosses_as_asked, None) {
        Err(err) if crosses_as_asked || check_permissions(true, None).is_err() => {
            return Err(err);
        }
        result => result,
    };
    let check_real_dest = |real_dest: &Path| {
        let crosses_for_real = different_rules(&src.real_parent.join(&src.name), real_dest);
        check_permissions(crosses_as_asked || crosses_for_real, Some(real_dest))
    };
    let trimmed_dest = dest.trim_end_matches('/');
    let dir = match ctx.roots.resolve(trimmed_dest, &ctx.opts()) {
        Ok(d) => d,
        Err(e) => {
            if e == PathError::NotFound
                && let Some(real) = ctx.real_when_missing(&asked_dest)
            {
                check_real_dest(&real)?;
            } else {
                asked_check?;
            }
            return Err(e.into());
        }
    };
    let real_dest = ctx.real_of(&dir)?;
    check_real_dest(&real_dest)?;
    if !dir.is_dir() {
        return Err(WriteError::BadRequest("dest must be a folder"));
    }
    if dest_passes_through(path, dest) {
        return Err(WriteError::BadRequest(THROUGH_ITSELF));
    }
    // A relative link keeps its text when it moves, so it may now point somewhere else. Refuse a
    // move that would aim it out of the destination's root. Links inside a moved folder aren't
    // checked.
    if src.lmeta.is_symlink()
        && let Ok(link) = src.dir.read_link(OsStr::new(&src.name))
        && link.is_relative()
        && escapes_root(ctx.base(&dir.fs_path)?, &dir.fs_path, &link)
    {
        return Err(WriteError::Path(PathError::Forbidden));
    }
    // A real folder only: a link to a folder moves as a link and holds nothing.
    if src.lmeta.is_dir() {
        let canon = fs::canonicalize(&src.path).map_err(source_error)?;
        if dir.fs_path.starts_with(&canon) {
            return Err(WriteError::BadRequest(INTO_ITSELF));
        }
    }
    let name = new_name.unwrap_or(&src.name);
    ctx.check_reserved(&asked_dest, name)?;
    let same_folder = dir.fs_path == src.parent.fs_path;
    if same_folder && name == src.name {
        return Err(WriteError::Conflict("already in that folder"));
    }
    let target = dir.fs_path.join(name);
    ctx.roots.check_cache_target(&ctx.names, &target)?;
    // Act in the destination folder as it is now, reached without following a link.
    let dest_dir = Folder::open(ctx.base(&dir.fs_path)?, &dir.fs_path)?;
    let (replaced, case_only) = match dest_dir.lstat(OsStr::new(name)) {
        // A case-only rename on a case-insensitive filesystem sees the source itself.
        Ok(m) if same_folder && is_the_source(&src, name, &m) => (None, true),
        Ok(_) if !overwrite => return Err(WriteError::Conflict(CLASH)),
        Ok(m) => {
            check_replaceable(ctx, dest, name)?;
            // The destination is the source's own parent, or higher: replacing it would remove
            // the source with it.
            if src.path.starts_with(&target) {
                return Err(WriteError::BadRequest(ONTO_ANCESTOR));
            }
            (Some(m), false)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => (None, false),
        Err(e) => return Err(e.into()),
    };
    Ok(CheckedMove {
        name: name.to_owned(),
        source: src,
        id,
        dest: dest_dir,
        target,
        dest_rel: dir.rel,
        replaced,
        case_only,
    })
}

impl PreparedMove {
    pub(crate) fn execute(self, ctx: &Ctx) -> WriteResult<(Entry, bool)> {
        // The WebDAV lock check runs between blocking tasks. Recheck the paths and keep
        // serv mutations out from this lookup through commit.
        let mutation = MOVE_GATE.write().unwrap_or_else(PoisonError::into_inner);
        verify_path(ctx, &self.seen)?;
        let checked = check_move(
            ctx,
            &self.path,
            &self.dest,
            self.new_name.as_deref(),
            self.overwrite,
        )?;
        if checked.source.path != self.seen.source
            || checked.id != self.seen.id
            || checked.source.lmeta.kind() != self.seen.kind
        {
            return Err(WriteError::Conflict(SOURCE_CHANGED));
        }
        if checked.target != self.seen.target {
            return Err(WriteError::Conflict(DEST_CHANGED));
        }
        checked.commit(ctx, mutation)
    }
}

impl CheckedMove {
    fn commit(self, ctx: &Ctx, mutation: RwLockWriteGuard<'_, ()>) -> WriteResult<(Entry, bool)> {
        let displaced = commit_move(
            ctx,
            &self.source,
            self.id,
            &self.dest,
            &self.name,
            self.replaced.as_ref(),
            self.case_only,
        )?;
        if self.source.lmeta.is_dir() {
            ctx.partials.rekey(&self.source.path, &self.target);
        }
        drop(mutation);
        let entry = ctx.entry(&self.dest_rel, &self.name, &self.target);
        if let Some(displaced) = displaced {
            displaced.remove(ctx, &self.dest);
        }
        self.dest.sync();
        self.source.dir.sync();
        Ok((entry?, self.replaced.is_some()))
    }
}

fn commit_move(
    ctx: &Ctx,
    src: &Existing,
    id: SourceId,
    dest: &Folder,
    name: &str,
    replaced: Option<&Stat>,
    case_only: bool,
) -> WriteResult<Option<Displaced>> {
    verify_source(src, id)?;
    let (from, to) = (OsStr::new(&src.name), OsStr::new(name));
    match (replaced, case_only) {
        (Some(m), _) if src.lmeta.is_dir() || m.is_dir() => {
            replace(ctx, src, dest, name, m.is_dir()).map(Some)
        }
        // A file over a file or link, or a case-only rename of the source itself.
        (Some(_), _) | (None, true) => {
            src.dir.rename(from, dest, to).map_err(rename_error)?;
            Ok(None)
        }
        (None, false) => {
            if !src
                .dir
                .rename_no_replace(from, dest, to)
                .map_err(rename_error)?
            {
                return Err(WriteError::Conflict(CLASH));
            }
            Ok(None)
        }
    }
}

/// The entry is still the one the move looked up, by identity through the held parent.
fn verify_source(src: &Existing, id: SourceId) -> WriteResult<()> {
    #[cfg(unix)]
    let (kind, now_id) = {
        let now = src.dir.lstat(OsStr::new(&src.name)).map_err(source_error)?;
        (now.kind(), (now.dev(), u128::from(now.ino())))
    };
    #[cfg(not(unix))]
    let (kind, now_id) = {
        let (now, now_id) = source_snapshot(&src.path).map_err(source_error)?;
        (Stat::from(&now).kind(), now_id)
    };
    if now_id != id || kind != src.lmeta.kind() {
        return Err(WriteError::Conflict(SOURCE_CHANGED));
    }
    Ok(())
}

/// [`verify_source`] for a prepared move, which holds no descriptor: walk to the source's
/// folder again. A folder that moved or changed since is the source having changed.
fn verify_path(ctx: &Ctx, seen: &Seen) -> WriteResult<()> {
    #[cfg(unix)]
    let (kind, now_id) = {
        let (dir, name) =
            Folder::open_parent(ctx.base(&seen.source)?, &seen.source).map_err(|e| match e {
                WriteError::Path(PathError::NotFound) => WriteError::Conflict(SOURCE_CHANGED),
                e => e,
            })?;
        let now = dir.lstat(name).map_err(source_error)?;
        (now.kind(), (now.dev(), u128::from(now.ino())))
    };
    #[cfg(not(unix))]
    let (kind, now_id) = {
        let _ = ctx;
        let (now, now_id) = source_snapshot(&seen.source).map_err(source_error)?;
        (Stat::from(&now).kind(), now_id)
    };
    if now_id != seen.id || kind != seen.kind {
        return Err(WriteError::Conflict(SOURCE_CHANGED));
    }
    Ok(())
}

fn source_error(e: io::Error) -> WriteError {
    match e.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => {
            WriteError::Conflict(SOURCE_CHANGED)
        }
        _ => e.into(),
    }
}

/// What the kernel's refusal of a rename means for the caller.
fn rename_error(e: io::Error) -> WriteError {
    match e.kind() {
        io::ErrorKind::CrossesDevices => WriteError::BadRequest("can't move between filesystems"),
        // A folder that appeared at the target since the check before it.
        io::ErrorKind::DirectoryNotEmpty => WriteError::Conflict(CLASH),
        // The kernel's own refusal of a folder into itself: a backstop for the check before it.
        io::ErrorKind::InvalidInput => WriteError::BadRequest(INTO_ITSELF),
        _ => e.into(),
    }
}

/// The destination `name` in the folder `dest` is taken and is going to be removed: the caller
/// must hold `delete` there, and a folder with a rule of its own (or below one) stays put.
fn check_replaceable(ctx: &Ctx, dest: &str, name: &str) -> WriteResult<()> {
    let path = format!(
        "{}/{}",
        dest.trim_end_matches('/'),
        utf8_percent_encode(name, NON_ALPHANUMERIC)
    );
    let existing = locate(ctx, Op::Delete, &path)?;
    ctx.check_pinned(&existing)
}

/// Puts `src` at `name` in `dest`, which holds something that isn't a plain file under a plain
/// file. Moves the old target aside and restores it if the source rename fails. On success, the
/// caller can remove the reserved entry after releasing the move gate.
fn replace(
    ctx: &Ctx,
    src: &Existing,
    dest: &Folder,
    name: &str,
    target_is_dir: bool,
) -> WriteResult<Displaced> {
    let aside_name = format!(".serv-upload-{:016x}.part", rand::random::<u64>());
    let target = dest.path().join(name);
    let aside = dest.path().join(&aside_name);
    let (from, to, aside_os) = (
        OsStr::new(&src.name),
        OsStr::new(name),
        OsStr::new(&aside_name),
    );
    // Reserve the folder while its path is still stable under the move gate. A later ancestor
    // move can then re-key it even if immediate cleanup has not started.
    let slot = target_is_dir
        .then(|| ctx.partials.slot(&aside, true))
        .transpose()?;
    if let Err(e) = dest.rename(to, dest, aside_os) {
        if let Some(slot) = &slot {
            ctx.partials.forget(&aside, slot);
        }
        return Err(e.into());
    }
    if let Err(e) = src.dir.rename(from, dest, to) {
        if dest.rename(aside_os, dest, to).is_ok() {
            if let Some(slot) = &slot {
                ctx.partials.forget(&aside, slot);
            }
        } else if target_is_dir {
            ctx.partials.rekey(&target, &aside);
        }
        return Err(rename_error(e));
    }
    if target_is_dir {
        ctx.partials.rekey(&target, &aside);
    }
    Ok(Displaced {
        path: aside,
        name: aside_name,
        slot,
    })
}

#[derive(Debug)]
struct Displaced {
    path: PathBuf,
    /// The entry's name in the destination folder.
    name: String,
    slot: Option<Arc<Slot>>,
}

impl Displaced {
    /// Removes what was moved aside. `dest` is the folder it sits in.
    fn remove(self, ctx: &Ctx, dest: &Folder) {
        #[cfg(test)]
        tests::BEFORE_REPLACE_CLEANUP.with(|hook| {
            if let Some(hook) = hook.take() {
                hook(&self.path);
            }
        });
        if let Some(slot) = &self.slot {
            // A shared guard keeps serv from re-keying the slot during cleanup and lets mkdir
            // and upload placement proceed.
            let _mutation = MOVE_GATE.read().unwrap_or_else(PoisonError::into_inner);
            if ctx.partials.is_registered(&self.path, slot)
                && ctx
                    .base(&self.path)
                    .is_ok_and(|root| remove_folder(root, &self.path).is_ok())
            {
                ctx.partials.forget(&self.path, slot);
            }
        } else {
            let _ = dest.unlink(OsStr::new(&self.name));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use super::*;
    use crate::access::{Access, Caller, Ops};
    use crate::names::NameFilter;
    use crate::roots::Roots;
    use crate::safe_path::{PathError, Root};

    type CleanupHook = Box<dyn FnOnce(&Path)>;

    thread_local! {
        pub(super) static BEFORE_REPLACE_CLEANUP: std::cell::Cell<Option<CleanupHook>> =
            const { std::cell::Cell::new(None) };
    }

    fn ctx_for(dir: &Path, dotfiles: bool, follow_external: bool) -> Ctx {
        Ctx {
            roots: Arc::new(Roots::single(Root::new(dir).unwrap())),
            target_locks: Arc::default(),
            partials: Arc::default(),
            body_idle_timeout: crate::server::BODY_IDLE_TIMEOUT,
            access: Arc::new(Access::from_flags(Ops::WRITE, &[], false)),
            caller: Caller::Anonymous,
            names: Arc::new(NameFilter::new(dotfiles, &[]).unwrap()),
            show_dir: true,
            follow_external,
            mimetypes: None,
            upload_mode: None,
            sibling_exts: Vec::new(),
            webdav: false,
            trash: false,
        }
    }

    /// A temp root, with the usual policy.
    fn setup() -> (tempfile::TempDir, Ctx) {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = ctx_for(tmp.path(), true, false);
        (tmp, ctx)
    }

    fn mkdir(root: &Path, rel: &str) {
        fs::create_dir_all(root.join(rel)).unwrap();
    }

    fn write(root: &Path, rel: &str, body: &str) {
        fs::write(root.join(rel), body).unwrap();
    }

    fn read(root: &Path, rel: &str) -> String {
        fs::read_to_string(root.join(rel)).unwrap()
    }

    #[test]
    fn a_name_that_folds_onto_the_source_is_the_source_even_without_file_identity() {
        use super::super::has_case_alias;

        // What Windows shows: the lookup of `B.txt` answers with `b.txt`'s own metadata, and the
        // folder lists `b.txt` under its actual spelling.
        let (tmp, _) = setup();
        write(tmp.path(), "b.txt", "src");
        assert!(has_case_alias(tmp.path(), "b.txt", "B.txt"));
        // Not when the name does not fold to the source's, or the folder lists it as its own.
        assert!(!has_case_alias(tmp.path(), "b.txt", "c.txt"));
        // On a case-sensitive filesystem a real `B.txt` is listed, so it is another entry.
        if !tmp.path().join("B.txt").exists() {
            write(tmp.path(), "B.txt", "different");
            assert!(!has_case_alias(tmp.path(), "b.txt", "B.txt"));
        }
    }

    #[test]
    fn a_file_moves_into_a_folder() {
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "d");
        write(tmp.path(), "a.txt", "hello");
        let e = move_entry(&ctx, "/a.txt", "/d/").unwrap();
        assert_eq!(e.path, "/d/a.txt");
        assert_eq!(e.name, "a.txt");
        assert!(!e.is_dir);
        assert!(!tmp.path().join("a.txt").exists());
        assert_eq!(read(tmp.path(), "d/a.txt"), "hello");
    }

    #[test]
    fn case_only_rename_works_for_rename_and_move() {
        let (tmp, ctx) = setup();
        write(tmp.path(), "source", "original");

        let entry = super::super::rename(&ctx, "/source", "Source").unwrap();
        assert_eq!(entry.name, "Source");
        assert_eq!(
            fs::read_dir(tmp.path())
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .file_name(),
            "Source"
        );

        let (entry, replaced) = move_to(&ctx, "/Source", "/", Some("SOURCE"), false).unwrap();
        assert_eq!(entry.name, "SOURCE");
        assert!(!replaced);
        assert_eq!(
            fs::read_dir(tmp.path())
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .file_name(),
            "SOURCE"
        );
        assert_eq!(read(tmp.path(), "SOURCE"), "original");
    }

    #[cfg(unix)]
    #[test]
    fn case_only_rename_works_with_another_hard_link() {
        let (tmp, ctx) = setup();
        write(tmp.path(), "source", "original");
        mkdir(tmp.path(), "other");
        fs::hard_link(tmp.path().join("source"), tmp.path().join("other/link")).unwrap();

        let (src, _) = move_source(&ctx, "/source").unwrap();
        let found = fs::symlink_metadata(tmp.path().join("Source")).unwrap_or_else(|err| {
            assert_eq!(err.kind(), io::ErrorKind::NotFound);
            // On a case-sensitive test volume, supply the metadata an alias lookup would return.
            fs::symlink_metadata(&src.path).unwrap()
        });
        assert!(is_the_source(&src, "Source", &Stat::from(&found)));

        let entry = super::super::rename(&ctx, "/source", "Source").unwrap();
        assert_eq!(entry.name, "Source");
        let (entry, replaced) = move_to(&ctx, "/Source", "/", Some("SOURCE"), false).unwrap();
        assert_eq!(entry.name, "SOURCE");
        assert!(!replaced);
        assert!(
            fs::read_dir(tmp.path())
                .unwrap()
                .any(|entry| { entry.unwrap().file_name() == "SOURCE" })
        );
        let renamed = fs::symlink_metadata(tmp.path().join("SOURCE")).unwrap();
        let link = fs::symlink_metadata(tmp.path().join("other/link")).unwrap();
        assert_eq!(
            super::super::file_id(&renamed),
            super::super::file_id(&link)
        );
        assert_eq!(read(tmp.path(), "other/link"), "original");
    }

    #[cfg(unix)]
    #[test]
    fn case_variant_that_is_a_separate_hard_link_conflicts() {
        let (tmp, ctx) = setup();
        write(tmp.path(), "source", "original");
        let target = tmp.path().join("Source");
        // Only a case-sensitive volume can store both spellings as separate entries.
        if target.exists() {
            return;
        }
        fs::hard_link(tmp.path().join("source"), &target).unwrap();

        let renamed = super::super::rename(&ctx, "/source", "Source");
        assert!(
            matches!(renamed, Err(WriteError::Conflict(_))),
            "{renamed:?}"
        );
        let moved = move_to(&ctx, "/source", "/", Some("Source"), false);
        assert!(
            matches!(moved, Err(WriteError::Conflict(CLASH))),
            "{moved:?}"
        );
        assert_eq!(read(tmp.path(), "source"), "original");
        assert_eq!(read(tmp.path(), "Source"), "original");
    }

    #[test]
    #[cfg(unix)]
    fn rename_refuses_a_separately_named_hard_link() {
        let (tmp, ctx) = setup();
        write(tmp.path(), "source", "original");
        fs::hard_link(tmp.path().join("source"), tmp.path().join("target")).unwrap();

        let result = super::super::rename(&ctx, "/source", "target");
        assert!(matches!(result, Err(WriteError::Conflict(_))), "{result:?}");
        assert_eq!(read(tmp.path(), "source"), "original");
        assert_eq!(read(tmp.path(), "target"), "original");
    }

    #[test]
    #[cfg(unix)]
    fn move_without_overwrite_refuses_a_separately_named_hard_link() {
        let (tmp, ctx) = setup();
        write(tmp.path(), "source", "original");
        fs::hard_link(tmp.path().join("source"), tmp.path().join("target")).unwrap();

        let result = move_to(&ctx, "/source", "/", Some("target"), false);
        assert!(
            matches!(result, Err(WriteError::Conflict(CLASH))),
            "{result:?}"
        );
        assert_eq!(read(tmp.path(), "source"), "original");
        assert_eq!(read(tmp.path(), "target"), "original");
    }

    #[test]
    fn move_commit_refuses_an_occupied_destination() {
        let (tmp, ctx) = setup();
        write(tmp.path(), "source", "original");
        write(tmp.path(), "target", "existing");
        let (src, id) = move_source(&ctx, "/source").unwrap();
        let dest = Folder::at(tmp.path()).unwrap();

        let result = commit_move(&ctx, &src, id, &dest, "target", None, false);
        assert!(
            matches!(result, Err(WriteError::Conflict(CLASH))),
            "{result:?}"
        );
        assert_eq!(read(tmp.path(), "source"), "original");
        assert_eq!(read(tmp.path(), "target"), "existing");
    }

    #[test]
    fn a_source_replaced_after_lookup_is_a_conflict() {
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "d");
        write(tmp.path(), "source", "hello");
        let (src, id) = move_source(&ctx, "/source").unwrap();
        fs::rename(&src.path, tmp.path().join("original")).unwrap();

        let target = tmp.path().join("d/source");
        let dest = Folder::at(&tmp.path().join("d")).unwrap();
        let assert_conflict = || {
            let result = commit_move(&ctx, &src, id, &dest, "source", None, false);
            assert!(
                matches!(result, Err(WriteError::Conflict(SOURCE_CHANGED))),
                "{result:?}"
            );
            assert!(!target.exists());
        };
        mkdir(tmp.path(), "source");
        assert_conflict();
        assert!(src.path.is_dir());
        fs::remove_dir(&src.path).unwrap();
        write(tmp.path(), "source", "replacement");
        assert_conflict();
        assert_eq!(read(tmp.path(), "source"), "replacement");
        fs::remove_file(&src.path).unwrap();
        assert_conflict();
    }

    #[test]
    fn a_prepared_webdav_move_refuses_a_changed_source() {
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "d");
        write(tmp.path(), "source", "original");
        let prepared = prepare_move(&ctx, "/source", "/d", Some("target"), false).unwrap();
        super::super::rename(&ctx, "/source", "original").unwrap();
        write(tmp.path(), "source", "replacement");

        let result = prepared.execute(&ctx);
        assert!(
            matches!(result, Err(WriteError::Conflict(SOURCE_CHANGED))),
            "{result:?}"
        );
        assert_eq!(read(tmp.path(), "source"), "replacement");
        assert!(!tmp.path().join("d/target").exists());
    }

    #[test]
    fn sweep_finds_an_aside_after_its_ancestor_is_renamed_before_cleanup() {
        use std::time::{Duration, SystemTime};

        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "parent/dst");
        mkdir(tmp.path(), "src");
        write(tmp.path(), "parent/dst/old.txt", "old");
        let rename_ctx = ctx.clone();
        BEFORE_REPLACE_CLEANUP.set(Some(Box::new(move |_| {
            super::super::rename(&rename_ctx, "/parent/", "renamed").unwrap();
        })));
        move_to(&ctx, "/src/", "/parent/", Some("dst"), true).unwrap();
        let parent = tmp.path().join("renamed");
        assert_eq!(fs::read_dir(&parent).unwrap().count(), 2);
        let expiry = Duration::from_secs(60);
        assert_eq!(
            ctx.partials
                .sweep(ctx.canon(), SystemTime::now() + 2 * expiry, expiry),
            usize::from(cfg!(unix))
        );
        assert_eq!(
            fs::read_dir(&parent).unwrap().count(),
            if cfg!(unix) { 1 } else { 2 }
        );
        assert!(parent.join("dst").is_dir());
    }

    #[test]
    fn an_unrelated_mkdir_finishes_during_webdav_move_cleanup() {
        use std::{sync::mpsc, thread, time::Duration};

        let (tmp, ctx) = setup();
        let root = tmp.path();
        mkdir(root, "src");
        mkdir(root, "dst");
        mkdir(root, "unrelated");
        write(root, "src/new.txt", "new");
        write(root, "dst/old.txt", "old");
        let prepared = prepare_move(&ctx, "/src", "/", Some("dst"), true).unwrap();

        thread::scope(|scope| {
            let (cleanup_started, started) = mpsc::channel();
            let (resume_cleanup, resume) = mpsc::channel::<()>();
            let ctx = &ctx;
            let mover = scope.spawn(move || {
                BEFORE_REPLACE_CLEANUP.set(Some(Box::new(move |aside| {
                    cleanup_started.send(aside.to_owned()).unwrap();
                    let _ = resume.recv();
                })));
                prepared.execute(ctx).unwrap()
            });
            let timeout = Duration::from_secs(5);
            let aside = started.recv_timeout(timeout).unwrap();
            assert_eq!(read(root, "dst/new.txt"), "new");
            assert_eq!(read(&aside, "old.txt"), "old");

            let (mkdir_done, done) = mpsc::channel();
            scope.spawn(move || {
                let _ = mkdir_done.send(super::super::mkdir(ctx, "/unrelated", "new"));
            });
            let result = done.recv_timeout(timeout);
            drop(resume_cleanup);
            assert!(mover.join().unwrap().1);
            assert_eq!(aside.exists(), !cfg!(unix));
            let entry = result
                .expect("mkdir waited for replacement cleanup")
                .unwrap();
            assert_eq!(entry.path, "/unrelated/new/");
            assert!(root.join("unrelated/new").is_dir());
        });
    }

    #[test]
    fn a_folder_moves_with_its_children() {
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "src/inner");
        mkdir(tmp.path(), "dst");
        write(tmp.path(), "src/one.txt", "1");
        write(tmp.path(), "src/inner/two.txt", "2");
        let e = move_entry(&ctx, "/src/", "/dst/").unwrap();
        assert_eq!(e.path, "/dst/src/");
        assert!(e.is_dir);
        assert!(!tmp.path().join("src").exists());
        assert_eq!(read(tmp.path(), "dst/src/one.txt"), "1");
        assert_eq!(read(tmp.path(), "dst/src/inner/two.txt"), "2");
    }

    #[test]
    fn an_entry_moves_into_the_root() {
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "d");
        write(tmp.path(), "d/a.txt", "x");
        let e = move_entry(&ctx, "/d/a.txt", "/").unwrap();
        assert_eq!(e.path, "/a.txt");
        assert_eq!(read(tmp.path(), "a.txt"), "x");
        assert!(!tmp.path().join("d/a.txt").exists());
    }

    #[test]
    fn dest_works_with_and_without_a_trailing_slash() {
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "d");
        write(tmp.path(), "a.txt", "a");
        write(tmp.path(), "b.txt", "b");
        assert_eq!(move_entry(&ctx, "/a.txt", "/d").unwrap().path, "/d/a.txt");
        assert_eq!(move_entry(&ctx, "/b.txt", "/d/").unwrap().path, "/d/b.txt");
    }

    #[test]
    fn a_percent_encoded_name_with_a_space_moves() {
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "my dir");
        write(tmp.path(), "a b.txt", "x");
        let e = move_entry(&ctx, "/a%20b.txt", "/my%20dir/").unwrap();
        assert_eq!(e.name, "a b.txt");
        assert_eq!(e.path, "/my dir/a b.txt");
        assert_eq!(read(tmp.path(), "my dir/a b.txt"), "x");
    }

    #[test]
    fn a_clash_with_a_file_is_a_conflict() {
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "d");
        write(tmp.path(), "a.txt", "new");
        write(tmp.path(), "d/a.txt", "old");
        let err = move_entry(&ctx, "/a.txt", "/d/").unwrap_err();
        assert!(matches!(err, WriteError::Conflict(_)), "{err:?}");
        assert_eq!(read(tmp.path(), "a.txt"), "new");
        assert_eq!(read(tmp.path(), "d/a.txt"), "old");
    }

    #[test]
    fn a_clash_with_a_folder_is_a_conflict() {
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "d/x");
        mkdir(tmp.path(), "x");
        write(tmp.path(), "x/mine.txt", "m");
        write(tmp.path(), "d/x/theirs.txt", "t");
        // The same name for a folder (moved) and for a file (moving onto a folder).
        let err = move_entry(&ctx, "/x/", "/d/").unwrap_err();
        assert!(matches!(err, WriteError::Conflict(_)), "{err:?}");
        write(tmp.path(), "y", "file");
        mkdir(tmp.path(), "d/y");
        let err = move_entry(&ctx, "/y", "/d/").unwrap_err();
        assert!(matches!(err, WriteError::Conflict(_)), "{err:?}");
        assert_eq!(read(tmp.path(), "x/mine.txt"), "m");
        assert_eq!(read(tmp.path(), "d/x/theirs.txt"), "t");
        assert_eq!(read(tmp.path(), "y"), "file");
        assert!(tmp.path().join("d/y").is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn a_clash_with_a_symlink_is_a_conflict() {
        use std::os::unix::fs::symlink;
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "d");
        write(tmp.path(), "a.txt", "new");
        write(tmp.path(), "real", "real");
        symlink("../real", tmp.path().join("d/a.txt")).unwrap();
        // A broken link holds the name too.
        write(tmp.path(), "b.txt", "b");
        symlink("nowhere", tmp.path().join("d/b.txt")).unwrap();
        for p in ["/a.txt", "/b.txt"] {
            let err = move_entry(&ctx, p, "/d/").unwrap_err();
            assert!(matches!(err, WriteError::Conflict(_)), "{p}: {err:?}");
        }
        assert_eq!(read(tmp.path(), "a.txt"), "new");
        assert_eq!(read(tmp.path(), "b.txt"), "b");
        assert_eq!(read(tmp.path(), "real"), "real");
        assert!(
            fs::symlink_metadata(tmp.path().join("d/a.txt"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[test]
    fn the_same_folder_is_a_conflict() {
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "d/sub");
        write(tmp.path(), "d/a.txt", "a");
        write(tmp.path(), "top.txt", "t");
        for (p, dest) in [
            ("/d/a.txt", "/d/"),
            ("/d/a.txt", "/d"),
            ("/top.txt", "/"),
            ("/d/sub/", "/d/"),
        ] {
            let err = move_entry(&ctx, p, dest).unwrap_err();
            assert!(
                matches!(err, WriteError::Conflict(_)),
                "{p} {dest}: {err:?}"
            );
        }
        assert_eq!(read(tmp.path(), "d/a.txt"), "a");
        assert!(tmp.path().join("d/sub").is_dir());
    }

    #[test]
    fn a_folder_cannot_go_into_itself_or_its_subtree() {
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "a/b/c/d");
        write(tmp.path(), "a/b/c/d/f.txt", "f");
        for dest in ["/a/", "/a", "/a/b/", "/a/b/c/d/"] {
            let err = move_entry(&ctx, "/a/", dest).unwrap_err();
            assert!(matches!(err, WriteError::BadRequest(_)), "{dest}: {err:?}");
        }
        assert_eq!(read(tmp.path(), "a/b/c/d/f.txt"), "f");
        assert!(!tmp.path().join("a/a").exists());
    }

    #[test]
    fn a_folder_goes_into_a_sibling_that_shares_its_name_prefix() {
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "a");
        mkdir(tmp.path(), "ab");
        write(tmp.path(), "a/f.txt", "f");
        let e = move_entry(&ctx, "/a/", "/ab/").unwrap();
        assert_eq!(e.path, "/ab/a/");
        assert_eq!(read(tmp.path(), "ab/a/f.txt"), "f");
    }

    #[test]
    fn the_root_cannot_be_moved() {
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "d");
        for p in ["/", ""] {
            let err = move_entry(&ctx, p, "/d/").unwrap_err();
            assert!(matches!(err, WriteError::BadRequest(_)), "{p:?}: {err:?}");
        }
    }

    #[test]
    fn a_missing_source_or_dest_is_not_found() {
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "d");
        write(tmp.path(), "a.txt", "a");
        let err = move_entry(&ctx, "/nope.txt", "/d/").unwrap_err();
        assert!(
            matches!(err, WriteError::Path(PathError::NotFound)),
            "{err:?}"
        );
        let err = move_entry(&ctx, "/a.txt", "/nope/").unwrap_err();
        assert!(
            matches!(err, WriteError::Path(PathError::NotFound)),
            "{err:?}"
        );
        assert_eq!(read(tmp.path(), "a.txt"), "a");
    }

    #[test]
    fn a_file_as_dest_is_a_bad_request() {
        let (tmp, ctx) = setup();
        write(tmp.path(), "a.txt", "a");
        write(tmp.path(), "b.txt", "b");
        let err = move_entry(&ctx, "/a.txt", "/b.txt").unwrap_err();
        assert!(matches!(err, WriteError::BadRequest(_)), "{err:?}");
        assert_eq!(read(tmp.path(), "a.txt"), "a");
        assert_eq!(read(tmp.path(), "b.txt"), "b");
    }

    #[test]
    fn no_dotfiles_hides_dot_sources_and_dot_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = ctx_for(tmp.path(), false, false);
        mkdir(tmp.path(), "d");
        mkdir(tmp.path(), ".hidden");
        write(tmp.path(), ".secret", "s");
        write(tmp.path(), "a.txt", "a");
        let err = move_entry(&ctx, "/.secret", "/d/").unwrap_err();
        assert!(
            matches!(err, WriteError::Path(PathError::NotFound)),
            "{err:?}"
        );
        let err = move_entry(&ctx, "/a.txt", "/.hidden/").unwrap_err();
        assert!(
            matches!(err, WriteError::Path(PathError::NotFound)),
            "{err:?}"
        );
        assert_eq!(read(tmp.path(), ".secret"), "s");
        assert_eq!(read(tmp.path(), "a.txt"), "a");
        assert!(!tmp.path().join(".hidden/a.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_moves_as_the_link() {
        use std::os::unix::fs::symlink;
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "d");
        mkdir(tmp.path(), "real_dir");
        write(tmp.path(), "real.txt", "r");
        write(tmp.path(), "real_dir/in.txt", "i");
        symlink("real.txt", tmp.path().join("file_link")).unwrap();
        symlink("real_dir", tmp.path().join("dir_link")).unwrap();

        let e = move_entry(&ctx, "/file_link", "/d/").unwrap();
        assert!(e.is_symlink);
        assert_eq!(e.path, "/d/file_link");
        let e = move_entry(&ctx, "/dir_link/", "/d/").unwrap();
        assert!(e.is_symlink);

        for name in ["file_link", "dir_link"] {
            assert!(!tmp.path().join(name).exists());
            assert!(
                fs::symlink_metadata(tmp.path().join("d").join(name))
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
        }
        assert_eq!(read(tmp.path(), "real.txt"), "r");
        assert_eq!(read(tmp.path(), "real_dir/in.txt"), "i");
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_into_a_link_to_its_own_subtree_is_refused() {
        use std::os::unix::fs::symlink;
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "a/b");
        write(tmp.path(), "a/b/f.txt", "f");
        symlink("a/b", tmp.path().join("shortcut")).unwrap();
        let err = move_entry(&ctx, "/a/", "/shortcut/").unwrap_err();
        assert!(matches!(err, WriteError::BadRequest(_)), "{err:?}");
        assert_eq!(read(tmp.path(), "a/b/f.txt"), "f");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_folder_as_dest_lands_in_the_real_folder() {
        use std::os::unix::fs::symlink;
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "real");
        write(tmp.path(), "a.txt", "a");
        symlink("real", tmp.path().join("alias")).unwrap();
        let e = move_entry(&ctx, "/a.txt", "/alias/").unwrap();
        // The response names the path as requested, like mkdir and upload do.
        assert_eq!(e.path, "/alias/a.txt");
        assert_eq!(read(tmp.path(), "real/a.txt"), "a");
        assert!(!tmp.path().join("a.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn dest_through_a_link_out_of_the_root_is_forbidden() {
        use std::os::unix::fs::symlink;
        let outside = tempfile::tempdir().unwrap();
        write(outside.path(), "keep.txt", "k");
        let tmp = tempfile::tempdir().unwrap();
        write(tmp.path(), "a.txt", "a");
        symlink(outside.path(), tmp.path().join("out")).unwrap();
        for follow in [false, true] {
            let ctx = ctx_for(tmp.path(), true, follow);
            let err = move_entry(&ctx, "/a.txt", "/out/").unwrap_err();
            assert!(
                matches!(err, WriteError::Path(PathError::Forbidden)),
                "follow={follow}: {err:?}"
            );
            assert_eq!(read(tmp.path(), "a.txt"), "a");
            assert!(!outside.path().join("a.txt").exists());
            assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 1);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_relative_link_that_would_leave_the_root_is_forbidden() {
        use std::os::unix::fs::symlink;
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "a/b");
        mkdir(tmp.path(), "a/deep/er");
        // `up` reaches the root from `a/b`, but would reach past it from `/`.
        symlink("..", tmp.path().join("a/b/up")).unwrap();
        symlink("../..", tmp.path().join("a/b/top")).unwrap();
        let err = move_entry(&ctx, "/a/b/up", "/").unwrap_err();
        assert!(
            matches!(err, WriteError::Path(PathError::Forbidden)),
            "{err:?}"
        );
        // Still in place, and still moving where it stays inside.
        assert!(fs::symlink_metadata(tmp.path().join("a/b/up")).is_ok());
        assert!(!tmp.path().join("up").exists());
        let e = move_entry(&ctx, "/a/b/top", "/a/deep/er/").unwrap();
        assert_eq!(e.path, "/a/deep/er/top/");
        let e = move_entry(&ctx, "/a/b/up", "/a/deep/").unwrap();
        assert!(e.is_symlink);
    }

    #[test]
    fn escapes_root_counts_dots_against_the_depth() {
        let root = Path::new("/r");
        let at = |dir: &str, t: &str| escapes_root(root, Path::new(dir), Path::new(t));
        assert!(at("/r", ".."));
        assert!(at("/r/a", "../.."));
        assert!(at("/r/a", "b/../../.."));
        assert!(!at("/r/a", ".."));
        assert!(!at("/r/a/b", "../../x"));
        assert!(!at("/r", "x/../y"));
        assert!(!at("/r", "./a"));
    }

    #[cfg(unix)]
    #[test]
    fn dest_reached_through_the_moved_link_is_refused() {
        use std::os::unix::fs::symlink;
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "real/inner");
        symlink("real", tmp.path().join("link2")).unwrap();
        for dest in ["/link2/", "/link2", "/link2/inner/", "/link2/./inner"] {
            let err = move_entry(&ctx, "/link2", dest).unwrap_err();
            assert!(matches!(err, WriteError::BadRequest(_)), "{dest}: {err:?}");
        }
        assert!(fs::symlink_metadata(tmp.path().join("link2")).is_ok());
        assert!(!tmp.path().join("real/link2").exists());
    }

    #[test]
    fn a_file_named_as_a_folder_is_a_bad_request() {
        let (tmp, ctx) = setup();
        write(tmp.path(), "a.txt", "a");
        write(tmp.path(), "b.txt", "b");
        for dest in ["/b.txt", "/b.txt/"] {
            let err = move_entry(&ctx, "/a.txt", dest).unwrap_err();
            assert!(matches!(err, WriteError::BadRequest(_)), "{dest}: {err:?}");
        }
        // A name that doesn't exist is still not found.
        let err = move_entry(&ctx, "/a.txt", "/nope.txt/").unwrap_err();
        assert!(
            matches!(err, WriteError::Path(PathError::NotFound)),
            "{err:?}"
        );
    }

    /// A context that holds exactly `ops`.
    fn ctx_with(dir: &Path, ops: Ops) -> Ctx {
        let mut ctx = ctx_for(dir, true, false);
        ctx.access = Arc::new(Access::from_flags(ops, &[], false));
        ctx
    }

    #[test]
    fn move_to_renames_in_place() {
        let (tmp, ctx) = setup();
        write(tmp.path(), "a.txt", "a");
        let (e, replaced) = move_to(&ctx, "/a.txt", "/", Some("b.txt"), false).unwrap();
        assert_eq!(e.path, "/b.txt");
        assert!(!replaced);
        assert!(!tmp.path().join("a.txt").exists());
        assert_eq!(read(tmp.path(), "b.txt"), "a");
        // The same name in the same folder is still nothing to do.
        let err = move_to(&ctx, "/b.txt", "/", Some("b.txt"), true).unwrap_err();
        assert!(matches!(err, WriteError::Conflict(_)), "{err:?}");
    }

    #[test]
    fn move_to_moves_and_renames_at_once() {
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "d");
        mkdir(tmp.path(), "src/inner");
        write(tmp.path(), "a.txt", "a");
        write(tmp.path(), "src/inner/f.txt", "f");
        let (e, _) = move_to(&ctx, "/a.txt", "/d/", Some("z.txt"), false).unwrap();
        assert_eq!(e.path, "/d/z.txt");
        assert_eq!(read(tmp.path(), "d/z.txt"), "a");
        let (e, _) = move_to(&ctx, "/src/", "/d", Some("moved"), false).unwrap();
        assert!(e.is_dir);
        assert_eq!(read(tmp.path(), "d/moved/inner/f.txt"), "f");
        assert!(!tmp.path().join("src").exists());
    }

    #[test]
    fn move_to_checks_the_new_name() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = ctx_for(tmp.path(), false, false);
        write(tmp.path(), "a.txt", "a");
        for bad in ["", "..", "x/y"] {
            let err = move_to(&ctx, "/a.txt", "/", Some(bad), true).unwrap_err();
            assert!(matches!(err, WriteError::Path(_)), "{bad:?}: {err:?}");
        }
        for hidden in [".dot", ".serv-upload-x.part"] {
            let err = move_to(&ctx, "/a.txt", "/", Some(hidden), true).unwrap_err();
            assert!(matches!(err, WriteError::Forbidden(_)), "{hidden}: {err:?}");
        }
        assert_eq!(read(tmp.path(), "a.txt"), "a");
    }

    #[test]
    fn move_to_without_overwrite_refuses_a_taken_name() {
        let (tmp, ctx) = setup();
        write(tmp.path(), "a.txt", "a");
        write(tmp.path(), "b.txt", "b");
        let err = move_to(&ctx, "/a.txt", "/", Some("b.txt"), false).unwrap_err();
        assert!(matches!(err, WriteError::Conflict(CLASH)), "{err:?}");
        assert_eq!(read(tmp.path(), "a.txt"), "a");
        assert_eq!(read(tmp.path(), "b.txt"), "b");
    }

    #[test]
    fn move_to_replaces_a_file_with_a_file() {
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "d");
        write(tmp.path(), "a.txt", "new");
        write(tmp.path(), "d/a.txt", "old");
        let (e, replaced) = move_to(&ctx, "/a.txt", "/d/", None, true).unwrap();
        assert!(replaced);
        assert_eq!(e.path, "/d/a.txt");
        assert_eq!(read(tmp.path(), "d/a.txt"), "new");
        assert!(!tmp.path().join("a.txt").exists());
        // Nothing is left behind in the folder.
        assert_eq!(fs::read_dir(tmp.path().join("d")).unwrap().count(), 1);
    }

    #[test]
    fn move_to_replaces_folders_and_across_kinds() {
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "src");
        mkdir(tmp.path(), "dst/x/deep");
        write(tmp.path(), "src/f.txt", "f");
        write(tmp.path(), "dst/x/deep/old.txt", "old");
        // A folder over a non-empty folder.
        let (_, replaced) = move_to(&ctx, "/src/", "/dst/", Some("x"), true).unwrap();
        assert!(replaced);
        assert_eq!(read(tmp.path(), "dst/x/f.txt"), "f");
        assert!(!tmp.path().join("dst/x/deep").exists());
        // A file over a folder, then a folder over a file.
        write(tmp.path(), "file", "F");
        let (_, replaced) = move_to(&ctx, "/file", "/dst/", Some("x"), true).unwrap();
        assert!(replaced);
        assert_eq!(read(tmp.path(), "dst/x"), "F");
        mkdir(tmp.path(), "dir");
        write(tmp.path(), "dir/in.txt", "i");
        let (_, replaced) = move_to(&ctx, "/dir/", "/dst/", Some("x"), true).unwrap();
        assert!(replaced);
        assert_eq!(read(tmp.path(), "dst/x/in.txt"), "i");
        assert_eq!(
            fs::read_dir(tmp.path().join("dst")).unwrap().count(),
            if cfg!(unix) { 1 } else { 3 }
        );
    }

    #[test]
    fn move_to_replacing_needs_delete_at_the_destination() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = ctx_with(tmp.path(), Ops::of(Op::Rename));
        write(tmp.path(), "a.txt", "new");
        write(tmp.path(), "b.txt", "old");
        let err = move_to(&ctx, "/a.txt", "/", Some("b.txt"), true).unwrap_err();
        assert!(
            matches!(err, WriteError::Denied { op: Op::Delete, .. }),
            "{err:?}"
        );
        assert_eq!(read(tmp.path(), "a.txt"), "new");
        assert_eq!(read(tmp.path(), "b.txt"), "old");
        // With `delete` too it goes through; a free name never needed it.
        let ctx = ctx_with(tmp.path(), Ops::of(Op::Rename).with(Op::Delete));
        move_to(&ctx, "/a.txt", "/", Some("b.txt"), true).unwrap();
        assert_eq!(read(tmp.path(), "b.txt"), "new");
        let ctx = ctx_with(tmp.path(), Ops::of(Op::Rename));
        move_to(&ctx, "/b.txt", "/", Some("c.txt"), true).unwrap();
    }

    #[test]
    fn move_to_never_replaces_the_folder_it_comes_from() {
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "a/b");
        write(tmp.path(), "a/b/f.txt", "f");
        let err = move_to(&ctx, "/a/b/", "/", Some("a"), true).unwrap_err();
        assert!(matches!(err, WriteError::BadRequest(_)), "{err:?}");
        assert_eq!(read(tmp.path(), "a/b/f.txt"), "f");
    }

    #[cfg(unix)]
    #[test]
    fn move_to_replacing_a_link_removes_the_link_only() {
        use std::os::unix::fs::symlink;
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "real");
        write(tmp.path(), "real/keep.txt", "k");
        write(tmp.path(), "a.txt", "a");
        symlink("real", tmp.path().join("alias")).unwrap();
        let (_, replaced) = move_to(&ctx, "/a.txt", "/", Some("alias"), true).unwrap();
        assert!(replaced);
        assert_eq!(read(tmp.path(), "alias"), "a");
        assert_eq!(read(tmp.path(), "real/keep.txt"), "k");
    }

    #[test]
    fn move_to_refuses_a_pinned_destination_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let mut ctx = ctx_for(tmp.path(), true, false);
        ctx.access = Arc::new(Access::from_flags(
            Ops::WRITE,
            &[(PathBuf::from("pin"), Ops::WRITE)],
            false,
        ));
        mkdir(tmp.path(), "pin");
        write(tmp.path(), "pin/f.txt", "f");
        mkdir(tmp.path(), "plain");
        let err = move_to(&ctx, "/plain/", "/", Some("pin"), true).unwrap_err();
        assert!(matches!(err, WriteError::Forbidden(_)), "{err:?}");
        assert_eq!(read(tmp.path(), "pin/f.txt"), "f");
    }

    /// Runs `swap` at the start of the `n`th next folder open (0 is the next), which is after
    /// the path policy passes ran.
    #[cfg(unix)]
    fn before_nth_open(n: usize, swap: impl FnOnce() + 'static) {
        use super::super::folder::BEFORE_OPEN;
        if n == 0 {
            BEFORE_OPEN.set(Some(Box::new(move |_| swap())));
        } else {
            BEFORE_OPEN.set(Some(Box::new(move |_| before_nth_open(n - 1, swap))));
        }
    }

    /// `root/rel` replaced by a link to the folder `outside`.
    #[cfg(unix)]
    fn swap_for_link(root: &Path, rel: &str, outside: &Path) -> impl FnOnce() + 'static {
        let (path, outside) = (root.join(rel), outside.to_path_buf());
        move || {
            fs::remove_dir_all(&path).unwrap();
            std::os::unix::fs::symlink(&outside, &path).unwrap();
        }
    }

    #[cfg(unix)]
    fn assert_path_changed<T: std::fmt::Debug>(result: WriteResult<T>) {
        assert!(
            matches!(
                result,
                Err(WriteError::Conflict(super::super::folder::PATH_CHANGED))
            ),
            "{result:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_destination_swapped_for_a_link_is_refused() {
        let (tmp, ctx) = setup();
        let outside = tempfile::tempdir().unwrap();
        let root = ctx.canon().to_path_buf();
        mkdir(&root, "d");
        write(&root, "a.txt", "hello");
        // The first open is the source's folder, the second the destination.
        before_nth_open(1, swap_for_link(&root, "d", outside.path()));

        assert_path_changed(move_to(&ctx, "/a.txt", "/d", None, false));
        assert_eq!(read(tmp.path(), "a.txt"), "hello");
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn a_source_folder_swapped_for_a_link_is_refused() {
        let (_tmp, ctx) = setup();
        let outside = tempfile::tempdir().unwrap();
        let root = ctx.canon().to_path_buf();
        mkdir(&root, "sub");
        mkdir(&root, "d");
        write(outside.path(), "a.txt", "outside");
        write(&root, "sub/a.txt", "inside");
        before_nth_open(0, swap_for_link(&root, "sub", outside.path()));

        assert_path_changed(move_to(&ctx, "/sub/a.txt", "/d", None, false));
        assert_eq!(read(outside.path(), "a.txt"), "outside");
        assert!(!root.join("d/a.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_source_folder_replaced_by_a_new_one_moves_nothing() {
        let (_tmp, ctx) = setup();
        let root = ctx.canon().to_path_buf();
        mkdir(&root, "sub");
        mkdir(&root, "d");
        write(&root, "sub/a.txt", "inside");
        let (sub, old) = (root.join("sub"), root.join("old"));
        before_nth_open(0, move || {
            fs::rename(&sub, &old).unwrap();
            fs::create_dir(&sub).unwrap();
        });

        let result = move_to(&ctx, "/sub/a.txt", "/d", None, false);
        assert!(
            matches!(result, Err(WriteError::Path(PathError::NotFound))),
            "{result:?}"
        );
        assert_eq!(read(&root, "old/a.txt"), "inside");
        assert!(!root.join("d/a.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_prepared_move_refuses_a_destination_swapped_for_a_link() {
        let (tmp, ctx) = setup();
        let outside = tempfile::tempdir().unwrap();
        mkdir(tmp.path(), "d");
        write(tmp.path(), "a.txt", "hello");
        let prepared = prepare_move(&ctx, "/a.txt", "/d", Some("b.txt"), false).unwrap();
        swap_for_link(ctx.canon(), "d", outside.path())();

        // The name-based policy pass may refuse first; either way nothing leaves the root.
        assert!(prepared.execute(&ctx).is_err());
        assert_eq!(read(tmp.path(), "a.txt"), "hello");
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn replacing_a_folder_in_a_destination_swapped_for_a_link_changes_nothing() {
        let (_tmp, ctx) = setup();
        let outside = tempfile::tempdir().unwrap();
        let root = ctx.canon().to_path_buf();
        mkdir(&root, "d/a");
        mkdir(&root, "a");
        write(&root, "a/f.txt", "source");
        mkdir(outside.path(), "a");
        write(outside.path(), "a/f.txt", "outside");
        // Opens: the source's folder, the destination, then the replaced entry's folder.
        before_nth_open(2, swap_for_link(&root, "d", outside.path()));

        assert_path_changed(move_to(&ctx, "/a", "/d", None, true));
        assert_eq!(read(&root, "a/f.txt"), "source");
        assert_eq!(read(outside.path(), "a/f.txt"), "outside");
        let names: Vec<_> = fs::read_dir(outside.path()).unwrap().collect();
        assert_eq!(names.len(), 1);
    }
}
