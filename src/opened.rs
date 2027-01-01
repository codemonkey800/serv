//! Opening for reads: the file or folder at a checked canonical path, and nothing else.
//!
//! A read resolves a request to a canonical path and runs its checks on it. Opening that path by
//! name later would follow whatever is there by then, so every content read opens it here
//! instead, and a path that changed since it was canonicalized reads as not found.
//!
//! - On Unix the path is walked from `/` one component at a time without following a link.
//! - On Windows the file or folder is opened by name, and the final path of the open handle must
//!   be the path asked for.
//! - Elsewhere the path is canonicalized again just before the open. That is no stronger than a
//!   name.
//!
//! **Pass canonical paths only** (`Resolved.fs_path`, or a canonical folder plus a name read
//! from it): any other spelling of a path reads as not found, or is refused.
//!
//! No root is taken. Containment and rules belong to [`crate::safe_path`] and the callers'
//! checks, which judged the canonical path itself: with `--follow-external-symlinks` it may lie
//! outside every served folder, and with several folders the rules applied are those of the
//! folder that holds it.

use std::fs::{File, Metadata};
use std::io;
use std::path::{Path, PathBuf};

use crate::write::DirStat;

/// A regular file opened at the canonical path that was checked, with the metadata of the
/// open file (not of the name).
pub(crate) struct Opened {
    pub(crate) file: File,
    pub(crate) meta: Metadata,
}

/// Opens the regular file at `real`, which must be the canonical path the read check returned
/// (`Resolved.fs_path`, or a canonical folder plus a name read from it). Blocking.
///
/// Errors: `io::ErrorKind::NotFound` when the file is gone or the path changed since it was
/// canonicalized (a component is now a link or not a folder; on Windows the open handle is
/// not at `real`); `io::ErrorKind::InvalidInput` when it is not a regular file; other OS
/// errors unchanged.
pub(crate) fn file(real: &Path) -> io::Result<Opened> {
    #[cfg(test)]
    hook::run(real);
    let file = open_file(real)?;
    let meta = file.metadata()?;
    Ok(Opened { file, meta })
}

/// [`file`] on a blocking thread.
pub(crate) async fn file_async(real: PathBuf) -> io::Result<Opened> {
    tokio::task::spawn_blocking(move || file(&real))
        .await
        .map_err(io::Error::other)?
}

/// The time and mode of the folder at the canonical path `real`, reached the same way.
/// Blocking. `NotFound` when the path changed or it is not a folder.
///
/// No permission on the folder itself is needed: one that can't be listed or entered still
/// has them, and a download includes it empty.
pub(crate) fn dir(real: &Path) -> io::Result<DirStat> {
    #[cfg(test)]
    hook::run(real);
    dir_stat(real)
}

/// The path is not what it was when it was checked.
#[cfg(not(unix))]
fn changed() -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, crate::write::PATH_CHANGED)
}

#[cfg(unix)]
fn open_file(real: &Path) -> io::Result<File> {
    let (Some(parent), Some(name)) = (real.parent(), real.file_name()) else {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    };
    crate::write::Folder::open_for_read(parent)?.open_regular(name)
}

/// Read in the parent, by name and without following a link: opening the folder itself would
/// need search permission on it where there is no `O_PATH` (macOS).
#[cfg(unix)]
fn dir_stat(real: &Path) -> io::Result<DirStat> {
    match (real.parent(), real.file_name()) {
        (Some(parent), Some(name)) => crate::write::Folder::open_for_read(parent)?.stat_dir(name),
        // `/` has no parent.
        _ => crate::write::Folder::open_for_read(real)?.stat_self(),
    }
}

#[cfg(windows)]
fn open_file(real: &Path) -> io::Result<File> {
    let file = File::open(real)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    check_path(&file, real)?;
    Ok(file)
}

#[cfg(windows)]
fn dir_stat(real: &Path) -> io::Result<DirStat> {
    plain_dir_stat(&windows_dir(real, true)?.metadata()?)
}

/// Hold the checked directory in place for callers that enumerate its entries by name.
#[cfg(windows)]
pub(crate) fn pinned_dir(real: &Path) -> io::Result<File> {
    windows_dir(real, false)
}

#[cfg(windows)]
fn windows_dir(real: &Path, share_delete: bool) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;

    const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const SHARE_READ_WRITE: u32 = 0x0000_0003;
    const SHARE_DELETE: u32 = 0x0000_0004;
    const LIST_DIRECTORY: u32 = 0x0000_0001;
    // A stat only needs metadata. A pinned handle asks for list access so Windows
    // enforces its sharing mode for the lifetime of the scan.
    let folder = std::fs::OpenOptions::new()
        .access_mode(if share_delete { 0 } else { LIST_DIRECTORY })
        .share_mode(SHARE_READ_WRITE | if share_delete { SHARE_DELETE } else { 0 })
        .custom_flags(BACKUP_SEMANTICS)
        .open(real)?;
    if !folder.metadata()?.is_dir() {
        return Err(changed());
    }
    check_path(&folder, real)?;
    Ok(folder)
}

/// The open handle must be at `real`, spelled the same.
#[cfg(windows)]
fn check_path(file: &File, real: &Path) -> io::Result<()> {
    if crate::write::final_path(file)?.as_os_str() != real.as_os_str() {
        return Err(changed());
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn open_file(real: &Path) -> io::Result<File> {
    check_path(real)?;
    if !std::fs::metadata(real)?.is_file() {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    File::open(real)
}

#[cfg(not(any(unix, windows)))]
fn dir_stat(real: &Path) -> io::Result<DirStat> {
    check_path(real)?;
    plain_dir_stat(&std::fs::metadata(real)?)
}

#[cfg(not(unix))]
fn plain_dir_stat(meta: &Metadata) -> io::Result<DirStat> {
    if !meta.is_dir() {
        return Err(changed());
    }
    Ok(DirStat {
        modified: meta.modified().ok(),
        mode: 0,
    })
}

/// `real` must still be itself once every link is resolved. This is no stronger than a name:
/// the path can change again before it is opened.
#[cfg(not(any(unix, windows)))]
fn check_path(real: &Path) -> io::Result<()> {
    if std::fs::canonicalize(real)?.as_os_str() != real.as_os_str() {
        return Err(changed());
    }
    Ok(())
}

/// Lets a test change the tree between a check and the open, on whatever thread opens.
#[cfg(test)]
pub(crate) mod hook {
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, PoisonError};

    type Hook = Box<dyn FnOnce() + Send>;

    /// Keyed by path: tests use their own temp folders, so they don't fire each other's hooks.
    static HOOKS: Mutex<Vec<(PathBuf, Hook)>> = Mutex::new(Vec::new());

    /// Run `f` once, on whatever thread next calls `file` or `dir` with exactly `path`,
    /// before anything is opened. Tests swap a folder for a link inside it.
    pub(crate) fn before_open(path: &Path, f: impl FnOnce() + Send + 'static) {
        let mut hooks = HOOKS.lock().unwrap_or_else(PoisonError::into_inner);
        hooks.push((path.to_path_buf(), Box::new(f)));
    }

    /// How many descriptors this process holds on the file at the canonical path `path`.
    /// Tests use their own temp files, so others can't add to it.
    #[cfg(target_os = "linux")]
    pub(crate) fn open_handles(path: &Path) -> usize {
        std::fs::read_dir("/proc/self/fd")
            .expect("/proc/self/fd")
            .filter_map(|entry| std::fs::read_link(entry.ok()?.path()).ok())
            .filter(|target| target == path)
            .count()
    }

    pub(super) fn run(path: &Path) {
        let hook = {
            let mut hooks = HOOKS.lock().unwrap_or_else(PoisonError::into_inner);
            let found = hooks
                .iter()
                .position(|(at, _)| at.as_os_str() == path.as_os_str());
            found.map(|index| hooks.remove(index).1)
        };
        if let Some(hook) = hook {
            hook();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Read;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tempfile::TempDir;

    use super::*;

    /// A temp folder and its canonical path, which is what the opens take.
    fn tree() -> (TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        (tmp, base)
    }

    /// The kind of error an open answered with. `Opened` has no `Debug` for `unwrap_err`.
    fn refused(opened: io::Result<Opened>) -> io::ErrorKind {
        match opened {
            Ok(_) => panic!("opened"),
            Err(e) => e.kind(),
        }
    }

    fn contents(mut opened: Opened) -> String {
        let mut text = String::new();
        opened.file.read_to_string(&mut text).unwrap();
        text
    }

    #[test]
    fn a_regular_file_opens_with_its_own_metadata() {
        let (_tmp, base) = tree();
        fs::create_dir_all(base.join("a/b")).unwrap();
        fs::write(base.join("a/b/f.txt"), "hello").unwrap();
        let opened = file(&base.join("a/b/f.txt")).unwrap();
        assert!(opened.meta.is_file());
        assert_eq!(opened.meta.len(), 5);
        assert_eq!(contents(opened), "hello");
    }

    #[tokio::test]
    async fn file_async_opens_the_same_way() {
        let (_tmp, base) = tree();
        fs::write(base.join("f.txt"), "hello").unwrap();
        assert_eq!(
            contents(file_async(base.join("f.txt")).await.unwrap()),
            "hello"
        );
        assert_eq!(
            refused(file_async(base.join("missing")).await),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn missing_and_non_file_paths_are_refused() {
        let (_tmp, base) = tree();
        fs::create_dir(base.join("sub")).unwrap();
        fs::write(base.join("f.txt"), "x").unwrap();
        for missing in ["missing", "missing/f.txt", "f.txt/below"] {
            assert_eq!(
                refused(file(&base.join(missing))),
                io::ErrorKind::NotFound,
                "{missing}"
            );
        }
        assert!(file(&base.join("sub")).is_err());
    }

    #[test]
    fn dir_answers_for_folders_only() {
        let (_tmp, base) = tree();
        fs::create_dir(base.join("sub")).unwrap();
        fs::write(base.join("f.txt"), "x").unwrap();
        let meta = fs::metadata(base.join("sub")).unwrap();
        assert_eq!(
            dir(&base.join("sub")).unwrap().modified,
            Some(meta.modified().unwrap())
        );
        dir(&base).unwrap();
        assert_eq!(
            dir(&base.join("f.txt")).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        assert_eq!(
            dir(&base.join("missing")).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn the_hook_runs_once_and_only_for_its_path() {
        let (_tmp, base) = tree();
        fs::write(base.join("a"), "a").unwrap();
        fs::write(base.join("b"), "b").unwrap();
        let runs = Arc::new(AtomicUsize::new(0));
        let counted = runs.clone();
        hook::before_open(&base.join("a"), move || {
            counted.fetch_add(1, Ordering::SeqCst);
        });
        file(&base.join("b")).unwrap();
        assert_eq!(runs.load(Ordering::SeqCst), 0);
        file(&base.join("a")).unwrap();
        file(&base.join("a")).unwrap();
        assert_eq!(runs.load(Ordering::SeqCst), 1);
    }

    #[cfg(unix)]
    mod unix {
        use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

        use super::*;
        use crate::names::NameFilter;
        use crate::roots::{Reserved, Roots, Spec};
        use crate::safe_path::{self, ResolveOpts, Root};

        /// Puts a link to `target` where the folder or file at `path` was.
        fn swap_for_link(path: &Path, target: &Path) {
            let mut aside = path.as_os_str().to_owned();
            aside.push(".aside");
            fs::rename(path, aside).unwrap();
            symlink(target, path).unwrap();
        }

        /// `base/root/a/f.txt` to be read, and a file of the same name in `base/outside`.
        fn tree_with_outside() -> (TempDir, PathBuf) {
            let (tmp, base) = tree();
            fs::create_dir_all(base.join("root/a")).unwrap();
            fs::create_dir(base.join("outside")).unwrap();
            fs::write(base.join("root/a/f.txt"), "inside").unwrap();
            fs::write(base.join("outside/f.txt"), "outside").unwrap();
            (tmp, base)
        }

        #[test]
        fn a_folder_swapped_for_a_link_is_not_followed() {
            let (_tmp, base) = tree_with_outside();
            let real = base.join("root/a/f.txt");
            swap_for_link(&base.join("root/a"), &base.join("outside"));
            assert_eq!(fs::read_to_string(&real).unwrap(), "outside");
            assert_eq!(refused(file(&real)), io::ErrorKind::NotFound);
        }

        #[test]
        fn a_file_swapped_for_a_link_is_not_followed() {
            let (_tmp, base) = tree_with_outside();
            let real = base.join("root/a/f.txt");
            swap_for_link(&real, &base.join("outside/f.txt"));
            assert_eq!(refused(file(&real)), io::ErrorKind::NotFound);
        }

        #[test]
        fn dir_does_not_follow_a_folder_swapped_for_a_link() {
            let (_tmp, base) = tree_with_outside();
            swap_for_link(&base.join("root/a"), &base.join("outside"));
            assert_eq!(
                dir(&base.join("root/a")).unwrap_err().kind(),
                io::ErrorKind::NotFound
            );
        }

        #[test]
        fn dir_needs_no_permission_on_the_folder_itself() {
            let (_tmp, base) = tree();
            let locked = base.join("locked");
            fs::create_dir(&locked).unwrap();
            fs::write(locked.join("f.txt"), "x").unwrap();
            let mode =
                |mode| fs::set_permissions(&locked, fs::Permissions::from_mode(mode)).unwrap();
            mode(0);
            // Root reads everything, so there is nothing to see.
            let as_root = fs::read_dir(&locked).is_ok();
            let stat = dir(&locked);
            mode(0o755);
            if !as_root {
                let stat = stat.unwrap();
                assert_eq!(stat.mode & 0o7777, 0);
                assert!(stat.modified.is_some());
            }
        }

        #[test]
        fn dir_answers_for_the_top_of_the_filesystem() {
            let top = dir(Path::new("/")).unwrap();
            assert_eq!(top.mode, fs::metadata("/").unwrap().mode());
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn a_file_under_a_write_lease_is_waited_for() {
            use std::os::fd::AsRawFd;
            use std::time::{Duration, Instant};

            /// `fcntl`'s command to pick the signal for a lease break. `libc` lacks it here.
            const F_SETSIG: libc::c_int = 10;

            let (_tmp, base) = tree();
            let path = base.join("f.txt");
            fs::write(&path, "hello").unwrap();
            let holder = fs::File::open(&path).unwrap();
            let fd = holder.as_raw_fd();
            // The default signal, SIGIO, would end the test run. SIGURG is ignored.
            // SAFETY: These commands take an int and the descriptor is open.
            let leased = unsafe {
                libc::fcntl(fd, F_SETSIG, libc::SIGURG) == 0
                    && libc::fcntl(fd, libc::F_SETLEASE, libc::F_WRLCK) == 0
            };
            if !leased {
                eprintln!(
                    "skipping: no write lease here: {}",
                    io::Error::last_os_error()
                );
                return;
            }
            // Gives the lease up once the kernel says an open is waiting for it.
            let releaser = std::thread::spawn(move || {
                let started = Instant::now();
                // SAFETY: As above; `holder` is moved here, so the descriptor stays open.
                while unsafe { libc::fcntl(holder.as_raw_fd(), libc::F_GETLEASE) } == libc::F_WRLCK
                {
                    if started.elapsed() > Duration::from_secs(10) {
                        return false;
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
                // Longer than one try, shorter than the read's wait.
                std::thread::sleep(Duration::from_millis(100));
                // SAFETY: As above.
                unsafe { libc::fcntl(holder.as_raw_fd(), libc::F_SETLEASE, libc::F_UNLCK) == 0 }
            });
            assert_eq!(contents(file(&path).unwrap()), "hello");
            assert!(releaser.join().unwrap(), "the open never met the lease");
        }

        #[test]
        fn a_followed_external_link_resolves_to_a_path_that_opens() {
            let (_tmp, base) = tree_with_outside();
            symlink(base.join("outside"), base.join("root/link")).unwrap();
            let root = Root::new(base.join("root")).unwrap();
            let opts = ResolveOpts {
                follow_external_symlinks: true,
                ..ResolveOpts::default()
            };
            let resolved = safe_path::resolve(&root, "/link/f.txt", &opts).unwrap();
            assert_eq!(contents(file(&resolved.fs_path).unwrap()), "outside");
        }

        #[test]
        fn a_fifo_is_refused_without_blocking() {
            let (_tmp, base) = tree();
            let fifo = base.join("pipe");
            let made = std::process::Command::new("mkfifo").arg(&fifo).status();
            if !matches!(made, Ok(s) if s.success()) {
                return;
            }
            assert_eq!(refused(file(&fifo)), io::ErrorKind::InvalidInput);
            assert_eq!(dir(&fifo).unwrap_err().kind(), io::ErrorKind::NotFound);
        }

        #[test]
        fn a_folder_swapped_between_the_check_and_the_open_is_not_found() {
            let (_tmp, base) = tree_with_outside();
            let root = Root::new(base.join("root")).unwrap();
            let checked = safe_path::resolve(&root, "/a/f.txt", &ResolveOpts::default()).unwrap();
            let (folder, outside) = (base.join("root/a"), base.join("outside"));
            hook::before_open(&checked.fs_path, move || swap_for_link(&folder, &outside));
            assert_eq!(refused(file(&checked.fs_path)), io::ErrorKind::NotFound);
            // The swap did happen: by name, the checked path now leads outside.
            assert_eq!(fs::read_to_string(&checked.fs_path).unwrap(), "outside");
        }

        #[test]
        fn a_folder_swapped_for_a_link_into_another_served_folder_is_not_found() {
            let (_tmp, base) = tree();
            for folder in ["A/a", "B"] {
                fs::create_dir_all(base.join(folder)).unwrap();
            }
            fs::write(base.join("A/a/f.txt"), "from A").unwrap();
            fs::write(base.join("B/f.txt"), "from B").unwrap();
            let specs = ["A", "B"].map(|name| Spec {
                name: None,
                path: base.join(name),
            });
            let roots = Roots::build(&specs, &NameFilter::default(), Reserved::default()).unwrap();
            let checked = roots
                .resolve("/A/a/f.txt", &ResolveOpts::default())
                .unwrap();
            let (folder, other) = (base.join("A/a"), base.join("B"));
            hook::before_open(&checked.fs_path, move || swap_for_link(&folder, &other));
            assert_eq!(refused(file(&checked.fs_path)), io::ErrorKind::NotFound);
            assert_eq!(fs::read_to_string(&checked.fs_path).unwrap(), "from B");
        }
    }

    #[cfg(windows)]
    mod windows {
        use super::*;

        #[test]
        fn only_the_path_as_the_disk_spells_it_opens() {
            let (_tmp, base) = tree();
            fs::create_dir(base.join("Folder")).unwrap();
            fs::write(base.join("Folder/File.txt"), "x").unwrap();
            let real = base.join("Folder").join("File.txt");
            let opened = file(&real).unwrap();
            assert_eq!(crate::write::final_path(&opened.file).unwrap(), real);
            dir(&base.join("Folder")).unwrap();
            assert_eq!(
                refused(file(&base.join("Folder").join("file.TXT"))),
                io::ErrorKind::NotFound
            );
            assert_eq!(
                dir(&base.join("folder")).unwrap_err().kind(),
                io::ErrorKind::NotFound
            );
        }
    }
}
