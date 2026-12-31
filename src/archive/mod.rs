//! Zip browsing and streamed folder downloads (zip, tar and tar.gz).
//!
//! [`ZipCache`] parses a zip's central directory once and keeps the result in a small LRU.
//! Nothing is ever extracted to disk: entries are read straight out of the archive file.
//! Folder downloads are built on the fly by [`download`] (zip) and [`tarball`] (tar, tar.gz).

pub mod download;
pub mod tarball;

use std::cmp::Ordering;
use std::collections::HashMap;
use std::fmt;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::num::NonZeroUsize;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use lru::LruCache;
use serde::Serialize;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot, watch};
use zip::result::ZipError;
use zip::{CompressionMethod, ZipArchive};

use crate::config::Config;
use crate::kind::{self, Kind};

/// How many parsed archives stay cached.
pub const CACHE_SIZE: usize = 32;
/// Archives with more entries than this are refused with 415.
pub const MAX_ENTRIES: usize = 200_000;
/// Maximum number of nonempty path components in an archive entry name.
const MAX_NAME_SEGMENTS: usize = 64;
/// Maximum byte length of an archive entry name.
const MAX_NAME_BYTES: usize = 4 * 1024;
/// Per-archive budget for central directory reads, ZIP metadata and the folder index.
const MAX_INDEX_BYTES: usize = 64 * 1024 * 1024;
/// Up-front allowance per declared entry for zip's index map and header-offset vector.
const ZIP_ENTRY_RESERVATION_BYTES: usize = 256;
/// Additional allowance per header for map growth and bookkeeping across footer retries.
const ZIP_HEADER_INDEX_BYTES: usize = 128;
/// Allowance for physical hash buckets per folder, including spare capacity.
const FOLDER_BUCKETS_PER_ENTRY: usize = 3;
/// Allowance for row vector capacity, including the minimum allocation for a single row.
const ROW_SLOTS_PER_ITEM: usize = 4;
/// Maximum number of remembered refusals.
const REFUSAL_CACHE_SIZE: usize = 32;
/// Maximum number of archives being parsed across all keys in the cache.
const MAX_CONCURRENT_PARSES: usize = 2;
/// Chunk size for streaming an entry, and the bound of its channel.
const CHUNK: usize = 64 * 1024;
const CHANNEL_CHUNKS: usize = 8;

#[derive(Debug, thiserror::Error)]
pub enum ArchiveError {
    #[error("the archive has more than {MAX_ENTRIES} entries")]
    TooManyEntries,
    #[error("an archive entry name exceeds {MAX_NAME_SEGMENTS} segments or {MAX_NAME_BYTES} bytes")]
    EntryNameTooLarge,
    #[error("the archive exceeds the {MAX_INDEX_BYTES}-byte index budget")]
    IndexTooLarge,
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
    parse_budget: Arc<AtomicUsize>,
    central_comment: Option<Range<u64>>,
}

impl Read for SharedFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let remaining = self.parse_budget.load(Relaxed);
        if remaining == 0 && !buf.is_empty() {
            return Err(io::Error::other("zip index budget exhausted"));
        }
        let limit = buf.len().min(remaining);
        let buf = &mut buf[..limit];
        #[cfg(unix)]
        let n = std::os::unix::fs::FileExt::read_at(&*self.file, buf, self.pos)?;
        #[cfg(windows)]
        let n = std::os::windows::fs::FileExt::seek_read(&*self.file, buf, self.pos)?;
        if remaining != usize::MAX {
            self.parse_budget.fetch_sub(n, Relaxed);
        }
        self.pos += n as u64;
        Ok(n)
    }

    fn read_exact(&mut self, buf: &mut [u8]) -> io::Result<()> {
        let start = self.pos;
        (&mut *self).take(buf.len() as u64).read_exact(buf)?;
        let remaining = self.parse_budget.load(Relaxed);
        let Some(comment) = &mut self.central_comment else {
            return Ok(());
        };
        if remaining == usize::MAX {
            return Ok(());
        }
        // zip reads each fixed central header in one read_exact, followed by
        // the name, extras, and comment. Only inspect headers, since the payload
        // can itself contain the signature.
        let bytes = if start >= comment.end
            && buf.len() == CENTRAL_HEADER_SIZE
            && buf.starts_with(b"PK\x01\x02")
        {
            let name_len = u16::from_le_bytes([buf[28], buf[29]]) as usize;
            let extra_len = u16::from_le_bytes([buf[30], buf[31]]) as usize;
            let comment_len = u16::from_le_bytes([buf[32], buf[33]]) as usize;
            let comment_start = self.pos.saturating_add((name_len + extra_len) as u64);
            *comment = comment_start..comment_start.saturating_add(comment_len as u64);
            // The read charge covers the original bytes. Extras may keep a
            // second copy of Unicode names or comments, and each field (at
            // least four bytes on disk) has a parsed slot.
            ZIP_HEADER_INDEX_BYTES + extra_len + extra_len / 4 * size_of::<zip::ExtraField>()
        } else if start == comment.start && self.pos == comment.end && !buf.is_ascii() {
            // A legacy or lossy UTF-8 comment can retain both the original
            // bytes and up to three decoded bytes per input byte.
            3 * buf.len()
        } else {
            return Ok(());
        };
        if bytes >= remaining {
            self.parse_budget.store(0, Relaxed);
            return Err(io::Error::other("zip index budget exhausted"));
        }
        self.parse_budget.fetch_sub(bytes, Relaxed);
        Ok(())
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
                if n != self.pos
                    && let Some(comment) = &mut self.central_comment
                {
                    *comment = 0..0;
                }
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
    /// Position in the parent's directory rows until the listings are sorted.
    row_in_parent: usize,
    dirs: Vec<ZipItem>,
    files: Vec<ZipItem>,
}

/// Fixed length of the ZIP32 end-of-central-directory record before its comment.
const EOCD_SIZE: usize = 22;
/// Length of the ZIP64 locator immediately preceding a ZIP32 end record.
const ZIP64_LOCATOR_SIZE: usize = 20;
/// Fixed length of the ZIP64 end record before any extensible data.
const ZIP64_EOCD_SIZE: usize = 56;
/// Fixed length of a central-directory entry header, including its signature.
const CENTRAL_HEADER_SIZE: usize = 46;

/// Checks every complete footer in the ZIP search window and returns the largest
/// entry count. The ZIP reader can fall back to an earlier footer when a later
/// candidate fails to parse.
fn check_entry_count(reader: &mut (impl Read + Seek)) -> Result<usize, ArchiveError> {
    /// Covers the maximum ZIP comment and the end records the ZIP reader searches.
    const FOOTER_WINDOW: usize =
        u16::MAX as usize + EOCD_SIZE + ZIP64_LOCATOR_SIZE + ZIP64_EOCD_SIZE;

    let len = reader.seek(SeekFrom::End(0))?;
    let start = len.saturating_sub(FOOTER_WINDOW as u64);
    let mut tail = vec![0; (len - start) as usize];
    reader.seek(SeekFrom::Start(start))?;
    reader.read_exact(&mut tail)?;

    let mut max_count = None;
    for (i, end) in tail.windows(EOCD_SIZE).enumerate().rev() {
        if &end[..4] != b"PK\x05\x06" {
            continue;
        }
        let comment_len = u16::from_le_bytes(end[20..22].try_into().unwrap()) as usize;
        if i + EOCD_SIZE + comment_len > tail.len() {
            continue;
        }
        let zip32_count = u16::from_le_bytes(end[10..12].try_into().unwrap());
        let mut count = check_count(u64::from(zip32_count))?;

        let end_offset = start + i as u64;
        if let Some(locator_offset) = end_offset.checked_sub(ZIP64_LOCATOR_SIZE as u64) {
            let mut locator = [0; ZIP64_LOCATOR_SIZE];
            reader.seek(SeekFrom::Start(locator_offset))?;
            reader.read_exact(&mut locator)?;
            if &locator[..4] == b"PK\x06\x07" {
                let offset = u64::from_le_bytes(locator[8..16].try_into().unwrap());
                let disk = &locator[4..8];
                let zip64_count = check_zip64_count(reader, offset, locator_offset, disk)?;
                count = count.max(zip64_count.unwrap_or_default());
            }
        }
        max_count = max_count.max(Some(count));
    }
    max_count.ok_or(ArchiveError::Invalid)
}

fn check_zip64_count(
    reader: &mut (impl Read + Seek),
    offset: u64,
    locator: u64,
    disk: &[u8],
) -> Result<Option<usize>, ArchiveError> {
    let Some(last) = locator.checked_sub(ZIP64_EOCD_SIZE as u64) else {
        return Ok(None);
    };
    if offset > last {
        return Ok(None);
    }
    let mut header = [0; ZIP64_EOCD_SIZE];
    reader.seek(SeekFrom::Start(offset))?;
    reader.read_exact(&mut header)?;
    if let Some(count) = check_zip64_record(&header, offset, locator, disk)? {
        return Ok(Some(count));
    }

    // The locator's offset is relative to the archive, so a prepended stub can
    // shift the record forward. Scan with overlap under the same parse budget.
    let mut buf = [0; CHUNK];
    let mut pos = offset + 1;
    while pos <= last {
        let len = (locator - pos).min(buf.len() as u64) as usize;
        reader.seek(SeekFrom::Start(pos))?;
        reader.read_exact(&mut buf[..len])?;
        for (i, header) in buf[..len].windows(ZIP64_EOCD_SIZE).enumerate() {
            if let Some(count) = check_zip64_record(header, pos + i as u64, locator, disk)? {
                return Ok(Some(count));
            }
        }
        pos += (len - ZIP64_EOCD_SIZE + 1) as u64;
    }
    Ok(None)
}

/// Returns the count if the ZIP reader can select this candidate and end its search.
fn check_zip64_record(
    header: &[u8],
    pos: u64,
    locator: u64,
    disk: &[u8],
) -> Result<Option<usize>, ArchiveError> {
    if &header[..4] != b"PK\x06\x06" {
        return Ok(None);
    }
    let size = u64::from_le_bytes(header[4..12].try_into().unwrap());
    if size != locator - pos - 12 {
        return Ok(None);
    }
    let count = check_count(u64::from_le_bytes(header[32..40].try_into().unwrap()))?;
    if size > MAX_INDEX_BYTES as u64 {
        return Err(ArchiveError::IndexTooLarge);
    }
    let cd_offset = u64::from_le_bytes(header[48..56].try_into().unwrap());
    // The ZIP reader checks the disk fields and space for the fixed entry headers
    // before selecting a ZIP64 record. Continue if it might select another record.
    let selectable = header[16..20] == [0; 4]
        && &header[20..24] == disk
        && header[24..32] == header[32..40]
        && pos >= cd_offset.saturating_add(count as u64 * CENTRAL_HEADER_SIZE as u64);
    Ok(selectable.then_some(count))
}

fn check_count(count: u64) -> Result<usize, ArchiveError> {
    if count > MAX_ENTRIES as u64 {
        return Err(ArchiveError::TooManyEntries);
    }
    Ok(count as usize)
}

fn charge_index(remaining: &mut usize, bytes: usize) -> Result<(), ArchiveError> {
    *remaining = remaining
        .checked_sub(bytes)
        .ok_or(ArchiveError::IndexTooLarge)?;
    Ok(())
}

/// Inserts a folder once, charging for its tree key and row before keeping them.
fn index_dir(
    tree: &mut HashMap<String, Children>,
    remaining: &mut usize,
    parent: &str,
    name: &str,
    child: &str,
    explicit: Option<Option<i64>>,
) -> Result<(), ArchiveError> {
    if let Some(folder) = tree.get(child) {
        if let Some(mtime) = explicit {
            let row = folder.row_in_parent;
            tree.get_mut(parent).expect("indexed parent").dirs[row].mtime = mtime;
        }
        return Ok(());
    }

    charge_index(
        remaining,
        FOLDER_BUCKETS_PER_ENTRY * (size_of::<(String, Children)>() + 1)
            + ROW_SLOTS_PER_ITEM * size_of::<ZipItem>()
            + 2 * child.len()
            + name.len(),
    )?;
    let dirs = &mut tree.get_mut(parent).expect("indexed parent").dirs;
    let row_in_parent = dirs.len();
    dirs.push(dir_item(name, child, explicit.flatten()));
    tree.insert(
        child.to_owned(),
        Children {
            row_in_parent,
            ..Children::default()
        },
    );
    Ok(())
}

/// A parsed archive: the open archive plus a folder tree keyed by display prefix.
pub struct ZipIndex {
    archive: ZipArchive<SharedFile>,
    /// `""` for the root, else `"a/b/"`.
    tree: HashMap<String, Vec<ZipItem>>,
}

impl ZipIndex {
    fn parse(file: File) -> Result<ZipIndex, ArchiveError> {
        let len = file.metadata()?.len();
        let parse_budget = Arc::new(AtomicUsize::new(MAX_INDEX_BYTES));
        let mut reader = SharedFile {
            file: Arc::new(file),
            len,
            pos: 0,
            parse_budget: Arc::clone(&parse_budget),
            central_comment: None,
        };
        // Limit library reads too. The declared directory size is advisory to
        // the ZIP reader, and entry comments and extra fields also cost memory.
        let archive = check_entry_count(&mut reader).and_then(|count| {
            // zip reserves both collections before reading the first header.
            // They are dropped between candidates, so reserve for the largest one.
            let mut remaining = parse_budget.load(Relaxed);
            charge_index(&mut remaining, count * ZIP_ENTRY_RESERVATION_BYTES)?;
            parse_budget.store(remaining, Relaxed);
            reader.central_comment = Some(0..0);
            ZipArchive::new(reader).map_err(ArchiveError::from)
        });
        let mut remaining = parse_budget.swap(usize::MAX, Relaxed);
        if remaining == 0 {
            return Err(ArchiveError::IndexTooLarge);
        }
        let archive = archive?;
        if archive.len() > MAX_ENTRIES {
            return Err(ArchiveError::TooManyEntries);
        }
        let mut tree: HashMap<String, Children> = HashMap::new();
        charge_index(
            &mut remaining,
            FOLDER_BUCKETS_PER_ENTRY * (size_of::<(String, Children)>() + 1),
        )?;
        tree.entry(String::new()).or_default();
        for i in 0..archive.len() {
            let e = archive.by_index_data(i)?;
            let encoded = e.name_raw();
            if encoded.len() > MAX_NAME_BYTES
                || encoded
                    .split(|&byte| matches!(byte, b'/' | b'\\'))
                    .filter(|part| !part.is_empty())
                    .count()
                    > MAX_NAME_SEGMENTS
            {
                return Err(ArchiveError::EntryNameTooLarge);
            }
            let Ok(raw) = e.name() else { continue };
            let segments = raw.split(['/', '\\']).filter(|part| !part.is_empty());
            if raw.len() > MAX_NAME_BYTES || segments.count() > MAX_NAME_SEGMENTS {
                return Err(ArchiveError::EntryNameTooLarge);
            }
            let Some((segs, slash_dir)) = sanitize(&raw) else {
                continue;
            };
            let is_dir = slash_dir || e.is_dir();
            // Synthesize every ancestor folder.
            let mut parent = String::new();
            for seg in &segs[..segs.len() - 1] {
                let child = format!("{parent}{seg}/");
                index_dir(&mut tree, &mut remaining, &parent, seg, &child, None)?;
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
                index_dir(
                    &mut tree,
                    &mut remaining,
                    &parent,
                    &name,
                    &child,
                    Some(mtime),
                )?;
            } else {
                charge_index(
                    &mut remaining,
                    ROW_SLOTS_PER_ITEM * size_of::<ZipItem>()
                        + name.capacity()
                        + match &raw {
                            std::borrow::Cow::Borrowed(name) => name.len(),
                            std::borrow::Cow::Owned(name) => name.capacity(),
                        },
                )?;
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
            .map(|(prefix, mut children)| {
                // Preserve the directory name order for ties in natural order.
                children.dirs.sort_unstable_by(|a, b| {
                    natural_cmp(&a.name, &b.name).then_with(|| a.name.cmp(&b.name))
                });
                children.files.sort_by(|a, b| natural_cmp(&a.name, &b.name));
                children.dirs.extend(children.files);
                (prefix, children.dirs)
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
        permit: Arc<OwnedSemaphorePermit>,
    ) -> Result<(u64, mpsc::Receiver<io::Result<Bytes>>), ArchiveError> {
        let (ready_tx, ready_rx) = oneshot::channel();
        let (tx, rx) = mpsc::channel(CHANNEL_CHUNKS);
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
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

type ParseResult = Result<Arc<ZipIndex>, Arc<ArchiveError>>;

struct CacheState {
    indexes: LruCache<Key, Arc<ZipIndex>>,
    refusals: LruCache<Key, Arc<ArchiveError>>,
    in_flight: HashMap<Key, watch::Receiver<Option<ParseResult>>>,
}

impl CacheState {
    /// The cached index or refusal for `key`.
    fn known(&mut self, key: &Key) -> Option<ParseResult> {
        if let Some(hit) = self.indexes.get(key) {
            return Some(Ok(Arc::clone(hit)));
        }
        self.refusals.get(key).map(|hit| Err(Arc::clone(hit)))
    }
}

/// Opens the archive at the canonical path `path` and says which version of it that is.
async fn open_stamped(path: &Path) -> Result<(File, Key), ArchiveError> {
    let opened = crate::opened::file_async(path.to_path_buf())
        .await
        .map_err(|e| match e.kind() {
            io::ErrorKind::InvalidInput => ArchiveError::Invalid,
            _ => ArchiveError::Io(e),
        })?;
    // The stamp and the parse both come from a handle, not from the name.
    let key = Key {
        path: path.to_path_buf(),
        len: opened.meta.len(),
        mtime: opened.meta.modified().ok(),
    };
    Ok((opened.file, key))
}

/// Parsed zip indexes and refusals, keyed by (canonical path, length, mtime).
pub struct ZipCache {
    state: Mutex<CacheState>,
    permits: Arc<Semaphore>,
    #[cfg(test)]
    parse_count: AtomicUsize,
    /// How many callers have started to wait for a parse.
    #[cfg(test)]
    waiting: AtomicUsize,
}

impl fmt::Debug for ZipCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ZipCache").finish_non_exhaustive()
    }
}

impl ZipCache {
    pub fn new(_config: &Config) -> ZipCache {
        ZipCache {
            state: Mutex::new(CacheState {
                indexes: LruCache::new(NonZeroUsize::new(CACHE_SIZE).unwrap()),
                refusals: LruCache::new(NonZeroUsize::new(REFUSAL_CACHE_SIZE).unwrap()),
                in_flight: HashMap::new(),
            }),
            permits: Arc::new(Semaphore::new(MAX_CONCURRENT_PARSES)),
            #[cfg(test)]
            parse_count: AtomicUsize::new(0),
            #[cfg(test)]
            waiting: AtomicUsize::new(0),
        }
    }

    /// The parsed index of the archive at the canonical path `path`. Concurrent callers with
    /// the same file stamp share one parse and its result. No handle is held while waiting:
    /// the archive is opened again when the parse's turn comes, and the index is that of the
    /// file read then, even when it has changed since this call.
    pub async fn open(self: &Arc<Self>, path: &Path) -> ParseResult {
        // Only for the stamp: the handle is dropped here.
        let key = open_stamped(path).await?.1;
        let mut result = {
            let mut state = self.lock();
            if let Some(known) = state.known(&key) {
                return known;
            }
            if let Some(in_flight) = state.in_flight.get(&key) {
                in_flight.clone()
            } else {
                let (tx, rx) = watch::channel(None);
                state.in_flight.insert(key.clone(), rx.clone());
                // The parse belongs to the cache so it survives request cancellation.
                tokio::spawn(Arc::clone(self).parse_and_cache(key, tx));
                rx
            }
        };
        #[cfg(test)]
        self.waiting.fetch_add(1, Relaxed);
        let result = result
            .wait_for(Option::is_some)
            .await
            .map_err(|_| ArchiveError::Invalid)?;
        result.as_ref().unwrap().clone()
    }

    /// Runs the parse that callers with the stamp `queued` are waiting for.
    async fn parse_and_cache(self: Arc<Self>, queued: Key, tx: watch::Sender<Option<ParseResult>>) {
        let result = self.parse(&queued).await;
        self.lock().in_flight.remove(&queued);
        tx.send_replace(Some(result));
    }

    /// Waits for a permit, then opens the archive and parses it. What comes of it is cached
    /// under the stamp of the file that was opened, which is not `queued` when the archive
    /// changed in the meantime.
    async fn parse(&self, queued: &Key) -> ParseResult {
        let permit = Arc::clone(&self.permits)
            .acquire_owned()
            .await
            .map_err(|_| ArchiveError::Invalid)?;
        let (file, key) = open_stamped(&queued.path).await?;
        if key != *queued
            && let Some(known) = self.lock().known(&key)
        {
            return known;
        }
        #[cfg(test)]
        self.parse_count.fetch_add(1, Relaxed);
        let result = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            ZipIndex::parse(file)
        })
        .await
        .map_err(|e| ArchiveError::Io(io::Error::other(e)))?;
        let result = result.map(Arc::new).map_err(Arc::new);
        let mut state = self.lock();
        match &result {
            Ok(index) => {
                state.indexes.put(key, Arc::clone(index));
            }
            // A transient filesystem error can clear without changing the key.
            Err(err) if !matches!(err.as_ref(), ArchiveError::Io(e) if e.kind() != io::ErrorKind::UnexpectedEof) =>
            {
                state.refusals.put(key, Arc::clone(err));
            }
            Err(_) => {}
        }
        result
    }

    /// How many parsed indexes are cached.
    pub fn cached(&self) -> usize {
        self.lock().indexes.len()
    }

    fn lock(&self) -> MutexGuard<'_, CacheState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    thread_local! {
        // Live and peak requested heap bytes on the thread parsing the archive.
        static PARSE_ALLOCATIONS: Cell<Option<(usize, usize)>> = const { Cell::new(None) };
    }

    struct TrackingAllocator;

    impl TrackingAllocator {
        fn record(allocated: usize, freed: usize) {
            let _ = PARSE_ALLOCATIONS.try_with(|tracking| {
                if let Some((live, peak)) = tracking.get() {
                    let live = live.saturating_add(allocated).saturating_sub(freed);
                    tracking.set(Some((live, peak.max(live))));
                }
            });
        }
    }

    unsafe impl GlobalAlloc for TrackingAllocator {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let ptr = unsafe { System.alloc(layout) };
            if !ptr.is_null() {
                Self::record(layout.size(), 0);
            }
            ptr
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            Self::record(0, layout.size());
            unsafe { System.dealloc(ptr, layout) };
        }

        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            let ptr = unsafe { System.alloc_zeroed(layout) };
            if !ptr.is_null() {
                Self::record(layout.size(), 0);
            }
            ptr
        }

        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
            let ptr = unsafe { System.realloc(ptr, layout, size) };
            if !ptr.is_null() {
                Self::record(size, layout.size());
            }
            ptr
        }
    }

    #[global_allocator]
    static ALLOCATOR: TrackingAllocator = TrackingAllocator;

    fn write_zip(path: &Path, name: &str) {
        use zip::write::SimpleFileOptions;

        let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.finish().unwrap();
    }

    #[test]
    fn entry_name_caps_accept_the_boundary_and_refuse_larger_names() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("names.zip");
        for name in [
            vec!["a"; MAX_NAME_SEGMENTS].join("/"),
            "a".repeat(MAX_NAME_BYTES),
        ] {
            write_zip(&path, &name);
            assert_eq!(
                ZipIndex::parse(File::open(&path).unwrap()).unwrap().len(),
                1
            );
        }
        for name in [
            vec!["a"; MAX_NAME_SEGMENTS + 1].join("/"),
            "a".repeat(MAX_NAME_BYTES + 1),
        ] {
            write_zip(&path, &name);
            assert!(matches!(
                ZipIndex::parse(File::open(&path).unwrap()),
                Err(ArchiveError::EntryNameTooLarge)
            ));
        }
    }

    #[test]
    fn index_budget_rejects_expanded_entry_comments() {
        use std::io::Cursor;
        use zip::write::FullFileOptions;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("comments.zip");
        let placeholder = "~".repeat(65_000);
        let options = FullFileOptions::default()
            .compression_method(CompressionMethod::Stored)
            .with_file_comment(placeholder.as_str());
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for i in 0..280 {
            zip.start_file(format!("{i}.txt"), options.clone()).unwrap();
        }
        let mut bytes = zip.finish().unwrap().into_inner();
        assert!(bytes.len() < MAX_INDEX_BYTES);
        std::fs::write(&path, &bytes).unwrap();
        assert_eq!(
            ZipIndex::parse(File::open(&path).unwrap()).unwrap().len(),
            280
        );

        // Replace the ASCII comments with CP437 box-drawing characters. ZIP
        // keeps these original bytes plus three UTF-8 bytes per character.
        let mut rest = bytes.as_mut_slice();
        for _ in 0..280 {
            let start = rest
                .windows(placeholder.len())
                .position(|window| window == placeholder.as_bytes())
                .unwrap();
            let (comment, next) = rest[start..].split_at_mut(placeholder.len());
            comment.fill(0xb3);
            rest = next;
        }
        std::fs::write(&path, bytes).unwrap();
        assert!(matches!(
            ZipIndex::parse(File::open(&path).unwrap()),
            Err(ArchiveError::IndexTooLarge)
        ));
    }

    #[test]
    fn index_budget_bounds_peak_allocation_with_many_entries_and_comments() {
        use std::io::BufWriter;
        use zip::write::{FullFileOptions, SimpleFileOptions};

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("many-entries.zip");
        let mut zip = zip::ZipWriter::new(BufWriter::new(File::create(&path).unwrap()));
        let comment = "~".repeat(65_000);
        let options = FullFileOptions::default()
            .compression_method(CompressionMethod::Stored)
            .with_file_comment(comment.as_str());
        for i in 0..900 {
            zip.start_file(format!("{i}.txt"), options.clone()).unwrap();
        }
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        for i in 900..150_000 {
            zip.start_file(format!("{i}.txt"), options).unwrap();
        }
        zip.finish().unwrap().into_inner().unwrap();

        PARSE_ALLOCATIONS.set(Some((0, 0)));
        let result = ZipIndex::parse(File::open(&path).unwrap());
        let (_, peak) = PARSE_ALLOCATIONS.take().unwrap();
        assert!(matches!(result, Err(ArchiveError::IndexTooLarge)));
        assert!(
            peak <= MAX_INDEX_BYTES,
            "ZIP parser allocated {peak} bytes with a {MAX_INDEX_BYTES}-byte budget"
        );
    }

    #[test]
    fn index_budget_covers_single_child_folder_allocations() {
        let mut tree = HashMap::from([(String::new(), Children::default())]);
        let mut remaining = 16 * 1024;

        PARSE_ALLOCATIONS.set(Some((0, 0)));
        for (parent, name, child) in [
            ("", "a", "a/"),
            ("a/", "b", "a/b/"),
            ("a/b/", "c", "a/b/c/"),
            ("a/b/c/", "d", "a/b/c/d/"),
        ] {
            index_dir(&mut tree, &mut remaining, parent, name, child, None).unwrap();
        }
        let (_, peak) = PARSE_ALLOCATIONS.take().unwrap();
        let charged = 16 * 1024 - remaining;
        assert!(
            peak <= charged,
            "folder index allocated {peak} bytes but charged {charged} bytes"
        );
    }

    #[test]
    fn index_budget_charges_each_stored_directory_once() {
        let mut tree = HashMap::from([(String::new(), Children::default())]);
        let mut remaining = MAX_INDEX_BYTES;
        index_dir(&mut tree, &mut remaining, "", "a", "a/", None).unwrap();
        let charged = MAX_INDEX_BYTES - remaining;
        assert!(charged >= 6);

        let mut remaining = charged;
        index_dir(&mut tree, &mut remaining, "", "a", "a/", Some(Some(1))).unwrap();
        assert_eq!(remaining, charged);
        assert_eq!(tree[""].dirs[0].mtime, Some(1));
        index_dir(&mut tree, &mut remaining, "", "b", "b/", None).unwrap();
        assert_eq!(remaining, 0);
        assert!(matches!(
            index_dir(&mut tree, &mut remaining, "", "c", "c/", None),
            Err(ArchiveError::IndexTooLarge)
        ));
        assert!(!tree.contains_key("c/"));
    }

    #[test]
    fn eocd_count_check_handles_comments_and_zip64() {
        use std::io::Cursor;

        let mut classic = [0; EOCD_SIZE];
        classic[..4].copy_from_slice(b"PK\x05\x06");
        classic[8..12].fill(0xff);
        classic[20..22].copy_from_slice(&3u16.to_le_bytes());
        let mut zip32 = classic.to_vec();
        zip32.extend_from_slice(b"abc");
        assert!(check_entry_count(&mut Cursor::new(&zip32)).is_ok());
        zip32.pop();
        assert!(matches!(
            check_entry_count(&mut Cursor::new(zip32)),
            Err(ArchiveError::Invalid)
        ));

        for count in [MAX_ENTRIES as u64, MAX_ENTRIES as u64 + 1] {
            // The locator offset is relative to the archive, with a prefix
            // before the ZIP64 footer and a short extensible data sector.
            let mut zip64 = vec![0; 5];
            let mut record = [0; ZIP64_EOCD_SIZE];
            record[..4].copy_from_slice(b"PK\x06\x06");
            record[4..12].copy_from_slice(&47u64.to_le_bytes());
            record[24..32].copy_from_slice(&count.to_le_bytes());
            record[32..40].copy_from_slice(&count.to_le_bytes());
            zip64.extend_from_slice(&record);
            zip64.extend_from_slice(b"ext");
            zip64.extend_from_slice(b"PK\x06\x07");
            zip64.extend_from_slice(&[0; 12]);
            zip64.extend_from_slice(&1u32.to_le_bytes());
            zip64.extend_from_slice(&classic);
            zip64.extend_from_slice(b"abc");
            let result = check_entry_count(&mut Cursor::new(zip64));
            if count > MAX_ENTRIES as u64 {
                assert!(matches!(result, Err(ArchiveError::TooManyEntries)));
            } else {
                assert!(result.is_ok());
            }
        }
    }

    #[tokio::test]
    async fn shares_and_caches_refused_archive_parses() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap().join("refused.zip");
        write_zip(&path, &"a".repeat(MAX_NAME_BYTES + 1));
        let cache = Arc::new(ZipCache::new(&Config::for_root(dir.path())));

        let (first, concurrent) = tokio::join!(cache.open(&path), cache.open(&path));
        for result in [first, concurrent, cache.open(&path).await] {
            assert!(
                matches!(result.as_deref(), Err(e) if matches!(e.as_ref(), ArchiveError::EntryNameTooLarge))
            );
        }
        assert_eq!(cache.parse_count.load(Relaxed), 1);
        assert_eq!(cache.cached(), 0);

        write_zip(&path, "ok.txt");
        assert_eq!(cache.open(&path).await.unwrap().len(), 1);
        assert_eq!(cache.parse_count.load(Relaxed), 2);
    }

    #[tokio::test]
    async fn a_waiting_parse_holds_no_handle_and_caches_what_it_read_under_its_own_key() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let path = base.join("a.zip");
        write_zip(&path, "old.txt");
        let cache = Arc::new(ZipCache::new(&Config::for_root(&base)));
        let permits = u32::try_from(MAX_CONCURRENT_PARSES).unwrap();
        let held = cache.permits.acquire_many(permits).await.unwrap();

        // One caller starts the parse and the other joins it.
        let mut first = Box::pin(cache.open(&path));
        let mut second = Box::pin(cache.open(&path));
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while cache.waiting.load(Relaxed) < 2 {
                if cache.waiting.load(Relaxed) == 0 {
                    assert!(futures_util::poll!(&mut first).is_pending());
                } else {
                    assert!(futures_util::poll!(&mut second).is_pending());
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the callers never waited");
        assert_eq!(cache.lock().in_flight.len(), 1);
        #[cfg(target_os = "linux")]
        assert_eq!(crate::opened::hook::open_handles(&path), 0);
        let queued = open_stamped(&path).await.unwrap().1;

        write_zip(&path, "a-longer-name.txt");
        let reopened = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = Arc::clone(&reopened);
        crate::opened::hook::before_open(&path, move || flag.store(true, Relaxed));
        assert!(!reopened.load(Relaxed));
        drop(held);
        for result in [first.await, second.await] {
            let Ok(index) = result else {
                panic!("not parsed");
            };
            assert_eq!(index.list("").unwrap()[0].name, "a-longer-name.txt");
        }
        assert!(reopened.load(Relaxed), "not opened again");

        let now = open_stamped(&path).await.unwrap().1;
        assert_ne!(now, queued);
        let state = cache.lock();
        assert!(state.indexes.contains(&now));
        assert!(!state.indexes.contains(&queued));
        assert!(state.in_flight.is_empty());
        assert_eq!(cache.parse_count.load(Relaxed), 1);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_zip_whose_folder_became_a_link_is_not_found() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let (folder, outside) = (base.join("in"), base.join("outside"));
        for (dir, name) in [(&folder, "checked.txt"), (&outside, "other.txt")] {
            std::fs::create_dir(dir).unwrap();
            write_zip(&dir.join("a.zip"), name);
        }
        let path = folder.join("a.zip");
        let cache = Arc::new(ZipCache::new(&Config::for_root(&base)));
        let aside = base.join("aside");
        crate::opened::hook::before_open(&path, move || {
            std::fs::rename(&folder, aside).unwrap();
            std::os::unix::fs::symlink(&outside, &folder).unwrap();
        });

        let Err(err) = cache.open(&path).await else {
            panic!("opened");
        };
        assert!(
            matches!(err.as_ref(), ArchiveError::Io(e) if e.kind() == io::ErrorKind::NotFound),
            "{err}"
        );
        assert_eq!(cache.cached(), 0);
        assert_eq!(cache.parse_count.load(Relaxed), 0);
        // The swap did happen: by name, the path now leads to the other zip.
        assert!(ZipIndex::parse(File::open(&path).unwrap()).is_ok());
    }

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
