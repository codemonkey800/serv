//! Folder handles for writes.
//!
//! A [`Folder`] is a descriptor reached from `/` without following any symlink, so work done
//! through it cannot be redirected by a component that is swapped for a link or renamed after
//! the path was checked.

use std::ffi::{CString, OsStr};
use std::io;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

use super::WriteResult;
use crate::safe_path::PathError;

mod unix;

use unix::{DIRECTORY_FLAGS, TRANSIT_ACCESS, owned_fd};

pub(super) use unix::{Directory, open_folder};

/// An open folder and the canonical path it was reached by.
pub(super) struct Folder {
    path: PathBuf,
    fd: OwnedFd,
}

impl Folder {
    /// Open `dir`, a canonical path below `root`, one component at a time from `/`.
    ///
    /// Every component is opened with `O_NOFOLLOW | O_DIRECTORY`, so a link or a non-folder on
    /// the way fails instead of being followed. Ancestors, and the folder itself, are opened
    /// search-only (`O_PATH` / `O_SEARCH`) where the platform has that, so a folder that can be
    /// entered but not read is still usable.
    pub(super) fn open(root: &Path, dir: &Path) -> WriteResult<Self> {
        if !dir.starts_with(root) {
            return Err(PathError::Forbidden.into());
        }
        let below = dir
            .strip_prefix("/")
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        // SAFETY: The pathname is NUL-terminated and the flags do not require a mode.
        let mut fd =
            owned_fd(unsafe { libc::open(c"/".as_ptr(), DIRECTORY_FLAGS | TRANSIT_ACCESS) })?;
        for part in below.components() {
            let Component::Normal(part) = part else {
                return Err(io::Error::from(io::ErrorKind::InvalidInput).into());
            };
            let part = CString::new(part.as_bytes()).map_err(io::Error::from)?;
            fd = open_folder(fd.as_raw_fd(), &part, TRANSIT_ACCESS)?;
        }
        Ok(Self {
            path: dir.to_path_buf(),
            fd,
        })
    }

    /// Open the folder holding `path` and return it with the final name.
    pub(super) fn open_parent<'a>(root: &Path, path: &'a Path) -> WriteResult<(Self, &'a OsStr)> {
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(io::Error::from(io::ErrorKind::InvalidInput).into());
        };
        Ok((Self::open(root, parent)?, name))
    }

    /// Open the folder `name` inside this one, again without following a link.
    #[allow(dead_code)] // TODO(#111): lifted in task 10
    pub(super) fn open_dir(&self, name: &OsStr) -> WriteResult<Self> {
        let cname = CString::new(name.as_bytes()).map_err(io::Error::from)?;
        let fd = open_folder(self.fd.as_raw_fd(), &cname, TRANSIT_ACCESS)?;
        Ok(Self {
            path: self.path.join(name),
            fd,
        })
    }

    /// Open the folder `name` inside this one for reading its entries.
    pub(super) fn open_listing(&self, name: &OsStr) -> WriteResult<OwnedFd> {
        let name = CString::new(name.as_bytes()).map_err(io::Error::from)?;
        open_folder(self.fd.as_raw_fd(), &name, libc::O_RDONLY)
    }

    /// Open a folder by `path`, following links, for reading its entries.
    ///
    /// This is the path-based open the descriptor walk replaces; it exists only for callers
    /// that still hold a plain path.
    pub(super) fn open_by_path(path: &Path) -> io::Result<Self> {
        let cpath = CString::new(path.as_os_str().as_bytes()).map_err(io::Error::from)?;
        // SAFETY: The pathname is NUL-terminated and the flags do not require a mode.
        let fd = owned_fd(unsafe { libc::open(cpath.as_ptr(), DIRECTORY_FLAGS | libc::O_RDONLY) })?;
        Ok(Self {
            path: path.to_path_buf(),
            fd,
        })
    }

    #[allow(dead_code)] // TODO(#111): lifted in task 10
    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn fd(&self) -> RawFd {
        self.fd.as_raw_fd()
    }
}
