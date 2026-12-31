//! The folder walker shared by every folder download, and the zip writer.
//!
//! [`walk`] lists the folders and regular files of a download, and [`Format`] names the archive
//! formats. The tar writers live in [`super::tarball`]. The walk reads each folder through
//! [`crate::dir_limit`], so no folder holds more than a bounded number of names in memory.
//!
//! Folders are listed by name, but every entry that goes into an archive is reached at its real
//! location through [`crate::opened`]: folders are looked up by the walk and files are opened by
//! the writer. An entry that is no longer what was judged there is left out.
//!
//! For a zip, a blocking walker feeds a bounded channel; an async task writes each file into an
//! async_zip writer over a duplex pipe, and the pipe's read half is the response body. Every
//! stage is bounded, so a slow client slows the walk, and a dropped client breaks the pipe,
//! which ends the writer task, which closes the channel, which stops the walker.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use async_zip::tokio::write::ZipFileWriter;
use async_zip::{Compression, ZipDateTimeBuilder, ZipEntryBuilder};
use bytes::Bytes;
use futures_util::{Stream, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWrite, AsyncWriteExt as _};
use tokio::sync::{OwnedSemaphorePermit, mpsc, oneshot};
use tokio_util::compat::FuturesAsyncWriteCompatExt;
use tokio_util::io::ReaderStream;
use tokio_util::sync::CancellationToken;

use crate::access::ReadFilter;
use crate::kind::{self, Kind};
use crate::names::NameFilter;
use crate::roots::Roots;
use crate::safe_path::Root;
use crate::write::DirStat;

const PIPE_BYTES: usize = 64 * 1024;
const READ_CHUNK: usize = 64 * 1024;
const WALK_QUEUE: usize = 64;

/// Maximum entries read below the folder being downloaded, including skipped entries. They
/// count when their folder is read, so the cap bounds the names held in memory.
const MAX_ENTRIES: usize = 1_000_000;
/// Maximum depth of an included entry relative to the folder being downloaded.
const MAX_DEPTH: usize = 256;

/// What to include in a folder download.
#[derive(Debug, Clone)]
pub struct WalkOpts {
    /// What is served; symlinks resolving outside the root that holds them are skipped.
    pub roots: Arc<Roots>,
    /// Names left out of the archive: dotfiles with `--no-dotfiles`, and `--hide` matches.
    pub names: Arc<NameFilter>,
    /// Follow symlinks that leave the root (`--follow-external-symlinks`).
    pub follow_external_symlinks: bool,
    /// What the caller may read. A folder, or a link to anything, whose real location it
    /// can't read is left out.
    pub filter: ReadFilter,
    /// The root-relative real location of the folder being archived, or `None` when it lies
    /// outside every root. `None` also for an archive of the top level.
    pub real_base: Option<PathBuf>,
    /// Most children read from any one folder; a folder over it fails the download.
    pub max_dir_children: usize,
    /// When set, the only children of the folder being archived that are included. Names are
    /// compared with the names the folder holds and are never joined to a path. It says nothing
    /// about deeper levels, and a name the other options leave out stays out.
    pub only: Option<Arc<HashSet<OsString>>>,
}

impl WalkOpts {
    /// Options for the one root `root` with no read rules to apply: everything the other
    /// options allow is included.
    pub fn unfiltered(
        root: PathBuf,
        names: Arc<NameFilter>,
        follow_external_symlinks: bool,
    ) -> WalkOpts {
        WalkOpts {
            roots: Arc::new(Roots::single(Root {
                canon: root,
                file: None,
            })),
            names,
            follow_external_symlinks,
            filter: ReadFilter::all(),
            real_base: None,
            max_dir_children: crate::dir_limit::MAX_DIR_CHILDREN,
            only: None,
        }
    }
}

/// One folder of an archive.
#[derive(Debug, Clone)]
pub struct Part {
    /// The folder of the archive its entries go in, itself an entry; `None` puts them at the
    /// top of the archive.
    pub name: Option<String>,
    /// Canonical.
    pub dir: PathBuf,
}

/// The archive format of a folder download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Zip,
    Tar,
    TarGz,
}

impl Format {
    /// `zip`, `tar` or `tar.gz`, exact.
    pub fn parse(s: &str) -> Option<Format> {
        match s {
            "zip" => Some(Format::Zip),
            "tar" => Some(Format::Tar),
            "tar.gz" => Some(Format::TarGz),
            _ => None,
        }
    }

    /// `zip`, `tar` or `tar.gz`: the download's file extension.
    pub fn extension(self) -> &'static str {
        match self {
            Format::Zip => "zip",
            Format::Tar => "tar",
            Format::TarGz => "tar.gz",
        }
    }

    /// `application/zip`, `application/x-tar` or `application/gzip`.
    pub fn content_type(self) -> &'static str {
        match self {
            Format::Zip => "application/zip",
            Format::Tar => "application/x-tar",
            Format::TarGz => "application/gzip",
        }
    }
}

/// A folder or regular file found by [`walk`].
pub(super) struct Item {
    /// Path inside the archive, `/`-separated, without a trailing `/`.
    pub(super) rel: String,
    /// The entry's real (canonical) location, the one the read filter judged. It is what
    /// gets opened, and can differ from the walk's path to it, which may go through links.
    pub(super) path: PathBuf,
    pub(super) is_dir: bool,
    /// This and `mode` are those of the opened folder or file. The walk leaves them empty for
    /// a file: the writer that opens it fills them in with [`Item::stamped`].
    pub(super) mtime: Option<SystemTime>,
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(super) mode: u32,
}

impl Item {
    /// A folder, with what [`crate::opened::dir`] says about it.
    fn folder(rel: String, path: PathBuf, stat: DirStat) -> Item {
        Item {
            rel,
            path,
            is_dir: true,
            mtime: stat.modified,
            mode: stat.mode,
        }
    }

    /// The item with the time and mode of `meta`, that of the file opened for it.
    pub(super) fn stamped(&self, meta: &fs::Metadata) -> Item {
        #[cfg(unix)]
        let mode = std::os::unix::fs::MetadataExt::mode(meta);
        #[cfg(not(unix))]
        let mode = 0;
        Item {
            rel: self.rel.clone(),
            path: self.path.clone(),
            is_dir: self.is_dir,
            mtime: meta.modified().ok(),
            mode,
        }
    }

    /// The Unix permission bits to store: the file's `mode & 0o7777` on Unix, and 755 for a
    /// folder or 644 for a file when that is 0 or off Unix.
    pub(super) fn unix_mode(&self) -> u32 {
        #[cfg(unix)]
        let mode = self.mode & 0o7777;
        #[cfg(not(unix))]
        let mode = 0;
        if mode != 0 {
            mode
        } else if self.is_dir {
            0o755
        } else {
            0o644
        }
    }
}

/// Starts zipping `parts` and returns the zip bytes as a stream. A failure after the first byte
/// surfaces as a stream error, so the client sees a broken download rather than a silently
/// truncated one.
pub fn stream_parts(
    parts: Vec<Part>,
    opts: WalkOpts,
    permit: OwnedSemaphorePermit,
) -> impl Stream<Item = io::Result<Bytes>> {
    let (items_tx, items_rx) = mpsc::channel(WALK_QUEUE);
    let (walk_tx, walk_rx) = oneshot::channel();
    // The response and both tasks share one slot.
    let permit = Arc::new(permit);
    let walker_permit = permit.clone();
    let writer_permit = permit.clone();
    tokio::task::spawn_blocking(move || {
        let _permit = walker_permit;
        let result = walk(
            &parts,
            &opts,
            || items_tx.is_closed(),
            |item| {
                items_tx
                    .blocking_send(item)
                    .map_err(|_| io::ErrorKind::BrokenPipe.into())
            },
        );
        let _ = walk_tx.send(result);
    });

    let (pipe_w, pipe_r) = tokio::io::duplex(PIPE_BYTES);
    let (err_tx, err_rx) = oneshot::channel::<io::Error>();
    let cancel = CancellationToken::new();
    let cancel_on_drop = cancel.clone().drop_guard();
    tokio::spawn(async move {
        let _permit = writer_permit;
        let result = tokio::select! {
            result = write_zip(pipe_w, items_rx, walk_rx) => result,
            () = cancel.cancelled() => Err(io::ErrorKind::BrokenPipe.into()),
        };
        if let Err(e) = result {
            if e.kind() == io::ErrorKind::BrokenPipe {
                tracing::debug!("folder download stopped: the client went away");
            } else {
                tracing::warn!("folder download failed: {e}");
                let _ = err_tx.send(e);
            }
        }
    });

    let tail = futures_util::stream::once(async move {
        let _cancel_on_drop = cancel_on_drop;
        let _permit = permit;
        err_rx.await.ok().map(Err)
    })
    .filter_map(|e| async move { e });
    ReaderStream::with_capacity(pipe_r, PIPE_BYTES).chain(tail)
}

fn zip_err(e: async_zip::error::ZipError) -> io::Error {
    match e {
        async_zip::error::ZipError::UpstreamReadError(e) => e,
        other => io::Error::other(other.to_string()),
    }
}

async fn write_zip<W: AsyncWrite + Unpin>(
    out: W,
    mut items: mpsc::Receiver<Item>,
    walked: oneshot::Receiver<io::Result<()>>,
) -> io::Result<()> {
    let mut zip = ZipFileWriter::with_tokio(out);
    let mut buf = vec![0u8; READ_CHUNK];
    while let Some(item) = items.recv().await {
        if item.is_dir {
            let entry = builder(format!("{}/", item.rel), Compression::Stored, &item);
            zip.write_entry_whole(entry, &[]).await.map_err(zip_err)?;
            continue;
        }
        let opened = match crate::opened::file_async(item.path.clone()).await {
            Ok(opened) => opened,
            Err(e) => {
                tracing::debug!("skipping {} in a download: {e}", item.path.display());
                continue;
            }
        };
        let item = item.stamped(&opened.meta);
        let mut file = tokio::fs::File::from_std(opened.file);
        let method = if stored(&item.rel) {
            Compression::Stored
        } else {
            Compression::Deflate
        };
        let entry = builder(item.rel.clone(), method, &item);
        let mut writer = zip
            .write_entry_stream(entry)
            .await
            .map_err(zip_err)?
            .compat_write();
        loop {
            let n = file.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            writer.write_all(&buf[..n]).await?;
        }
        writer.into_inner().close().await.map_err(zip_err)?;
    }
    walked.await.map_err(io::Error::other)??;
    let mut out = zip.close().await.map_err(zip_err)?.into_inner();
    out.shutdown().await
}

fn builder(name: String, method: Compression, item: &Item) -> ZipEntryBuilder {
    let mode = item.unix_mode();
    let kind_bits = if item.is_dir { 0o040000 } else { 0o100000 };
    let mut b =
        ZipEntryBuilder::new(name.into(), method).unix_permissions((kind_bits | mode) as u16);
    if let Some(t) = item.mtime {
        let (y, m, d, hh, mm, ss) = super::civil(t);
        // Zip dates start in 1980; older files get the earliest representable date.
        let (y, m, d, hh, mm, ss) = if y < 1980 {
            (1980, 1, 1, 0, 0, 0)
        } else {
            (y, m, d, hh, mm, ss)
        };
        let dt = ZipDateTimeBuilder::new()
            .year(y as i32)
            .month(m)
            .day(d)
            .hour(hh)
            .minute(mm)
            .second(ss)
            .build();
        b = b.last_modification_date(dt);
    }
    b
}

/// Formats that are already compressed get stored; everything else is deflated.
pub fn stored(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let ext = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    match kind::classify(&lower, false) {
        Kind::Image => !matches!(ext, "svg" | "bmp" | "tif" | "tiff" | "ico"),
        Kind::Video | Kind::Audio | Kind::Archive => !matches!(ext, "wav"),
        Kind::Font => ext == "woff2" || ext == "woff",
        _ => matches!(
            ext,
            "gz" | "tgz"
                | "bz2"
                | "xz"
                | "zst"
                | "br"
                | "7z"
                | "rar"
                | "lz4"
                | "apk"
                | "docx"
                | "xlsx"
                | "pptx"
                | "odt"
                | "epub"
        ),
    }
}

/// Calls `sink` for every folder and regular file of `parts`, one part after another, each in
/// name order, a named part's own folder first. The entry cap covers them all.
/// Blocking: run it on a blocking thread.
pub(super) fn walk(
    parts: &[Part],
    opts: &WalkOpts,
    cancelled: impl Fn() -> bool,
    sink: impl FnMut(Item) -> io::Result<()>,
) -> io::Result<()> {
    walk_parts(parts, opts, MAX_ENTRIES, MAX_DEPTH, cancelled, sink)
}

fn walk_parts(
    parts: &[Part],
    opts: &WalkOpts,
    max_entries: usize,
    max_depth: usize,
    cancelled: impl Fn() -> bool,
    mut sink: impl FnMut(Item) -> io::Result<()>,
) -> io::Result<()> {
    let mut seen = 0;
    for part in parts {
        let prefix = part.name.as_deref().map(sanitize_component);
        if let Some(rel) = &prefix {
            let stat = crate::opened::dir(&part.dir)?;
            sink(Item::folder(rel.clone(), part.dir.clone(), stat))?;
        }
        walk_tree(
            &part.dir,
            prefix.as_deref(),
            opts,
            (max_entries, max_depth),
            &mut seen,
            &cancelled,
            &mut sink,
        )?;
    }
    Ok(())
}

/// One open directory of the depth-first walk.
struct Frame {
    path: PathBuf,
    /// The directory's real location: the folder that is listed, and that its children are
    /// opened in. `path` may reach it through a followed link.
    real: PathBuf,
    /// The children still to visit, in name order: name, is a symlink, is a folder (not
    /// following links).
    children: std::vec::IntoIter<(OsString, bool, bool)>,
    /// Archive names already used by this directory's children.
    names: HashSet<String>,
}

/// Why reading a directory failed.
enum ReadError {
    /// The walk can't go on; the error is the download's.
    Fatal(io::Error),
    /// The directory couldn't be opened.
    Unreadable(io::Error),
}

/// Reads the names in `real` and charges them to `seen`. Nothing is kept past `max_entries`,
/// nor past `opts.max_dir_children` for this one directory.
fn open_frame(
    path: PathBuf,
    real: PathBuf,
    opts: &WalkOpts,
    max_entries: usize,
    seen: &mut usize,
) -> Result<Frame, ReadError> {
    let left = max_entries - *seen;
    let limit = opts.max_dir_children.min(left);
    let mut children = Vec::new();
    match crate::dir_limit::read_dir(&real, limit) {
        Ok(iter) => {
            for item in iter {
                match item {
                    Ok(entry) => {
                        let Ok(kind) = entry.file_type() else {
                            continue;
                        };
                        children.push((entry.file_name(), kind.is_symlink(), kind.is_dir()));
                    }
                    Err(e) if crate::dir_limit::too_many(&e).is_some() => {
                        return Err(ReadError::Fatal(io::Error::other(
                            if left <= opts.max_dir_children {
                                format!("folder download exceeds {max_entries} entries")
                            } else {
                                format!(
                                    "folder download has a folder with more than {} entries",
                                    opts.max_dir_children
                                )
                            },
                        )));
                    }
                    // Unreadable entries are skipped.
                    Err(_) => {}
                }
            }
        }
        Err(e) => return Err(ReadError::Unreadable(e)),
    }
    children.sort_by(|a, b| a.0.cmp(&b.0));
    *seen += children.len();
    Ok(Frame {
        path,
        real,
        children: children.into_iter(),
        names: HashSet::new(),
    })
}

#[cfg(test)]
fn walk_with_limits(
    dir: &Path,
    opts: &WalkOpts,
    max_entries: usize,
    max_depth: usize,
    cancelled: impl Fn() -> bool,
    sink: impl FnMut(Item) -> io::Result<()>,
) -> io::Result<()> {
    let part = Part {
        name: None,
        dir: dir.to_path_buf(),
    };
    walk_parts(&[part], opts, max_entries, max_depth, cancelled, sink)
}

/// The walk of one part: the entries under `dir`, named below `prefix` in the archive.
fn walk_tree(
    dir: &Path,
    prefix: Option<&str>,
    opts: &WalkOpts,
    (max_entries, max_depth): (usize, usize),
    seen: &mut usize,
    cancelled: &dyn Fn() -> bool,
    sink: &mut dyn FnMut(Item) -> io::Result<()>,
) -> io::Result<()> {
    let check = opts.names.has_hidden_cache() || opts.filter.uniform() != Some(true);
    let top_real = opts
        .real_base
        .as_ref()
        .and_then(|rel| opts.roots.fs_path(rel))
        .unwrap_or_else(|| dir.to_path_buf());
    let mut stack = Vec::new();
    match open_frame(dir.to_path_buf(), top_real, opts, max_entries, seen) {
        Ok(frame) => stack.push(frame),
        Err(ReadError::Fatal(e)) => return Err(e),
        Err(ReadError::Unreadable(_)) => return Ok(()),
    }
    loop {
        if cancelled() {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        // Children of the folder at depth `n` are at depth `n + 1`.
        let depth = stack.len();
        let Some(frame) = stack.last_mut() else {
            return Ok(());
        };
        let Some((name, is_symlink, mut is_dir)) = frame.children.next() else {
            stack.pop();
            continue;
        };
        // First of all: an entry that wasn't asked for is never looked at.
        if depth == 1 && opts.only.as_ref().is_some_and(|only| !only.contains(&name)) {
            continue;
        }
        let path = frame.path.join(&name);
        if opts.names.excludes(&name.to_string_lossy()) {
            continue;
        }
        // A symlink is judged by what it points at; it is canonicalized once.
        let mut meta = None;
        let canon = if is_symlink {
            let canon = fs::canonicalize(&path).ok();
            if !opts.follow_external_symlinks
                && !canon
                    .as_ref()
                    .is_some_and(|c| opts.roots.stays_in_root(&path, c))
            {
                continue;
            }
            // A broken link has nothing to archive.
            let Ok(m) = fs::metadata(&path) else { continue };
            is_dir = m.is_dir();
            meta = Some(m);
            canon
        } else {
            None
        };
        // Where the entry really is: what is judged here, and what gets opened.
        let real = match canon {
            Some(canon) => canon,
            None if is_symlink => continue,
            None => frame.real.join(&name),
        };
        if check && !readable(is_symlink, is_dir, &real, opts) {
            continue;
        }
        if depth > max_depth {
            return Err(io::Error::other(format!(
                "folder download exceeds depth {max_depth}"
            )));
        }
        // By name, only to tell the kinds apart: nothing else of it goes into the archive.
        let meta = match meta {
            Some(m) => m,
            None => match fs::metadata(&path) {
                Ok(m) => m,
                Err(_) => continue,
            },
        };
        // Only folders and regular files: never block on a FIFO or a device. One that changed
        // from file to folder or back since it was listed was judged as something else.
        if (!meta.is_dir() && !meta.is_file()) || meta.is_dir() != is_dir {
            continue;
        }
        let Some(mut rel) = archive_path(&path, dir) else {
            continue;
        };
        if let Some(prefix) = prefix {
            rel = format!("{prefix}/{rel}");
        }
        // A file and a directory with the same archive name also collide.
        let leaf = rel.rsplit_once('/').map_or(rel.as_str(), |(_, name)| name);
        if !frame.names.insert(leaf.to_owned()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("folder download has colliding archive path {rel:?}"),
            ));
        }
        if !is_dir {
            sink(Item {
                rel,
                path: real,
                is_dir: false,
                mtime: None,
                mode: 0,
            })?;
            continue;
        }
        let folder = match crate::opened::dir(&real) {
            Ok(stat) => stat,
            Err(e) => {
                tracing::debug!("skipping {} in a download: {e}", real.display());
                continue;
            }
        };
        sink(Item::folder(rel, real.clone(), folder))?;
        // A link back to a folder being walked is sent as a folder but not opened.
        if is_symlink && stack.iter().any(|f| f.real == real) {
            continue;
        }
        match open_frame(path, real, opts, max_entries, seen) {
            Ok(frame) => stack.push(frame),
            Err(ReadError::Fatal(e)) => return Err(e),
            Err(ReadError::Unreadable(e)) => {
                tracing::debug!("skipping an unreadable folder in a download: {e}");
            }
        }
    }
}

/// Whether the caller may read what an entry really is, at its real location `real`. A plain
/// file takes its folder's answer, which was checked when the walk entered it.
fn readable(is_symlink: bool, is_dir: bool, real: &Path, opts: &WalkOpts) -> bool {
    let rel = opts.roots.rel_of(real);
    match rel.as_deref() {
        Some(rel) if opts.names.hides_real(rel) => false,
        Some(rel) if is_symlink || is_dir => opts.filter.allows_path(rel),
        _ => true,
    }
}

/// The `/`-separated path of `path` under `base`.
fn archive_path(path: &Path, base: &Path) -> Option<String> {
    let rel = path.strip_prefix(base).ok()?;
    let mut parts = Vec::new();
    for c in rel.components() {
        match c {
            Component::Normal(s) => parts.push(sanitize_component(&s.to_string_lossy())),
            _ => return None,
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Names are emitted with portable separators and without control characters.
pub(super) fn sanitize_component(name: &str) -> String {
    name.replace(|c: char| c == '\\' || c.is_control(), "_")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_walk_enforces_entry_and_depth_limits() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        fs::create_dir(dir.join("sub")).unwrap();
        fs::write(dir.join("sub/file"), b"hello").unwrap();
        let opts = WalkOpts::unfiltered(
            dir.clone(),
            Arc::new(NameFilter::new(true, &[]).unwrap()),
            false,
        );

        for (entries, depth, expected, error) in [
            (2, 2, &["sub", "sub/file"][..], None),
            (
                1,
                2,
                &["sub"][..],
                Some("folder download exceeds 1 entries"),
            ),
            (2, 1, &["sub"][..], Some("folder download exceeds depth 1")),
        ] {
            let mut seen = Vec::new();
            let result = walk_with_limits(
                &dir,
                &opts,
                entries,
                depth,
                || false,
                |item| {
                    seen.push(item.rel);
                    Ok(())
                },
            );
            assert_eq!(seen, expected);
            assert_eq!(result.err().map(|e| e.to_string()).as_deref(), error);
        }
    }

    #[test]
    fn named_parts_go_under_their_folders_and_share_the_entry_cap() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        touch(&dir.join("a"), &["1"]);
        touch(&dir.join("b"), &["2"]);
        let part = |name: &str| Part {
            name: Some(name.to_owned()),
            dir: dir.join(name),
        };
        let parts = [part("a"), part("b")];
        for (max_entries, expected, error) in [
            (2, &["a", "a/1", "b", "b/2"][..], None),
            (
                1,
                &["a", "a/1", "b"][..],
                Some("folder download exceeds 1 entries"),
            ),
        ] {
            let mut seen = Vec::new();
            let result = walk_parts(
                &parts,
                &opts_in(&dir, 100),
                max_entries,
                MAX_DEPTH,
                || false,
                |item| {
                    seen.push(item.rel);
                    Ok(())
                },
            );
            assert_eq!(seen, expected);
            assert_eq!(result.err().map(|e| e.to_string()).as_deref(), error);
        }
    }

    fn opts_in(dir: &Path, max_dir_children: usize) -> WalkOpts {
        let mut opts = WalkOpts::unfiltered(
            dir.to_path_buf(),
            Arc::new(NameFilter::new(true, &[]).unwrap()),
            false,
        );
        opts.max_dir_children = max_dir_children;
        opts
    }

    /// Walks `dir`: the archive names sent, and the error text.
    fn walked(dir: &Path, opts: &WalkOpts, max_entries: usize) -> (Vec<String>, Option<String>) {
        let mut seen = Vec::new();
        let result = walk_with_limits(
            dir,
            opts,
            max_entries,
            MAX_DEPTH,
            || false,
            |item| {
                seen.push(item.rel);
                Ok(())
            },
        );
        (seen, result.err().map(|e| e.to_string()))
    }

    fn touch(dir: &Path, names: &[&str]) {
        fs::create_dir_all(dir).unwrap();
        for n in names {
            fs::write(dir.join(n), b"x").unwrap();
        }
    }

    #[test]
    fn a_folder_over_the_bound_fails_without_sending_its_files() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        touch(&dir, &["a", "b", "c", "d"]);
        let (sent, error) = walked(&dir, &opts_in(&dir, 3), 1_000);
        assert!(sent.is_empty());
        assert_eq!(
            error.as_deref(),
            Some("folder download has a folder with more than 3 entries")
        );
        // Exactly at the bound is fine.
        let (sent, error) = walked(&dir, &opts_in(&dir, 4), 1_000);
        assert_eq!(sent, ["a", "b", "c", "d"]);
        assert_eq!(error, None);
    }

    #[test]
    fn a_nested_folder_over_the_bound_fails_after_the_entries_before_it() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        touch(&dir, &["a"]);
        touch(&dir.join("big"), &["1", "2", "3", "4"]);
        touch(&dir, &["z"]);
        let (sent, error) = walked(&dir, &opts_in(&dir, 3), 1_000);
        assert_eq!(sent, ["a", "big"]);
        assert_eq!(
            error.as_deref(),
            Some("folder download has a folder with more than 3 entries")
        );
    }

    #[test]
    fn the_entry_cap_is_charged_when_a_folder_is_read() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        touch(&dir, &["a", "b", "c"]);
        let (sent, error) = walked(&dir, &opts_in(&dir, 100), 2);
        assert!(sent.is_empty());
        assert_eq!(error.as_deref(), Some("folder download exceeds 2 entries"));
    }

    #[test]
    fn names_are_sorted_and_parents_come_before_their_contents() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        touch(&dir, &["b", "a.txt"]);
        touch(&dir.join("a"), &["y", "x"]);
        touch(&dir.join("c"), &["m"]);
        let (sent, error) = walked(&dir, &opts_in(&dir, 100), 1_000);
        assert_eq!(error, None);
        assert_eq!(sent, ["a", "a/x", "a/y", "a.txt", "b", "c", "c/m"]);
    }

    fn only(names: &[&str]) -> Option<Arc<HashSet<OsString>>> {
        Some(Arc::new(names.iter().map(OsString::from).collect()))
    }

    #[test]
    fn a_set_of_names_filters_the_top_folder_only() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        touch(&dir, &["b", "c"]);
        touch(&dir.join("a"), &["b", "z"]);
        touch(&dir.join("x/a"), &["y"]);
        let mut opts = opts_in(&dir, 100);

        opts.only = only(&["a", "c", "missing"]);
        let (sent, error) = walked(&dir, &opts, 1_000);
        assert_eq!(error, None);
        assert_eq!(sent, ["a", "a/b", "a/z", "c"]);

        // A deeper entry is not reached by its own name, or by a path.
        for names in [&["y"][..], &["x/a"], &["a/z"], &[]] {
            opts.only = only(names);
            let (sent, error) = walked(&dir, &opts, 1_000);
            assert_eq!(error, None);
            assert!(sent.is_empty(), "{names:?}: {sent:?}");
        }
    }

    #[test]
    fn a_name_in_the_set_is_still_left_out_by_the_other_options() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        touch(&dir, &[".env", "a.key", "keep"]);
        let mut opts = WalkOpts::unfiltered(
            dir.clone(),
            Arc::new(NameFilter::new(false, &["*.key".parse().unwrap()]).unwrap()),
            false,
        );
        opts.only = only(&[".env", "a.key", "keep"]);
        let (sent, error) = walked(&dir, &opts, 1_000);
        assert_eq!(error, None);
        assert_eq!(sent, ["keep"]);
    }

    #[test]
    fn every_name_is_charged_whether_it_is_in_the_set_or_not() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        touch(&dir, &["a", "b", "c"]);
        let mut opts = opts_in(&dir, 100);
        opts.only = only(&["a"]);
        let (sent, error) = walked(&dir, &opts, 2);
        assert!(sent.is_empty());
        assert_eq!(error.as_deref(), Some("folder download exceeds 2 entries"));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_an_ancestor_is_sent_once_and_not_opened() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        touch(&dir.join("sub"), &["file"]);
        std::os::unix::fs::symlink(&dir, dir.join("sub/up")).unwrap();
        let (sent, error) = walked(&dir, &opts_in(&dir, 100), 1_000);
        assert_eq!(error, None);
        assert_eq!(sent, ["sub", "sub/file", "sub/up"]);
    }

    #[test]
    fn stores_compressed_formats() {
        for n in [
            "a.JPG", "b.png", "c.mp4", "d.mp3", "e.zip", "f.woff2", "g.gz",
        ] {
            assert!(stored(n), "{n}");
        }
        for n in ["a.txt", "b.svg", "c.json", "d", "e.wav", "f.ttf"] {
            assert!(!stored(n), "{n}");
        }
    }

    #[cfg(unix)]
    mod swapped {
        use std::io::{Cursor, Read};
        use std::os::unix::fs::{PermissionsExt, symlink};
        use std::time::{Duration, UNIX_EPOCH};

        use futures_util::StreamExt;
        use tokio::sync::Semaphore;

        use super::*;
        use crate::archive::tarball;

        /// One entry of a finished archive.
        struct Entry {
            name: String,
            data: Vec<u8>,
            mode: u32,
            year: u16,
        }

        const FORMATS: [Format; 2] = [Format::Tar, Format::Zip];

        /// `top/a.txt`, `top/sub/f.txt` and `top/z.txt` to be archived, and an `outside`
        /// folder with a file of the same name as the one in `sub`.
        fn tree() -> (tempfile::TempDir, PathBuf) {
            let tmp = tempfile::tempdir().unwrap();
            let base = tmp.path().canonicalize().unwrap();
            touch(&base.join("top/sub"), &[]);
            touch(&base.join("outside"), &[]);
            for (file, text) in [
                ("top/a.txt", "first"),
                ("top/sub/f.txt", "inside"),
                ("top/z.txt", "last"),
                ("outside/f.txt", "OUTSIDE"),
                ("outside/secret.txt", "OUTSIDE"),
            ] {
                fs::write(base.join(file), text).unwrap();
            }
            (tmp, base)
        }

        /// Puts a link to `target` where the folder at `path` was.
        fn swap_for_link(path: PathBuf, target: PathBuf) -> impl FnOnce() + Send + 'static {
            move || {
                let mut aside = path.clone().into_os_string();
                aside.push(".aside");
                fs::rename(&path, aside).unwrap();
                symlink(target, path).unwrap();
            }
        }

        /// Archives what is in `dir` with the real stream functions.
        async fn archive(dir: &Path, name: Option<&str>, format: Format) -> io::Result<Vec<u8>> {
            let parts = vec![Part {
                name: name.map(str::to_owned),
                dir: dir.to_path_buf(),
            }];
            let opts = opts_in(dir, 100);
            let permit = Arc::new(Semaphore::new(1)).try_acquire_owned().unwrap();
            let stream = match format {
                Format::Zip => stream_parts(parts, opts, permit).boxed(),
                Format::Tar => tarball::stream_parts(parts, opts, false, permit).boxed(),
                Format::TarGz => unreachable!("gzip only wraps the tar"),
            };
            let chunks: Vec<_> = stream.collect().await;
            let mut out = Vec::new();
            for chunk in chunks {
                out.extend_from_slice(&chunk?);
            }
            Ok(out)
        }

        async fn entries(dir: &Path, format: Format) -> Vec<Entry> {
            let bytes = archive(dir, None, format).await.unwrap();
            let mut out = Vec::new();
            if format == Format::Zip {
                let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
                for i in 0..zip.len() {
                    let mut e = zip.by_index(i).unwrap();
                    let mut data = Vec::new();
                    e.read_to_end(&mut data).unwrap();
                    out.push(Entry {
                        name: e.name().unwrap().into_owned(),
                        mode: e.unix_mode().unwrap() & 0o777,
                        year: e.last_modified().unwrap().year(),
                        data,
                    });
                }
            } else {
                for e in ::tar::Archive::new(&bytes[..]).entries().unwrap() {
                    let mut e = e.unwrap();
                    let mut data = Vec::new();
                    e.read_to_end(&mut data).unwrap();
                    assert_eq!(e.header().size().unwrap(), data.len() as u64);
                    let secs = e.header().mtime().unwrap();
                    out.push(Entry {
                        name: e.path().unwrap().to_string_lossy().into_owned(),
                        mode: e.header().mode().unwrap(),
                        year: crate::archive::civil(UNIX_EPOCH + Duration::from_secs(secs)).0
                            as u16,
                        data,
                    });
                }
            }
            out
        }

        fn names(entries: &[Entry]) -> Vec<&str> {
            entries.iter().map(|e| e.name.as_str()).collect()
        }

        #[tokio::test]
        async fn a_folder_swapped_before_the_walk_opens_it_is_left_out() {
            for format in FORMATS {
                let (_tmp, base) = tree();
                let sub = base.join("top/sub");
                crate::opened::hook::before_open(
                    &sub,
                    swap_for_link(sub.clone(), base.join("outside")),
                );
                let got = entries(&base.join("top"), format).await;
                assert_eq!(names(&got), ["a.txt", "z.txt"], "{format:?}");
                assert_eq!(got[0].data, b"first");
                assert_eq!(got[1].data, b"last");
                assert!(sub.is_symlink(), "the swap happened");
            }
        }

        #[tokio::test]
        async fn a_file_whose_folder_is_swapped_before_the_writer_opens_it_is_left_out() {
            for format in FORMATS {
                let (_tmp, base) = tree();
                let sub = base.join("top/sub");
                crate::opened::hook::before_open(
                    &sub.join("f.txt"),
                    swap_for_link(sub.clone(), base.join("outside")),
                );
                let got = entries(&base.join("top"), format).await;
                assert_eq!(names(&got), ["a.txt", "sub/", "z.txt"], "{format:?}");
                assert!(got.iter().all(|e| e.data != b"OUTSIDE"));
                assert_eq!(got[2].data, b"last");
                assert!(sub.is_symlink(), "the swap happened");
            }
        }

        #[tokio::test]
        async fn a_file_is_described_as_it_was_opened() {
            for format in FORMATS {
                let (_tmp, base) = tree();
                let file = base.join("top/a.txt");
                let changed = file.clone();
                // After the walk has seen the file, before the writer opens it.
                crate::opened::hook::before_open(&file, move || {
                    fs::write(&changed, "a longer text than before").unwrap();
                    fs::set_permissions(&changed, fs::Permissions::from_mode(0o700)).unwrap();
                    fs::File::options()
                        .write(true)
                        .open(&changed)
                        .unwrap()
                        // 2001-09-09.
                        .set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000_000))
                        .unwrap();
                });
                let got = entries(&base.join("top"), format).await;
                assert_eq!(got[0].name, "a.txt");
                assert_eq!(got[0].data, b"a longer text than before", "{format:?}");
                assert_eq!((got[0].mode, got[0].year), (0o700, 2001), "{format:?}");
            }
        }

        #[tokio::test]
        async fn a_swapped_top_folder_of_a_named_part_fails_the_download() {
            for format in FORMATS {
                let (_tmp, base) = tree();
                let top = base.join("top");
                crate::opened::hook::before_open(
                    &top,
                    swap_for_link(top.clone(), base.join("outside")),
                );
                let err = archive(&top, Some("top"), format).await.unwrap_err();
                assert_eq!(err.kind(), io::ErrorKind::NotFound, "{format:?}");
            }
        }

        #[test]
        fn an_entry_that_changed_kind_since_it_was_listed_is_left_out() {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path().canonicalize().unwrap();
            touch(&dir, &["a", "b", "c"]);
            let mut seen = Vec::new();
            walk_with_limits(
                &dir,
                &opts_in(&dir, 100),
                1_000,
                MAX_DEPTH,
                || false,
                |item| {
                    // `b` was listed as a file.
                    if item.rel == "a" {
                        fs::remove_file(dir.join("b")).unwrap();
                        touch(&dir.join("b"), &["inner"]);
                    }
                    seen.push(item.rel);
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!(seen, ["a", "c"]);
        }
    }
}
