//! Write mode: upload, mkdir, rename, delete.
//!
//! Which of them a caller may do is decided in [`crate::api::fs`]; [`prepare_upload`] also
//! takes the caller's operations, because an upload may need `mkdir` and `delete` too.
//!
//! The filesystem side of the `/__serv/api/fs/*` routes. Everything here is blocking; the
//! handlers in [`crate::api::fs`] call it from `spawn_blocking`. Every path is resolved with
//! the follow flag off, so writes never leave the root through a symlink.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use percent_encoding::percent_decode_str;

use crate::access::{Op, Ops};
use crate::api::list::Entry;
use crate::files::mime;
use crate::safe_path::{self, PathError, ResolveOpts, Resolved, Root};

/// Why a write failed. [`crate::api::fs`] maps each variant to the JSON error shape.
#[derive(Debug)]
pub enum WriteError {
    Path(PathError),
    BadRequest(&'static str),
    Forbidden(&'static str),
    Conflict(&'static str),
    TooLarge,
    Io(io::Error),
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

/// What every write op needs from the app state.
#[derive(Debug, Clone)]
pub struct Ctx {
    pub root: std::sync::Arc<Root>,
    /// False with `--no-dotfiles`: dotfile names and parents are refused.
    pub dotfiles: bool,
    pub mimetypes: Option<PathBuf>,
}

impl Ctx {
    /// Parents resolve with the dotfile policy applied and the follow flag always off.
    fn opts(&self) -> ResolveOpts {
        ResolveOpts {
            allow_dotfiles: self.dotfiles,
            follow_external_symlinks: false,
        }
    }

    /// Resolves an existing folder that a new entry goes into.
    fn folder(&self, path: &str) -> WriteResult<Resolved> {
        let dir = safe_path::resolve(&self.root, path, &self.opts())?;
        if !dir.is_dir() {
            return Err(WriteError::BadRequest("path must be a folder"));
        }
        Ok(dir)
    }

    /// Refuses new names with a dotfile segment under `--no-dotfiles`.
    fn check_new_name(&self, rel_name: &str) -> WriteResult<()> {
        if !self.dotfiles && rel_name.split('/').any(|s| s.starts_with('.')) {
            return Err(WriteError::Forbidden("dotfiles are disabled"));
        }
        Ok(())
    }

    /// Builds the response Entry for `name` inside the folder `dir_rel`.
    fn entry(&self, dir_rel: &str, name: &str, path: &Path) -> WriteResult<Entry> {
        let lmeta = fs::symlink_metadata(path)?;
        let is_symlink = lmeta.file_type().is_symlink();
        let meta = if is_symlink {
            fs::metadata(path).unwrap_or(lmeta)
        } else {
            lmeta
        };
        let overrides = self.mimetypes.as_deref().map(mime::load_overrides);
        Ok(Entry::new(
            dir_rel,
            name,
            &meta,
            is_symlink,
            overrides.as_deref(),
        ))
    }
}

/// An existing entry found without following its final component, so a symlink is the
/// link itself.
struct Existing {
    parent: Resolved,
    name: String,
    path: PathBuf,
    lmeta: fs::Metadata,
}

/// Locates an existing entry from a percent-encoded request path. The root gives 400.
fn locate(ctx: &Ctx, url_path: &str) -> WriteResult<Existing> {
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
    if !ctx.dotfiles && name.starts_with('.') {
        return Err(WriteError::Path(PathError::NotFound));
    }
    let parent_raw = if parent_raw.is_empty() {
        "/"
    } else {
        parent_raw
    };
    let parent = safe_path::resolve(&ctx.root, parent_raw, &ctx.opts())?;
    if !parent.is_dir() {
        return Err(WriteError::Path(PathError::NotFound));
    }
    let path = parent.fs_path.join(&name);
    let lmeta = fs::symlink_metadata(&path)?;
    Ok(Existing {
        parent,
        name,
        path,
        lmeta,
    })
}

/// `POST mkdir {path, name}`.
pub fn mkdir(ctx: &Ctx, path: &str, name: &str) -> WriteResult<Entry> {
    safe_path::validate_name(name)?;
    ctx.check_new_name(name)?;
    let dir = ctx.folder(path)?;
    let target = safe_path::resolve_new(&ctx.root, path, name)?;
    fs::create_dir(&target).map_err(|e| match e.kind() {
        io::ErrorKind::AlreadyExists => WriteError::Conflict("the name already exists"),
        _ => e.into(),
    })?;
    ctx.entry(&dir.rel, name, &target)
}

/// `POST rename {path, newName}`: within the same folder, never replacing anything.
pub fn rename(ctx: &Ctx, path: &str, new_name: &str) -> WriteResult<Entry> {
    safe_path::validate_name(new_name)?;
    ctx.check_new_name(new_name)?;
    let src = locate(ctx, path)?;
    let dst = src.parent.fs_path.join(new_name);
    match fs::symlink_metadata(&dst) {
        // A case-only rename on a case-insensitive filesystem sees the source itself.
        Ok(m) if !(new_name != src.name && same_file(&src.lmeta, &m)) => {
            return Err(WriteError::Conflict("the new name already exists"));
        }
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    fs::rename(&src.path, &dst)?;
    ctx.entry(&src.parent.rel, new_name, &dst)
}

/// `POST delete {path, recursive}`: permanent. A symlink loses the link only.
pub fn delete(ctx: &Ctx, path: &str, recursive: bool) -> WriteResult<()> {
    let src = locate(ctx, path)?;
    if src.lmeta.is_dir() {
        if recursive {
            // std's remove_dir_all removes links inside the tree without following them.
            fs::remove_dir_all(&src.path)?;
        } else {
            fs::remove_dir(&src.path).map_err(|e| match e.kind() {
                io::ErrorKind::DirectoryNotEmpty => {
                    WriteError::Conflict("the folder isn't empty; pass recursive")
                }
                _ => e.into(),
            })?;
        }
        return Ok(());
    }
    match fs::remove_file(&src.path) {
        Ok(()) => Ok(()),
        // Windows folder symlinks are removed like folders.
        Err(_) if cfg!(windows) && src.lmeta.file_type().is_symlink() => {
            Ok(fs::remove_dir(&src.path)?)
        }
        Err(e) => Err(e.into()),
    }
}

#[cfg(unix)]
fn same_file(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.dev() == b.dev() && a.ino() == b.ino()
}

#[cfg(not(unix))]
fn same_file(_a: &fs::Metadata, _b: &fs::Metadata) -> bool {
    false
}

/// Where an upload lands, worked out before the body is read.
#[derive(Debug)]
pub struct UploadTarget {
    /// Root-relative folder of the new file, ending in `/`.
    pub dir_rel: String,
    pub file_name: String,
    pub target: PathBuf,
    /// The `.serv-upload-<random>.part` file the body streams into.
    pub part: PathBuf,
    pub overwrite: bool,
}

/// Checks an upload against what the caller `can` do. Missing intermediate folders are created
/// with `mkdir`, and refused (creating nothing) without it. `overwrite` is ignored without
/// `delete`, so an existing file is a conflict and keeps its content.
pub fn prepare_upload(
    ctx: &Ctx,
    path: &str,
    rel_name: &str,
    overwrite: bool,
    can: Ops,
) -> WriteResult<UploadTarget> {
    let overwrite = overwrite && can.contains(Op::Delete);
    ctx.check_new_name(rel_name)?;
    let dir = ctx.folder(path)?;
    let target = safe_path::resolve_new(&ctx.root, path, rel_name)?;
    match fs::symlink_metadata(&target) {
        Ok(m) if m.is_dir() => return Err(WriteError::Conflict("a folder has that name")),
        Ok(_) if !overwrite => return Err(WriteError::Conflict("the file already exists")),
        _ => {}
    }
    let (subdirs, file_name) = rel_name.rsplit_once('/').unwrap_or(("", rel_name));
    let Some(target_dir) = target.parent() else {
        return Err(WriteError::BadRequest("invalid name"));
    };
    if can.contains(Op::Mkdir) {
        fs::create_dir_all(target_dir)?;
    } else if !target_dir.is_dir() {
        return Err(WriteError::Forbidden(
            "this upload needs a new folder, and mkdir is not allowed",
        ));
    }
    // Re-check after creating folders, in case a link was swapped in meanwhile.
    let target_dir = fs::canonicalize(target_dir)?;
    if !target_dir.starts_with(&ctx.root.canon) {
        return Err(WriteError::Path(PathError::Forbidden));
    }
    let mut dir_rel = dir.rel;
    if !subdirs.is_empty() {
        dir_rel.push_str(subdirs);
        dir_rel.push('/');
    }
    Ok(UploadTarget {
        dir_rel,
        file_name: file_name.to_string(),
        target: target_dir.join(file_name),
        part: target_dir.join(format!(".serv-upload-{:016x}.part", rand::random::<u64>())),
        overwrite,
    })
}

/// Moves a fully written, fsynced part file into place. Without `overwrite` the move is
/// atomic no-replace (a hard link), so of two concurrent uploads exactly one wins.
pub fn finish_upload(ctx: &Ctx, up: &UploadTarget) -> WriteResult<Entry> {
    if up.overwrite {
        if fs::symlink_metadata(&up.target).is_ok_and(|m| m.is_dir()) {
            return Err(WriteError::Conflict("a folder has that name"));
        }
        fs::rename(&up.part, &up.target)?;
    } else {
        match fs::hard_link(&up.part, &up.target) {
            Ok(()) => {
                let _ = fs::remove_file(&up.part);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                return Err(WriteError::Conflict("the file already exists"));
            }
            // Filesystems without hard links: check, then rename.
            Err(_) => {
                if fs::symlink_metadata(&up.target).is_ok() {
                    return Err(WriteError::Conflict("the file already exists"));
                }
                fs::rename(&up.part, &up.target)?;
            }
        }
    }
    sync_dir(&up.target);
    ctx.entry(&up.dir_rel, &up.file_name, &up.target)
}

/// Best-effort fsync of the folder holding `path`, so the rename is durable.
fn sync_dir(path: &Path) {
    #[cfg(unix)]
    if let Some(dir) = path.parent()
        && let Ok(f) = fs::File::open(dir)
    {
        let _ = f.sync_all();
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Deletes the part file when dropped, so errors, 413s and client disconnects (which drop
/// the handler future) leave nothing behind.
pub struct PartGuard(pub PathBuf);

impl Drop for PartGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
