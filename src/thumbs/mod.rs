//! Image, video and audio cover art thumbnails with an on-disk cache.
//!
//! Thumbnails live at `<cache_dir>/thumbs/<key>.<jpg|png>`, where the key is the xxh3 of the
//! source's canonical path, length, mtime and the requested size. The source is opened to make
//! a [`ThumbSource`], which keeps what the key needs and no handle, so requests that queue hold
//! no descriptors. A miss opens it again once it has its turn, and the key, the decode and
//! ffmpeg all come from that file. Writes go through a temp file and a rename, concurrent
//! requests for one key share a lock, and decodes and ffmpeg runs are bounded by semaphores.

use std::fs::{self, File};
use std::io::{self, BufReader, Cursor, Seek, SeekFrom};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

use dashmap::DashMap;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use lru::LruCache;
use tokio::io::AsyncReadExt;
use tokio::sync::{Mutex, Semaphore, SemaphorePermit};

use crate::config::Config;
use crate::kind::{Kind, classify};
use crate::media::{FFMPEG_AUDIO_INPUT_GUARD, FFMPEG_INPUT_GUARD, ToolInput};
use crate::opened::Opened;
use crate::safe_path::Resolved;

mod cache;
pub(crate) use cache::location as cache_location;

/// The thumbnail edge lengths a client may ask for.
pub const SIZES: [u32; 3] = [128, 256, 512];

/// Largest decoded image, in pixels.
const MAX_PIXELS: u64 = 100_000_000;
/// Longest allowed edge of a source image, in pixels.
const MAX_IMAGE_EDGE: u32 = 32_768;
/// Decoder allocation budget, including the decoded pixel buffer.
const MAX_ALLOC: u64 = 512 * 1024 * 1024;
/// Largest source image file.
const MAX_SOURCE_BYTES: u64 = 200 * 1024 * 1024;
/// On-disk thumbnail size that triggers eviction.
const MAX_CACHE_BYTES: u64 = 512 * 1024 * 1024;
const JPEG_QUALITY: u8 = 80;
const FFMPEG_TIMEOUT: Duration = Duration::from_secs(10);
const FFPROBE_TIMEOUT: Duration = Duration::from_secs(5);
const FFMPEG_CONCURRENCY: usize = 2;
/// Maximum number of thumbnail failures retained per instance.
const FAILED_KEYS: NonZeroUsize = NonZeroUsize::new(4_096).unwrap();
/// How long a failed cache key is suppressed before allowing a retry.
const FAILURE_TTL: Duration = Duration::from_secs(10 * 60);

/// Maximum accepted stdout from a thumbnail subprocess.
const MAX_TOOL_STDOUT: u64 = 16 * 1024 * 1024;
/// Maximum stderr retained from a thumbnail subprocess.
const MAX_TOOL_STDERR: u64 = 64 * 1024;
/// Maximum bytes of subprocess stderr included in a warning.
const MAX_LOG_STDERR: usize = 1024;

/// A cached thumbnail ready to send.
#[derive(Debug, Clone)]
pub struct Thumb {
    pub path: PathBuf,
    /// The cache key, also used as the ETag.
    pub key: String,
    pub mime: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Image,
    Video,
    Audio,
}

/// A file a thumbnail is made from, as it was when it was opened. It holds no handle: a
/// request may wait long for its turn, and the file is opened again when that comes.
#[derive(Debug)]
pub struct ThumbSource {
    kind: Source,
    /// The canonical path it was opened at.
    path: PathBuf,
    /// The requested path, for log lines.
    rel: String,
    len: u64,
    mtime_nanos: u128,
}

impl ThumbSource {
    /// This request with the length and time of the file that `meta` describes.
    fn stamped(mut self, meta: &fs::Metadata) -> ThumbSource {
        self.len = meta.len();
        self.mtime_nanos = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        self
    }

    /// The cache key at `size`, also the ETag: xxh3 over the canonical path, length, mtime and
    /// size, as 16 hex digits.
    pub fn key(&self, size: u32) -> String {
        let mut buf = Vec::with_capacity(self.path.as_os_str().len() + 32);
        buf.extend_from_slice(self.path.as_os_str().as_encoded_bytes());
        buf.push(0);
        buf.extend_from_slice(&self.len.to_le_bytes());
        buf.extend_from_slice(&self.mtime_nanos.to_le_bytes());
        buf.extend_from_slice(&size.to_le_bytes());
        format!("{:016x}", xxhash_rust::xxh3::xxh3_64(&buf))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ext {
    Jpg,
    Png,
}

impl Ext {
    fn as_str(self) -> &'static str {
        match self {
            Ext::Jpg => "jpg",
            Ext::Png => "png",
        }
    }

    fn mime(self) -> &'static str {
        match self {
            Ext::Jpg => "image/jpeg",
            Ext::Png => "image/png",
        }
    }
}

#[derive(Debug)]
pub struct Thumbs {
    enabled: bool,
    dir: PathBuf,
    max_cache_bytes: u64,
    cache_usage: Arc<StdMutex<CacheUsage>>,
    locks: DashMap<String, Arc<Mutex<()>>>,
    failed: StdMutex<LruCache<String, Instant>>,
    decode: Arc<Semaphore>,
    ffmpeg: Semaphore,
    generated: AtomicU64,
    /// How many misses have started to wait for their turn.
    #[cfg(test)]
    queued: AtomicU64,
}

#[derive(Debug, Default)]
struct CacheUsage {
    bytes: Option<u64>,
    scan_scheduled: bool,
}

struct KeyLockCleanup<'a> {
    locks: &'a DashMap<String, Arc<Mutex<()>>>,
    key: &'a str,
}

impl Drop for KeyLockCleanup<'_> {
    fn drop(&mut self) {
        // The request's own handle has already dropped. Keep the same mutex
        // while any holder or waiter still has a handle.
        self.locks
            .remove_if(self.key, |_, lock| Arc::strong_count(lock) == 1);
    }
}

impl Thumbs {
    pub fn new(config: &Config) -> Thumbs {
        Self::with_cache_base(config, cache_location(&config.cache_dir))
    }

    pub(crate) fn with_cache_base(config: &Config, base: io::Result<PathBuf>) -> Thumbs {
        let (enabled, base) = match base {
            Ok(base) => (config.thumbs, base),
            Err(error) => {
                if config.thumbs {
                    tracing::warn!(path = %config.cache_dir.display(), %error, "cannot locate thumbnail cache, disabling thumbnails");
                }
                (false, config.cache_dir.clone())
            }
        };
        let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
        Thumbs {
            enabled,
            // Resolve the configured base only. Eviction refuses a symlink at `thumbs`.
            dir: base.join("thumbs"),
            max_cache_bytes: MAX_CACHE_BYTES,
            cache_usage: Arc::default(),
            locks: DashMap::new(),
            failed: StdMutex::new(LruCache::new(FAILED_KEYS)),
            decode: Arc::new(Semaphore::new((cpus / 2).max(1))),
            ffmpeg: Semaphore::new(FFMPEG_CONCURRENCY),
            generated: AtomicU64::new(0),
            #[cfg(test)]
            queued: AtomicU64::new(0),
        }
    }

    /// False with `--no-thumbs`.
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Shares the ffmpeg subprocess budget with metadata requests.
    pub(crate) async fn ffmpeg_permit(&self) -> Option<SemaphorePermit<'_>> {
        self.ffmpeg.acquire().await.ok()
    }

    /// The folder thumbnails are cached in.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// How many thumbnails this instance has generated (cache misses that ran a decode or
    /// ffmpeg). For diagnostics and tests.
    pub fn generated(&self) -> u64 {
        self.generated.load(Ordering::Relaxed)
    }

    /// Opens `src` for a thumbnail. `None` when it can't have one (a folder, a kind serv
    /// doesn't thumbnail, video or audio without ffmpeg) or it can't be opened as the file
    /// that was checked.
    pub async fn source(&self, src: &Resolved, ffmpeg: Option<&Path>) -> Option<ThumbSource> {
        let kind = source_kind(src, ffmpeg.is_some())?;
        let opened = match crate::opened::file_async(src.fs_path.clone()).await {
            Ok(opened) => opened,
            Err(e) => {
                tracing::debug!("no thumbnail for {}: {e}", src.rel);
                return None;
            }
        };
        // The open shows the file can be read, and gives the key. The handle is dropped here.
        let source = ThumbSource {
            kind,
            path: src.fs_path.clone(),
            rel: src.rel.clone(),
            len: 0,
            mtime_nanos: 0,
        };
        Some(source.stamped(&opened.meta))
    }

    /// Returns the cached thumbnail for `src`, generating it first on a miss. A miss opens
    /// the file again when its turn comes; if it has changed by then, the thumbnail is that of
    /// the new file, under the new key, which [`Thumb::key`] holds.
    /// `None` means there is no thumbnail: unsupported size, corrupt or oversized input, an
    /// audio file without cover art, or a failed ffmpeg run. Failures are logged as warnings;
    /// missing cover art is normal and only logged at debug level.
    pub async fn get(
        &self,
        src: ThumbSource,
        size: u32,
        ffmpeg: Option<&Path>,
        ffprobe: Option<&Path>,
    ) -> Option<Thumb> {
        if !self.enabled || !SIZES.contains(&size) {
            return None;
        }
        let key = src.key(size);
        if let Some(known) = self.known(&key).await {
            return known;
        }

        // Declare cleanup first so the guard and lock handle drop before it.
        let _cleanup = KeyLockCleanup {
            locks: &self.locks,
            key: &key,
        };
        let lock = self
            .locks
            .entry(key.clone())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone();
        let _guard = lock.lock().await;
        // Another request may have finished this key while we waited.
        if let Some(known) = self.known(&key).await {
            return known;
        }
        self.generate(src, size, &key, ffmpeg, ffprobe).await
    }

    /// What is already settled for `key`: its cached thumbnail, or `Some(None)` after a
    /// recent failure.
    async fn known(&self, key: &str) -> Option<Option<Thumb>> {
        if let Some(hit) = self.lookup(key).await {
            return Some(Some(hit));
        }
        self.recently_failed(key).then_some(None)
    }

    fn remember_failure(&self, key: String) {
        self.failed.lock().unwrap().put(key, Instant::now());
    }

    fn recently_failed(&self, key: &str) -> bool {
        let mut failed = self.failed.lock().unwrap();
        if failed.get(key).is_some_and(|at| at.elapsed() < FAILURE_TTL) {
            return true;
        }
        failed.pop(key);
        false
    }

    async fn lookup(&self, key: &str) -> Option<Thumb> {
        for ext in [Ext::Jpg, Ext::Png] {
            let path = self.dir.join(format!("{key}.{}", ext.as_str()));
            if tokio::fs::metadata(&path)
                .await
                .is_ok_and(|m| m.is_file() && m.len() > 0)
            {
                return Some(Thumb {
                    path,
                    key: key.to_string(),
                    mime: ext.mime(),
                });
            }
        }
        None
    }

    /// Makes the thumbnail when this request's turn comes. The source is opened again then,
    /// and everything comes from that handle: when it is no longer the file `queued_key` was
    /// made from, the result is returned and remembered under the key of the file that was
    /// read. A file that can't be opened any more is not remembered as a failure.
    async fn generate(
        &self,
        src: ThumbSource,
        size: u32,
        queued_key: &str,
        ffmpeg: Option<&Path>,
        ffprobe: Option<&Path>,
    ) -> Option<Thumb> {
        #[cfg(test)]
        self.queued.fetch_add(1, Ordering::Relaxed);
        let (key, shown, made) = match src.kind {
            Source::Image => {
                let permit = Arc::clone(&self.decode).acquire_owned().await.ok()?;
                let path = src.path.clone();
                // The permit goes with the open, so a dropped request keeps it until then.
                let (opened, permit) =
                    tokio::task::spawn_blocking(move || (crate::opened::file(&path), permit))
                        .await
                        .ok()?;
                let (src, file) = reopened(src, opened)?;
                let key = src.key(size);
                if key != queued_key
                    && let Some(known) = self.known(&key).await
                {
                    return known;
                }
                self.generated.fetch_add(1, Ordering::Relaxed);
                let ThumbSource { path, rel, len, .. } = src;
                let made = match tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    image_thumb(file, &path, len, size)
                })
                .await
                {
                    Ok(Ok(out)) => Some(out),
                    Ok(Err(e)) => {
                        tracing::warn!("no thumbnail for {rel}: {e}");
                        None
                    }
                    Err(e) => {
                        tracing::warn!("thumbnail task for {rel} failed: {e}");
                        None
                    }
                };
                (key, rel, made)
            }
            Source::Video | Source::Audio => {
                let ffmpeg = ffmpeg?;
                let _permit = self.ffmpeg_permit().await?;
                let opened = crate::opened::file_async(src.path.clone()).await;
                let (src, file) = reopened(src, opened)?;
                let key = src.key(size);
                if key != queued_key
                    && let Some(known) = self.known(&key).await
                {
                    return known;
                }
                self.generated.fetch_add(1, Ordering::Relaxed);
                let ThumbSource {
                    kind, path, rel, ..
                } = src;
                let input = ToolInput::new(file, path);
                let made = if kind == Source::Video {
                    match video_thumb(ffmpeg, ffprobe, &input, size).await {
                        Ok(bytes) => Some((bytes, Ext::Jpg)),
                        Err(e) => {
                            tracing::warn!("no video thumbnail for {rel}: {e}");
                            None
                        }
                    }
                } else {
                    match cover_thumb(ffmpeg, &input, size, FFMPEG_TIMEOUT).await {
                        Ok(bytes) => bytes.map(|bytes| (bytes, Ext::Jpg)),
                        Err(e) => {
                            tracing::warn!("no cover thumbnail for {rel}: {e}");
                            None
                        }
                    }
                };
                (key, rel, made)
            }
        };
        let Some((bytes, ext)) = made else {
            self.remember_failure(key);
            return None;
        };
        match self.store(&key, ext, bytes).await {
            Ok(path) => Some(Thumb {
                path,
                key,
                mime: ext.mime(),
            }),
            Err(e) => {
                tracing::warn!("could not cache the thumbnail for {shown}: {e}");
                self.remember_failure(key);
                None
            }
        }
    }

    /// Writes `bytes` to a temp file in the cache folder, then renames it into place.
    async fn store(&self, key: &str, ext: Ext, bytes: Vec<u8>) -> io::Result<PathBuf> {
        let dir = self.dir.clone();
        let path = dir.join(format!("{key}.{}", ext.as_str()));
        let tmp = dir.join(format!(
            ".{key}.{}.{:016x}.tmp",
            ext.as_str(),
            rand::random::<u64>()
        ));
        let usage = Arc::clone(&self.cache_usage);
        let cap = self.max_cache_bytes;
        tokio::task::spawn_blocking(move || {
            fs::create_dir_all(&dir)?;
            if let Err(err) = fs::write(&tmp, &bytes) {
                let _ = fs::remove_file(&tmp);
                return Err(err);
            }

            // Keep renames and accounting in step with the worker's directory scan.
            let mut state = usage.lock().unwrap();
            let replaced = fs::symlink_metadata(&path)
                .ok()
                .filter(fs::Metadata::is_file)
                .map_or(0, |metadata| metadata.len());
            if let Err(err) = fs::rename(&tmp, &path) {
                let _ = fs::remove_file(&tmp);
                return Err(err);
            }
            if let Some(total) = &mut state.bytes {
                *total = total.saturating_sub(replaced).saturating_add(bytes.len() as u64);
            }
            if !state.scan_scheduled && state.bytes.is_none_or(|total| total > cap) {
                state.scan_scheduled = true;
                let usage = Arc::clone(&usage);
                tokio::task::spawn_blocking(move || {
                    let mut state = usage.lock().unwrap();
                    state.bytes = match cache::prune(&dir, cap) {
                        Ok(total) => Some(total),
                        Err(err) => {
                            tracing::warn!(path = %dir.display(), "could not scan thumbnail cache: {err}");
                            None
                        }
                    };
                    state.scan_scheduled = false;
                });
            }
            Ok(path)
        })
        .await?
    }
}

/// `src` with the stamp of the file as just opened again, and that file. `None` when it can no
/// longer be opened as the file that was checked.
fn reopened(src: ThumbSource, opened: io::Result<Opened>) -> Option<(ThumbSource, File)> {
    match opened {
        Ok(opened) => Some((src.stamped(&opened.meta), opened.file)),
        Err(e) => {
            tracing::debug!("no thumbnail for {}: {e}", src.rel);
            None
        }
    }
}

/// Which pipeline makes `src`'s thumbnail, if any.
fn source_kind(src: &Resolved, have_ffmpeg: bool) -> Option<Source> {
    if src.is_dir() {
        return None;
    }
    let name = src.fs_path.file_name()?.to_str()?;
    let lower = name.to_ascii_lowercase();
    let ext = lower.rsplit_once('.').map(|(_, e)| e)?;
    match ext {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tif" | "tiff" | "ico" => {
            Some(Source::Image)
        }
        _ if have_ffmpeg => match classify(name, false) {
            Kind::Video => Some(Source::Video),
            Kind::Audio => Some(Source::Audio),
            _ => None,
        },
        _ => None,
    }
}

#[derive(Debug, thiserror::Error)]
enum ThumbError {
    #[error("source is {0} bytes, over the 200 MB limit")]
    TooLarge(u64),
    #[error("image is {0}x{1}, over the 100 MP limit")]
    TooManyPixels(u32, u32),
    #[error("{0}")]
    Image(#[from] image::ImageError),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Ffmpeg(String),
}

fn image_limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_EDGE);
    limits.max_image_height = Some(MAX_IMAGE_EDGE);
    limits.max_alloc = Some(MAX_ALLOC);
    limits
}

/// Decodes, orients, shrinks and encodes one opened image. `name` picks the format, by its
/// extension. Blocking.
fn image_thumb(file: File, name: &Path, len: u64, size: u32) -> Result<(Vec<u8>, Ext), ThumbError> {
    if len > MAX_SOURCE_BYTES {
        return Err(ThumbError::TooLarge(len));
    }
    let mut reader = ImageReader::new(BufReader::new(&file));
    if let Ok(format) = ImageFormat::from_path(name) {
        reader.set_format(format);
    }
    let mut reader = reader.with_guessed_format()?;
    let mut limits = image_limits();
    reader.limits(limits.clone());
    // For a GIF this decodes the first frame only.
    let mut decoder = reader.into_decoder()?;
    let (w, h) = decoder.dimensions();
    if u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err(ThumbError::TooManyPixels(w, h));
    }
    // into_decoder leaves the output buffer unaccounted for. Reserve it as
    // ImageReader::decode does, then give the decoder the remaining budget.
    limits.reserve(decoder.total_bytes())?;
    decoder.set_limits(limits)?;
    let mut img = DynamicImage::from_decoder(decoder)?;
    if let Some(orientation) = exif_orientation(&file) {
        img.apply_orientation(orientation);
    }
    if img.width() > size || img.height() > size {
        img = img.thumbnail(size, size);
    }
    encode(&img)
}

/// The EXIF orientation of `file`, read from its start with kamadak-exif. `None` when absent
/// or unreadable.
fn exif_orientation(mut file: &File) -> Option<image::metadata::Orientation> {
    file.seek(SeekFrom::Start(0)).ok()?;
    let exif = exif::Reader::new()
        .read_from_container(&mut BufReader::new(file))
        .ok()?;
    let field = exif.get_field(exif::Tag::Orientation, exif::In::PRIMARY)?;
    let value = u8::try_from(field.value.get_uint(0)?).ok()?;
    image::metadata::Orientation::from_exif(value)
}

/// JPEG at quality 80 for opaque images, PNG when any pixel is translucent.
fn encode(img: &DynamicImage) -> Result<(Vec<u8>, Ext), ThumbError> {
    let mut out = Vec::new();
    if has_translucency(img) {
        img.to_rgba8()
            .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)?;
        Ok((out, Ext::Png))
    } else {
        let rgb = img.to_rgb8();
        let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY);
        rgb.write_with_encoder(encoder)?;
        Ok((out, Ext::Jpg))
    }
}

fn has_translucency(img: &DynamicImage) -> bool {
    if !img.color().has_alpha() {
        return false;
    }
    match img {
        DynamicImage::ImageRgba8(b) => b.pixels().any(|p| p.0[3] < u8::MAX),
        DynamicImage::ImageLumaA8(b) => b.pixels().any(|p| p.0[1] < u8::MAX),
        DynamicImage::ImageRgba16(b) => b.pixels().any(|p| p.0[3] < u16::MAX),
        DynamicImage::ImageLumaA16(b) => b.pixels().any(|p| p.0[1] < u16::MAX),
        DynamicImage::ImageRgba32F(b) => b.pixels().any(|p| p.0[3] < 1.0),
        _ => img.to_rgba8().pixels().any(|p| p.0[3] < u8::MAX),
    }
}

/// Grabs one frame with ffmpeg as a JPEG `size` pixels wide.
async fn video_thumb(
    ffmpeg: &Path,
    ffprobe: Option<&Path>,
    input: &ToolInput,
    size: u32,
) -> Result<Vec<u8>, ThumbError> {
    let seek = match ffprobe {
        Some(probe) => probe_duration(probe, input)
            .await
            .map_or(1.0, |secs| secs * 0.1),
        None => 1.0,
    };
    let mut cmd = tokio::process::Command::new(ffmpeg);
    cmd.args(["-nostdin", "-v", "error", "-ss"])
        .arg(format!("{seek:.3}"))
        .args(FFMPEG_INPUT_GUARD)
        .arg("-i")
        .arg(input.arg())
        .args(["-frames:v", "1", "-vf"])
        .arg(format!("scale={size}:-2"))
        .args(["-f", "image2", "-c:v", "mjpeg", "pipe:1"]);
    let out = run_with_timeout(cmd, input.stdin()?, FFMPEG_TIMEOUT).await?;
    if !out.status.success() {
        return Err(ThumbError::Ffmpeg(format!(
            "ffmpeg exited with {}: {}",
            out.status,
            stderr_preview(&out.stderr)
        )));
    }
    if !out.stdout.starts_with(&[0xFF, 0xD8]) {
        return Err(ThumbError::Ffmpeg("ffmpeg produced no frame".into()));
    }
    Ok(out.stdout)
}

/// Extracts an audio file's embedded cover art with ffmpeg as a JPEG that fits inside
/// `size` x `size`: the picture tagged as the front cover, else the first one. `None` when
/// ffmpeg exits with an error for both, which is what a file without a picture does; its exit
/// code and message differ by version, so neither is inspected. When that happens to a file
/// whose format ffmpeg may have taken wrongly ([`hidden_format`]), both are tried once more
/// with the format named. All the runs share `limit`.
async fn cover_thumb(
    ffmpeg: &Path,
    input: &ToolInput,
    size: u32,
    limit: Duration,
) -> Result<Option<Vec<u8>>, ThumbError> {
    let started = Instant::now();
    let mut out = cover_runs(ffmpeg, input, size, None, limit).await?;
    if !out.status.success()
        && let Some(format) = hidden_format(input)
    {
        let left = limit.saturating_sub(started.elapsed());
        out = cover_runs(ffmpeg, input, size, Some(format), left).await?;
    }
    if !out.status.success() {
        tracing::debug!(
            path = %input.path().display(),
            "no cover art: ffmpeg exited with {}: {}",
            out.status,
            stderr_preview(&out.stderr)
        );
        return Ok(None);
    }
    if !out.stdout.starts_with(&[0xFF, 0xD8]) {
        return Err(ThumbError::Ffmpeg("ffmpeg produced no cover".into()));
    }
    Ok(Some(out.stdout))
}

/// The front cover run and, when it fails, the first picture run, both within `limit`.
async fn cover_runs(
    ffmpeg: &Path,
    input: &ToolInput,
    size: u32,
    format: Option<&str>,
    limit: Duration,
) -> Result<std::process::Output, ThumbError> {
    let started = Instant::now();
    let front = cover_command(ffmpeg, input, size, "v:m:comment:Cover (front)", format);
    let out = run_with_timeout(front, input.stdin()?, limit).await?;
    if out.status.success() {
        return Ok(out);
    }
    // No picture is tagged as the front cover, or that one can't be decoded.
    let first = cover_command(ffmpeg, input, size, "v:0", format);
    let left = limit.saturating_sub(started.elapsed());
    run_with_timeout(first, input.stdin()?, left).await
}

/// The format to name for `input` when ffmpeg, which can't see the file's extension in
/// `/dev/stdin`, may have guessed it wrongly: AAC and FLAC behind an ID3 tag too big to look
/// past are taken for MP3. It is not named up front, because a file under the wrong extension
/// is read right by its content.
fn hidden_format(input: &ToolInput) -> Option<&'static str> {
    let extension = input.path().extension()?.to_str()?;
    let format = ["aac", "flac"]
        .into_iter()
        .find(|format| extension.eq_ignore_ascii_case(format))?;
    // Elsewhere the tool gets the path, extension and all.
    (cfg!(unix) && input.starts_with_id3()).then_some(format)
}

/// The ffmpeg run that scales one picture of an audio file, picked by the stream specifier
/// `stream`, reading it as `format` when one is given. A filtergraph input takes only the first
/// stream that matches; `-map` would take every picture with the same tag and fail on the
/// second.
fn cover_command(
    ffmpeg: &Path,
    input: &ToolInput,
    size: u32,
    stream: &str,
    format: Option<&str>,
) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(ffmpeg);
    cmd.args(["-nostdin", "-v", "error"])
        .args(FFMPEG_AUDIO_INPUT_GUARD)
        .arg("-max_pixels")
        .arg(MAX_PIXELS.to_string());
    if let Some(format) = format {
        cmd.args(["-f", format]);
    }
    cmd.arg("-i")
        .arg(input.arg())
        .arg("-filter_complex")
        // Fit inside the square, keeping the aspect ratio and never upscaling.
        .arg(format!(
            "[0:{stream}]scale=w='min({size},iw)':h='min({size},ih)':force_original_aspect_ratio=decrease[cover]"
        ))
        .args(["-map", "[cover]", "-frames:v", "1"])
        .args(["-f", "image2", "-c:v", "mjpeg", "pipe:1"]);
    cmd
}

/// The start of a subprocess's stderr, short enough for a log line.
fn stderr_preview(stderr: &[u8]) -> String {
    let preview = String::from_utf8_lossy(&stderr[..stderr.len().min(MAX_LOG_STDERR)]);
    preview[..preview.floor_char_boundary(MAX_LOG_STDERR)]
        .trim()
        .to_string()
}

/// The container duration in seconds, from ffprobe.
async fn probe_duration(ffprobe: &Path, input: &ToolInput) -> Option<f64> {
    let mut cmd = tokio::process::Command::new(ffprobe);
    cmd.args([
        "-v",
        "error",
        "-show_entries",
        "format=duration",
        "-of",
        "default=noprint_wrappers=1:nokey=1",
    ])
    .args(FFMPEG_INPUT_GUARD)
    .arg(input.arg());
    let out = run_with_timeout(cmd, input.stdin().ok()?, FFPROBE_TIMEOUT)
        .await
        .ok()?;
    let secs: f64 = String::from_utf8_lossy(&out.stdout).trim().parse().ok()?;
    (out.status.success() && secs.is_finite() && secs > 0.0).then_some(secs)
}

/// Runs `cmd` on `stdin` with bounded output and kills it on timeout or excess stdout.
async fn run_with_timeout(
    mut cmd: tokio::process::Command,
    stdin: Stdio,
    limit: Duration,
) -> Result<std::process::Output, ThumbError> {
    cmd.stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd.spawn()?;
    let mut stdout = child.stdout.take().expect("piped stdout");
    let mut stderr = child.stderr.take().expect("piped stderr");
    let work = async {
        let read_out = async {
            let mut out = Vec::new();
            (&mut stdout)
                .take(MAX_TOOL_STDOUT)
                .read_to_end(&mut out)
                .await?;
            if stdout.read(&mut [0]).await? != 0 {
                return Err(ThumbError::Ffmpeg(
                    "subprocess stdout exceeded the limit".into(),
                ));
            }
            Ok(out)
        };
        let read_err = async {
            let mut err = Vec::new();
            (&mut stderr)
                .take(MAX_TOOL_STDERR)
                .read_to_end(&mut err)
                .await?;
            // Keep draining so diagnostics can't block writes to stdout or exit.
            tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await?;
            Ok::<_, ThumbError>(err)
        };
        let wait = async { Ok::<_, ThumbError>(child.wait().await?) };
        let (stdout, stderr, status) = tokio::try_join!(read_out, read_err, wait)?;
        Ok(std::process::Output {
            status,
            stdout,
            stderr,
        })
    };
    match tokio::time::timeout(limit, work).await {
        Ok(out) => out,
        Err(_) => {
            let _ = child.start_kill();
            Err(ThumbError::Ffmpeg(format!(
                "timed out after {}s and was killed",
                limit.as_secs()
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::safe_path::{ResolveOpts, Root, resolve};

    #[tokio::test]
    async fn cache_prunes_oldest_thumbnails_after_first_write() {
        let root = tempfile::tempdir().unwrap();
        let mut config = Config::for_root(root.path());
        std::fs::create_dir(root.path().join("anchor")).unwrap();
        config.cache_dir = root.path().join("anchor").join("..").join("cache");
        let mut thumbs = Thumbs::new(&config);
        thumbs.max_cache_bytes = 100;
        let dir = thumbs.dir();
        let cache = root.path().canonicalize().unwrap().join("cache");
        assert_eq!(dir.as_os_str(), cache.join("thumbs").as_os_str());
        assert!(!cache.exists());
        std::fs::create_dir_all(dir).unwrap();

        let oldest = dir.join("0000000000000003.jpg");
        let older = dir.join("0000000000000002.png");
        let recent = dir.join("0000000000000001.jpg");
        for (index, path) in [&oldest, &older, &recent].into_iter().enumerate() {
            let file = std::fs::File::create(path).unwrap();
            file.set_len(36).unwrap();
            file.set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000_000 + 10 * index as u64))
                .unwrap();
        }
        let foreign = dir.join("notes.jpg");
        let foreign_bytes = [7; 150];
        std::fs::write(&foreign, foreign_bytes).unwrap();
        let nested = dir.join("0000000000000004.jpg");
        std::fs::create_dir(&nested).unwrap();
        let nested_file = nested.join("0000000000000000.jpg");
        std::fs::write(&nested_file, b"keep").unwrap();
        #[cfg(unix)]
        let link = {
            let link = dir.join("0000000000000005.jpg");
            std::os::unix::fs::symlink(&foreign, &link).unwrap();
            link
        };
        assert!(oldest.is_file());

        let newest = thumbs
            .store("0000000000000000", Ext::Png, vec![1; 10])
            .await
            .unwrap();
        let pruned = tokio::time::timeout(Duration::from_secs(5), async {
            while older.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        assert!(pruned.is_ok(), "the cache was not pruned to 80 bytes");
        assert!(!oldest.exists());
        assert!(recent.is_file());

        let later = thumbs
            .store("0000000000000006", Ext::Jpg, vec![2; 35])
            .await
            .unwrap();
        let latest = thumbs
            .store("0000000000000007", Ext::Jpg, vec![3; 25])
            .await
            .unwrap();
        let pruned = tokio::time::timeout(Duration::from_secs(5), async {
            while recent.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        assert!(pruned.is_ok(), "later writes did not trigger another prune");
        assert!(newest.is_file() && later.is_file() && latest.is_file());
        assert_eq!(std::fs::read(&foreign).unwrap(), foreign_bytes);
        assert_eq!(std::fs::read(&nested_file).unwrap(), b"keep");
        #[cfg(unix)]
        assert_eq!(std::fs::read_link(link).unwrap(), foreign);
    }

    #[tokio::test]
    async fn a_single_file_share_normalizes_its_cache_before_eviction() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("photo.png");
        std::fs::write(&file, b"fixture").unwrap();
        let mut config = Config::for_root(&file);
        let unnormalized = root.path().join("cache");
        #[cfg(unix)]
        {
            // Express the temp path relative to the current directory without changing it
            // for other tests.
            let cwd = std::env::current_dir().unwrap();
            let to_root: PathBuf = cwd.components().skip(1).map(|_| "..").collect();
            config.cache_dir = to_root.join(unnormalized.strip_prefix("/").unwrap());
            assert!(config.cache_dir.is_relative());
        }
        #[cfg(not(unix))]
        {
            config.cache_dir = unnormalized;
        }
        let mut state = crate::state::AppState::new(config, None).unwrap();
        assert!(state.roots.file().is_some());
        let expected = root.path().canonicalize().unwrap().join("cache");
        assert_eq!(state.config.cache_dir.as_os_str(), expected.as_os_str());
        let thumbs = Arc::get_mut(&mut state.thumbs).unwrap();
        thumbs.max_cache_bytes = 0;
        let path = thumbs
            .store("0000000000000000", Ext::Png, vec![1])
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while path.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("single-file cache evicts the thumbnail");
    }

    fn corrupt_image() -> (tempfile::TempDir, Thumbs, Resolved) {
        source_file("bad.png", b"not a PNG")
    }

    /// A root holding one file called `name`, with the thumbnail cache inside it.
    fn source_file(name: &str, bytes: &[u8]) -> (tempfile::TempDir, Thumbs, Resolved) {
        let root = tempfile::tempdir().unwrap();
        let mut config = Config::for_root(root.path());
        config.cache_dir = root.path().join("cache");
        std::fs::write(root.path().join(name), bytes).unwrap();
        let src = resolve(
            &Root::new(root.path()).unwrap(),
            &format!("/{name}"),
            &ResolveOpts {
                names: Default::default(),
                follow_external_symlinks: false,
            },
        )
        .unwrap();
        (root, Thumbs::new(&config), src)
    }

    /// Opens `src` and asks for its thumbnail, as the route does.
    async fn thumb(
        thumbs: &Thumbs,
        src: &Resolved,
        size: u32,
        ffmpeg: Option<&Path>,
    ) -> Option<Thumb> {
        let source = thumbs.source(src, ffmpeg).await?;
        thumbs.get(source, size, ffmpeg, None).await
    }

    fn input(src: &Resolved) -> ToolInput {
        ToolInput::new(File::open(&src.fs_path).unwrap(), src.fs_path.clone())
    }

    /// The cache key of `path` with the metadata `meta`, written out apart from the code under
    /// test: thumbnails cached on disk by earlier versions must stay valid.
    fn expected_key(path: &Path, meta: &fs::Metadata, size: u32) -> String {
        let mtime = meta.modified().unwrap().duration_since(UNIX_EPOCH).unwrap();
        let mut buf = path.as_os_str().as_encoded_bytes().to_vec();
        buf.push(0);
        buf.extend_from_slice(&meta.len().to_le_bytes());
        buf.extend_from_slice(&mtime.as_nanos().to_le_bytes());
        buf.extend_from_slice(&size.to_le_bytes());
        format!("{:016x}", xxhash_rust::xxh3::xxh3_64(&buf))
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        image::RgbImage::new(width, height)
            .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .unwrap();
        out
    }

    #[tokio::test]
    async fn cancelled_request_removes_key_lock() {
        let (_root, thumbs, src) = corrupt_image();
        let permits = thumbs.decode.available_permits();
        let _permits = thumbs
            .decode
            .acquire_many(u32::try_from(permits).unwrap())
            .await
            .unwrap();
        let source = thumbs.source(&src, None).await.unwrap();
        let mut request = Box::pin(thumbs.get(source, 128, None, None));
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                assert!(futures_util::poll!(&mut request).is_pending());
                if thumbs.queued.load(Ordering::Relaxed) == 1 {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(thumbs.locks.len(), 1);
        drop(request);
        assert!(thumbs.locks.is_empty());
    }

    #[tokio::test]
    async fn failed_thumbnail_key_is_cached() {
        let (_root, thumbs, src) = corrupt_image();
        for _ in 0..2 {
            assert!(thumb(&thumbs, &src, 128, None).await.is_none());
        }
        assert_eq!(thumbs.generated(), 1);
    }

    #[tokio::test]
    async fn audio_needs_ffmpeg() {
        let (_root, thumbs, src) = source_file("song.mp3", b"ID3");
        assert_eq!(source_kind(&src, true), Some(Source::Audio));
        assert_eq!(source_kind(&src, false), None);
        assert!(thumbs.source(&src, None).await.is_none());
        assert_eq!(thumbs.generated(), 0);
    }

    /// An executable shell script standing in for ffmpeg.
    #[cfg(unix)]
    fn fake_ffmpeg(dir: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;

        let path = dir.join("ffmpeg");
        // `cp` writes the script. A test that forks while this process had it open for writing
        // would make running it fail with "text file busy".
        let text = dir.join("ffmpeg.sh");
        std::fs::write(&text, format!("#!/bin/sh\n{body}\n")).unwrap();
        let copied = std::process::Command::new("cp")
            .args([&text, &path])
            .status()
            .unwrap();
        assert!(copied.success());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    /// How many times a fake ffmpeg that appends a line to `ffmpeg.runs` has run.
    #[cfg(unix)]
    fn runs(dir: &Path) -> usize {
        std::fs::read_to_string(dir.join("ffmpeg.runs")).map_or(0, |runs| runs.lines().count())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn audio_without_cover_is_remembered() {
        let (root, thumbs, src) = source_file("song.mp3", b"ID3");
        let ffmpeg = fake_ffmpeg(root.path(), "echo run >> \"$0.runs\"\nexit 1");
        for _ in 0..2 {
            assert!(thumb(&thumbs, &src, 128, Some(&ffmpeg)).await.is_none());
        }
        assert_eq!(thumbs.generated(), 1);
        // The front cover and then the first picture, and neither again.
        assert_eq!(runs(root.path()), 2);
        assert!(!thumbs.dir().exists(), "nothing was cached on disk");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn audio_cover_is_cached_and_guarded() {
        let (root, thumbs, src) = source_file("song.mp3", b"ID3");
        let ffmpeg = fake_ffmpeg(
            root.path(),
            r#"printf '%s\n' "$@" >> "$0.args"
printf '\377\330\377\331'"#,
        );
        let first = thumb(&thumbs, &src, 256, Some(&ffmpeg)).await.unwrap();
        assert_eq!(first.mime, "image/jpeg");
        let second = thumb(&thumbs, &src, 256, Some(&ffmpeg)).await.unwrap();
        assert_eq!(second.key, first.key);
        assert_eq!(second.mime, "image/jpeg");
        assert_eq!(thumbs.generated(), 1);

        let recorded = std::fs::read_to_string(root.path().join("ffmpeg.args")).unwrap();
        let args: Vec<&str> = recorded.lines().collect();
        let at = |flag: &str, value: &str| {
            args.windows(2)
                .position(|pair| pair == [flag, value])
                .unwrap_or_else(|| panic!("no {flag} {value} in {args:?}"))
        };
        let formats = at("-format_whitelist", "mp3,mov,flac,ogg,wav,aac,matroska");
        let pixels = at("-max_pixels", "100000000");
        let input = at("-i", "/dev/stdin");
        let graph = at(
            "-filter_complex",
            "[0:v:m:comment:Cover (front)]scale=w='min(256,iw)':h='min(256,ih)':force_original_aspect_ratio=decrease[cover]",
        );
        assert!(
            formats < pixels && pixels < input && input < graph,
            "{args:?}"
        );
        at("-protocol_whitelist", "file");
        at("-map", "[cover]");
        let inputs = args.iter().filter(|arg| **arg == "-i").count();
        assert_eq!(inputs, 1, "one run when there is a front cover");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn audio_cover_falls_back_to_the_first_picture() {
        let (root, thumbs, src) = source_file("song.mp3", b"ID3");
        let ffmpeg = fake_ffmpeg(
            root.path(),
            r#"echo "$*" >> "$0.args"
case "$*" in *"Cover (front)"*) exit 1 ;; esac
printf '\377\330\377\331'"#,
        );
        assert!(thumb(&thumbs, &src, 128, Some(&ffmpeg)).await.is_some());
        assert_eq!(thumbs.generated(), 1);

        let recorded = std::fs::read_to_string(root.path().join("ffmpeg.args")).unwrap();
        let [front, first] = recorded.lines().collect::<Vec<_>>()[..] else {
            panic!("expected two runs: {recorded}");
        };
        // The same guard, pixel cap and output options; only the picture differs.
        assert_eq!(
            front.replace("[0:v:m:comment:Cover (front)]", "[0:v:0]"),
            first
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_format_is_named_only_after_a_failed_run_that_could_need_it() {
        // Fails unless it is told the format.
        let script = r#"echo "$*" >> "$0.args"
case "$*" in *"-f flac -i"*|*"-f aac -i"*) printf '\377\330\377\331' ;; *) exit 1 ;; esac"#;
        for (name, bytes, format) in [
            ("song.flac", &b"ID3 and more"[..], Some("flac")),
            ("song.AAC", b"ID3 and more", Some("aac")),
            ("song.flac", b"fLaC and more", None),
            ("song.mp3", b"ID3 and more", None),
        ] {
            let (root, _thumbs, src) = source_file(name, bytes);
            let ffmpeg = fake_ffmpeg(root.path(), script);
            let out = cover_thumb(&ffmpeg, &input(&src), 128, Duration::from_secs(20))
                .await
                .unwrap();
            assert_eq!(out.is_some(), format.is_some(), "{name}");
            let recorded = std::fs::read_to_string(root.path().join("ffmpeg.args")).unwrap();
            let runs: Vec<&str> = recorded.lines().collect();
            // Both pictures as they are first, then, only if it can help, the front cover
            // with the format named.
            assert_eq!(runs.len(), if format.is_some() { 3 } else { 2 }, "{name}");
            assert!(!runs[0].contains("-f flac") && !runs[0].contains("-f aac"));
            if let Some(format) = format {
                assert!(runs[2].contains(&format!("-f {format} -i /dev/stdin")));
                assert!(runs[2].contains("-format_whitelist"), "{}", runs[2]);
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn ffmpeg_reads_the_opened_file_from_its_start_on_every_run() {
        let bytes = b"ID3\x04\0\xff\xfb and the rest of the song";
        let (root, thumbs, src) = source_file("song.mp3", bytes);
        // The front cover run reads the whole input, then fails.
        let ffmpeg = fake_ffmpeg(
            root.path(),
            r#"cat >> "$0.stdin"
case "$*" in *"Cover (front)"*) exit 1 ;; esac
printf '\377\330\377\331'"#,
        );
        assert!(thumb(&thumbs, &src, 128, Some(&ffmpeg)).await.is_some());
        let read = std::fs::read(root.path().join("ffmpeg.stdin")).unwrap();
        assert_eq!(read, bytes.repeat(2));
    }

    #[tokio::test]
    async fn key_of_an_unchanged_file_keeps_its_formula() {
        let (_root, thumbs, src) = corrupt_image();
        let source = thumbs.source(&src, None).await.unwrap();
        let meta = std::fs::metadata(&src.fs_path).unwrap();
        for size in SIZES {
            assert_eq!(source.key(size), expected_key(&src.fs_path, &meta, size));
        }
    }

    #[tokio::test]
    async fn a_file_replaced_after_the_check_is_cached_under_its_own_key() {
        let (root, thumbs, src) = source_file("pic.png", &png(300, 200));
        let replacement = root.path().join("replacement.png");
        std::fs::write(&replacement, png(40, 30)).unwrap();
        File::options()
            .write(true)
            .open(&replacement)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000_000))
            .unwrap();
        std::fs::rename(&replacement, &src.fs_path).unwrap();

        let made = thumb(&thumbs, &src, 128, None).await.unwrap();
        let now = std::fs::metadata(&src.fs_path).unwrap();
        assert_eq!(made.key, expected_key(&src.fs_path, &now, 128));
        assert_ne!(made.key, expected_key(&src.fs_path, &src.meta, 128));
        assert_eq!(image::image_dimensions(&made.path).unwrap(), (40, 30));
        assert_eq!(std::fs::read_dir(thumbs.dir()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_folder_swapped_after_the_check_gives_no_thumbnail() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        for folder in ["served/a", "outside"] {
            std::fs::create_dir_all(base.join(folder)).unwrap();
            std::fs::write(base.join(folder).join("pic.png"), png(8, 8)).unwrap();
        }
        let mut config = Config::for_root(base.join("served"));
        config.cache_dir = base.join("cache");
        let thumbs = Thumbs::new(&config);
        let root = Root::new(base.join("served")).unwrap();
        let src = resolve(&root, "/a/pic.png", &ResolveOpts::default()).unwrap();
        let (folder, outside) = (base.join("served/a"), base.join("outside"));
        crate::opened::hook::before_open(&src.fs_path, move || {
            std::fs::rename(&folder, folder.with_extension("aside")).unwrap();
            std::os::unix::fs::symlink(outside, &folder).unwrap();
        });

        assert!(thumbs.source(&src, None).await.is_none());
        // The swap did happen: by name, the checked path now leads outside.
        assert!(
            std::fs::symlink_metadata(base.join("served/a"))
                .unwrap()
                .is_symlink()
        );
        assert_eq!(thumbs.generated(), 0);
        assert!(!thumbs.dir().exists(), "nothing was cached on disk");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn audio_cover_runs_share_one_time_limit() {
        let (root, _thumbs, src) = source_file("song.mp3", b"ID3");
        // Each run fits the limit on its own, both together don't.
        let ffmpeg = fake_ffmpeg(
            root.path(),
            r#"echo run >> "$0.runs"
sleep 2
case "$*" in *"Cover (front)"*) exit 1 ;; esac
printf '\377\330\377\331'"#,
        );
        let out = cover_thumb(&ffmpeg, &input(&src), 128, Duration::from_secs(3)).await;
        assert!(matches!(out, Err(ThumbError::Ffmpeg(_))), "{out:?}");
        assert_eq!(runs(root.path()), 2);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn audio_cover_timeout_does_not_start_the_second_run() {
        let (root, _thumbs, src) = source_file("song.mp3", b"ID3");
        let ffmpeg = fake_ffmpeg(root.path(), "echo run >> \"$0.runs\"\nexec sleep 30");
        let out = cover_thumb(&ffmpeg, &input(&src), 128, Duration::from_secs(2)).await;
        assert!(matches!(out, Err(ThumbError::Ffmpeg(_))), "{out:?}");
        assert_eq!(runs(root.path()), 1);
    }

    /// Runs `request` until it has joined the wait for a permit, which the test holds.
    async fn until_queued<F: Future>(thumbs: &Thumbs, request: &mut std::pin::Pin<Box<F>>) {
        tokio::time::timeout(Duration::from_secs(10), async {
            while thumbs.queued.load(Ordering::Relaxed) == 0 {
                assert!(futures_util::poll!(request.as_mut()).is_pending());
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the request never queued");
    }

    /// Puts another file, with another time, where `path` is.
    fn replace(path: &Path, bytes: &[u8]) {
        let replacement = path.with_extension("new");
        std::fs::write(&replacement, bytes).unwrap();
        File::options()
            .write(true)
            .open(&replacement)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000_000))
            .unwrap();
        std::fs::rename(replacement, path).unwrap();
    }

    /// Notes when `path` is next opened.
    fn watch_opens(path: &Path) -> Arc<std::sync::atomic::AtomicBool> {
        let opened = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = Arc::clone(&opened);
        crate::opened::hook::before_open(path, move || flag.store(true, Ordering::SeqCst));
        opened
    }

    #[tokio::test]
    async fn a_queued_request_holds_no_handle_and_reads_the_file_as_it_is_then() {
        let (_root, thumbs, src) = source_file("pic.png", &png(300, 200));
        let permits = u32::try_from(thumbs.decode.available_permits()).unwrap();
        let held = thumbs.decode.acquire_many(permits).await.unwrap();
        let source = thumbs.source(&src, None).await.unwrap();
        let queued_key = source.key(128);
        let mut request = Box::pin(thumbs.get(source, 128, None, None));
        until_queued(&thumbs, &mut request).await;
        #[cfg(target_os = "linux")]
        assert_eq!(crate::opened::hook::open_handles(&src.fs_path), 0);

        replace(&src.fs_path, &png(40, 30));
        let opened = watch_opens(&src.fs_path);
        assert!(!opened.load(Ordering::SeqCst));
        drop(held);
        let made = request.await.unwrap();
        assert!(opened.load(Ordering::SeqCst), "not opened again");

        // The bytes, the ETag and the cache entry are all the new file's.
        let now = std::fs::metadata(&src.fs_path).unwrap();
        assert_eq!(made.key, expected_key(&src.fs_path, &now, 128));
        assert_ne!(made.key, queued_key);
        assert_eq!(image::image_dimensions(&made.path).unwrap(), (40, 30));
        let cached: Vec<_> = std::fs::read_dir(thumbs.dir())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(cached, [made.path]);
    }

    #[tokio::test]
    async fn a_failure_of_a_file_changed_while_queued_is_its_own() {
        let (_root, thumbs, src) = source_file("pic.png", &png(300, 200));
        let permits = u32::try_from(thumbs.decode.available_permits()).unwrap();
        let held = thumbs.decode.acquire_many(permits).await.unwrap();
        let source = thumbs.source(&src, None).await.unwrap();
        let queued_key = source.key(128);
        let mut request = Box::pin(thumbs.get(source, 128, None, None));
        until_queued(&thumbs, &mut request).await;

        replace(&src.fs_path, b"not a PNG");
        drop(held);
        assert!(request.await.is_none());
        let now = std::fs::metadata(&src.fs_path).unwrap();
        assert!(thumbs.recently_failed(&expected_key(&src.fs_path, &now, 128)));
        assert!(!thumbs.recently_failed(&queued_key));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_queued_ffmpeg_run_reads_the_file_as_it_is_then() {
        let (root, thumbs, src) = source_file("song.mp3", b"ID3 the first song");
        let ffmpeg = fake_ffmpeg(
            root.path(),
            "cat >> \"$0.stdin\"\nprintf '\\377\\330\\377\\331'",
        );
        let held = thumbs.ffmpeg.acquire_many(2).await.unwrap();
        let source = thumbs.source(&src, Some(&ffmpeg)).await.unwrap();
        let queued_key = source.key(128);
        let mut request = Box::pin(thumbs.get(source, 128, Some(&ffmpeg), None));
        until_queued(&thumbs, &mut request).await;
        #[cfg(target_os = "linux")]
        assert_eq!(crate::opened::hook::open_handles(&src.fs_path), 0);

        replace(&src.fs_path, b"ID3 another, longer song");
        drop(held);
        let made = request.await.unwrap();
        let now = std::fs::metadata(&src.fs_path).unwrap();
        assert_eq!(made.key, expected_key(&src.fs_path, &now, 128));
        assert_ne!(made.key, queued_key);
        let read = std::fs::read(root.path().join("ffmpeg.stdin")).unwrap();
        assert_eq!(read, b"ID3 another, longer song");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_file_swapped_for_a_link_while_queued_gives_no_thumbnail() {
        let (root, thumbs, src) = source_file("pic.png", &png(8, 8));
        let permits = u32::try_from(thumbs.decode.available_permits()).unwrap();
        let held = thumbs.decode.acquire_many(permits).await.unwrap();
        let source = thumbs.source(&src, None).await.unwrap();
        let key = source.key(128);
        let mut request = Box::pin(thumbs.get(source, 128, None, None));
        until_queued(&thumbs, &mut request).await;

        let other = root.path().join("other.png");
        std::fs::write(&other, png(9, 9)).unwrap();
        std::fs::remove_file(&src.fs_path).unwrap();
        std::os::unix::fs::symlink(other, &src.fs_path).unwrap();
        drop(held);
        assert!(request.await.is_none());
        assert_eq!(thumbs.generated(), 0);
        assert!(!thumbs.dir().exists(), "nothing was cached on disk");
        // It may be back to normal at the next request.
        assert!(!thumbs.recently_failed(&key));
    }

    #[test]
    fn oversized_dimensions_are_refused_by_decoder_limits() {
        let limits = image_limits();
        assert!(limits.check_dimensions(60_000, 1).is_err());
        assert!(limits.check_dimensions(1, 60_000).is_err());
    }

    #[tokio::test]
    async fn cancelled_decode_retains_permit_while_blocking_task_is_pending() {
        let (_root, thumbs, src) = corrupt_image();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        let available = thumbs.decode.available_permits();
        let source = thumbs.source(&src, None).await.unwrap();
        let key = source.key(128);
        // While the source is opened again, on the only blocking thread, queue a task that
        // holds that thread. The decode then waits behind it.
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let blocking = runtime.handle().clone();
        crate::opened::hook::before_open(&src.fs_path, move || {
            blocking.spawn_blocking(move || {
                let _ = wait.recv();
            });
        });
        let remaining = {
            let mut request = Box::pin(thumbs.generate(source, 128, &key, None, None));
            tokio::time::timeout(Duration::from_secs(10), async {
                while thumbs.generated() == 0 {
                    let _entered = runtime.enter();
                    assert!(futures_util::poll!(&mut request).is_pending());
                    drop(_entered);
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            })
            .await
            .expect("the decode never started");
            assert_eq!(thumbs.decode.available_permits(), available - 1);
            drop(request);
            thumbs.decode.available_permits()
        };
        release.send(()).unwrap();
        runtime.shutdown_background();
        assert_eq!(remaining, available - 1);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn thumbnail_command_rejects_stdout_over_budget() {
        let mut cmd = tokio::process::Command::new("head");
        cmd.args(["-c", "16777217", "/dev/zero"]);
        let run = run_with_timeout(cmd, Stdio::null(), Duration::from_secs(5)).await;
        assert!(run.is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn thumbnail_command_caps_stderr_without_losing_stdout() {
        let mut cmd = tokio::process::Command::new("sh");
        cmd.args(["-c", "head -c 65537 /dev/zero >&2 && printf frame"]);
        let output = run_with_timeout(cmd, Stdio::null(), Duration::from_secs(5))
            .await
            .unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"frame");
        assert_eq!(output.stderr.len(), 64 * 1024);
    }
}
