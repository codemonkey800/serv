//! The folder walker shared by every folder download, and the zip writer.
//!
//! [`walk`] lists the folders and regular files of a download, and [`Format`] names the archive
//! formats. The tar writers live in [`super::tarball`].
//!
//! For a zip, a blocking walker feeds a bounded channel; an async task writes each file into an
//! async_zip writer over a duplex pipe, and the pipe's read half is the response body. Every
//! stage is bounded, so a slow client slows the walk, and a dropped client breaks the pipe,
//! which ends the writer task, which closes the channel, which stops the walker.

use std::collections::HashSet;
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

const PIPE_BYTES: usize = 64 * 1024;
const READ_CHUNK: usize = 64 * 1024;
const WALK_QUEUE: usize = 64;

/// Maximum entries visited below the folder being downloaded, including skipped entries.
const MAX_ENTRIES: usize = 1_000_000;
/// Maximum depth of an included entry relative to the folder being downloaded.
const MAX_DEPTH: usize = 256;

/// What to include in a folder download.
#[derive(Debug, Clone)]
pub struct WalkOpts {
    /// The canonical served root; symlinks resolving outside it are skipped.
    pub root: PathBuf,
    /// Names left out of the archive: dotfiles with `--no-dotfiles`, and `--hide` matches.
    pub names: Arc<NameFilter>,
    /// Follow symlinks that leave the root (`--follow-external-symlinks`).
    pub follow_external_symlinks: bool,
    /// What the caller may read. A folder, or a link to anything, whose real location it
    /// can't read is left out.
    pub filter: ReadFilter,
    /// The root-relative real location of the folder being archived, or `None` when it lies
    /// outside the root.
    pub real_base: Option<PathBuf>,
}

impl WalkOpts {
    /// Options with no read rules to apply: everything the other options allow is included.
    pub fn unfiltered(
        root: PathBuf,
        names: Arc<NameFilter>,
        follow_external_symlinks: bool,
    ) -> WalkOpts {
        WalkOpts {
            root,
            names,
            follow_external_symlinks,
            filter: ReadFilter::all(),
            real_base: None,
        }
    }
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
    pub(super) path: PathBuf,
    pub(super) is_dir: bool,
    pub(super) mtime: Option<SystemTime>,
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(super) mode: u32,
}

impl Item {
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

/// Starts zipping the folder `dir` (canonical) and returns the zip bytes as a stream. A
/// failure after the first byte surfaces as a stream error, so the client sees a broken
/// download rather than a silently truncated one.
pub fn stream_folder(
    dir: PathBuf,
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
            &dir,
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
        let mut file = match tokio::fs::File::open(&item.path).await {
            Ok(f) => f,
            Err(e) => {
                tracing::debug!("skipping {} in a download: {e}", item.path.display());
                continue;
            }
        };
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

/// Calls `sink` for every folder and regular file under `dir`, in name order.
/// Blocking: run it on a blocking thread.
pub(super) fn walk(
    dir: &Path,
    opts: &WalkOpts,
    cancelled: impl Fn() -> bool,
    sink: impl FnMut(Item) -> io::Result<()>,
) -> io::Result<()> {
    walk_with_limits(dir, opts, MAX_ENTRIES, MAX_DEPTH, cancelled, sink)
}

fn walk_with_limits(
    dir: &Path,
    opts: &WalkOpts,
    max_entries: usize,
    max_depth: usize,
    cancelled: impl Fn() -> bool,
    mut sink: impl FnMut(Item) -> io::Result<()>,
) -> io::Result<()> {
    // A path under a followed link isn't a real path. Track the real location by depth.
    let check = opts.names.has_hidden_cache() || opts.filter.uniform() != Some(true);
    let mut reals = vec![Some(
        opts.real_base
            .as_ref()
            .map_or_else(|| dir.to_path_buf(), |rel| opts.root.join(rel)),
    )];
    // Keep one set per active parent in the depth-first walk.
    let mut sibling_names = Vec::new();
    let mut entries = walkdir::WalkDir::new(dir)
        .follow_links(true)
        .min_depth(1)
        .max_depth(max_depth + 1)
        .max_open(crate::WALK_MAX_OPEN)
        .sort_by_file_name()
        .into_iter();
    let mut seen = 0;
    loop {
        if cancelled() {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let Some(entry) = entries.next() else {
            return Ok(());
        };
        if seen == max_entries {
            return Err(io::Error::other(format!(
                "folder download exceeds {max_entries} entries"
            )));
        }
        seen += 1;
        // Unreadable entries and symlink loops are skipped.
        let Ok(entry) = entry else { continue };
        let depth = entry.depth();
        sibling_names.truncate(depth);
        if opts.names.excludes(&entry.file_name().to_string_lossy())
            || (entry.path_is_symlink()
                && !opts.follow_external_symlinks
                && !fs::canonicalize(entry.path()).is_ok_and(|c| c.starts_with(&opts.root)))
            || (check && !readable(&entry, opts, &mut reals))
        {
            if entry.file_type().is_dir() {
                entries.skip_current_dir();
            }
            continue;
        }
        if depth > max_depth {
            return Err(io::Error::other(format!(
                "folder download exceeds depth {max_depth}"
            )));
        }
        let Ok(meta) = entry.metadata() else { continue };
        // Only folders and regular files: never block on a FIFO or a device.
        if !meta.is_dir() && !meta.is_file() {
            continue;
        }
        let Some(rel) = archive_path(entry.path(), dir) else {
            continue;
        };
        // A file and a directory with the same archive name also collide.
        let name = rel.rsplit_once('/').map_or(rel.as_str(), |(_, name)| name);
        sibling_names.resize_with(depth, HashSet::new);
        if !sibling_names[depth - 1].insert(name.to_owned()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("folder download has colliding archive path {rel:?}"),
            ));
        }
        #[cfg(unix)]
        let mode = walkdir::os::unix::MetadataExt::mode(&meta);
        #[cfg(not(unix))]
        let mode = 0;
        let item = Item {
            rel,
            path: entry.path().to_path_buf(),
            is_dir: meta.is_dir(),
            mtime: meta.modified().ok(),
            mode,
        };
        sink(item)?;
    }
}

/// Whether the caller may read what `e` really is, and records its real location in `reals`.
/// A plain file takes its folder's answer, which was checked when the walk entered the folder.
fn readable(e: &walkdir::DirEntry, opts: &WalkOpts, reals: &mut Vec<Option<PathBuf>>) -> bool {
    let depth = e.depth();
    reals.truncate(depth);
    let real = if e.path_is_symlink() {
        fs::canonicalize(e.path()).ok()
    } else {
        reals
            .get(depth - 1)
            .cloned()
            .flatten()
            .map(|parent| parent.join(e.file_name()))
    };
    let rel = real
        .as_deref()
        .and_then(|path| path.strip_prefix(&opts.root).ok());
    let allowed = match rel {
        Some(rel) if opts.names.hides_real(rel) => false,
        Some(rel) if e.path_is_symlink() || e.file_type().is_dir() => opts.filter.allows_path(rel),
        _ => true,
    };
    reals.push(real);
    allowed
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
}
