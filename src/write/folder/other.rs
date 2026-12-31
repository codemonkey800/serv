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
    /// still be `dir` once every link is resolved (`checked`): a link swapped in meanwhile fails closed.
    /// `create` only matters on Unix, where it bounds which components may be made.
    pub(crate) fn open_creating(root: &Path, dir: &Path, create: usize) -> WriteResult<Self> {
        #[cfg(test)]
        super::run_before_open(dir);
        let _ = create;
        if !dir.starts_with(root) {
            return Err(PathError::Forbidden.into());
        }
        fs::create_dir_all(dir)?;
        Self::checked(root, dir)
    }

    /// `dir` must still be itself once every link and junction is resolved: one swapped in
    /// since the caller canonicalized fails closed (`403`), as it did before folder handles.
    fn checked(root: &Path, dir: &Path) -> WriteResult<Self> {
        if !dir.starts_with(root) {
            return Err(PathError::Forbidden.into());
        }
        if fs::canonicalize(dir)? != dir {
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

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Folder {
    pub(crate) fn lstat(&self, name: &OsStr) -> io::Result<Stat> {
        fs::symlink_metadata(self.path.join(name)).map(|meta| Stat::from(&meta))
    }

    pub(crate) fn read_link(&self, name: &OsStr) -> io::Result<PathBuf> {
        fs::read_link(self.path.join(name))
    }

    pub(crate) fn mkdir(&self, name: &OsStr) -> io::Result<()> {
        fs::create_dir(self.path.join(name))
    }

    /// Like [`mkdir`](Self::mkdir): there is no mode to set here. Only Unix code calls it.
    #[allow(dead_code)]
    pub(crate) fn mkdir_private(&self, name: &OsStr) -> io::Result<()> {
        self.mkdir(name)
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
        rename_no_replace(&self.path.join(from), &to.path.join(to_name))
    }

    /// Move the file `part` to `name` without ever replacing something already there.
    pub(crate) fn place_no_replace(&self, part: &OsStr, name: &OsStr) -> io::Result<bool> {
        place_no_replace(&self.path.join(part), &self.path.join(name))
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

/// Renames `from` to `to` unless `to` exists. `Ok(false)` means the name is taken.
#[cfg(windows)]
fn rename_no_replace(from: &Path, to: &Path) -> io::Result<bool> {
    match rename_no_replace_platform(from, to) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e),
    }
}

/// Renames `from` to `to` unless `to` exists. `Ok(false)` means the name is taken. Without a
/// native no-replace rename this is check-then-rename.
#[cfg(not(windows))]
fn rename_no_replace(from: &Path, to: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(to) {
        Ok(_) => Ok(false),
        Err(e) if e.kind() == io::ErrorKind::NotFound => fs::rename(from, to).map(|()| true),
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

/// The final path of an open handle: every link and junction resolved, in the form
/// `std::fs::canonicalize` returns (the same call it makes).
#[cfg(windows)]
pub(crate) fn final_path(file: &File) -> io::Result<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::io::AsRawHandle;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFinalPathNameByHandleW(
            file: *mut std::ffi::c_void,
            path: *mut u16,
            len: u32,
            flags: u32,
        ) -> u32;
    }

    let mut buf = vec![0u16; 512];
    loop {
        // SAFETY: the handle is open for the call and buf is writable for its length.
        // Flags 0 are FILE_NAME_NORMALIZED | VOLUME_NAME_DOS, as std uses.
        let len = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle().cast(),
                buf.as_mut_ptr(),
                buf.len() as u32,
                0,
            )
        } as usize;
        if len == 0 {
            return Err(io::Error::last_os_error());
        }
        if len < buf.len() {
            // On success `len` excludes the terminating NUL.
            return Ok(PathBuf::from(std::ffi::OsString::from_wide(&buf[..len])));
        }
        // Too small: `len` is the size needed, NUL included.
        buf.resize(len + 1, 0);
    }
}

/// Moves `part` to `target` without ever replacing something already there. `Ok(true)` means
/// it was placed (and `part` is gone); `Ok(false)` means the name is taken and `part` is still
/// there. A hard link is atomic no-replace; filesystems without them use
/// [`reserve_then_rename`].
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
fn reserve_then_rename(part: &Path, target: &Path) -> io::Result<bool> {
    match OpenOptions::new().write(true).create_new(true).open(target) {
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

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn rename_placement_preserves_a_late_destination() {
        let dir = tempfile::tempdir().unwrap();
        let parent = fs::canonicalize(dir.path()).unwrap();
        let from = parent.join("from");
        let to = parent.join("to");
        fs::write(&from, "source").unwrap();
        fs::write(&to, "destination").unwrap();

        let result = rename_no_replace_platform(&from, &to);
        assert_eq!(fs::read_to_string(&to).unwrap(), "destination");
        assert_eq!(fs::read_to_string(&from).unwrap(), "source");
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    }

    #[test]
    fn reserve_then_rename_places_and_leaves_a_taken_name_alone() {
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join(".part");
        let target = dir.path().join("f.txt");
        fs::write(&part, "new").unwrap();
        assert!(reserve_then_rename(&part, &target).unwrap());
        assert_eq!(fs::read_to_string(&target).unwrap(), "new");
        assert!(!part.exists());

        fs::write(&part, "again").unwrap();
        assert!(!reserve_then_rename(&part, &target).unwrap());
        assert_eq!(fs::read_to_string(&target).unwrap(), "new");
        assert_eq!(fs::read_to_string(&part).unwrap(), "again");
    }
}
