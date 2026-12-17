//! Descriptor primitives: opening folders without following symlinks and reading them.

use std::ffi::CStr;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd, RawFd};
use std::ptr::NonNull;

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

pub(in crate::write) fn open_folder(
    parent: RawFd,
    name: &CStr,
    access: libc::c_int,
) -> WriteResult<OwnedFd> {
    // O_DIRECTORY also rejects symlinks when Linux O_PATH | O_NOFOLLOW is used.
    // SAFETY: The parent descriptor is open and the name is NUL-terminated.
    let fd = unsafe {
        libc::openat(
            parent,
            name.as_ptr(),
            DIRECTORY_FLAGS | libc::O_NOFOLLOW | access,
        )
    };
    owned_fd(fd).map_err(|error| match error.raw_os_error() {
        Some(libc::ELOOP | libc::ENOTDIR) => WriteError::Conflict(DELETE_TREE_CONFLICT),
        _ => error.into(),
    })
}

pub(in crate::write) struct Directory(NonNull<libc::DIR>);

impl Directory {
    pub(in crate::write) fn new(folder: OwnedFd) -> io::Result<Self> {
        // SAFETY: The descriptor refers to an open directory. fdopendir takes
        // ownership only on success, so OwnedFd still closes it on failure.
        let stream = unsafe { libc::fdopendir(folder.as_raw_fd()) };
        let stream = NonNull::new(stream).ok_or_else(io::Error::last_os_error)?;
        // The stream owns the original descriptor, one per recursion level.
        let _ = folder.into_raw_fd();
        Ok(Self(stream))
    }

    pub(in crate::write) fn fd(&self) -> RawFd {
        // SAFETY: The stream came from fdopendir and still owns its descriptor.
        unsafe { libc::dirfd(self.0.as_ptr()) }
    }

    pub(in crate::write) fn next_name(&mut self) -> io::Result<Option<&CStr>> {
        // SAFETY: errno is thread-local and the stream is open and exclusively
        // borrowed. readdir supplies a NUL-terminated name valid until the next
        // read on this stream or until it is closed.
        unsafe {
            let errno = errno_location();
            *errno = 0;
            let entry = libc::readdir(self.0.as_ptr());
            if !entry.is_null() {
                Ok(Some(CStr::from_ptr((*entry).d_name.as_ptr())))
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
        unsafe { libc::closedir(self.0.as_ptr()) };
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
