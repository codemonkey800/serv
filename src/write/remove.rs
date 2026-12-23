use std::ffi::OsStr;
use std::path::Path;

use super::folder::{Directory, Folder, Stat};
use super::trash::MAX_TRASH_PARENT_DEPTH;
use super::{
    DELETE_TREE_CONFLICT, Limits, MAX_DELETE_DEPTH, NameFilter, WriteError, WriteResult,
    check_delete_limits, check_delete_name,
};

/// Why the purge keeps an item: part of it is on another device than the trash folder.
const OTHER_DEVICE: &str = "the item holds another filesystem, such as a mount";

/// Remove an internal directory without following symlinks or applying request name filters.
pub(super) fn remove_tree_below(root: &Path, rel: &Path) -> WriteResult<()> {
    remove_below(root, rel, Limits::DELETE)
}

/// Remove an expired item of the trash, like [`remove_tree_below`] but with room for all a
/// delete can put in one: the recreated parent folders, the entry, and a tree as deep as a
/// recursive delete accepts below it. There is no limit on entries, so no item is too big to
/// ever go.
///
/// No folder on another device than `device`, the trash folder's, is emptied or removed. The
/// item is walked once before anything goes, so one holding a mounted folder is left as it is.
pub(super) fn remove_trash_item(root: &Path, rel: &Path, device: u64) -> WriteResult<()> {
    let limits = Limits {
        entries: usize::MAX,
        depth: MAX_DELETE_DEPTH + MAX_TRASH_PARENT_DEPTH + 2,
        device: Some(device),
    };
    let path = root.join(rel);
    let (parent, name) = Folder::open_parent(root, &path)?;
    check_device(parent.open_listing(name)?, limits, 0, &mut 0)?;
    remove_below(root, rel, limits)
}

/// Refuses a folder the walk must not leave its device for. Folders only: on an overlayfs with
/// layers on different filesystems a file can report another device than its folder. A file
/// that is itself a mount point is still safe, because it can't be unlinked (`EBUSY`).
fn check_same_device(limits: Limits, folder: &Stat) -> WriteResult<()> {
    if limits.device.is_some_and(|device| folder.dev() != device) {
        return Err(WriteError::Conflict(OTHER_DEVICE));
    }
    Ok(())
}

/// The walk of [`remove_folder`] with nothing removed: is every folder on the device of `limits`?
fn check_device(
    folder: Folder,
    limits: Limits,
    depth: usize,
    entries: &mut usize,
) -> WriteResult<()> {
    check_same_device(limits, &folder.fstat()?)?;
    let mut directory = Directory::new(folder)?;
    while let Some(entry) = directory.next_name()? {
        let entry = entry.to_owned();
        let entry = entry.as_os_str();
        let folder = directory.folder();
        if matches!(entry.as_encoded_bytes(), b"." | b"..") {
            continue;
        }
        check_delete_limits(limits, *entries, depth + 1)?;
        *entries += 1;
        if folder.lstat(entry)?.is_dir() {
            check_device(folder.open_listing(entry)?, limits, depth + 1, entries)?;
        }
    }
    Ok(())
}

fn remove_below(root: &Path, rel: &Path, limits: Limits) -> WriteResult<()> {
    // The walk starts at the filesystem root, so ancestors of the served root are opened
    // without following symlinks as well.
    let path = root.join(rel);
    let (parent, name) = Folder::open_parent(root, &path)?;
    let folder = parent.open_listing(name)?;
    let identity = folder.fstat()?;
    let mut entries = 0;
    remove_folder(
        &parent,
        name,
        folder,
        &identity,
        None,
        limits,
        0,
        &mut entries,
    )
}

/// Remove the folder `name` in `parent`, and everything below it, acting only through
/// descriptors. `expect` is the folder the caller checked: a different one at `name` by now is
/// a conflict. Every folder is emptied through its own descriptor, then removed from its parent
/// only if the name still holds that same folder.
pub(super) fn remove_tree(
    parent: &Folder,
    name: &OsStr,
    expect: &Stat,
    names: &NameFilter,
) -> WriteResult<()> {
    let folder = parent.open_listing(name)?;
    let identity = folder.fstat()?;
    if !identity.same_entry(expect) {
        return Err(WriteError::Conflict(DELETE_TREE_CONFLICT));
    }
    let mut entries = 0;
    remove_folder(
        parent,
        name,
        folder,
        &identity,
        Some(names),
        Limits::DELETE,
        0,
        &mut entries,
    )
}

#[allow(clippy::too_many_arguments)] // One recursive walk; the last two are its progress.
fn remove_folder(
    parent: &Folder,
    name: &OsStr,
    folder: Folder,
    identity: &Stat,
    names: Option<&NameFilter>,
    limits: Limits,
    depth: usize,
    entries: &mut usize,
) -> WriteResult<()> {
    // Here and below, in case something was mounted after the item was checked.
    check_same_device(limits, identity)?;
    let mut directory = Directory::new(folder)?;
    while let Some(entry) = directory.next_name()? {
        // The name borrows the stream; the folder acts on it through the same descriptor.
        let entry = entry.to_owned();
        let entry = entry.as_os_str();
        let folder = directory.folder();
        if matches!(entry.as_encoded_bytes(), b"." | b"..") {
            continue;
        }
        check_delete_limits(limits, *entries, depth + 1)?;
        *entries += 1;
        if let Some(names) = names {
            check_delete_name(entry, names)?;
        }

        if folder.lstat(entry)?.is_dir() {
            let child = folder.open_listing(entry)?;
            let child_identity = child.fstat()?;
            remove_folder(
                folder,
                entry,
                child,
                &child_identity,
                names,
                limits,
                depth + 1,
                entries,
            )?;
        } else {
            remove_file(folder, entry)?;
        }
    }

    remove_emptied(parent, name, identity)
}

/// Remove a file or link. One that became a folder since it was listed is a conflict.
fn remove_file(folder: &Folder, name: &OsStr) -> WriteResult<()> {
    match folder.unlink(name) {
        Ok(()) => Ok(()),
        // Linux says EISDIR for a folder, others EPERM, which also means an immutable file.
        Err(error)
            if matches!(error.raw_os_error(), Some(libc::EISDIR | libc::EPERM))
                && folder.lstat(name).is_ok_and(|now| now.is_dir()) =>
        {
            Err(WriteError::Conflict(DELETE_TREE_CONFLICT))
        }
        Err(error) => Err(error.into()),
    }
}

/// Remove the folder `name` from `parent` after it was emptied through its descriptor.
///
/// The name is checked first: it must still hold the folder that was emptied (`identity`), not
/// another one put there since. POSIX cannot unlink by descriptor, so the instant between this
/// check and the unlink remains. In it only a different, empty folder at the same name can be
/// removed: a link fails with `ENOTDIR` and a folder with entries with `ENOTEMPTY`, both of
/// which are conflicts. serv's own requests cannot be that racer: a delete holds `MOVE_GATE`,
/// and no request reaches into the trash items the purge removes.
fn remove_emptied(parent: &Folder, name: &OsStr, identity: &Stat) -> WriteResult<()> {
    #[cfg(test)]
    tests::run_before_remove(&parent.path().join(name));
    let now = parent.lstat(name)?;
    if !now.is_dir() || !now.same_entry(identity) {
        return Err(WriteError::Conflict(DELETE_TREE_CONFLICT));
    }
    match parent.rmdir(name) {
        Ok(()) => Ok(()),
        Err(error)
            if matches!(
                error.raw_os_error(),
                Some(libc::ENOTEMPTY | libc::EEXIST | libc::ENOTDIR | libc::ELOOP)
            ) =>
        {
            Err(WriteError::Conflict(DELETE_TREE_CONFLICT))
        }
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::ffi::OsStr;
    use std::fs;
    use std::io;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{MetadataExt, symlink};
    use std::path::PathBuf;

    type RemoveHook = Box<dyn FnMut(&Path)>;

    thread_local! {
        /// Runs before each final identity check with the path of the emptied folder, so a test
        /// can swap that folder for another entry in the gap the check closes.
        static BEFORE_REMOVE: Cell<Option<RemoveHook>> = const { Cell::new(None) };
    }

    pub(super) fn run_before_remove(path: &Path) {
        if let Some(mut hook) = BEFORE_REMOVE.take() {
            hook(path);
            BEFORE_REMOVE.set(Some(hook));
        }
    }

    /// Runs `swap` once, just before the folder at `at` gets removed.
    fn before_remove(at: PathBuf, swap: impl FnOnce() + 'static) {
        let mut swap = Some(swap);
        BEFORE_REMOVE.set(Some(Box::new(move |path| {
            if path == at
                && let Some(swap) = swap.take()
            {
                swap();
            }
        })));
    }

    fn all_names() -> NameFilter {
        NameFilter::new(true, &[]).unwrap()
    }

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

    /// Descriptors this process holds on `tree` or anything below it.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    fn open_below(tree: &Path) -> usize {
        fs::read_dir("/proc/self/fd")
            .unwrap()
            .filter_map(|fd| fs::read_link(fd.unwrap().path()).ok())
            .filter(|target| target.starts_with(tree))
            .count()
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[test]
    fn a_deep_delete_holds_one_descriptor_per_level() {
        const LEVELS: usize = 40;
        let fixture = tempfile::tempdir().unwrap();
        let base = fixture.path().canonicalize().unwrap();
        let tree = base.join("tree");
        let mut deepest = tree.clone();
        for level in 1..LEVELS {
            deepest.push(format!("d{level}"));
        }
        fs::create_dir_all(&deepest).unwrap();
        fs::write(deepest.join("file.txt"), b"deep").unwrap();
        let expect = Stat::from(&fs::symlink_metadata(&tree).unwrap());
        let parent = Folder::at(&base).unwrap();
        let held = std::rc::Rc::new(Cell::new(0));
        let seen = held.clone();
        let (below, at) = (tree.clone(), deepest.clone());
        BEFORE_REMOVE.set(Some(Box::new(move |path| {
            if path == at {
                seen.set(open_below(&below));
            }
        })));

        remove_tree(&parent, OsStr::new("tree"), &expect, &all_names()).unwrap();
        BEFORE_REMOVE.set(None);

        assert_eq!(held.get(), LEVELS);
        assert!(!tree.exists());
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
        let held = Folder::at(parent).unwrap();

        let result = remove_tree(&held, OsStr::new("tree"), &expect, &names);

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
        let parent = Folder::at(fixture.path()).unwrap();
        let tree = fixture.path().join("tree");
        let renamed = fixture.path().join("renamed");
        fs::create_dir(&tree).unwrap();
        fs::write(tree.join("file.txt"), b"visible").unwrap();
        let folder = parent.open_listing(OsStr::new("tree")).unwrap();
        fs::rename(&tree, &renamed).unwrap();
        let names = NameFilter::new(true, &[]).unwrap();
        let mut entries = 0;

        let identity = folder.fstat().unwrap();

        let result = remove_folder(
            &parent,
            OsStr::new("tree"),
            folder,
            &identity,
            Some(&names),
            Limits::DELETE,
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
        let expect = Stat::from(&fs::symlink_metadata(&tree).unwrap());
        let names = NameFilter::new(false, &[]).unwrap();

        let parent = Folder::at(fixture.path()).unwrap();

        remove_tree(&parent, OsStr::new("tree"), &expect, &names).unwrap();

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

            let parent = Folder::at(fixture.path()).unwrap();

            let result = remove_tree(&parent, OsStr::new("tree"), &expect, &names);

            assert!(
                matches!(result, Err(WriteError::Conflict(DELETE_TREE_CONFLICT))),
                "{result:?}"
            );
            assert_eq!(fs::read(file).unwrap(), b"protected");
        }
    }

    #[test]
    fn refuses_a_tree_deeper_than_a_delete_accepts() {
        let fixture = tempfile::tempdir().unwrap();
        let base = fixture.path().canonicalize().unwrap();
        let tree = base.join("tree");
        let mut deepest = tree.clone();
        for _ in 0..=MAX_DELETE_DEPTH {
            deepest.push("d");
        }
        fs::create_dir_all(&deepest).unwrap();
        let expect = Stat::from(&fs::symlink_metadata(&tree).unwrap());
        let parent = Folder::at(&base).unwrap();

        let result = remove_tree(&parent, OsStr::new("tree"), &expect, &all_names());

        assert!(matches!(result, Err(WriteError::Conflict(_))), "{result:?}");
        assert!(deepest.is_dir());
    }

    /// A planted item with a file two folders down, and the device it is on.
    fn item() -> (tempfile::TempDir, PathBuf, u64) {
        let fixture = tempfile::tempdir().unwrap();
        let base = fixture.path().canonicalize().unwrap();
        fs::create_dir_all(base.join("item/a/b")).unwrap();
        fs::write(base.join("item/a/b/file.txt"), b"data").unwrap();
        fs::write(base.join("item/top.txt"), b"data").unwrap();
        let device = fs::metadata(&base).unwrap().dev();
        (fixture, base, device)
    }

    #[test]
    fn a_trash_item_on_the_trash_device_is_removed() {
        let (_fixture, base, device) = item();

        remove_trash_item(&base, Path::new("item"), device).unwrap();

        assert!(!base.join("item").exists());
    }

    #[test]
    fn a_trash_item_on_another_device_is_left_whole() {
        let (_fixture, base, device) = item();
        let other =
            |result: &WriteResult<()>| matches!(result, Err(WriteError::Conflict(OTHER_DEVICE)));

        let result = remove_trash_item(&base, Path::new("item"), device + 1);

        assert!(other(&result), "{result:?}");
        assert!(base.join("item/a/b/file.txt").is_file());
        assert!(base.join("item/top.txt").is_file());

        // The remover refuses on its own too, for what is mounted after the first walk.
        let parent = Folder::at(&base).unwrap();
        let folder = parent.open_listing(OsStr::new("item")).unwrap();
        let identity = folder.fstat().unwrap();
        let limits = Limits {
            device: Some(device + 1),
            ..Limits::DELETE
        };
        let name = OsStr::new("item");
        let result = remove_folder(&parent, name, folder, &identity, None, limits, 0, &mut 0);

        assert!(other(&result), "{result:?}");
        assert!(base.join("item/a/b/file.txt").is_file());
        assert!(base.join("item/top.txt").is_file());
    }

    fn conflict(result: &WriteResult<()>) -> bool {
        matches!(result, Err(WriteError::Conflict(DELETE_TREE_CONFLICT)))
    }

    #[test]
    fn leaves_a_new_folder_put_at_the_name_after_the_walk() {
        let fixture = tempfile::tempdir().unwrap();
        let base = fixture.path().canonicalize().unwrap();
        let tree = base.join("tree");
        fs::create_dir(&tree).unwrap();
        fs::write(tree.join("file.txt"), b"visible").unwrap();
        let expect = Stat::from(&fs::symlink_metadata(&tree).unwrap());
        let parent = Folder::at(&base).unwrap();
        let (moved, new) = (base.join("moved"), tree.clone());
        before_remove(tree.clone(), move || {
            fs::rename(&new, &moved).unwrap();
            fs::create_dir(&new).unwrap();
        });

        let result = remove_tree(&parent, OsStr::new("tree"), &expect, &all_names());

        assert!(conflict(&result), "{result:?}");
        assert!(tree.is_dir());
        assert!(base.join("moved").is_dir());
        assert!(!tree.join("file.txt").exists());
    }

    #[test]
    fn leaves_a_link_put_at_the_name_after_the_walk() {
        let fixture = tempfile::tempdir().unwrap();
        let base = fixture.path().canonicalize().unwrap();
        let (tree, target) = (base.join("tree"), base.join("target"));
        fs::create_dir(&tree).unwrap();
        fs::create_dir(&target).unwrap();
        fs::write(target.join("keep.txt"), b"keep").unwrap();
        let expect = Stat::from(&fs::symlink_metadata(&tree).unwrap());
        let parent = Folder::at(&base).unwrap();
        let (moved, link, to) = (base.join("moved"), tree.clone(), target.clone());
        before_remove(tree.clone(), move || {
            fs::rename(&link, &moved).unwrap();
            symlink(&to, &link).unwrap();
        });

        let result = remove_tree(&parent, OsStr::new("tree"), &expect, &all_names());

        assert!(conflict(&result), "{result:?}");
        assert!(fs::symlink_metadata(&tree).unwrap().is_symlink());
        assert_eq!(fs::read(target.join("keep.txt")).unwrap(), b"keep");
    }

    #[test]
    fn leaves_a_new_folder_put_at_a_nested_name() {
        let fixture = tempfile::tempdir().unwrap();
        let base = fixture.path().canonicalize().unwrap();
        let (tree, sub) = (base.join("tree"), base.join("tree/sub"));
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join("file.txt"), b"visible").unwrap();
        let expect = Stat::from(&fs::symlink_metadata(&tree).unwrap());
        let parent = Folder::at(&base).unwrap();
        let (moved, new) = (tree.join("moved"), sub.clone());
        before_remove(sub.clone(), move || {
            fs::rename(&new, &moved).unwrap();
            fs::create_dir(&new).unwrap();
        });

        let result = remove_tree(&parent, OsStr::new("tree"), &expect, &all_names());

        assert!(conflict(&result), "{result:?}");
        assert!(sub.is_dir());
        assert!(tree.join("moved").is_dir());
    }

    #[test]
    fn a_file_that_became_a_folder_is_a_conflict() {
        let fixture = tempfile::tempdir().unwrap();
        let base = fixture.path().canonicalize().unwrap();
        let tree = base.join("tree");
        fs::create_dir(&tree).unwrap();
        let parent = Folder::at(&base).unwrap();
        fs::write(tree.join("entry"), b"file").unwrap();
        let folder = parent.open_listing(OsStr::new("tree")).unwrap();
        fs::remove_file(tree.join("entry")).unwrap();
        fs::create_dir(tree.join("entry")).unwrap();

        let result = remove_file(&folder, OsStr::new("entry"));

        assert!(conflict(&result), "{result:?}");
        assert!(tree.join("entry").is_dir());
    }
}
