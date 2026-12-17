use std::ffi::{CStr, CString, OsStr};
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use super::folder::{Directory, Folder, Stat, open_folder};
use super::{
    DELETE_TREE_CONFLICT, NameFilter, WriteError, WriteResult, check_delete_limits,
    check_delete_name,
};

/// Remove an internal directory without following symlinks or applying request name filters.
pub(super) fn remove_tree_below(root: &Path, rel: &Path) -> WriteResult<()> {
    // The walk starts at the filesystem root, so ancestors of the served root are opened
    // without following symlinks as well.
    let path = root.join(rel);
    let (parent, name) = Folder::open_parent(root, &path)?;
    let folder = parent.open_listing(name)?;
    let name = CString::new(name.as_bytes()).map_err(io::Error::from)?;
    let mut entries = 0;
    remove_folder(parent.fd(), &name, folder, None, 0, &mut entries)
}

pub(super) fn remove_tree(
    parent: &Path,
    name: &OsStr,
    expect: &Stat,
    names: &NameFilter,
) -> WriteResult<()> {
    let parent = Folder::open_by_path(parent)?;
    let folder = parent.open_listing(name)?;
    let name = CString::new(name.as_bytes()).map_err(io::Error::from)?;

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
    remove_folder(parent.fd(), &name, folder, Some(names), 0, &mut entries)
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
            let child = open_folder(fd, entry, libc::O_RDONLY, DELETE_TREE_CONFLICT)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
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
        let expect = Stat::from(&fs::symlink_metadata(parent.join("expected")).unwrap());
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
        let parent = Folder::open_by_path(fixture.path()).unwrap();
        let tree = fixture.path().join("tree");
        let renamed = fixture.path().join("renamed");
        fs::create_dir(&tree).unwrap();
        fs::write(tree.join("file.txt"), b"visible").unwrap();
        let folder = parent.open_listing(OsStr::new("tree")).unwrap();
        fs::rename(&tree, &renamed).unwrap();
        let names = NameFilter::new(true, &[]).unwrap();
        let mut entries = 0;

        let result = remove_folder(parent.fd(), c"tree", folder, Some(&names), 0, &mut entries);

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
        let expect = Stat::from(&fs::symlink_metadata(&tree).unwrap());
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
            let expect = Stat::from(&fs::symlink_metadata(&tree).unwrap());

            let result = remove_tree(fixture.path(), OsStr::new("tree"), &expect, &names);

            assert!(
                matches!(result, Err(WriteError::Conflict(DELETE_TREE_CONFLICT))),
                "{result:?}"
            );
            assert_eq!(fs::read(file).unwrap(), b"protected");
        }
    }
}
