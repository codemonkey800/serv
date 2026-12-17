//! Folder handles where there are no handle-relative calls: a canonical path and the `std::fs`
//! calls the write code has always made, with the callers' existing rechecks (the canonical
//! compare after creating folders, COPY's source rechecks). Nothing here is stronger than a
//! name; it only gives the call sites the same shape as on Unix.

use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use super::{PATH_CHANGED, Stat};
use crate::safe_path::PathError;
use crate::write::{WriteError, WriteResult};

/// A folder, as the canonical path it was reached by.
#[derive(Debug)]
pub(crate) struct Folder {
    path: PathBuf,
}

impl Folder {
    /// Open `dir`, a canonical path below `root`.
    pub(crate) fn open(root: &Path, dir: &Path) -> WriteResult<Self> {
        #[cfg(test)]
        super::run_before_open(dir);
        Self::checked(root, dir)
    }

    /// Like [`open`](Self::open), but missing folders are created first, and the result must
    /// still be `dir` once every link is resolved: a link swapped in meanwhile fails closed.
    /// `create` only matters on Unix, where it bounds which components may be made.
    #[allow(dead_code)] // TODO(#111): lifted in task 10
    pub(crate) fn open_creating(root: &Path, dir: &Path, create: usize) -> WriteResult<Self> {
        #[cfg(test)]
        super::run_before_open(dir);
        let _ = create;
        if !dir.starts_with(root) {
            return Err(PathError::Forbidden.into());
        }
        fs::create_dir_all(dir)?;
        if fs::canonicalize(dir)? != dir {
            return Err(PathError::Forbidden.into());
        }
        Self::checked(root, dir)
    }

    fn checked(root: &Path, dir: &Path) -> WriteResult<Self> {
        if !dir.starts_with(root) {
            return Err(PathError::Forbidden.into());
        }
        if !fs::metadata(dir)?.is_dir() {
            return Err(WriteError::Conflict(PATH_CHANGED));
        }
        Ok(Self {
            path: dir.to_path_buf(),
        })
    }

    /// Open the folder holding `path` and return it with the final name.
    pub(crate) fn open_parent<'a>(root: &Path, path: &'a Path) -> WriteResult<(Self, &'a OsStr)> {
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(io::Error::from(io::ErrorKind::InvalidInput).into());
        };
        Ok((Self::open(root, parent)?, name))
    }

    #[allow(dead_code)] // TODO(#111): lifted in task 10
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

// TODO(#111): the dead-code allowance is lifted in task 10, once every caller uses these.
#[allow(dead_code)]
impl Folder {
    /// Open the folder `name` inside this one; a link or a file there is a conflict.
    pub(crate) fn open_dir(&self, name: &OsStr) -> WriteResult<Self> {
        let path = self.path.join(name);
        #[cfg(test)]
        super::run_before_open(&path);
        if !fs::symlink_metadata(&path)?.is_dir() {
            return Err(WriteError::Conflict(PATH_CHANGED));
        }
        Ok(Self { path })
    }

    pub(crate) fn lstat(&self, name: &OsStr) -> io::Result<Stat> {
        fs::symlink_metadata(self.path.join(name)).map(|meta| Stat::from(&meta))
    }

    pub(crate) fn read_link(&self, name: &OsStr) -> io::Result<PathBuf> {
        fs::read_link(self.path.join(name))
    }

    pub(crate) fn mkdir(&self, name: &OsStr) -> io::Result<()> {
        fs::create_dir(self.path.join(name))
    }

    pub(crate) fn rmdir(&self, name: &OsStr) -> io::Result<()> {
        fs::remove_dir(self.path.join(name))
    }

    pub(crate) fn unlink(&self, name: &OsStr) -> io::Result<()> {
        fs::remove_file(self.path.join(name))
    }

    pub(crate) fn rename(&self, from: &OsStr, to: &Folder, to_name: &OsStr) -> io::Result<()> {
        fs::rename(self.path.join(from), to.path.join(to_name))
    }

    /// Rename unless the target exists. `Ok(false)` means the name is taken.
    pub(crate) fn rename_no_replace(
        &self,
        from: &OsStr,
        to: &Folder,
        to_name: &OsStr,
    ) -> io::Result<bool> {
        crate::write::rename_no_replace(&self.path.join(from), &to.path.join(to_name))
    }

    /// Move the file `part` to `name` without ever replacing something already there.
    pub(crate) fn place_no_replace(&self, part: &OsStr, name: &OsStr) -> io::Result<bool> {
        crate::write::place_no_replace(&self.path.join(part), &self.path.join(name))
    }

    /// Create the file `name`, which must not exist. `private` only matters on Unix.
    pub(crate) fn create_new(&self, name: &OsStr, private: bool) -> io::Result<File> {
        let _ = private;
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(self.path.join(name))
    }

    /// Open the file `name` for reading. A link is followed here; callers check what they got.
    pub(crate) fn open_read(&self, name: &OsStr) -> io::Result<File> {
        File::open(self.path.join(name))
    }

    pub(crate) fn open_append(&self, name: &OsStr) -> io::Result<File> {
        OpenOptions::new().append(true).open(self.path.join(name))
    }

    /// Create the file `name` for appending; it must not exist. `private` only matters on Unix.
    pub(crate) fn create_append(&self, name: &OsStr, private: bool) -> io::Result<File> {
        let _ = private;
        OpenOptions::new()
            .append(true)
            .create_new(true)
            .open(self.path.join(name))
    }

    /// Nothing to sync off Unix.
    pub(crate) fn sync(&self) {}
}
