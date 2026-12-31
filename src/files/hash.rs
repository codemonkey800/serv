//! SHA-256 of a file, read in fixed-size chunks on a blocking thread.
//!
//! Digests are cached in memory by canonical path, size and mtime, so a changed file never
//! gets an old digest. At most [`MAX_HASHES`] files are read at once. A request waiting its
//! turn holds no handle on its file, and one whose client goes away stops reading between
//! chunks.

use std::fmt::Write as _;
use std::io::{self, Read};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use lru::LruCache;
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

use crate::safe_path::Resolved;

/// Most files hashed at once.
pub const MAX_HASHES: usize = 2;
const CACHE_ENTRIES: usize = 4096;
/// Size of the read buffer.
const BUF: usize = 1024 * 1024;

/// What identifies a version of a file. `path` is canonical, so a symlink and its target
/// share an entry.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Key {
    path: PathBuf,
    len: u64,
    mtime: SystemTime,
}

/// Size and modification time of an open file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    len: u64,
    mtime: SystemTime,
}

impl Stamp {
    fn of(meta: &std::fs::Metadata) -> Stamp {
        Stamp {
            len: meta.len(),
            mtime: meta.modified().unwrap_or(UNIX_EPOCH),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum HashError {
    /// The file could not be opened.
    #[error("file not found")]
    NotFound,
    #[error("read failed: {0}")]
    Io(#[from] io::Error),
}

pub struct Hashes {
    cache: Mutex<LruCache<Key, String>>,
    permits: Arc<Semaphore>,
    /// How many misses have started to wait for a permit.
    #[cfg(test)]
    queued: std::sync::atomic::AtomicUsize,
}

impl std::fmt::Debug for Hashes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hashes").finish_non_exhaustive()
    }
}

impl Default for Hashes {
    fn default() -> Self {
        Self::new()
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Sets the flag when dropped, which is when the request future is dropped.
struct CancelOnDrop(Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl Hashes {
    pub fn new() -> Hashes {
        Hashes {
            cache: Mutex::new(LruCache::new(
                NonZeroUsize::new(CACHE_ENTRIES).unwrap_or(NonZeroUsize::MIN),
            )),
            permits: Arc::new(Semaphore::new(MAX_HASHES)),
            #[cfg(test)]
            queued: Default::default(),
        }
    }

    /// The lowercase hex SHA-256 of `file`. Cached digests are returned without reading.
    /// Dropping the returned future stops the read.
    pub async fn sha256(&self, file: &Resolved) -> Result<String, HashError> {
        // Only to look in the cache: the handle is dropped before the wait for a permit, so
        // the files open here are never more than the permits.
        let queued = open(&file.fs_path).await?.1;
        if let Some(hit) = lock(&self.cache).get(&queued) {
            return Ok(hit.clone());
        }
        #[cfg(test)]
        self.queued.fetch_add(1, Ordering::Relaxed);
        let permit = Arc::clone(&self.permits)
            .acquire_owned()
            .await
            .map_err(|_| io::Error::other("hash limiter closed"))?;
        // Opened again, now that it can be read: the key comes from the handle the bytes do.
        let (handle, want) = open(&file.fs_path).await?;
        // A request for the same file may have finished while this one waited.
        if let Some(hit) = lock(&self.cache).get(&want) {
            return Ok(hit.clone());
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let _guard = CancelOnDrop(Arc::clone(&cancel));
        let done = tokio::task::spawn_blocking(move || {
            // Held until the thread is done reading, so the cap counts real readers.
            let _permit = permit;
            digest(handle, &cancel)
        })
        .await
        .map_err(|e| io::Error::other(e.to_string()))??;
        let Some(done) = done else {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "hash cancelled").into());
        };
        if done.before == done.after {
            let key = Key {
                path: want.path,
                len: done.before.len,
                mtime: done.before.mtime,
            };
            lock(&self.cache).put(key, done.hex.clone());
        }
        Ok(done.hex)
    }
}

/// Opens the file at the canonical path `path` and says which version of it that is.
async fn open(path: &Path) -> Result<(std::fs::File, Key), HashError> {
    let opened = crate::opened::file_async(path.to_path_buf())
        .await
        .map_err(|_| HashError::NotFound)?;
    // The size and time of the open file, which is the one that gets read.
    let stamp = Stamp::of(&opened.meta);
    let key = Key {
        path: path.to_path_buf(),
        len: stamp.len,
        mtime: stamp.mtime,
    };
    Ok((opened.file, key))
}

/// A finished read: the digest and the file's stamp before and after it.
#[derive(Debug)]
struct Digested {
    hex: String,
    before: Stamp,
    after: Stamp,
}

/// Reads `file` in `BUF`-sized chunks. `Ok(None)` means `cancel` was set and the read
/// stopped early.
fn digest(mut file: std::fs::File, cancel: &AtomicBool) -> io::Result<Option<Digested>> {
    let before = Stamp::of(&file.metadata()?);
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; BUF];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let n = match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        hasher.update(&buf[..n]);
    }
    let after = Stamp::of(&file.metadata()?);
    let out: [u8; 32] = hasher.finalize().into();
    let mut hex = String::with_capacity(64);
    for b in out {
        let _ = write!(hex, "{b:02x}");
    }
    Ok(Some(Digested { hex, before, after }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::safe_path::{self, ResolveOpts, Root};
    use std::fs::{File, FileTimes};
    use std::time::Duration;

    const EMPTY: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    struct Fixture {
        dir: tempfile::TempDir,
        root: Root,
        opts: ResolveOpts,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let cfg = Config::for_root(dir.path());
        let root = Root {
            canon: std::fs::canonicalize(&cfg.root).unwrap(),
            file: None,
        };
        Fixture {
            dir,
            root,
            opts: ResolveOpts {
                names: Default::default(),
                follow_external_symlinks: false,
            },
        }
    }

    impl Fixture {
        fn write(&self, name: &str, bytes: &[u8]) {
            std::fs::write(self.dir.path().join(name), bytes).unwrap();
        }

        fn resolve(&self, name: &str) -> Resolved {
            safe_path::resolve(&self.root, name, &self.opts).unwrap()
        }

        fn set_mtime(&self, name: &str, t: SystemTime) {
            let f = File::options()
                .write(true)
                .open(self.dir.path().join(name))
                .unwrap();
            f.set_times(FileTimes::new().set_modified(t)).unwrap();
        }

        fn mtime(&self, name: &str) -> SystemTime {
            std::fs::metadata(self.dir.path().join(name))
                .unwrap()
                .modified()
                .unwrap()
        }
    }

    /// Non-repeating bytes, so a misplaced chunk changes the digest.
    fn noise(len: usize) -> Vec<u8> {
        let mut x: u32 = 0x1234_5678;
        (0..len)
            .map(|_| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (x >> 24) as u8
            })
            .collect()
    }

    fn hex_of(bytes: &[u8]) -> String {
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    #[tokio::test]
    async fn known_vectors() {
        let f = fixture();
        let hashes = Hashes::new();
        f.write("empty", b"");
        f.write("abc", b"abc");
        assert_eq!(hashes.sha256(&f.resolve("/empty")).await.unwrap(), EMPTY);
        assert_eq!(hashes.sha256(&f.resolve("/abc")).await.unwrap(), ABC);
    }

    #[tokio::test]
    async fn large_file_with_ragged_tail() {
        let f = fixture();
        let bytes = noise(2 * BUF + 17);
        f.write("big", &bytes);
        let got = Hashes::new().sha256(&f.resolve("/big")).await.unwrap();
        assert_eq!(got, hex_of(&bytes));
        assert_eq!(got.len(), 64);
    }

    #[tokio::test]
    async fn cache_hit_skips_the_read() {
        let f = fixture();
        let hashes = Hashes::new();
        f.write("a", b"old bytes");
        let old_mtime = f.mtime("a");
        let first = hashes.sha256(&f.resolve("/a")).await.unwrap();
        assert_eq!(first, hex_of(b"old bytes"));

        f.write("a", b"new bytes");
        f.set_mtime("a", old_mtime);
        let second = hashes.sha256(&f.resolve("/a")).await.unwrap();
        assert_eq!(second, first, "same size and mtime must hit the cache");
    }

    #[tokio::test]
    async fn cache_miss_on_change() {
        let f = fixture();
        let hashes = Hashes::new();
        f.write("a", b"old bytes");
        let old_mtime = f.mtime("a");
        hashes.sha256(&f.resolve("/a")).await.unwrap();

        f.write("a", b"longer new bytes");
        assert_eq!(
            hashes.sha256(&f.resolve("/a")).await.unwrap(),
            hex_of(b"longer new bytes")
        );

        f.write("a", b"same size!");
        let t = old_mtime + Duration::from_secs(60);
        f.set_mtime("a", t);
        let first = hashes.sha256(&f.resolve("/a")).await.unwrap();
        assert_eq!(first, hex_of(b"same size!"));

        f.write("a", b"SAME SIZE!");
        f.set_mtime("a", t + Duration::from_secs(60));
        assert_eq!(
            hashes.sha256(&f.resolve("/a")).await.unwrap(),
            hex_of(b"SAME SIZE!")
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn symlink_and_target_agree() {
        let f = fixture();
        f.write("real", b"abc");
        std::os::unix::fs::symlink(f.dir.path().join("real"), f.dir.path().join("link")).unwrap();
        let hashes = Hashes::new();
        let a = hashes.sha256(&f.resolve("/real")).await.unwrap();
        let link = f.resolve("/link");
        assert_eq!(link.fs_path, f.resolve("/real").fs_path);
        assert_eq!(hashes.sha256(&link).await.unwrap(), a);
        assert_eq!(a, ABC);
    }

    #[test]
    fn cancelled_read_returns_no_digest() {
        let f = fixture();
        f.write("a", &noise(BUF + 1));
        let cancel = AtomicBool::new(true);
        let file = File::open(f.dir.path().join("a")).unwrap();
        let got = digest(file, &cancel).unwrap();
        assert!(got.is_none());
    }

    #[tokio::test]
    async fn cancelled_request_frees_its_permit_and_caches_nothing() {
        let f = fixture();
        // A sparse 4 GiB file takes seconds to read, so the timeout always fires mid-read.
        let big = File::create(f.dir.path().join("big")).unwrap();
        big.set_len(4 << 30).unwrap();
        drop(big);
        let hashes = Hashes::new();
        let resolved = f.resolve("/big");
        let res = tokio::time::timeout(Duration::from_millis(100), hashes.sha256(&resolved)).await;
        assert!(res.is_err(), "the read should still be running");
        // The reader notices the flag between chunks and then gives its permit back.
        tokio::time::timeout(Duration::from_secs(30), async {
            while hashes.permits.available_permits() != MAX_HASHES {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the blocking read should stop and release its permit");
        assert_eq!(lock(&hashes.cache).len(), 0);
    }

    #[tokio::test]
    async fn vanished_file_is_not_found() {
        let f = fixture();
        f.write("a", b"abc");
        let resolved = f.resolve("/a");
        std::fs::remove_file(f.dir.path().join("a")).unwrap();
        let err = Hashes::new().sha256(&resolved).await.unwrap_err();
        assert!(matches!(err, HashError::NotFound), "{err:?}");
    }

    /// Runs `request` until it has joined the wait for a permit, which the test holds.
    async fn until_queued<F: Future>(hashes: &Hashes, request: &mut std::pin::Pin<Box<F>>) {
        tokio::time::timeout(Duration::from_secs(10), async {
            while hashes.queued.load(Ordering::Relaxed) == 0 {
                assert!(futures_util::poll!(request.as_mut()).is_pending());
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the request never queued");
    }

    #[tokio::test]
    async fn a_queued_request_holds_no_handle_and_hashes_the_file_as_it_is_then() {
        let f = fixture();
        let hashes = Hashes::new();
        f.write("a", b"old bytes");
        let resolved = f.resolve("/a");
        let held = hashes
            .permits
            .acquire_many(MAX_HASHES as u32)
            .await
            .unwrap();
        let mut request = Box::pin(hashes.sha256(&resolved));
        until_queued(&hashes, &mut request).await;
        #[cfg(target_os = "linux")]
        assert_eq!(crate::opened::hook::open_handles(&resolved.fs_path), 0);

        f.write("a", b"longer new bytes");
        let opened = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&opened);
        crate::opened::hook::before_open(&resolved.fs_path, move || {
            flag.store(true, Ordering::SeqCst);
        });
        assert!(!opened.load(Ordering::SeqCst));
        drop(held);
        assert_eq!(request.await.unwrap(), hex_of(b"longer new bytes"));
        assert!(opened.load(Ordering::SeqCst), "not opened again");

        // Stored for the file that was read, and nothing for the one that was queued.
        let cache = lock(&hashes.cache);
        let lengths: Vec<u64> = cache.iter().map(|(key, _)| key.len).collect();
        assert_eq!(lengths, [b"longer new bytes".len() as u64]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn folder_swapped_after_the_check_is_not_found() {
        let f = fixture();
        let other = tempfile::tempdir().unwrap();
        std::fs::create_dir(f.dir.path().join("sub")).unwrap();
        f.write("sub/a", b"abc");
        std::fs::write(other.path().join("a"), b"elsewhere").unwrap();
        let resolved = f.resolve("/sub/a");
        let folder = resolved.fs_path.parent().unwrap().to_path_buf();
        let target = other.path().canonicalize().unwrap();
        crate::opened::hook::before_open(&resolved.fs_path, move || {
            std::fs::rename(&folder, folder.with_extension("aside")).unwrap();
            std::os::unix::fs::symlink(target, folder).unwrap();
        });
        let hashes = Hashes::new();
        let err = hashes.sha256(&resolved).await.unwrap_err();
        assert!(matches!(err, HashError::NotFound), "{err:?}");
        assert_eq!(lock(&hashes.cache).len(), 0);
        // The swap did happen: by name, the checked path now leads elsewhere.
        assert_eq!(std::fs::read(&resolved.fs_path).unwrap(), b"elsewhere");
    }
}
