use std::ffi::{CStr, CString, OsStr};
use std::fs;
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path};
use std::ptr::NonNull;

use super::{
    DELETE_TREE_CONFLICT, NameFilter, WriteError, WriteResult, check_delete_limits,
    check_delete_name,
};

const DIRECTORY_FLAGS: libc::c_int = libc::O_DIRECTORY | libc::O_CLOEXEC;

#[cfg(any(target_os = "linux", target_os = "android"))]
const TRANSIT_ACCESS: libc::c_int = libc::O_PATH;
#[cfg(any(
    target_vendor = "apple",
    target_os = "aix",
    target_os = "freebsd",
    target_os = "illumos",
    target_os = "netbsd",
    target_os = "solaris",
))]
const TRANSIT_ACCESS: libc::c_int = libc::O_SEARCH;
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
const TRANSIT_ACCESS: libc::c_int = libc::O_RDONLY;

/// Remove an internal directory without following symlinks or applying request name filters.
pub(super) fn remove_tree_below(root: &Path, rel: &Path) -> WriteResult<()> {
    let root = root
        .strip_prefix("/")
        .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let mut parts = rel.components();
    let Some(Component::Normal(name)) = parts.next_back() else {
        return Err(io::Error::from(io::ErrorKind::InvalidInput).into());
    };
    let name = CString::new(name.as_bytes()).map_err(io::Error::from)?;

    // Start at the filesystem root so ancestors of the served root are opened without
    // following symlinks as well.
    // SAFETY: The pathname is NUL-terminated and the flags do not require a mode.
    let mut parent =
        owned_fd(unsafe { libc::open(c"/".as_ptr(), DIRECTORY_FLAGS | TRANSIT_ACCESS) })?;
    for part in root.components().chain(parts) {
        let Component::Normal(part) = part else {
            return Err(io::Error::from(io::ErrorKind::InvalidInput).into());
        };
        let part = CString::new(part.as_bytes()).map_err(io::Error::from)?;
        parent = open_folder(parent.as_raw_fd(), &part, TRANSIT_ACCESS)?;
    }
    let folder = open_folder(parent.as_raw_fd(), &name, libc::O_RDONLY)?;
    let mut entries = 0;
    remove_folder(parent.as_raw_fd(), &name, folder, None, 0, &mut entries)
}

pub(super) fn remove_tree(
    parent: &Path,
    name: &OsStr,
    expect: &fs::Metadata,
    names: &NameFilter,
) -> WriteResult<()> {
    let parent = CString::new(parent.as_os_str().as_bytes()).map_err(io::Error::from)?;
    let name = CString::new(name.as_bytes()).map_err(io::Error::from)?;
    // SAFETY: The pathname is NUL-terminated and the flags do not require a mode.
    let parent =
        owned_fd(unsafe { libc::open(parent.as_ptr(), DIRECTORY_FLAGS | libc::O_RDONLY) })?;
    let folder = open_folder(parent.as_raw_fd(), &name, libc::O_RDONLY)?;

    let mut stat = MaybeUninit::<libc::stat>::uninit();
    // SAFETY: The descriptor is open and stat points to writable storage.
    if unsafe { libc::fstat(folder.as_raw_fd(), stat.as_mut_ptr()) } < 0 {
        return Err(io::Error::last_os_error().into());
    }
    // SAFETY: A successful fstat initialized stat.
    let stat = unsafe { stat.assume_init() };
    // Unix targets use different widths for the two fields in stat.
    #[allow(clippy::unnecessary_cast)]
    let same_folder = stat.st_dev as u64 == expect.dev() && stat.st_ino as u64 == expect.ino();
    if !same_folder {
        return Err(WriteError::Conflict(DELETE_TREE_CONFLICT));
    }

    let mut entries = 0;
    remove_folder(
        parent.as_raw_fd(),
        &name,
        folder,
        Some(names),
        0,
        &mut entries,
    )
}

fn owned_fd(fd: RawFd) -> io::Result<OwnedFd> {
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: The successful open returned a new descriptor owned by the caller.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn open_folder(parent: RawFd, name: &CStr, access: libc::c_int) -> WriteResult<OwnedFd> {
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

fn remove_folder(
    parent: RawFd,
    name: &CStr,
    folder: OwnedFd,
    names: Option<&NameFilter>,
    depth: usize,
    entries: &mut usize,
) -> WriteResult<()> {
    let mut directory = Directory::new(folder)?;
    let fd = directory.fd();
    while let Some(entry) = directory.next_name()? {
        if matches!(entry.to_bytes(), b"." | b"..") {
            continue;
        }
        check_delete_limits(*entries, depth + 1)?;
        *entries += 1;
        if let Some(names) = names {
            check_delete_name(OsStr::from_bytes(entry.to_bytes()), names)?;
        }

        let mut stat = MaybeUninit::<libc::stat>::uninit();
        // SAFETY: The directory descriptor is open, entry is NUL-terminated,
        // and stat points to writable storage.
        if unsafe {
            libc::fstatat(
                fd,
                entry.as_ptr(),
                stat.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } < 0
        {
            return Err(io::Error::last_os_error().into());
        }
        // SAFETY: A successful fstatat initialized stat.
        let stat = unsafe { stat.assume_init() };
        if stat.st_mode & libc::S_IFMT == libc::S_IFDIR {
            let child = open_folder(fd, entry, libc::O_RDONLY)?;
            remove_folder(fd, entry, child, names, depth + 1, entries)?;
        } else {
            unlink_entry(fd, entry, 0)?;
        }
    }

    unlink_entry(parent, name, libc::AT_REMOVEDIR)
}

fn unlink_entry(parent: RawFd, name: &CStr, flags: libc::c_int) -> WriteResult<()> {
    // SAFETY: The parent descriptor is open and the name is NUL-terminated.
    if unsafe { libc::unlinkat(parent, name.as_ptr(), flags) } == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error() {
        Some(libc::ENOTEMPTY | libc::EEXIST | libc::ENOTDIR | libc::ELOOP)
            if flags == libc::AT_REMOVEDIR =>
        {
            Err(WriteError::Conflict(DELETE_TREE_CONFLICT))
        }
        _ => Err(error.into()),
    }
}

struct Directory(NonNull<libc::DIR>);

impl Directory {
    fn new(folder: OwnedFd) -> io::Result<Self> {
        // SAFETY: The descriptor refers to an open directory. fdopendir takes
        // ownership only on success, so OwnedFd still closes it on failure.
        let stream = unsafe { libc::fdopendir(folder.as_raw_fd()) };
        let stream = NonNull::new(stream).ok_or_else(io::Error::last_os_error)?;
        // The stream owns the original descriptor, one per recursion level.
        let _ = folder.into_raw_fd();
        Ok(Self(stream))
    }

    fn fd(&self) -> RawFd {
        // SAFETY: The stream came from fdopendir and still owns its descriptor.
        unsafe { libc::dirfd(self.0.as_ptr()) }
    }

    fn next_name(&mut self) -> io::Result<Option<&CStr>> {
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
#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
    #[test]
    fn removes_internal_tree_through_search_only_ancestor() {
        use std::os::unix::fs::PermissionsExt;

        let fixture = tempfile::tempdir().unwrap();
        let ancestor = fixture.path().canonicalize().unwrap().join("private");
        let root = ancestor.join("shared");
        let tree = root.join("displaced");
        fs::create_dir_all(tree.join("sub")).unwrap();
        fs::write(tree.join("sub/file.txt"), b"displaced").unwrap();
        fs::set_permissions(&ancestor, fs::Permissions::from_mode(0o100)).unwrap();

        let read_error = match fs::read_dir(&ancestor) {
            Ok(_) => {
                // Privileged test runners can read directories regardless of mode.
                fs::set_permissions(&ancestor, fs::Permissions::from_mode(0o700)).unwrap();
                return;
            }
            Err(error) => error,
        };
        let result = remove_tree_below(&root, Path::new("displaced"));
        fs::set_permissions(&ancestor, fs::Permissions::from_mode(0o700)).unwrap();

        assert_eq!(read_error.kind(), io::ErrorKind::PermissionDenied);
        result.unwrap();
        assert!(!tree.exists());
        assert!(root.is_dir());
    }

    #[test]
    fn refuses_metadata_from_a_different_directory() {
        let fixture = tempfile::tempdir().unwrap();
        let parent = fixture.path();
        fs::create_dir(parent.join("expected")).unwrap();
        fs::create_dir(parent.join("tree")).unwrap();
        fs::write(parent.join("expected/keep.txt"), b"expected").unwrap();
        fs::write(parent.join("tree/keep.txt"), b"current").unwrap();
        let expect = fs::symlink_metadata(parent.join("expected")).unwrap();
        let names = NameFilter::new(true, &[]).unwrap();

        let result = remove_tree(parent, OsStr::new("tree"), &expect, &names);

        assert!(
            matches!(result, Err(WriteError::Conflict(DELETE_TREE_CONFLICT))),
            "{result:?}"
        );
        assert_eq!(
            fs::read(parent.join("expected/keep.txt")).unwrap(),
            b"expected"
        );
        assert_eq!(fs::read(parent.join("tree/keep.txt")).unwrap(), b"current");
    }

    #[test]
    fn empties_the_open_directory_after_it_is_renamed() {
        let fixture = tempfile::tempdir().unwrap();
        let parent = fs::File::open(fixture.path()).unwrap();
        let tree = fixture.path().join("tree");
        let renamed = fixture.path().join("renamed");
        fs::create_dir(&tree).unwrap();
        fs::write(tree.join("file.txt"), b"visible").unwrap();
        let folder = open_folder(parent.as_raw_fd(), c"tree", libc::O_RDONLY).unwrap();
        fs::rename(&tree, &renamed).unwrap();
        let names = NameFilter::new(true, &[]).unwrap();
        let mut entries = 0;

        let result = remove_folder(
            parent.as_raw_fd(),
            c"tree",
            folder,
            Some(&names),
            0,
            &mut entries,
        );

        assert!(matches!(
            result,
            Err(WriteError::Path(crate::safe_path::PathError::NotFound))
        ));
        assert_eq!(entries, 1);
        assert!(fs::read_dir(renamed).unwrap().next().is_none());
    }

    #[test]
    fn removes_a_visible_tree_and_leaves_the_link_target() {
        let fixture = tempfile::tempdir().unwrap();
        let tree = fixture.path().join("tree");
        let target = fixture.path().join("target");
        fs::create_dir_all(tree.join("sub")).unwrap();
        fs::write(tree.join("sub/file.txt"), b"visible").unwrap();
        fs::create_dir(&target).unwrap();
        fs::write(target.join("keep.txt"), b"keep").unwrap();
        symlink(&target, tree.join("sub/link")).unwrap();
        let expect = fs::symlink_metadata(&tree).unwrap();
        let names = NameFilter::new(false, &[]).unwrap();

        remove_tree(fixture.path(), OsStr::new("tree"), &expect, &names).unwrap();

        assert!(!tree.exists());
        assert_eq!(fs::read(target.join("keep.txt")).unwrap(), b"keep");
    }

    #[test]
    fn refuses_non_utf8_and_excluded_names() {
        let names = NameFilter::new(false, &[]).unwrap();
        for name in [
            b"non-utf8-\xff".as_slice(),
            b".secret",
            b".serv-upload-0123abcd.part",
        ] {
            let fixture = tempfile::tempdir().unwrap();
            let tree = fixture.path().join("tree");
            fs::create_dir_all(tree.join("sub")).unwrap();
            let file = tree.join("sub").join(OsStr::from_bytes(name));
            if let Err(e) = fs::write(&file, b"protected") {
                // UTF-8-only file systems such as APFS refuse the name outright, so no
                // such entry can exist there to protect.
                assert_eq!(e.raw_os_error(), Some(libc::EILSEQ), "{e}");
                continue;
            }
            let expect = fs::symlink_metadata(&tree).unwrap();

            let result = remove_tree(fixture.path(), OsStr::new("tree"), &expect, &names);

            assert!(
                matches!(result, Err(WriteError::Conflict(DELETE_TREE_CONFLICT))),
                "{result:?}"
            );
            assert_eq!(fs::read(file).unwrap(), b"protected");
        }
    }
}
