//! Unix folder handles: descriptors reached from `/` without following a symlink, and the
//! `*at` calls that act through them.

use std::ffi::{CStr, CString, OsStr, OsString};
use std::fs::File;
use std::io;
use std::mem::ManuallyDrop;
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf};
use std::ptr::NonNull;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::{DirStat, Kind, PATH_CHANGED, Stat};
use crate::safe_path::PathError;
use crate::write::{DELETE_TREE_CONFLICT, WriteError, WriteResult};

pub(super) const DIRECTORY_FLAGS: libc::c_int = libc::O_DIRECTORY | libc::O_CLOEXEC;

#[cfg(any(target_os = "linux", target_os = "android"))]
pub(super) const TRANSIT_ACCESS: libc::c_int = libc::O_PATH;
#[cfg(any(
    target_vendor = "apple",
    target_os = "aix",
    target_os = "freebsd",
    target_os = "illumos",
    target_os = "netbsd",
    target_os = "solaris",
))]
pub(super) const TRANSIT_ACCESS: libc::c_int = libc::O_SEARCH;
#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_vendor = "apple",
    target_os = "aix",
    target_os = "freebsd",
    target_os = "illumos",
    target_os = "netbsd",
    target_os = "solaris",
)))]
pub(super) const TRANSIT_ACCESS: libc::c_int = libc::O_RDONLY;

pub(super) fn owned_fd(fd: RawFd) -> io::Result<OwnedFd> {
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: The successful open returned a new descriptor owned by the caller.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// `openat` for a folder, without following a link in the last component.
fn openat_folder(parent: RawFd, name: &CStr, access: libc::c_int) -> io::Result<OwnedFd> {
    // O_DIRECTORY also rejects symlinks when Linux O_PATH | O_NOFOLLOW is used.
    // SAFETY: The parent descriptor is open and the name is NUL-terminated.
    let fd = unsafe {
        libc::openat(
            parent,
            name.as_ptr(),
            DIRECTORY_FLAGS | libc::O_NOFOLLOW | access,
        )
    };
    owned_fd(fd)
}

/// A link or a non-folder where a folder was expected (Linux reports `ENOTDIR` for a link under
/// `O_PATH | O_NOFOLLOW | O_DIRECTORY`, macOS `ELOOP`) means the path changed: `conflict`.
fn link_or_io(error: io::Error, conflict: &'static str) -> WriteError {
    match error.raw_os_error() {
        Some(libc::ELOOP | libc::ENOTDIR) => WriteError::Conflict(conflict),
        _ => error.into(),
    }
}

pub(in crate::write) fn open_folder(
    parent: RawFd,
    name: &CStr,
    access: libc::c_int,
    conflict: &'static str,
) -> WriteResult<OwnedFd> {
    openat_folder(parent, name, access).map_err(|error| link_or_io(error, conflict))
}

/// A single path component, as a C string. Refuses what is not one: an empty name, `.`, `..` or
/// a name with a `/` would let a `*at` call reach outside the folder it is given.
fn cname(name: &OsStr) -> io::Result<CString> {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes == b"." || bytes == b".." || bytes.contains(&b'/') {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    CString::new(bytes).map_err(io::Error::from)
}

fn check(result: libc::c_int) -> io::Result<()> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

impl Stat {
    #[allow(clippy::unnecessary_cast)] // The field widths differ between Unix targets.
    fn from_raw(stat: &libc::stat) -> Self {
        let kind = match stat.st_mode & libc::S_IFMT {
            libc::S_IFREG => Kind::File,
            libc::S_IFDIR => Kind::Dir,
            libc::S_IFLNK => Kind::Symlink,
            _ => Kind::Other,
        };
        Self {
            kind,
            len: stat.st_size as u64,
            dev: stat.st_dev as u64,
            ino: stat.st_ino as u64,
            nlink: stat.st_nlink as u64,
        }
    }
}

/// The walk for a read: a component that is now a link or not a folder is a path that changed
/// since it was canonicalized, which reads as not found. FreeBSD answers `O_NOFOLLOW` on a link
/// with `EMLINK`.
fn changed(error: io::Error) -> io::Error {
    match error.raw_os_error() {
        Some(libc::ELOOP | libc::ENOTDIR | libc::EMLINK) => {
            io::Error::new(io::ErrorKind::NotFound, PATH_CHANGED)
        }
        _ => error,
    }
}

/// How long a read waits for another process to give up a lease on the file it is opening
/// (Linux: Samba with kernel oplocks, an NFS server). The open never blocks, so meanwhile it
/// fails with `EAGAIN`, while the kernel asks the holder to let go and, after
/// `/proc/sys/fs/lease-break-time` (45 s by default), takes the lease away. A holder usually
/// answers in milliseconds. A read gives up far sooner than the kernel does, because it waits
/// on a blocking thread and the pool of those is limited.
const LEASE_WAIT: Duration = Duration::from_secs(3);

/// Calls `open` again, pausing a little longer each time, while it answers `WouldBlock` and
/// `limit` has not passed. Blocking.
pub(super) fn retry_while_leased<T>(
    limit: Duration,
    mut open: impl FnMut() -> io::Result<T>,
) -> io::Result<T> {
    let started = Instant::now();
    let mut pause = Duration::from_millis(1);
    loop {
        match open() {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && started.elapsed() < limit => {
                std::thread::sleep(pause);
                pause = (pause * 2).min(Duration::from_millis(50));
            }
            answer => return answer,
        }
    }
}

/// `st_mtime` as a time.
#[allow(clippy::unnecessary_cast)] // The field widths differ between Unix targets.
fn modified(stat: &libc::stat) -> Option<SystemTime> {
    let secs = stat.st_mtime as i64;
    #[cfg(not(target_os = "netbsd"))]
    let nanos = stat.st_mtime_nsec as u64;
    #[cfg(target_os = "netbsd")]
    let nanos = stat.st_mtimensec as u64;
    let whole = Duration::from_secs(secs.unsigned_abs());
    let second = if secs < 0 {
        UNIX_EPOCH.checked_sub(whole)
    } else {
        UNIX_EPOCH.checked_add(whole)
    };
    second?.checked_add(Duration::from_nanos(nanos))
}

/// `stat` as a folder's, or `NotFound` when it is a link or anything else by now.
#[allow(clippy::unnecessary_cast)] // The field widths differ between Unix targets.
fn dir_stat(stat: &libc::stat) -> io::Result<DirStat> {
    if stat.st_mode & libc::S_IFMT != libc::S_IFDIR {
        return Err(io::Error::new(io::ErrorKind::NotFound, PATH_CHANGED));
    }
    Ok(DirStat {
        modified: modified(stat),
        mode: stat.st_mode as u32,
    })
}

/// An open folder and the canonical path it was reached by.
#[derive(Debug)]
pub(crate) struct Folder {
    path: PathBuf,
    fd: OwnedFd,
}

impl Folder {
    /// Open `dir`, a canonical path below `root`, one component at a time from `/`.
    ///
    /// Every component is opened with `O_NOFOLLOW | O_DIRECTORY`, so a link or a non-folder on
    /// the way fails (`409`, [`PATH_CHANGED`]) instead of being followed. Ancestors, and the
    /// folder itself, are opened search-only (`O_PATH` / `O_SEARCH`) where the platform has
    /// that, so a folder that can be entered but not read is still usable.
    pub(crate) fn open(root: &Path, dir: &Path) -> WriteResult<Self> {
        #[cfg(test)]
        super::run_before_open(dir);
        Self::walk(root, dir, 0)
    }

    /// Like [`open`](Self::open), but the last `create` components of `dir` are made with
    /// `mkdirat` when they are missing. Another request making one first is fine. A component
    /// before those that is missing fails with `NotFound`.
    pub(crate) fn open_creating(root: &Path, dir: &Path, create: usize) -> WriteResult<Self> {
        #[cfg(test)]
        super::run_before_open(dir);
        Self::walk(root, dir, create)
    }

    fn walk(root: &Path, dir: &Path, create: usize) -> WriteResult<Self> {
        let below_root = dir.strip_prefix(root).map_err(|_| PathError::Forbidden)?;
        if create > below_root.components().count() {
            return Err(PathError::Forbidden.into());
        }
        let below = dir
            .strip_prefix("/")
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        let parts = below
            .components()
            .map(|part| match part {
                Component::Normal(part) => Ok(part),
                _ => Err(io::Error::from(io::ErrorKind::InvalidInput)),
            })
            .collect::<io::Result<Vec<_>>>()?;
        let first_created = parts.len() - create;

        // SAFETY: The pathname is NUL-terminated and the flags do not require a mode.
        let mut fd =
            owned_fd(unsafe { libc::open(c"/".as_ptr(), DIRECTORY_FLAGS | TRANSIT_ACCESS) })?;
        for (index, part) in parts.into_iter().enumerate() {
            let part = cname(part)?;
            fd = if index < first_created {
                open_folder(fd.as_raw_fd(), &part, TRANSIT_ACCESS, PATH_CHANGED)?
            } else {
                match openat_folder(fd.as_raw_fd(), &part, TRANSIT_ACCESS) {
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {
                        // SAFETY: The descriptor is open and the name is NUL-terminated.
                        let made =
                            check(unsafe { libc::mkdirat(fd.as_raw_fd(), part.as_ptr(), 0o777) });
                        match made {
                            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => {
                                return Err(e.into());
                            }
                            _ => {}
                        }
                        open_folder(fd.as_raw_fd(), &part, TRANSIT_ACCESS, PATH_CHANGED)?
                    }
                    opened => opened.map_err(|error| link_or_io(error, PATH_CHANGED))?,
                }
            };
        }
        Ok(Self {
            path: dir.to_path_buf(),
            fd,
        })
    }

    /// Open `dir`, a canonical absolute path anywhere on the filesystem, for reading: one
    /// component at a time from `/`, never following a link. A link or non-folder on the way is
    /// `NotFound`. No root is involved: the caller has already judged the path.
    pub(crate) fn open_for_read(dir: &Path) -> io::Result<Self> {
        let invalid = || io::Error::from(io::ErrorKind::InvalidInput);
        let below = dir.strip_prefix("/").map_err(|_| invalid())?;
        // SAFETY: The pathname is NUL-terminated and the flags do not require a mode.
        let mut fd =
            owned_fd(unsafe { libc::open(c"/".as_ptr(), DIRECTORY_FLAGS | TRANSIT_ACCESS) })?;
        for part in below.components() {
            let Component::Normal(part) = part else {
                return Err(invalid());
            };
            fd = openat_folder(fd.as_raw_fd(), &cname(part)?, TRANSIT_ACCESS).map_err(changed)?;
        }
        Ok(Self {
            path: dir.to_path_buf(),
            fd,
        })
    }

    /// The time and mode of the folder `name` in this one, read without opening it, so no
    /// permission on that folder is needed. A link or a non-folder there is `NotFound`.
    pub(crate) fn stat_dir(&self, name: &OsStr) -> io::Result<DirStat> {
        dir_stat(&self.fstatat(name)?)
    }

    /// The time and mode of this folder, by its descriptor. For `/`, which has no parent to
    /// read them from.
    pub(crate) fn stat_self(&self) -> io::Result<DirStat> {
        dir_stat(&self.raw_fstat()?)
    }

    /// Open the regular file `name` for reading. A link there is `NotFound`; anything else
    /// that is not a regular file (a folder, a FIFO, a device) is `InvalidInput`. A file
    /// another process holds a lease on is waited for, up to [`LEASE_WAIT`], and is
    /// `WouldBlock` after that. Blocking.
    pub(crate) fn open_regular(&self, name: &OsStr) -> io::Result<File> {
        let invalid = || io::Error::from(io::ErrorKind::InvalidInput);
        let before = self.lstat(name)?;
        if before.is_symlink() {
            return Err(io::Error::new(io::ErrorKind::NotFound, PATH_CHANGED));
        }
        // Looked at first, so a device is not opened at all.
        if !before.is_file() {
            return Err(invalid());
        }
        let file = retry_while_leased(LEASE_WAIT, || self.open_read(name)).map_err(changed)?;
        // It may have been replaced since the look.
        if !file.metadata()?.is_file() {
            return Err(invalid());
        }
        Ok(file)
    }

    /// Open the folder holding `path` and return it with the final name.
    pub(crate) fn open_parent<'a>(root: &Path, path: &'a Path) -> WriteResult<(Self, &'a OsStr)> {
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(io::Error::from(io::ErrorKind::InvalidInput).into());
        };
        Ok((Self::open(root, parent)?, name))
    }

    /// Open the folder `name` inside this one for reading its entries, without following a
    /// link. A link or non-folder at `name` fails with [`DELETE_TREE_CONFLICT`]: this is the
    /// recursive delete's open.
    pub(crate) fn open_listing(&self, name: &OsStr) -> WriteResult<Self> {
        let path = self.path.join(name);
        let cname = cname(name)?;
        let fd = open_folder(
            self.fd.as_raw_fd(),
            &cname,
            libc::O_RDONLY,
            DELETE_TREE_CONFLICT,
        )?;
        Ok(Self { path, fd })
    }

    /// What this folder itself is, by its descriptor: it stays true after the folder is renamed.
    pub(crate) fn fstat(&self) -> io::Result<Stat> {
        Ok(Stat::from_raw(&self.raw_fstat()?))
    }

    fn raw_fstat(&self) -> io::Result<libc::stat> {
        let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
        // SAFETY: The descriptor is open and stat points to writable storage.
        check(unsafe { libc::fstat(self.fd.as_raw_fd(), stat.as_mut_ptr()) })?;
        // SAFETY: A successful fstat initialized stat.
        Ok(unsafe { stat.assume_init() })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Folder {
    /// What `name` is, without following a link in it.
    pub(crate) fn lstat(&self, name: &OsStr) -> io::Result<Stat> {
        Ok(Stat::from_raw(&self.fstatat(name)?))
    }

    /// The entry identity and modification time from one descriptor-relative lookup.
    pub(crate) fn stat_modified(&self, name: &OsStr) -> io::Result<(Stat, Option<SystemTime>)> {
        let raw = self.fstatat(name)?;
        Ok((Stat::from_raw(&raw), modified(&raw)))
    }

    /// `fstatat` of `name`, not following a link there.
    fn fstatat(&self, name: &OsStr) -> io::Result<libc::stat> {
        let name = cname(name)?;
        let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
        // SAFETY: The descriptor is open, the name is NUL-terminated and stat points to
        // writable storage.
        check(unsafe {
            libc::fstatat(
                self.fd.as_raw_fd(),
                name.as_ptr(),
                stat.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        })?;
        // SAFETY: A successful fstatat initialized stat.
        Ok(unsafe { stat.assume_init() })
    }

    /// Where the link `name` points.
    pub(crate) fn read_link(&self, name: &OsStr) -> io::Result<PathBuf> {
        let name = cname(name)?;
        let mut buf = vec![0u8; 256];
        loop {
            // SAFETY: The descriptor is open, the name is NUL-terminated and buf is writable
            // for its whole length.
            let len = unsafe {
                libc::readlinkat(
                    self.fd.as_raw_fd(),
                    name.as_ptr(),
                    buf.as_mut_ptr().cast(),
                    buf.len(),
                )
            };
            let Ok(len) = usize::try_from(len) else {
                return Err(io::Error::last_os_error());
            };
            if len < buf.len() {
                buf.truncate(len);
                return Ok(PathBuf::from(OsString::from_vec(buf)));
            }
            // The target may have been cut off: read again with more room.
            buf.resize(buf.len() * 2, 0);
        }
    }

    /// Make the folder `name` (mode `0o777` before the umask).
    pub(crate) fn mkdir(&self, name: &OsStr) -> io::Result<()> {
        let name = cname(name)?;
        // SAFETY: The descriptor is open and the name is NUL-terminated.
        check(unsafe { libc::mkdirat(self.fd.as_raw_fd(), name.as_ptr(), 0o777) })
    }

    /// Make the folder `name`, open to its owner only (mode `0o700`).
    pub(crate) fn mkdir_private(&self, name: &OsStr) -> io::Result<()> {
        let name = cname(name)?;
        // SAFETY: The descriptor is open and the name is NUL-terminated.
        check(unsafe { libc::mkdirat(self.fd.as_raw_fd(), name.as_ptr(), 0o700) })
    }

    /// Remove the empty folder `name`.
    pub(crate) fn rmdir(&self, name: &OsStr) -> io::Result<()> {
        self.unlink_flags(name, libc::AT_REMOVEDIR)
    }

    /// Remove the file or link `name`.
    pub(crate) fn unlink(&self, name: &OsStr) -> io::Result<()> {
        self.unlink_flags(name, 0)
    }

    fn unlink_flags(&self, name: &OsStr, flags: libc::c_int) -> io::Result<()> {
        let name = cname(name)?;
        // SAFETY: The descriptor is open and the name is NUL-terminated.
        check(unsafe { libc::unlinkat(self.fd.as_raw_fd(), name.as_ptr(), flags) })
    }

    /// Rename `from` here to `to_name` in `to`, replacing what is there where the OS allows.
    pub(crate) fn rename(&self, from: &OsStr, to: &Folder, to_name: &OsStr) -> io::Result<()> {
        let (from, to_name) = (cname(from)?, cname(to_name)?);
        // SAFETY: Both descriptors are open and both names are NUL-terminated.
        check(unsafe {
            libc::renameat(
                self.fd.as_raw_fd(),
                from.as_ptr(),
                to.fd.as_raw_fd(),
                to_name.as_ptr(),
            )
        })
    }

    /// Rename `from` here to `to_name` in `to` unless that exists. `Ok(false)` means the name is
    /// taken and nothing moved.
    pub(crate) fn rename_no_replace(
        &self,
        from: &OsStr,
        to: &Folder,
        to_name: &OsStr,
    ) -> io::Result<bool> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        match self.rename_excl(from, to, to_name) {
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
        if self.lstat(from)?.is_file() {
            return place_between(self, from, to, to_name, OldName::MustGo);
        }
        match to.lstat(to_name) {
            Ok(_) => Ok(false),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                self.rename(from, to, to_name).map(|()| true)
            }
            Err(e) => Err(e),
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn rename_excl(&self, from: &OsStr, to: &Folder, to_name: &OsStr) -> io::Result<()> {
        let (from, to_name) = (cname(from)?, cname(to_name)?);
        // Both descriptors are open and both names are NUL-terminated paths valid for the call.
        #[cfg(target_os = "linux")]
        // SAFETY: Use the syscall directly so older C libraries need no renameat2 symbol.
        let result = unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                self.fd.as_raw_fd(),
                from.as_ptr(),
                to.fd.as_raw_fd(),
                to_name.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        #[cfg(target_os = "macos")]
        // SAFETY: See above; the flag makes the call fail instead of replacing.
        let result = unsafe {
            libc::renameatx_np(
                self.fd.as_raw_fd(),
                from.as_ptr(),
                to.fd.as_raw_fd(),
                to_name.as_ptr(),
                libc::RENAME_EXCL,
            )
        };
        if result == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    /// Move the file `part` here to `name` without ever replacing something already there.
    /// `Ok(true)` means it was placed (and `part` is gone); `Ok(false)` means the name is taken
    /// and `part` is still there. A hard link is atomic no-replace; filesystems without them
    /// claim the name with a placeholder first.
    pub(crate) fn place_no_replace(&self, part: &OsStr, name: &OsStr) -> io::Result<bool> {
        place_between(self, part, self, name, OldName::MayStay)
    }

    /// Create the file `name`, which must not exist and is not followed if it is a link.
    /// `private` makes it readable by the owner only; otherwise the usual `0o666` applies.
    pub(crate) fn create_new(&self, name: &OsStr, private: bool) -> io::Result<File> {
        self.open_file(name, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL, private)
    }

    /// Open the file `name` for reading, refusing a link. The caller checks what it got
    /// (`O_NONBLOCK` keeps a FIFO from blocking the open).
    pub(crate) fn open_read(&self, name: &OsStr) -> io::Result<File> {
        self.open_file(name, libc::O_RDONLY, false)
    }

    /// Open the existing file `name` for appending, refusing a link.
    pub(crate) fn open_append(&self, name: &OsStr) -> io::Result<File> {
        self.open_file(name, libc::O_WRONLY | libc::O_APPEND, false)
    }

    /// Create the file `name` for appending; it must not exist.
    pub(crate) fn create_append(&self, name: &OsStr, private: bool) -> io::Result<File> {
        self.open_file(
            name,
            libc::O_WRONLY | libc::O_APPEND | libc::O_CREAT | libc::O_EXCL,
            private,
        )
    }

    fn open_file(&self, name: &OsStr, flags: libc::c_int, private: bool) -> io::Result<File> {
        let name = cname(name)?;
        let mode: libc::c_uint = if private { 0o600 } else { 0o666 };
        // SAFETY: The descriptor is open, the name is NUL-terminated and the mode is only read
        // when the flags create the file.
        let fd = unsafe {
            libc::openat(
                self.fd.as_raw_fd(),
                name.as_ptr(),
                flags | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
                mode,
            )
        };
        Ok(File::from(owned_fd(fd)?))
    }

    /// Best-effort fsync of this folder, so a rename in it is durable.
    pub(crate) fn sync(&self) {
        // SAFETY: The descriptor is open and the name is NUL-terminated.
        let fd = unsafe {
            libc::openat(
                self.fd.as_raw_fd(),
                c".".as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
            )
        };
        if let Ok(fd) = owned_fd(fd) {
            let _ = File::from(fd).sync_all();
        }
    }
}

/// What a placement by hard link does when the old name can't be removed afterwards.
#[derive(Debug, Clone, Copy)]
pub(super) enum OldName {
    /// An upload's part file: the file is in place, and a leftover part does no harm.
    MayStay,
    /// A rename or a move: the new name is taken back and the failure reported, so an entry
    /// that is still where it was is never reported moved or deleted.
    MustGo,
}

/// Move `from` in `from_dir` to `to` in `to_dir` without replacing anything: by a hard link,
/// or through [`reserve_then_rename`] where the link can't be made. `Ok(false)` means the name
/// is taken and nothing moved.
pub(super) fn place_between(
    from_dir: &Folder,
    from: &OsStr,
    to_dir: &Folder,
    to: &OsStr,
    old: OldName,
) -> io::Result<bool> {
    let linked = (|| {
        let (cfrom, cto) = (cname(from)?, cname(to)?);
        // SAFETY: Both descriptors are open and both names are NUL-terminated.
        check(unsafe {
            libc::linkat(
                from_dir.fd.as_raw_fd(),
                cfrom.as_ptr(),
                to_dir.fd.as_raw_fd(),
                cto.as_ptr(),
                0,
            )
        })
    })();
    match linked {
        Ok(()) => match (from_dir.unlink(from), old) {
            (Err(e), OldName::MustGo) => undo_link(from_dir, from, to_dir, to, e),
            _ => Ok(true),
        },
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        // The part file is gone (a client disconnect dropped its guard): nothing to place, and
        // the fallback must not create anything in the folder.
        Err(e) if e.kind() == io::ErrorKind::NotFound => Err(e),
        Err(_) => reserve_then_rename(from_dir, from, to_dir, to),
    }
}

/// After the link from `from` to `to` was made and removing `from` failed with `error`: takes
/// the link back and returns the error. The link is only removed while `from` still names the
/// same file, so the last name of a file is never removed.
fn undo_link(
    from_dir: &Folder,
    from: &OsStr,
    to_dir: &Folder,
    to: &OsStr,
    error: io::Error,
) -> io::Result<bool> {
    match (from_dir.lstat(from), to_dir.lstat(to)) {
        // Something else removed the old name meanwhile: the move is done.
        (Err(e), Ok(_)) if e.kind() == io::ErrorKind::NotFound => return Ok(true),
        (Ok(old), Ok(new)) if old.same_entry(&new) => {
            let _ = to_dir.unlink(to);
        }
        _ => {}
    }
    Err(error)
}

/// Fallback for filesystems without hard links: `create_new` atomically claims the name (and
/// never follows a symlink), then `from` is renamed over the empty placeholder.
pub(super) fn reserve_then_rename(
    from_dir: &Folder,
    from: &OsStr,
    to_dir: &Folder,
    to: &OsStr,
) -> io::Result<bool> {
    match to_dir.create_new(to, false) {
        Ok(placeholder) => drop(placeholder),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(false),
        Err(e) => return Err(e),
    }
    if let Err(e) = from_dir.rename(from, to_dir, to) {
        // Only undo our own placeholder: an empty regular file. Anything else was put there by
        // someone else after we claimed the name.
        if to_dir
            .lstat(to)
            .is_ok_and(|stat| stat.is_file() && stat.len() == 0)
        {
            let _ = to_dir.unlink(to);
        }
        return Err(e);
    }
    Ok(true)
}

/// The entries of a readable folder. The stream owns the folder's one descriptor, and the
/// folder's `*at` operations run through that same descriptor, so a level of a deep walk costs
/// one descriptor.
pub(crate) struct Directory {
    stream: NonNull<libc::DIR>,
    /// A view of the stream's descriptor. Never dropped: `closedir` closes it.
    folder: ManuallyDrop<Folder>,
}

impl Directory {
    /// Open a canonical folder for listing, retaining the descriptor for entry operations.
    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        let folder = Folder::open_for_read(path)?;
        let fd = openat_folder(folder.fd.as_raw_fd(), c".", libc::O_RDONLY)?;
        Self::new(Folder {
            path: folder.path,
            fd,
        })
    }

    /// Read the entries of `folder`, which must have been opened readable (`open_listing`).
    pub(in crate::write) fn new(folder: Folder) -> io::Result<Self> {
        let Folder { path, fd } = folder;
        // SAFETY: The descriptor refers to an open directory. fdopendir takes
        // ownership only on success, so OwnedFd still closes it on failure.
        let stream = unsafe { libc::fdopendir(fd.as_raw_fd()) };
        let stream = NonNull::new(stream).ok_or_else(io::Error::last_os_error)?;
        // The stream owns the descriptor now.
        let raw = fd.into_raw_fd();
        // SAFETY: The descriptor is open until `closedir`, which `Drop` runs after the view
        // is gone. The view is wrapped in ManuallyDrop, so it is not closed twice.
        let view = Folder {
            path,
            fd: unsafe { OwnedFd::from_raw_fd(raw) },
        };
        Ok(Self {
            stream,
            folder: ManuallyDrop::new(view),
        })
    }

    /// The folder being read, for acting on its entries.
    pub(crate) fn folder(&self) -> &Folder {
        &self.folder
    }

    /// The next entry name, `.` and `..` included, or `None` at the end.
    pub(crate) fn next_name(&mut self) -> io::Result<Option<&OsStr>> {
        // SAFETY: errno is thread-local and the stream is open and exclusively
        // borrowed. readdir supplies a NUL-terminated name valid until the next
        // read on this stream or until it is closed.
        unsafe {
            let errno = errno_location();
            *errno = 0;
            let entry = libc::readdir(self.stream.as_ptr());
            if !entry.is_null() {
                let name = CStr::from_ptr((*entry).d_name.as_ptr());
                Ok(Some(OsStr::from_bytes(name.to_bytes())))
            } else if *errno == 0 {
                Ok(None)
            } else {
                Err(io::Error::from_raw_os_error(*errno))
            }
        }
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        // SAFETY: This is the only owner of the stream and its descriptor.
        unsafe { libc::closedir(self.stream.as_ptr()) };
    }
}

#[cfg(any(target_os = "illumos", target_os = "solaris"))]
use libc::___errno as errno_location;
#[cfg(any(
    target_os = "android",
    target_os = "cygwin",
    target_os = "espidf",
    target_os = "helenos",
    target_os = "netbsd",
    target_os = "nuttx",
    target_os = "openbsd",
    target_env = "newlib"
))]
use libc::__errno as errno_location;
#[cfg(any(
    target_os = "dragonfly",
    target_os = "emscripten",
    target_os = "fuchsia",
    target_os = "hurd",
    target_os = "linux",
    target_os = "l4re",
    target_os = "qurt",
    target_os = "redox",
))]
use libc::__errno_location as errno_location;
#[cfg(any(target_vendor = "apple", target_os = "freebsd"))]
use libc::__error as errno_location;
#[cfg(target_os = "nto")]
use libc::__get_errno_ptr as errno_location;
#[cfg(target_os = "aix")]
use libc::_Errno as errno_location;
#[cfg(target_os = "haiku")]
use libc::_errnop as errno_location;

#[cfg(target_os = "vxworks")]
unsafe extern "C" {
    #[link_name = "__errno"]
    fn errno_location() -> *mut libc::c_int;
}
