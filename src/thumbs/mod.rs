//! Image and video thumbnails with an on-disk cache.
//!
//! Thumbnails live at `<cache_dir>/thumbs/<key>.<jpg|png>`, where the key is the xxh3 of the
//! source's canonical path, length, mtime and the requested size. Writes go through a temp
//! file and a rename, concurrent requests for one key share a lock, and decodes and ffmpeg
//! runs are bounded by semaphores.

use std::io::{BufReader, Cursor};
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
use crate::media::FFMPEG_INPUT_GUARD;
use crate::safe_path::Resolved;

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
    locks: DashMap<String, Arc<Mutex<()>>>,
    failed: StdMutex<LruCache<String, Instant>>,
    decode: Arc<Semaphore>,
    ffmpeg: Semaphore,
    generated: AtomicU64,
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
        let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
        Thumbs {
            enabled: config.thumbs,
            dir: config.cache_dir.join("thumbs"),
            locks: DashMap::new(),
            failed: StdMutex::new(LruCache::new(FAILED_KEYS)),
            decode: Arc::new(Semaphore::new((cpus / 2).max(1))),
            ffmpeg: Semaphore::new(FFMPEG_CONCURRENCY),
            generated: AtomicU64::new(0),
        }
    }

    /// False with `--no-thumbs`.
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Shares the video subprocess budget with metadata requests.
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

    /// The cache key for `src` at `size`, or `None` when `src` can't have a thumbnail
    /// (a folder, or a kind serv doesn't thumbnail).
    pub fn key_for(&self, src: &Resolved, size: u32, ffmpeg: Option<&Path>) -> Option<String> {
        source_kind(src, ffmpeg.is_some())?;
        Some(cache_key(src, size))
    }

    /// Returns the cached thumbnail for `src`, generating it first on a miss.
    /// `None` means there is no thumbnail: unsupported kind, corrupt or oversized input, or a
    /// failed ffmpeg run. Failures are logged as warnings.
    pub async fn get(
        &self,
        src: &Resolved,
        size: u32,
        ffmpeg: Option<&Path>,
        ffprobe: Option<&Path>,
    ) -> Option<Thumb> {
        if !self.enabled || !SIZES.contains(&size) {
            return None;
        }
        let source = source_kind(src, ffmpeg.is_some())?;
        let key = cache_key(src, size);
        if let Some(hit) = self.lookup(&key).await {
            return Some(hit);
        }
        if self.recently_failed(&key) {
            return None;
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
        if let Some(hit) = self.lookup(&key).await {
            return Some(hit);
        }
        if self.recently_failed(&key) {
            return None;
        }
        let result = self
            .generate(src, size, source, &key, ffmpeg, ffprobe)
            .await;
        if result.is_none() {
            self.failed.lock().unwrap().put(key.clone(), Instant::now());
        }
        result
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

    async fn generate(
        &self,
        src: &Resolved,
        size: u32,
        source: Source,
        key: &str,
        ffmpeg: Option<&Path>,
        ffprobe: Option<&Path>,
    ) -> Option<Thumb> {
        let shown = src.rel.clone();
        self.generated.fetch_add(1, Ordering::Relaxed);
        let (bytes, ext) = match source {
            Source::Image => {
                let permit = Arc::clone(&self.decode).acquire_owned().await.ok()?;
                let path = src.fs_path.clone();
                let len = src.meta.len();
                match tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    image_thumb(&path, len, size)
                })
                .await
                {
                    Ok(Ok(out)) => out,
                    Ok(Err(e)) => {
                        tracing::warn!("no thumbnail for {shown}: {e}");
                        return None;
                    }
                    Err(e) => {
                        tracing::warn!("thumbnail task for {shown} failed: {e}");
                        return None;
                    }
                }
            }
            Source::Video => {
                let ffmpeg = ffmpeg?;
                let _permit = self.ffmpeg_permit().await?;
                match video_thumb(ffmpeg, ffprobe, &src.fs_path, size).await {
                    Ok(bytes) => (bytes, Ext::Jpg),
                    Err(e) => {
                        tracing::warn!("no video thumbnail for {shown}: {e}");
                        return None;
                    }
                }
            }
        };
        match self.store(key, ext, bytes).await {
            Ok(path) => Some(Thumb {
                path,
                key: key.to_string(),
                mime: ext.mime(),
            }),
            Err(e) => {
                tracing::warn!("could not cache the thumbnail for {shown}: {e}");
                None
            }
        }
    }

    /// Writes `bytes` to a temp file in the cache folder, then renames it into place.
    async fn store(&self, key: &str, ext: Ext, bytes: Vec<u8>) -> std::io::Result<PathBuf> {
        tokio::fs::create_dir_all(&self.dir).await?;
        let path = self.dir.join(format!("{key}.{}", ext.as_str()));
        let tmp = self.dir.join(format!(
            ".{key}.{}.{:016x}.tmp",
            ext.as_str(),
            rand::random::<u64>()
        ));
        if let Err(e) = tokio::fs::write(&tmp, &bytes).await {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(e);
        }
        if let Err(e) = tokio::fs::rename(&tmp, &path).await {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(e);
        }
        Ok(path)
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
        _ if classify(name, false) == Kind::Video && have_ffmpeg => Some(Source::Video),
        _ => None,
    }
}

/// xxh3 over the canonical path, length, mtime and size, as 16 hex digits.
fn cache_key(src: &Resolved, size: u32) -> String {
    let mtime = src
        .meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    let mut buf = Vec::with_capacity(src.fs_path.as_os_str().len() + 32);
    buf.extend_from_slice(src.fs_path.as_os_str().as_encoded_bytes());
    buf.push(0);
    buf.extend_from_slice(&src.meta.len().to_le_bytes());
    buf.extend_from_slice(&mtime.to_le_bytes());
    buf.extend_from_slice(&size.to_le_bytes());
    format!("{:016x}", xxhash_rust::xxh3::xxh3_64(&buf))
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

/// Decodes, orients, shrinks and encodes one image. Blocking.
fn image_thumb(path: &Path, len: u64, size: u32) -> Result<(Vec<u8>, Ext), ThumbError> {
    if len > MAX_SOURCE_BYTES {
        return Err(ThumbError::TooLarge(len));
    }
    let file = std::fs::File::open(path)?;
    let mut reader = ImageReader::new(BufReader::new(file));
    if let Ok(format) = ImageFormat::from_path(path) {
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
    if let Some(orientation) = exif_orientation(path) {
        img.apply_orientation(orientation);
    }
    if img.width() > size || img.height() > size {
        img = img.thumbnail(size, size);
    }
    encode(&img)
}

/// The EXIF orientation of `path`, read with kamadak-exif. `None` when absent or unreadable.
fn exif_orientation(path: &Path) -> Option<image::metadata::Orientation> {
    let file = std::fs::File::open(path).ok()?;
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
    path: &Path,
    size: u32,
) -> Result<Vec<u8>, ThumbError> {
    let seek = match ffprobe {
        Some(probe) => probe_duration(probe, path)
            .await
            .map_or(1.0, |secs| secs * 0.1),
        None => 1.0,
    };
    let mut cmd = tokio::process::Command::new(ffmpeg);
    cmd.args(["-nostdin", "-v", "error", "-ss"])
        .arg(format!("{seek:.3}"))
        .args(FFMPEG_INPUT_GUARD)
        .arg("-i")
        .arg(path)
        .args(["-frames:v", "1", "-vf"])
        .arg(format!("scale={size}:-2"))
        .args(["-f", "image2", "-c:v", "mjpeg", "pipe:1"]);
    let out = run_with_timeout(cmd, FFMPEG_TIMEOUT).await?;
    if !out.status.success() {
        let preview = String::from_utf8_lossy(&out.stderr[..out.stderr.len().min(MAX_LOG_STDERR)]);
        let preview = &preview[..preview.floor_char_boundary(MAX_LOG_STDERR)];
        return Err(ThumbError::Ffmpeg(format!(
            "ffmpeg exited with {}: {}",
            out.status,
            preview.trim()
        )));
    }
    if !out.stdout.starts_with(&[0xFF, 0xD8]) {
        return Err(ThumbError::Ffmpeg("ffmpeg produced no frame".into()));
    }
    Ok(out.stdout)
}

/// The container duration in seconds, from ffprobe.
async fn probe_duration(ffprobe: &Path, path: &Path) -> Option<f64> {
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
    .arg(path);
    let out = run_with_timeout(cmd, FFPROBE_TIMEOUT).await.ok()?;
    let secs: f64 = String::from_utf8_lossy(&out.stdout).trim().parse().ok()?;
    (out.status.success() && secs.is_finite() && secs > 0.0).then_some(secs)
}

/// Runs `cmd` with bounded output and kills it on timeout or excess stdout.
async fn run_with_timeout(
    mut cmd: tokio::process::Command,
    limit: Duration,
) -> Result<std::process::Output, ThumbError> {
    cmd.stdin(Stdio::null())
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

    fn corrupt_image() -> (tempfile::TempDir, Thumbs, Resolved) {
        let root = tempfile::tempdir().unwrap();
        let mut config = Config::for_root(root.path());
        config.cache_dir = root.path().join("cache");
        std::fs::write(root.path().join("bad.png"), b"not a PNG").unwrap();
        let src = resolve(
            &Root::new(root.path()).unwrap(),
            "/bad.png",
            &ResolveOpts {
                names: Default::default(),
                follow_external_symlinks: false,
            },
        )
        .unwrap();
        (root, Thumbs::new(&config), src)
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
        let mut request = Box::pin(thumbs.get(&src, 128, None, None));
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                assert!(futures_util::poll!(&mut request).is_pending());
                if thumbs.generated() == 1 {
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
            assert!(thumbs.get(&src, 128, None, None).await.is_none());
        }
        assert_eq!(thumbs.generated(), 1);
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
        let (started, ready) = tokio::sync::oneshot::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let worker = runtime.spawn_blocking(move || {
            started.send(()).unwrap();
            let _ = wait.recv();
        });
        ready.await.unwrap();

        let available = thumbs.decode.available_permits();
        let key = cache_key(&src, 128);
        let remaining = {
            let _entered = runtime.enter();
            let mut request = Box::pin(thumbs.generate(&src, 128, Source::Image, &key, None, None));
            assert!(futures_util::poll!(&mut request).is_pending());
            assert_eq!(thumbs.decode.available_permits(), available - 1);
            drop(request);
            thumbs.decode.available_permits()
        };
        release.send(()).unwrap();
        worker.await.unwrap();
        runtime.shutdown_background();
        assert_eq!(remaining, available - 1);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn thumbnail_command_rejects_stdout_over_budget() {
        let mut cmd = tokio::process::Command::new("head");
        cmd.args(["-c", "16777217", "/dev/zero"]);
        assert!(run_with_timeout(cmd, Duration::from_secs(5)).await.is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn thumbnail_command_caps_stderr_without_losing_stdout() {
        let mut cmd = tokio::process::Command::new("sh");
        cmd.args(["-c", "head -c 65537 /dev/zero >&2 && printf frame"]);
        let output = run_with_timeout(cmd, Duration::from_secs(5)).await.unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"frame");
        assert_eq!(output.stderr.len(), 64 * 1024);
    }
}
