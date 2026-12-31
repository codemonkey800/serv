use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::Path;

use super::*;
use crate::safe_path::PathError;
use crate::write::WriteError;

fn name(name: &str) -> &OsStr {
    OsStr::new(name)
}

fn read(path: impl AsRef<Path>) -> String {
    fs::read_to_string(path).unwrap()
}

// What the old path-based `rename_no_replace_*`, `reserve_then_rename_*` and
// `place_no_replace_*` tests pinned, through the facade. These run on every OS.

#[test]
fn rename_no_replace_refuses_an_existing_file() {
    let dir = tempfile::tempdir().unwrap();
    let folder = Folder::at(dir.path()).unwrap();
    fs::write(dir.path().join("from"), "source").unwrap();
    fs::write(dir.path().join("to"), "destination").unwrap();

    assert!(
        !folder
            .rename_no_replace(name("from"), &folder, name("to"))
            .unwrap()
    );
    assert_eq!(read(dir.path().join("from")), "source");
    assert_eq!(read(dir.path().join("to")), "destination");
}

#[test]
fn rename_no_replace_refuses_an_existing_folder() {
    let dir = tempfile::tempdir().unwrap();
    let folder = Folder::at(dir.path()).unwrap();
    fs::create_dir(dir.path().join("from")).unwrap();
    fs::create_dir(dir.path().join("to")).unwrap();
    fs::write(dir.path().join("from/file"), "source").unwrap();

    assert!(
        !folder
            .rename_no_replace(name("from"), &folder, name("to"))
            .unwrap()
    );
    assert_eq!(read(dir.path().join("from/file")), "source");
    assert_eq!(fs::read_dir(dir.path().join("to")).unwrap().count(), 0);
}

#[test]
fn rename_no_replace_places_on_a_free_name() {
    let dir = tempfile::tempdir().unwrap();
    let folder = Folder::at(dir.path()).unwrap();
    fs::write(dir.path().join("from"), "source").unwrap();

    assert!(
        folder
            .rename_no_replace(name("from"), &folder, name("to"))
            .unwrap()
    );
    assert!(!dir.path().join("from").exists());
    assert_eq!(read(dir.path().join("to")), "source");
}

#[test]
fn rename_no_replace_moves_between_folders() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("a")).unwrap();
    fs::create_dir(dir.path().join("b")).unwrap();
    let a = Folder::at(&dir.path().join("a")).unwrap();
    let b = Folder::at(&dir.path().join("b")).unwrap();
    fs::write(dir.path().join("a/f"), "source").unwrap();

    assert!(a.rename_no_replace(name("f"), &b, name("g")).unwrap());
    assert!(!dir.path().join("a/f").exists());
    assert_eq!(read(dir.path().join("b/g")), "source");
}

#[test]
fn rename_replaces_what_is_there() {
    let dir = tempfile::tempdir().unwrap();
    let folder = Folder::at(dir.path()).unwrap();
    fs::write(dir.path().join("from"), "source").unwrap();
    fs::write(dir.path().join("to"), "destination").unwrap();

    folder.rename(name("from"), &folder, name("to")).unwrap();

    assert!(!dir.path().join("from").exists());
    assert_eq!(read(dir.path().join("to")), "source");
}

#[test]
fn place_no_replace_places_on_a_free_name() {
    let dir = tempfile::tempdir().unwrap();
    let folder = Folder::at(dir.path()).unwrap();
    fs::write(dir.path().join(".part"), "new").unwrap();

    assert!(
        folder
            .place_no_replace(name(".part"), name("f.txt"))
            .unwrap()
    );
    assert_eq!(read(dir.path().join("f.txt")), "new");
    assert!(!dir.path().join(".part").exists());
}

#[test]
fn place_no_replace_leaves_a_taken_name_alone() {
    let dir = tempfile::tempdir().unwrap();
    let folder = Folder::at(dir.path()).unwrap();
    fs::write(dir.path().join(".part"), "new").unwrap();
    fs::write(dir.path().join("f.txt"), "old").unwrap();

    assert!(
        !folder
            .place_no_replace(name(".part"), name("f.txt"))
            .unwrap()
    );
    assert_eq!(read(dir.path().join("f.txt")), "old");
    assert_eq!(read(dir.path().join(".part")), "new");
}

#[test]
fn place_no_replace_with_a_missing_part_leaves_the_folder_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let folder = Folder::at(dir.path()).unwrap();

    let err = folder
        .place_no_replace(name(".serv-upload-gone.part"), name("f.txt"))
        .unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::NotFound);
    assert!(!dir.path().join("f.txt").exists());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);

    // A taken name is also left alone.
    fs::write(dir.path().join("f.txt"), "old").unwrap();
    assert!(
        folder
            .place_no_replace(name(".serv-upload-gone.part"), name("f.txt"))
            .is_err()
    );
    assert_eq!(read(dir.path().join("f.txt")), "old");
}

#[test]
fn create_new_refuses_an_existing_name() {
    let dir = tempfile::tempdir().unwrap();
    let folder = Folder::at(dir.path()).unwrap();
    fs::write(dir.path().join("f"), "old").unwrap();

    let err = folder.create_new(name("f"), false).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(read(dir.path().join("f")), "old");
    folder.create_new(name("g"), true).unwrap();
    assert!(dir.path().join("g").is_file());
}

#[test]
fn lstat_describes_the_entry() {
    let dir = tempfile::tempdir().unwrap();
    let folder = Folder::at(dir.path()).unwrap();
    fs::write(dir.path().join("file"), "four").unwrap();
    fs::create_dir(dir.path().join("sub")).unwrap();

    let file = folder.lstat(name("file")).unwrap();
    assert!(file.is_file() && !file.is_dir() && !file.is_symlink());
    assert_eq!(file.len(), 4);
    assert!(folder.lstat(name("sub")).unwrap().is_dir());
    assert_eq!(
        folder.lstat(name("missing")).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    let meta = fs::symlink_metadata(dir.path().join("file")).unwrap();
    assert_eq!(Stat::from(&meta).len(), 4);
    assert!(Stat::from(&meta).is_file());
}

#[cfg(unix)]
#[test]
fn mkdir_private_makes_an_owner_only_folder() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let folder = Folder::at(dir.path()).unwrap();

    folder.mkdir_private(name("private")).unwrap();

    let mode = fs::metadata(dir.path().join("private"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700, "{mode:o}");
    assert_eq!(
        folder.mkdir_private(name("private")).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
}

#[test]
fn mkdir_rmdir_unlink_and_sync_act_in_the_folder() {
    let dir = tempfile::tempdir().unwrap();
    let folder = Folder::at(dir.path()).unwrap();

    folder.mkdir(name("sub")).unwrap();
    assert!(dir.path().join("sub").is_dir());
    assert_eq!(
        folder.mkdir(name("sub")).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    folder.rmdir(name("sub")).unwrap();
    assert!(!dir.path().join("sub").exists());

    fs::write(dir.path().join("f"), "x").unwrap();
    folder.unlink(name("f")).unwrap();
    assert!(!dir.path().join("f").exists());
    folder.sync();
}

#[test]
fn a_walk_outside_the_root_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    fs::create_dir(root.join("a")).unwrap();
    let other = tempfile::tempdir().unwrap();

    let result = Folder::open(&root.join("a"), &root);
    assert!(
        matches!(result, Err(WriteError::Path(PathError::Forbidden))),
        "{result:?}"
    );
    let result = Folder::open(&root, other.path());
    assert!(
        matches!(result, Err(WriteError::Path(PathError::Forbidden))),
        "{result:?}"
    );
}

#[test]
fn the_before_open_hook_runs_once_with_the_path() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sink = seen.clone();
    BEFORE_OPEN.set(Some(Box::new(move |path| {
        sink.borrow_mut().push(path.to_path_buf());
    })));

    Folder::open(&root, &root).unwrap();
    Folder::open(&root, &root).unwrap();

    assert_eq!(*seen.borrow(), vec![root]);
}

#[cfg(unix)]
#[test]
fn a_leased_open_is_retried_only_so_long() {
    use std::time::Duration;

    use super::unix::retry_while_leased;

    let busy = || io::Error::from(io::ErrorKind::WouldBlock);
    let mut tries = 0;
    let opened = retry_while_leased(Duration::from_secs(10), || {
        tries += 1;
        if tries < 3 { Err(busy()) } else { Ok(tries) }
    });
    assert_eq!(opened.unwrap(), 3);

    let limit = Duration::from_millis(20);
    let started = std::time::Instant::now();
    let held = retry_while_leased(limit, || Err::<(), _>(busy()));
    assert_eq!(held.unwrap_err().kind(), io::ErrorKind::WouldBlock);
    assert!(started.elapsed() >= limit);

    // Any other answer is passed on at once.
    let mut tries = 0;
    let other = retry_while_leased(Duration::from_secs(10), || {
        tries += 1;
        Err::<(), _>(io::Error::from(io::ErrorKind::PermissionDenied))
    });
    assert_eq!(other.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(tries, 1);
}

#[cfg(unix)]
mod race {
    use std::os::unix::fs::symlink;

    use super::*;
    use crate::write::WriteResult;

    struct Fixture {
        _tmp: tempfile::TempDir,
        root: std::path::PathBuf,
        outside: std::path::PathBuf,
    }

    fn fixture() -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let root = base.join("root");
        let outside = base.join("outside");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&outside).unwrap();
        Fixture {
            _tmp: tmp,
            root,
            outside,
        }
    }

    fn is_path_changed<T: std::fmt::Debug>(result: &WriteResult<T>) -> bool {
        matches!(result, Err(WriteError::Conflict(PATH_CHANGED)))
    }

    #[test]
    fn the_walk_refuses_a_component_swapped_for_a_symlink() {
        let f = fixture();
        fs::create_dir_all(f.root.join("a/b")).unwrap();
        let (root, outside) = (f.root.clone(), f.outside.clone());
        BEFORE_OPEN.set(Some(Box::new(move |_| {
            fs::rename(root.join("a"), root.join("a-away")).unwrap();
            symlink(&outside, root.join("a")).unwrap();
        })));

        let result = Folder::open(&f.root, &f.root.join("a/b"));

        assert!(is_path_changed(&result), "{result:?}");
    }

    #[test]
    fn the_walk_refuses_a_final_symlink_and_a_file_where_a_folder_was() {
        let f = fixture();
        symlink(&f.outside, f.root.join("link")).unwrap();
        fs::write(f.root.join("file"), "x").unwrap();

        for entry in ["link", "file"] {
            let result = Folder::open(&f.root, &f.root.join(entry));
            assert!(is_path_changed(&result), "{entry}: {result:?}");
        }
    }

    #[test]
    fn a_missing_folder_is_not_found() {
        let f = fixture();
        let result = Folder::open(&f.root, &f.root.join("missing"));
        assert!(
            matches!(result, Err(WriteError::Path(PathError::NotFound))),
            "{result:?}"
        );
    }

    #[test]
    fn a_held_handle_keeps_acting_in_the_folder_after_it_is_swapped() {
        let f = fixture();
        fs::create_dir(f.root.join("d")).unwrap();
        fs::write(f.root.join("d/old"), "old").unwrap();
        let held = Folder::open(&f.root, &f.root.join("d")).unwrap();
        fs::rename(f.root.join("d"), f.root.join("moved")).unwrap();
        symlink(&f.outside, f.root.join("d")).unwrap();

        held.mkdir(name("sub")).unwrap();
        drop(held.create_new(name("new"), false).unwrap());
        held.rename(name("new"), &held, name("renamed")).unwrap();
        held.unlink(name("old")).unwrap();

        assert!(f.root.join("moved/sub").is_dir());
        assert!(f.root.join("moved/renamed").is_file());
        assert!(!f.root.join("moved/old").exists());
        assert_eq!(fs::read_dir(&f.outside).unwrap().count(), 0);
    }

    #[test]
    fn create_new_and_mkdir_do_not_follow_a_dangling_final_symlink() {
        let f = fixture();
        let folder = Folder::at(&f.root).unwrap();
        let target = f.outside.join("created");
        symlink(&target, f.root.join("x")).unwrap();

        let err = folder.create_new(name("x"), false).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        let err = folder.mkdir(name("x")).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        let err = folder.create_append(name("x"), false).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert!(!target.exists());
    }

    #[test]
    fn open_read_and_open_append_refuse_a_final_symlink() {
        let f = fixture();
        let folder = Folder::at(&f.root).unwrap();
        let secret = f.outside.join("secret");
        fs::write(&secret, "secret").unwrap();
        symlink(&secret, f.root.join("link")).unwrap();

        assert!(folder.open_read(name("link")).is_err());
        assert!(folder.open_append(name("link")).is_err());
        assert_eq!(read(&secret), "secret");
        assert!(folder.lstat(name("link")).unwrap().is_symlink());
        assert_eq!(folder.read_link(name("link")).unwrap(), secret);
    }

    #[test]
    fn open_read_and_append_work_on_a_regular_file() {
        use std::io::{Read, Write};

        let f = fixture();
        let folder = Folder::at(&f.root).unwrap();
        fs::write(f.root.join("file"), "ab").unwrap();

        let mut text = String::new();
        folder
            .open_read(name("file"))
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text, "ab");
        folder
            .open_append(name("file"))
            .unwrap()
            .write_all(b"c")
            .unwrap();
        assert_eq!(read(f.root.join("file")), "abc");
        folder
            .create_append(name("new"), true)
            .unwrap()
            .write_all(b"d")
            .unwrap();
        assert_eq!(read(f.root.join("new")), "d");
    }

    #[test]
    fn a_private_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;

        let f = fixture();
        let folder = Folder::at(&f.root).unwrap();
        drop(folder.create_new(name("private"), true).unwrap());
        let mode = fs::metadata(f.root.join("private"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0, "{mode:o}");
    }

    #[test]
    fn rename_no_replace_keeps_a_destination_that_appears_late() {
        let f = fixture();
        fs::create_dir(f.root.join("a")).unwrap();
        fs::create_dir(f.root.join("b")).unwrap();
        let a = Folder::at(&f.root.join("a")).unwrap();
        let b = Folder::at(&f.root.join("b")).unwrap();
        fs::write(f.root.join("a/f"), "source").unwrap();
        // A local process puts the destination in place after the caller looked.
        fs::write(f.root.join("b/f"), "late").unwrap();

        assert!(!a.rename_no_replace(name("f"), &b, name("f")).unwrap());
        assert_eq!(read(f.root.join("a/f")), "source");
        assert_eq!(read(f.root.join("b/f")), "late");
    }

    #[test]
    fn reserve_then_rename_places_and_leaves_a_taken_name_alone() {
        let f = fixture();
        let folder = Folder::at(&f.root).unwrap();
        fs::write(f.root.join(".part"), "new").unwrap();

        assert!(
            super::super::unix::reserve_then_rename(&folder, name(".part"), &folder, name("f"))
                .unwrap()
        );
        assert_eq!(read(f.root.join("f")), "new");
        assert!(!f.root.join(".part").exists());

        fs::write(f.root.join(".part"), "newer").unwrap();
        assert!(
            !super::super::unix::reserve_then_rename(&folder, name(".part"), &folder, name("f"))
                .unwrap()
        );
        assert_eq!(read(f.root.join("f")), "new");
        assert_eq!(read(f.root.join(".part")), "newer");
    }

    /// The hard-link fallback of `rename_no_replace`, driven directly: the filesystems that
    /// reach it can't be had in a test.
    #[test]
    fn a_link_fallback_that_cannot_remove_the_source_undoes_itself() {
        use std::os::unix::fs::PermissionsExt;

        use super::super::unix::{OldName, place_between};

        let f = fixture();
        let (locked, open) = (f.root.join("locked"), f.root.join("open"));
        fs::create_dir(&locked).unwrap();
        fs::create_dir(&open).unwrap();
        fs::write(locked.join("f"), "source").unwrap();
        let from = Folder::at(&locked).unwrap();
        let to = Folder::at(&open).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();
        // Privileged runners write any folder, so the unlink can't be made to fail.
        if fs::write(locked.join("probe"), "").is_ok() {
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
            return;
        }

        let renamed = place_between(&from, name("f"), &to, name("renamed"), OldName::MustGo);
        let placed = place_between(&from, name("f"), &to, name("placed"), OldName::MayStay);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();

        let error = renamed.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(!open.join("renamed").exists());
        assert_eq!(read(locked.join("f")), "source");
        // An upload's placement stands, whatever became of the part file.
        assert!(placed.unwrap());
        assert_eq!(read(open.join("placed")), "source");
    }

    #[test]
    fn names_that_are_not_one_component_are_refused() {
        let f = fixture();
        let folder = Folder::at(&f.root).unwrap();
        fs::write(f.outside.join("file"), "x").unwrap();

        for bad in ["", ".", "..", "a/b", "../outside/file"] {
            let err = folder.lstat(name(bad)).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "{bad:?}");
            assert!(folder.unlink(name(bad)).is_err(), "{bad:?}");
            assert!(folder.open_read(name(bad)).is_err(), "{bad:?}");
        }
        assert!(f.outside.join("file").exists());
    }

    #[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
    #[test]
    fn the_walk_passes_a_search_only_ancestor() {
        use std::os::unix::fs::PermissionsExt;

        let f = fixture();
        let ancestor = f.root.join("private");
        let root = ancestor.join("shared");
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::set_permissions(&ancestor, fs::Permissions::from_mode(0o100)).unwrap();

        let readable = fs::read_dir(&ancestor).is_ok();
        let result = Folder::open(&root, &root.join("sub")).and_then(|folder| {
            // Both the folder and its ancestor are search-only, yet writes land in it.
            folder.mkdir(name("made"))?;
            Ok(())
        });
        fs::set_permissions(&ancestor, fs::Permissions::from_mode(0o700)).unwrap();

        if readable {
            // Privileged runners read any folder: the permission check proves nothing.
            return;
        }
        result.unwrap();
        assert!(root.join("sub/made").is_dir());
    }

    #[test]
    fn open_creating_makes_only_the_allowed_trailing_components() {
        let f = fixture();
        fs::create_dir(f.root.join("x")).unwrap();

        let folder = Folder::open_creating(&f.root, &f.root.join("x/y/z"), 2).unwrap();

        assert_eq!(folder.path(), f.root.join("x/y/z"));
        assert!(f.root.join("x/y/z").is_dir());
    }

    #[test]
    fn open_creating_fails_on_an_earlier_missing_component() {
        let f = fixture();

        let result = Folder::open_creating(&f.root, &f.root.join("x/y/z"), 2);

        assert!(
            matches!(result, Err(WriteError::Path(PathError::NotFound))),
            "{result:?}"
        );
        assert!(!f.root.join("x").exists());
        let result = Folder::open_creating(&f.root, &f.root.join("x"), 2);
        assert!(
            matches!(result, Err(WriteError::Path(PathError::Forbidden))),
            "{result:?}"
        );
    }

    #[test]
    fn open_creating_accepts_a_folder_another_upload_made_first() {
        let f = fixture();
        let made = f.root.join("x");
        let hook_made = made.clone();
        BEFORE_OPEN.set(Some(Box::new(move |_| {
            fs::create_dir(&hook_made).unwrap();
        })));

        let folder = Folder::open_creating(&f.root, &made.join("y"), 2).unwrap();

        assert_eq!(folder.path(), made.join("y"));
    }

    #[test]
    fn open_creating_refuses_a_link_swapped_in_for_a_component() {
        let f = fixture();
        fs::create_dir(f.root.join("x")).unwrap();
        let (root, outside) = (f.root.clone(), f.outside.clone());
        BEFORE_OPEN.set(Some(Box::new(move |_| {
            fs::remove_dir(root.join("x")).unwrap();
            symlink(&outside, root.join("x")).unwrap();
        })));

        let result = Folder::open_creating(&f.root, &f.root.join("x/y"), 1);

        assert!(is_path_changed(&result), "{result:?}");
        assert_eq!(fs::read_dir(&f.outside).unwrap().count(), 0);
    }
}
