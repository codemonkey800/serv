//! Streams a folder as a tar or a gzipped tar built on the fly.
//!
//! One blocking task does the walk, the file reads, the tar framing and the gzip. It writes
//! through [`ChannelWriter`] into a bounded channel, and the channel's receiving end is the
//! response body. A slow client fills the channel and stalls the task, and a dropped client
//! closes the channel, which fails the next write and stops the walk. Memory per download is
//! bounded by the writer's buffer, the channel and the gzip window.
//!
//! The module is not named `tar`, which would clash with the crate.

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use flate2::Compression;
use flate2::write::GzEncoder;
use futures_util::Stream;
use tar::{Builder, EntryType, Header};
use tokio::sync::{OwnedSemaphorePermit, mpsc};

use super::download::{Item, WalkOpts, sanitize_component, walk};

/// The size of each chunk sent down the channel.
const CHUNK: usize = 64 * 1024;
/// How many chunks the channel holds.
const CHANNEL_CHUNKS: usize = 8;

type Chunk = io::Result<Bytes>;

/// Starts archiving the folder `dir` (canonical) as a tar, gzipped when `gzip` is set, with
/// every entry under the folder `top`. A failure after the first byte surfaces as a stream
/// error.
pub fn stream_folder(
    dir: PathBuf,
    opts: WalkOpts,
    top: String,
    gzip: bool,
    permit: OwnedSemaphorePermit,
) -> impl Stream<Item = io::Result<Bytes>> + Send + 'static {
    let (tx, mut rx) = mpsc::channel::<Chunk>(CHANNEL_CHUNKS);
    let permit = Arc::new(permit);
    let worker_permit = permit.clone();
    tokio::task::spawn_blocking(move || {
        let _permit = worker_permit;
        run(&dir, &opts, &sanitize_component(&top), gzip, tx);
    });
    futures_util::stream::poll_fn(move |cx| {
        let _permit = &permit;
        rx.poll_recv(cx)
    })
}

/// Builds the whole archive and reports how it ended.
fn run(dir: &Path, opts: &WalkOpts, top: &str, gzip: bool, tx: mpsc::Sender<Chunk>) {
    let discard = Arc::new(AtomicBool::new(false));
    let out = ChannelWriter::new(tx.clone(), discard.clone());
    let result = if gzip {
        write_tar(
            GzEncoder::new(out, Compression::default()),
            dir,
            opts,
            top,
            &discard,
            || tx.is_closed(),
        )
        .and_then(GzEncoder::finish)
    } else {
        write_tar(out, dir, opts, top, &discard, || tx.is_closed())
    }
    .and_then(|mut out| out.flush());
    match result {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => {
            tracing::debug!("folder download stopped: the client went away");
        }
        Err(e) => {
            tracing::warn!("folder download failed: {e}");
            let _ = tx.blocking_send(Err(e));
        }
    }
}

/// Writes every entry into `w` and returns it after the end-of-archive blocks. On a failure
/// the output is switched to discard before the builder drops, because `Builder` (and any
/// `GzEncoder` inside `w`) write their trailers in `Drop`, and a failed stream must never end
/// with a valid trailer.
fn write_tar<W: Write>(
    w: W,
    dir: &Path,
    opts: &WalkOpts,
    top: &str,
    discard: &AtomicBool,
    cancelled: impl Fn() -> bool,
) -> io::Result<W> {
    let mut builder = Builder::new(w);
    if let Err(e) = append_all(&mut builder, dir, opts, top, cancelled) {
        discard.store(true, Ordering::Relaxed);
        return Err(e);
    }
    builder.into_inner()
}

fn append_all<W: Write>(
    builder: &mut Builder<W>,
    dir: &Path,
    opts: &WalkOpts,
    top: &str,
    cancelled: impl Fn() -> bool,
) -> io::Result<()> {
    let meta = fs::metadata(dir)?;
    let root = Item {
        rel: String::new(),
        path: dir.to_path_buf(),
        is_dir: true,
        mtime: meta.modified().ok(),
        mode: mode_of(&meta),
    };
    append_dir(builder, &format!("{top}/"), &root)?;
    walk(dir, opts, &cancelled, |item| {
        append_item(builder, top, &item, &cancelled)
    })
}

#[cfg(unix)]
fn mode_of(meta: &fs::Metadata) -> u32 {
    std::os::unix::fs::PermissionsExt::mode(&meta.permissions())
}

#[cfg(not(unix))]
fn mode_of(_: &fs::Metadata) -> u32 {
    0
}

fn append_item<W: Write>(
    builder: &mut Builder<W>,
    top: &str,
    item: &Item,
    cancelled: &dyn Fn() -> bool,
) -> io::Result<()> {
    if item.is_dir {
        return append_dir(builder, &format!("{top}/{}/", item.rel), item);
    }
    let file = match fs::File::open(&item.path) {
        Ok(f) => f,
        Err(e) => {
            tracing::debug!("skipping {} in a download: {e}", item.path.display());
            return Ok(());
        }
    };
    // The header states the size, so it comes from the open file and no other count is written.
    let size = match file.metadata() {
        Ok(m) if m.is_file() => m.len(),
        _ => {
            tracing::debug!("skipping {} in a download: not a file", item.path.display());
            return Ok(());
        }
    };
    let mut header = header_for(item, EntryType::Regular);
    header.set_size(size);
    let mut data = ExactReader::new(file, size, &item.path, cancelled);
    builder.append_data(&mut header, format!("{top}/{}", item.rel), &mut data)
}

fn append_dir<W: Write>(builder: &mut Builder<W>, name: &str, item: &Item) -> io::Result<()> {
    let mut header = header_for(item, EntryType::Directory);
    header.set_size(0);
    builder.append_data(&mut header, name, io::empty())
}

/// A GNU header with the entry's type, mode and mtime and no owner.
fn header_for(item: &Item, kind: EntryType) -> Header {
    let mtime = item
        .mtime
        .and_then(|t: SystemTime| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    let mut header = Header::new_gnu();
    header.set_entry_type(kind);
    // Drop setuid, setgid and sticky: the owner is forced to 0, so they would extract as root-owned.
    header.set_mode(item.unix_mode() & 0o777);
    header.set_mtime(mtime);
    header.set_uid(0);
    header.set_gid(0);
    header
}

/// Yields exactly `left` bytes of `inner`: it stops there if the source grew, and yields zeros
/// if the source ended early, so the data always matches the size in the tar header.
struct ExactReader<'a, R> {
    inner: R,
    left: u64,
    path: &'a Path,
    cancelled: &'a dyn Fn() -> bool,
    warned: bool,
}

impl<'a, R> ExactReader<'a, R> {
    fn new(inner: R, size: u64, path: &'a Path, cancelled: &'a dyn Fn() -> bool) -> Self {
        ExactReader {
            inner,
            left: size,
            path,
            cancelled,
            warned: false,
        }
    }
}

impl<R: Read> Read for ExactReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 || buf.is_empty() {
            return Ok(0);
        }
        if (self.cancelled)() {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let max = buf
            .len()
            .min(usize::try_from(self.left).unwrap_or(usize::MAX));
        let mut n = self.inner.read(&mut buf[..max])?;
        if n == 0 {
            if !self.warned {
                self.warned = true;
                tracing::warn!(
                    "{} shrank while it was archived; padding it with zeros",
                    self.path.display()
                );
            }
            buf[..max].fill(0);
            n = max;
        }
        self.left -= n as u64;
        Ok(n)
    }
}

/// An `io::Write` that sends what it is given down a channel in chunks of at most [`CHUNK`].
struct ChannelWriter {
    tx: mpsc::Sender<Chunk>,
    buf: Vec<u8>,
    /// Set on a failure: later writes vanish, so no trailer reaches the client.
    discard: Arc<AtomicBool>,
}

impl ChannelWriter {
    fn new(tx: mpsc::Sender<Chunk>, discard: Arc<AtomicBool>) -> Self {
        ChannelWriter {
            tx,
            buf: Vec::with_capacity(CHUNK),
            discard,
        }
    }

    fn send(&mut self) -> io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let chunk = std::mem::replace(&mut self.buf, Vec::with_capacity(CHUNK));
        self.tx
            .blocking_send(Ok(Bytes::from(chunk)))
            .map_err(|_| io::ErrorKind::BrokenPipe.into())
    }
}

impl Write for ChannelWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.discard.load(Ordering::Relaxed) {
            return Ok(data.len());
        }
        if self.tx.is_closed() {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let n = data.len().min(CHUNK - self.buf.len());
        self.buf.extend_from_slice(&data[..n]);
        if self.buf.len() == CHUNK {
            self.send()?;
        }
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.discard.load(Ordering::Relaxed) {
            return Ok(());
        }
        self.send()
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use futures_util::StreamExt;
    use tar::Archive;
    use tokio::sync::Semaphore;

    use super::*;
    use crate::names::NameFilter;

    fn opts(dir: &Path, names: NameFilter) -> WalkOpts {
        WalkOpts::unfiltered(dir.canonicalize().unwrap(), Arc::new(names), false)
    }

    fn dot_names(dotfiles: bool) -> NameFilter {
        NameFilter::new(dotfiles, &[]).unwrap()
    }

    async fn collect(dir: &Path, names: NameFilter, gzip: bool) -> Vec<u8> {
        let dir = dir.canonicalize().unwrap();
        let permit = Arc::new(Semaphore::new(1)).try_acquire_owned().unwrap();
        let stream = stream_folder(dir.clone(), opts(&dir, names), "top".into(), gzip, permit);
        let mut stream = std::pin::pin!(stream);
        let mut out = Vec::new();
        while let Some(chunk) = stream.next().await {
            out.extend_from_slice(&chunk.unwrap());
        }
        out
    }

    /// Entry names in archive order, with the type and bytes of each.
    fn entries(tar: &[u8]) -> Vec<(String, EntryType, Vec<u8>)> {
        let mut out = Vec::new();
        for e in Archive::new(tar).entries().unwrap() {
            let mut e = e.unwrap();
            let name = e.path().unwrap().to_string_lossy().into_owned();
            let kind = e.header().entry_type();
            let mut data = Vec::new();
            e.read_to_end(&mut data).unwrap();
            out.push((name, kind, data));
        }
        out
    }

    fn noise(len: usize) -> Vec<u8> {
        let mut x = 0x9e37_79b9_u32;
        (0..len)
            .map(|_| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (x >> 24) as u8
            })
            .collect()
    }

    fn fixture() -> (tempfile::TempDir, Vec<u8>) {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path();
        fs::write(p.join("a.txt"), "hello").unwrap();
        fs::create_dir(p.join("empty")).unwrap();
        fs::create_dir(p.join("sub")).unwrap();
        let big = noise(3 * 1024 * 1024 + 17);
        fs::write(p.join("sub/b.bin"), &big).unwrap();
        (tmp, big)
    }

    #[tokio::test]
    async fn tar_round_trips() {
        let (tmp, big) = fixture();
        let tar = collect(tmp.path(), dot_names(true), false).await;
        let got = entries(&tar);
        let names: Vec<_> = got.iter().map(|e| e.0.as_str()).collect();
        assert_eq!(
            names,
            [
                "top/",
                "top/a.txt",
                "top/empty/",
                "top/sub/",
                "top/sub/b.bin"
            ]
        );
        assert!(
            got.iter()
                .all(|e| matches!(e.1, EntryType::Directory | EntryType::Regular))
        );
        assert_eq!(got[1].2, b"hello");
        assert!(got[2].2.is_empty());
        assert!(got[4].2 == big, "the large file arrives intact");
    }

    #[tokio::test]
    async fn gzip_decodes_to_the_same_entries() {
        let (tmp, _) = fixture();
        let plain = collect(tmp.path(), dot_names(true), false).await;
        let gz = collect(tmp.path(), dot_names(true), true).await;
        assert_eq!(gz[..2], [0x1f, 0x8b]);
        let mut decoded = Vec::new();
        flate2::read::GzDecoder::new(&gz[..])
            .read_to_end(&mut decoded)
            .unwrap();
        assert_eq!(entries(&decoded), entries(&plain));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn keeps_modes_and_mtimes() {
        use std::collections::BTreeMap;
        use std::os::unix::fs::PermissionsExt;
        use std::time::Duration;

        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path();
        fs::write(p.join("f"), "x").unwrap();
        fs::write(p.join("run.sh"), "#!/bin/sh").unwrap();
        fs::create_dir(p.join("d")).unwrap();
        fs::write(p.join("suid"), "x").unwrap();
        fs::create_dir(p.join("sgid")).unwrap();
        let mode = |path: &str, m: u32| {
            fs::set_permissions(p.join(path), fs::Permissions::from_mode(m)).unwrap();
        };
        mode("f", 0o640);
        mode("run.sh", 0o755);
        mode("d", 0o750);
        mode("suid", 0o4755);
        mode("sgid", 0o2755);
        let when = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        fs::File::options()
            .write(true)
            .open(p.join("f"))
            .unwrap()
            .set_modified(when)
            .unwrap();

        let tar = collect(p, dot_names(true), false).await;
        let mut seen = BTreeMap::new();
        for e in Archive::new(&tar[..]).entries().unwrap() {
            let e = e.unwrap();
            let h = e.header();
            seen.insert(
                e.path().unwrap().to_string_lossy().into_owned(),
                (
                    h.mode().unwrap(),
                    h.mtime().unwrap(),
                    h.uid().unwrap(),
                    h.gid().unwrap(),
                ),
            );
        }
        assert_eq!(seen["top/f"], (0o640, 1_700_000_000, 0, 0));
        assert_eq!(seen["top/run.sh"].0, 0o755);
        assert_eq!(seen["top/d/"].0, 0o750);
        assert_eq!(seen["top/suid"].0, 0o755, "setuid is dropped");
        assert_eq!(seen["top/sgid/"].0, 0o755, "setgid is dropped");
        assert_eq!(seen["top/d/"].2, 0);
        assert_eq!(seen["top/"].3, 0);
    }

    #[tokio::test]
    async fn long_paths_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let (d1, d2) = ("d".repeat(100), "e".repeat(100));
        let name = "f".repeat(150);
        let nested = tmp.path().join(&d1).join(&d2);
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join(&name), "deep").unwrap();

        let tar = collect(tmp.path(), dot_names(true), false).await;
        let want = format!("top/{d1}/{d2}/{name}");
        assert!(want.len() > 255);
        let got = entries(&tar);
        let file = got.iter().find(|e| e.1 == EntryType::Regular).unwrap();
        assert_eq!(file.0, want);
        assert_eq!(file.2, b"deep");
    }

    #[tokio::test]
    async fn dotfiles_follow_the_option() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join(".hidden"), "h").unwrap();
        fs::write(tmp.path().join("shown"), "s").unwrap();
        let names = |tar: &[u8]| -> Vec<String> { entries(tar).into_iter().map(|e| e.0).collect() };

        let without = collect(tmp.path(), dot_names(false), false).await;
        assert_eq!(names(&without), ["top/", "top/shown"]);
        let with = collect(tmp.path(), dot_names(true), false).await;
        assert_eq!(names(&with), ["top/", "top/.hidden", "top/shown"]);
    }

    #[tokio::test]
    async fn hidden_names_are_left_out_at_any_depth() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("node_modules/pkg")).unwrap();
        fs::write(tmp.path().join("node_modules/pkg/a.txt"), "x").unwrap();
        fs::create_dir(tmp.path().join("sub")).unwrap();
        fs::write(tmp.path().join("sub/b.LOG"), "x").unwrap();
        fs::write(tmp.path().join("sub/b.txt"), "x").unwrap();
        fs::write(tmp.path().join("a.log"), "x").unwrap();
        let hide = ["*.log".parse().unwrap(), "node_modules".parse().unwrap()];
        let names = NameFilter::new(true, &hide).unwrap();

        let tar = collect(tmp.path(), names, false).await;
        let got: Vec<String> = entries(&tar).into_iter().map(|e| e.0).collect();
        assert_eq!(got, ["top/", "top/sub/", "top/sub/b.txt"]);
    }

    #[test]
    fn exact_reader_pads_and_cuts() {
        let path = Path::new("x");
        let mut out = Vec::new();
        ExactReader::new(io::Cursor::new(b"abc".to_vec()), 6, path, &|| false)
            .read_to_end(&mut out)
            .unwrap();
        assert_eq!(out, b"abc\0\0\0");

        out.clear();
        ExactReader::new(io::Cursor::new(b"abcdef".to_vec()), 4, path, &|| false)
            .read_to_end(&mut out)
            .unwrap();
        assert_eq!(out, b"abcd");
    }

    #[test]
    fn channel_writer_chunks_and_detects_a_gone_receiver() {
        let (tx, mut rx) = mpsc::channel::<Chunk>(CHANNEL_CHUNKS);
        let mut w = ChannelWriter::new(tx, Arc::new(AtomicBool::new(false)));
        let total = 200 * 1024 + 5;
        w.write_all(&vec![7u8; total]).unwrap();
        w.flush().unwrap();
        drop(w);
        let mut got = 0;
        while let Some(chunk) = rx.blocking_recv() {
            let chunk = chunk.unwrap();
            assert!(chunk.len() <= CHUNK);
            got += chunk.len();
        }
        assert_eq!(got, total);

        let (tx, rx) = mpsc::channel::<Chunk>(CHANNEL_CHUNKS);
        let mut w = ChannelWriter::new(tx, Arc::new(AtomicBool::new(false)));
        drop(rx);
        let err = w.write_all(&[1]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
    }

    #[tokio::test]
    async fn a_failed_walk_ends_with_one_error_and_no_data() {
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().canonicalize().unwrap().join("gone");
        let stream = stream_folder(
            missing.clone(),
            opts(tmp.path(), dot_names(true)),
            "top".into(),
            false,
            Arc::new(Semaphore::new(1)).try_acquire_owned().unwrap(),
        );
        let items: Vec<_> = stream.collect().await;
        assert_eq!(items.len(), 1, "exactly one item");
        assert_eq!(
            items[0].as_ref().unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }

    #[tokio::test]
    async fn tar_worker_holds_its_stream_slot_until_disconnect() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        fs::File::create(dir.join("large"))
            .unwrap()
            .set_len((CHUNK * (CHANNEL_CHUNKS + 2)) as u64)
            .unwrap();

        let slots = Arc::new(Semaphore::new(1));
        let permit = slots.clone().try_acquire_owned().unwrap();
        let stream = stream_folder(
            dir.clone(),
            opts(&dir, dot_names(true)),
            "top".into(),
            false,
            permit,
        );
        let mut stream = Box::pin(stream);
        assert!(stream.next().await.unwrap().is_ok());
        assert!(slots.clone().try_acquire_owned().is_err());
        drop(stream);

        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(5), slots.acquire())
                .await
                .unwrap()
                .is_ok()
        );
    }

    #[test]
    fn channel_writer_discards_once_told_to() {
        let (tx, mut rx) = mpsc::channel::<Chunk>(CHANNEL_CHUNKS);
        let discard = Arc::new(AtomicBool::new(false));
        let mut w = ChannelWriter::new(tx, discard.clone());
        discard.store(true, Ordering::Relaxed);
        w.write_all(&vec![1u8; 2 * CHUNK]).unwrap();
        w.flush().unwrap();
        drop(w);
        assert!(rx.blocking_recv().is_none(), "nothing was sent");
    }
}
