//! Zip browsing and streamed folder downloads (zip, tar and tar.gz).
//!
//! [`ZipCache`] parses a zip's central directory once and keeps the result in a small LRU.
//! Nothing is ever extracted to disk: entries are read straight out of the archive file.
//! Folder downloads are built on the fly by [`download`] (zip) and [`tarball`] (tar, tar.gz).

pub mod download;
pub mod tarball;

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use lru::LruCache;
use serde::Serialize;
use tokio::sync::{mpsc, oneshot};
use zip::result::ZipError;
use zip::{CompressionMethod, ZipArchive};

use crate::config::Config;
use crate::kind::{self, Kind};

/// How many parsed archives stay cached.
pub const CACHE_SIZE: usize = 32;
/// Archives with more entries than this are refused with 415.
pub const MAX_ENTRIES: usize = 200_000;
/// Chunk size for streaming an entry, and the bound of its channel.
const CHUNK: usize = 64 * 1024;
const CHANNEL_CHUNKS: usize = 8;

#[derive(Debug, thiserror::Error)]
pub enum ArchiveError {
    #[error("the archive has more than {MAX_ENTRIES} entries")]
    TooManyEntries,
    #[error("not a readable zip archive")]
    Invalid,
    #[error("the entry is encrypted")]
    Encrypted,
    #[error("the entry uses an unsupported compression method")]
    Unsupported,
    #[error("no such entry")]
    NotFound,
    #[error("cannot read the archive: {0}")]
    Io(#[from] io::Error),
}

impl From<ZipError> for ArchiveError {
    fn from(e: ZipError) -> Self {
        match e {
            ZipError::Io(e) => ArchiveError::Io(e),
            ZipError::FileNotFound => ArchiveError::NotFound,
            ZipError::UnsupportedArchive(msg) if msg == ZipError::PASSWORD_REQUIRED => {
                ArchiveError::Encrypted
            }
            ZipError::InvalidPassword => ArchiveError::Encrypted,
            ZipError::UnsupportedArchive(_) => ArchiveError::Unsupported,
            _ => ArchiveError::Invalid,
        }
    }
}

/// A file handle that can be cloned cheaply, each clone with its own cursor. Reads use
/// positional I/O so clones never disturb each other.
#[derive(Clone)]
struct SharedFile {
    file: Arc<File>,
    len: u64,
    pos: u64,
}

impl Read for SharedFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        #[cfg(unix)]
        let n = std::os::unix::fs::FileExt::read_at(&*self.file, buf, self.pos)?;
        #[cfg(windows)]
        let n = std::os::windows::fs::FileExt::seek_read(&*self.file, buf, self.pos)?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for SharedFile {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let next = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(d) => self.len.checked_add_signed(d),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        };
        match next {
            Some(n) => {
                self.pos = n;
                Ok(n)
            }
            None => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "seek before the start of the file",
            )),
        }
    }
}

/// One row of a `zip/list` response.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ZipItem {
    /// Display name: the last segment of the sanitized path.
    pub name: String,
    /// For files, the exact original name to pass to `zip/entry`. For folders, the prefix to
    /// list next (sanitized, ending in `/`).
    pub entry: String,
    pub is_dir: bool,
    pub size: u64,
    pub compressed_size: u64,
    pub mtime: Option<i64>,
    pub kind: Kind,
}

#[derive(Default)]
struct Children {
    dirs: BTreeMap<String, ZipItem>,
    files: Vec<ZipItem>,
}

/// A parsed archive: the open archive plus a folder tree keyed by display prefix.
pub struct ZipIndex {
    archive: ZipArchive<SharedFile>,
    /// `""` for the root, else `"a/b/"`.
    tree: HashMap<String, Vec<ZipItem>>,
}

impl ZipIndex {
    fn parse(path: &Path) -> Result<ZipIndex, ArchiveError> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        let reader = SharedFile {
            file: Arc::new(file),
            len,
            pos: 0,
        };
        let archive = ZipArchive::new(reader)?;
        if archive.len() > MAX_ENTRIES {
            return Err(ArchiveError::TooManyEntries);
        }
        let mut tree: HashMap<String, Children> = HashMap::new();
        tree.entry(String::new()).or_default();
        for i in 0..archive.len() {
            let e = archive.by_index_data(i)?;
            let Ok(raw) = e.name() else { continue };
            let Some((segs, slash_dir)) = sanitize(&raw) else {
                continue;
            };
            let is_dir = slash_dir || e.is_dir();
            // Synthesize every ancestor folder.
            let mut parent = String::new();
            for seg in &segs[..segs.len() - 1] {
                let child = format!("{parent}{seg}/");
                tree.entry(parent.clone())
                    .or_default()
                    .dirs
                    .entry(seg.clone())
                    .or_insert_with(|| dir_item(seg, &child, None));
                tree.entry(child.clone()).or_default();
                parent = child;
            }
            let name = segs[segs.len() - 1].clone();
            let mtime = e.last_modified().and_then(|d| {
                epoch_ms(
                    i64::from(d.year()),
                    u32::from(d.month()),
                    u32::from(d.day()),
                    u32::from(d.hour()),
                    u32::from(d.minute()),
                    u32::from(d.second()),
                )
            });
            if is_dir {
                let child = format!("{parent}{name}/");
                let item = dir_item(&name, &child, mtime);
                tree.entry(parent).or_default().dirs.insert(name, item);
                tree.entry(child).or_default();
            } else {
                let item = ZipItem {
                    kind: kind::classify(&name, false),
                    name,
                    entry: raw.into_owned(),
                    is_dir: false,
                    size: e.size(),
                    compressed_size: e.compressed_size(),
                    mtime,
                };
                tree.entry(parent).or_default().files.push(item);
            }
        }
        let tree = tree
            .into_iter()
            .map(|(k, c)| {
                let mut items: Vec<ZipItem> = c.dirs.into_values().collect();
                let mut files = c.files;
                files.sort_by(|a, b| natural_cmp(&a.name, &b.name));
                items.sort_by(|a, b| natural_cmp(&a.name, &b.name));
                items.extend(files);
                (k, items)
            })
            .collect();
        Ok(ZipIndex { archive, tree })
    }

    /// Number of entries in the central directory.
    pub fn len(&self) -> usize {
        self.archive.len()
    }

    pub fn is_empty(&self) -> bool {
        self.archive.is_empty()
    }

    /// One level under `prefix`, which must already be normalized with [`normalize_prefix`].
    /// `None` when no folder has that prefix.
    pub fn list(&self, prefix: &str) -> Option<&[ZipItem]> {
        self.tree.get(prefix).map(Vec::as_slice)
    }

    /// Opens the entry with exactly this original name and streams its decompressed bytes
    /// through a bounded channel. Returns the uncompressed size first, so the caller can send
    /// headers before any bytes. The reading stops when the receiver is dropped.
    pub async fn stream_entry(
        self: Arc<Self>,
        name: String,
    ) -> Result<(u64, mpsc::Receiver<io::Result<Bytes>>), ArchiveError> {
        let (ready_tx, ready_rx) = oneshot::channel();
        let (tx, rx) = mpsc::channel(CHANNEL_CHUNKS);
        tokio::task::spawn_blocking(move || {
            let mut archive = self.archive.clone();
            let opened = (|| {
                let i = archive
                    .index_for_name(&name)
                    .ok_or(ArchiveError::NotFound)?;
                let data = archive.by_index_data(i)?;
                if data.is_dir() {
                    return Err(ArchiveError::NotFound);
                }
                if data.encrypted() {
                    return Err(ArchiveError::Encrypted);
                }
                if !matches!(
                    data.compression(),
                    CompressionMethod::Stored | CompressionMethod::Deflated
                ) {
                    return Err(ArchiveError::Unsupported);
                }
                Ok(i)
            })();
            let i = match opened {
                Ok(i) => i,
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                    return;
                }
            };
            let mut file = match archive.by_index(i) {
                Ok(f) => f,
                Err(e) => {
                    let _ = ready_tx.send(Err(e.into()));
                    return;
                }
            };
            if ready_tx.send(Ok(file.size())).is_err() {
                return;
            }
            let mut buf = vec![0u8; CHUNK];
            loop {
                match file.read(&mut buf) {
                    Ok(0) => return,
                    Ok(n) => {
                        if tx
                            .blocking_send(Ok(Bytes::copy_from_slice(&buf[..n])))
                            .is_err()
                        {
                            return;
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(e) => {
                        let _ = tx.blocking_send(Err(e));
                        return;
                    }
                }
            }
        });
        match ready_rx.await {
            Ok(Ok(size)) => Ok((size, rx)),
            Ok(Err(e)) => Err(e),
            Err(_) => Err(ArchiveError::Io(io::Error::other("entry reader stopped"))),
        }
    }
}

fn dir_item(name: &str, prefix: &str, mtime: Option<i64>) -> ZipItem {
    ZipItem {
        name: name.to_owned(),
        entry: prefix.to_owned(),
        is_dir: true,
        size: 0,
        compressed_size: 0,
        mtime,
        kind: Kind::Directory,
    }
}

/// Splits an entry name into safe display segments. Backslashes count as separators, and
/// empty, `.`, `..` and NUL-bearing segments are dropped, so absolute and `..` names land
/// inside the archive tree. Returns `None` when nothing is left. The bool is whether the name
/// ends in a separator (a folder).
pub fn sanitize(raw: &str) -> Option<(Vec<String>, bool)> {
    let is_dir = raw.ends_with('/') || raw.ends_with('\\');
    let segs: Vec<String> = raw
        .split(['/', '\\'])
        .filter(|s| !s.is_empty() && *s != "." && *s != ".." && !s.contains('\0'))
        .map(str::to_owned)
        .collect();
    (!segs.is_empty()).then_some((segs, is_dir))
}

/// Normalizes a decoded `prefix` query value to the tree's key form: `""` for the root, else
/// sanitized segments joined by `/` with a trailing `/`.
pub fn normalize_prefix(prefix: &str) -> String {
    match sanitize(prefix) {
        Some((segs, _)) => format!("{}/", segs.join("/")),
        None => String::new(),
    }
}

/// Epoch milliseconds for a UTC civil date and time; `None` when out of range.
pub fn epoch_ms(y: i64, m: u32, d: u32, hh: u32, mm: u32, ss: u32) -> Option<i64> {
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || hh > 23 || mm > 59 || ss > 60 {
        return None;
    }
    let days = days_from_civil(y, m, d);
    Some(((days * 24 + i64::from(hh)) * 60 + i64::from(mm)) * 60_000 + i64::from(ss) * 1000)
}

/// Days since 1970-01-01 (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(m);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The UTC civil date and time `(year, month, day, hour, minute, second)` of `t`.
pub fn civil(t: SystemTime) -> (i64, u32, u32, u32, u32, u32) {
    let secs = match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs() as i64),
    };
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (
        y,
        m,
        d,
        (rem / 3600) as u32,
        (rem % 3600 / 60) as u32,
        (rem % 60) as u32,
    )
}

/// Natural, case-insensitive order: digit runs compare by value.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut s = String::new();
                    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
                        s.push(c);
                        it.next();
                    }
                    s
                };
                let (na, nb) = (take(&mut a), take(&mut b));
                let (ta, tb) = (na.trim_start_matches('0'), nb.trim_start_matches('0'));
                let ord = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(x), Some(y)) => {
                let ord = x.to_lowercase().cmp(y.to_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
                a.next();
                b.next();
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Key {
    path: PathBuf,
    len: u64,
    mtime: Option<SystemTime>,
}

/// Parsed zip indexes, keyed by (canonical path, length, mtime).
pub struct ZipCache {
    lru: Mutex<LruCache<Key, Arc<ZipIndex>>>,
}

impl fmt::Debug for ZipCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ZipCache").finish_non_exhaustive()
    }
}

impl ZipCache {
    pub fn new(_config: &Config) -> ZipCache {
        ZipCache {
            lru: Mutex::new(LruCache::new(
                NonZeroUsize::new(CACHE_SIZE).unwrap_or(NonZeroUsize::MIN),
            )),
        }
    }

    /// The parsed index of the archive at the canonical path `path`, from the cache when its
    /// length and mtime still match. Blocking: call it from `spawn_blocking`.
    pub fn open(&self, path: &Path) -> Result<Arc<ZipIndex>, ArchiveError> {
        let meta = fs::metadata(path)?;
        if !meta.is_file() {
            return Err(ArchiveError::Invalid);
        }
        let key = Key {
            path: path.to_path_buf(),
            len: meta.len(),
            mtime: meta.modified().ok(),
        };
        if let Some(hit) = self.lock().get(&key) {
            return Ok(hit.clone());
        }
        let index = Arc::new(ZipIndex::parse(path)?);
        self.lock().put(key, index.clone());
        Ok(index)
    }

    /// How many archives are cached.
    pub fn cached(&self) -> usize {
        self.lock().len()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, LruCache<Key, Arc<ZipIndex>>> {
        self.lru.lock().unwrap_or_else(|p| p.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_names() {
        let s = |n: &str| sanitize(n).map(|(s, d)| (s.join("/"), d));
        assert_eq!(s("../evil.txt"), Some(("evil.txt".into(), false)));
        assert_eq!(s("/abs/x"), Some(("abs/x".into(), false)));
        assert_eq!(s("a\\b\\"), Some(("a/b".into(), true)));
        assert_eq!(s("../.."), None);
        assert_eq!(normalize_prefix("/a//b"), "a/b/");
        assert_eq!(normalize_prefix(""), "");
    }

    #[test]
    fn civil_round_trips() {
        let t = UNIX_EPOCH + std::time::Duration::from_secs(1_764_547_200);
        let (y, m, d, hh, mm, ss) = civil(t);
        assert_eq!((y, m, d), (2025, 12, 1));
        assert_eq!(epoch_ms(y, m, d, hh, mm, ss), Some(1_764_547_200_000));
    }

    #[test]
    fn natural_order() {
        let mut v = vec!["b10", "B2", "a", "b1"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, ["a", "b1", "B2", "b10"]);
    }
}
