mod common;

use std::io::Cursor;
use std::path::Path;
use std::time::{Duration, SystemTime};

use common::{TestServer, spawn};
use image::{DynamicImage, ImageFormat, Rgb, RgbImage, Rgba, RgbaImage};
use reqwest::StatusCode;

fn rgb(w: u32, h: u32) -> DynamicImage {
    DynamicImage::ImageRgb8(RgbImage::from_fn(w, h, |x, y| {
        Rgb([(x % 256) as u8, (y % 256) as u8, 128])
    }))
}

fn encoded(img: &DynamicImage, format: ImageFormat) -> Vec<u8> {
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), format)
        .expect("encode test image");
    out
}

/// Inserts an EXIF APP1 segment with the given orientation right after the JPEG SOI marker.
fn with_exif_orientation(jpeg: &[u8], orientation: u16) -> Vec<u8> {
    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"MM\0\x2a\0\0\0\x08"); // big-endian TIFF, IFD at offset 8
    tiff.extend_from_slice(&1u16.to_be_bytes()); // one entry
    tiff.extend_from_slice(&0x0112u16.to_be_bytes()); // Orientation
    tiff.extend_from_slice(&3u16.to_be_bytes()); // SHORT
    tiff.extend_from_slice(&1u32.to_be_bytes()); // count
    tiff.extend_from_slice(&orientation.to_be_bytes());
    tiff.extend_from_slice(&[0, 0]); // value padding
    tiff.extend_from_slice(&0u32.to_be_bytes()); // no next IFD
    let mut payload = b"Exif\0\0".to_vec();
    payload.extend_from_slice(&tiff);
    let seg_len = (payload.len() + 2) as u16;
    let mut out = vec![0xFF, 0xD8, 0xFF, 0xE1];
    out.extend_from_slice(&seg_len.to_be_bytes());
    out.extend_from_slice(&payload);
    out.extend_from_slice(&jpeg[2..]);
    out
}

async fn thumb(s: &TestServer, path: &str, size: u32) -> reqwest::Response {
    s.get(&format!("/__serv/thumb?path={path}&size={size}"))
        .await
}

/// Fetches a thumbnail that must exist and decodes it.
async fn fetch(s: &TestServer, path: &str, size: u32) -> (String, DynamicImage, String) {
    let res = thumb(s, path, size).await;
    assert_eq!(res.status(), StatusCode::OK, "thumb for {path}");
    assert_eq!(
        res.headers()["cache-control"].to_str().unwrap(),
        "private, max-age=86400"
    );
    let ctype = res.headers()["content-type"].to_str().unwrap().to_string();
    let etag = res.headers()["etag"].to_str().unwrap().to_string();
    let bytes = res.bytes().await.unwrap();
    let img = image::load_from_memory(&bytes).expect("thumbnail decodes");
    (ctype, img, etag)
}

/// Finished thumbnails in the cache, ignoring temp files.
fn cached(cache: &Path) -> Vec<std::path::PathBuf> {
    let dir = cache.join("thumbs");
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    rd.filter_map(|e| e.ok().map(|e| e.path())).collect()
}

async fn assert_404(s: &TestServer, path: &str, size: u32) {
    let res = thumb(s, path, size).await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND, "{path}");
    let body: serde_json::Value = res.json().await.unwrap();
    assert_eq!(body["error"], "not_found");
}

#[tokio::test]
async fn png_jpeg_gif_have_the_right_size_and_type() {
    let s = spawn(|_| {}).await;
    let img = rgb(400, 200);
    s.write("a.png", &encoded(&img, ImageFormat::Png));
    s.write("b.jpg", &encoded(&img, ImageFormat::Jpeg));
    s.write("c.gif", &encoded(&img, ImageFormat::Gif));
    s.write("d.webp", &encoded(&img, ImageFormat::WebP));
    s.write("e.bmp", &encoded(&img, ImageFormat::Bmp));
    s.write("f.tiff", &encoded(&img, ImageFormat::Tiff));

    for name in ["a.png", "b.jpg", "c.gif", "d.webp", "e.bmp", "f.tiff"] {
        let (ctype, t, _) = fetch(&s, &format!("/{name}"), 128).await;
        assert_eq!(ctype, "image/jpeg", "{name} is opaque");
        assert_eq!((t.width(), t.height()), (128, 64), "{name}");
    }
    let (_, t, _) = fetch(&s, "/a.png", 256).await;
    assert_eq!((t.width(), t.height()), (256, 128));
    let (_, t, _) = fetch(&s, "/a.png", 512).await;
    // Small sources are not upscaled.
    assert_eq!((t.width(), t.height()), (400, 200));
}

#[tokio::test]
async fn gif_uses_its_first_frame() {
    use image::codecs::gif::GifEncoder;
    use image::{Delay, Frame};
    let s = spawn(|_| {}).await;
    let mut out = Vec::new();
    {
        let mut enc = GifEncoder::new(&mut out);
        for color in [[255u8, 0, 0, 255], [0, 0, 255, 255]] {
            let buf = RgbaImage::from_pixel(300, 150, Rgba(color));
            enc.encode_frame(Frame::from_parts(
                buf,
                0,
                0,
                Delay::from_numer_denom_ms(100, 1),
            ))
            .unwrap();
        }
    }
    s.write("anim.gif", &out);
    let (ctype, t, _) = fetch(&s, "/anim.gif", 128).await;
    assert_eq!(ctype, "image/jpeg");
    assert_eq!((t.width(), t.height()), (128, 64));
    let p = t.to_rgb8().get_pixel(64, 32).0;
    assert!(p[0] > 200 && p[2] < 60, "first frame is red, got {p:?}");
}

#[tokio::test]
async fn alpha_gives_png() {
    let s = spawn(|_| {}).await;
    let img = DynamicImage::ImageRgba8(RgbaImage::from_fn(300, 300, |x, _| {
        Rgba([10, 20, 30, if x < 150 { 0 } else { 255 }])
    }));
    s.write("alpha.png", &encoded(&img, ImageFormat::Png));
    let (ctype, t, _) = fetch(&s, "/alpha.png", 128).await;
    assert_eq!(ctype, "image/png");
    assert_eq!((t.width(), t.height()), (128, 128));
    assert!(t.color().has_alpha());

    // An RGBA image with every pixel opaque is still a JPEG.
    let opaque = DynamicImage::ImageRgba8(RgbaImage::from_pixel(300, 300, Rgba([1, 2, 3, 255])));
    s.write("opaque.png", &encoded(&opaque, ImageFormat::Png));
    let (ctype, _, _) = fetch(&s, "/opaque.png", 128).await;
    assert_eq!(ctype, "image/jpeg");
}

#[tokio::test]
async fn ico_is_thumbnailed() {
    let s = spawn(|_| {}).await;
    // ICO frames are at most 256x256, and the decoder only accepts RGBA PNG frames.
    let opaque = DynamicImage::ImageRgba8(rgb(256, 128).to_rgba8());
    s.write("opaque.ico", &encoded(&opaque, ImageFormat::Ico));
    let (ctype, t, _) = fetch(&s, "/opaque.ico", 128).await;
    assert_eq!(ctype, "image/jpeg");
    assert_eq!((t.width(), t.height()), (128, 64));

    let alpha = DynamicImage::ImageRgba8(RgbaImage::from_fn(256, 256, |x, _| {
        Rgba([10, 20, 30, if x < 128 { 0 } else { 255 }])
    }));
    s.write("alpha.ico", &encoded(&alpha, ImageFormat::Ico));
    let (ctype, t, _) = fetch(&s, "/alpha.ico", 128).await;
    assert_eq!(ctype, "image/png");
    assert_eq!((t.width(), t.height()), (128, 128));
    assert!(t.color().has_alpha());
}

#[tokio::test]
async fn exif_orientation_6_rotates() {
    let s = spawn(|_| {}).await;
    let jpeg = encoded(&rgb(400, 200), ImageFormat::Jpeg);
    s.write("rot.jpg", &with_exif_orientation(&jpeg, 6));
    s.write("plain.jpg", &with_exif_orientation(&jpeg, 1));
    let (_, t, _) = fetch(&s, "/rot.jpg", 128).await;
    assert_eq!((t.width(), t.height()), (64, 128));
    let (_, t, _) = fetch(&s, "/plain.jpg", 128).await;
    assert_eq!((t.width(), t.height()), (128, 64));
}

#[tokio::test]
async fn second_request_is_a_cache_hit_and_touch_changes_the_key() {
    let s = spawn(|_| {}).await;
    s.write("a.png", &encoded(&rgb(300, 300), ImageFormat::Png));
    let (_, _, etag1) = fetch(&s, "/a.png", 128).await;
    let files = cached(s.cache.path());
    assert_eq!(files.len(), 1);
    let file = &files[0];
    assert!(etag1.contains(file.file_stem().unwrap().to_str().unwrap()));

    // Replace the cached bytes: a hit serves them as-is, a rewrite would overwrite them.
    let marker = encoded(&rgb(7, 7), ImageFormat::Jpeg);
    std::fs::write(file, &marker).unwrap();
    let before = std::fs::metadata(file).unwrap().modified().unwrap();
    let res = thumb(&s, "/a.png", 128).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["etag"].to_str().unwrap(), etag1);
    assert_eq!(res.bytes().await.unwrap().as_ref(), marker.as_slice());
    assert_eq!(std::fs::metadata(file).unwrap().modified().unwrap(), before);

    // If-None-Match gives 304.
    let res = s
        .client
        .get(s.at("/__serv/thumb?path=/a.png&size=128"))
        .header("If-None-Match", &etag1)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(res.headers()["etag"].to_str().unwrap(), etag1);

    // Touching the source changes the key and makes a new file.
    let f = std::fs::File::options()
        .write(true)
        .open(s.path("a.png"))
        .unwrap();
    f.set_modified(SystemTime::now() - Duration::from_secs(3600))
        .unwrap();
    drop(f);
    let (_, t, etag2) = fetch(&s, "/a.png", 128).await;
    assert_ne!(etag1, etag2);
    assert_eq!(t.width(), 128);
    assert_eq!(cached(s.cache.path()).len(), 2);

    // A different size is a different key.
    let (_, _, etag3) = fetch(&s, "/a.png", 256).await;
    assert_ne!(etag2, etag3);
}

#[tokio::test]
async fn concurrent_identical_requests_make_one_file() {
    let s = spawn(|_| {}).await;
    s.write("big.png", &encoded(&rgb(2000, 1500), ImageFormat::Png));
    let url = s.at("/__serv/thumb?path=/big.png&size=256");
    let mut tasks = Vec::new();
    for _ in 0..12 {
        let client = s.client.clone();
        let url = url.clone();
        tasks.push(tokio::spawn(async move {
            let res = client.get(url).send().await.unwrap();
            let status = res.status();
            let etag = res.headers()["etag"].to_str().unwrap().to_string();
            let len = res.bytes().await.unwrap().len();
            (status, etag, len)
        }));
    }
    let mut results = Vec::new();
    for t in tasks {
        results.push(t.await.unwrap());
    }
    assert!(results.iter().all(|r| r.0 == StatusCode::OK && r.2 > 0));
    assert!(results.iter().all(|r| r.1 == results[0].1));
    let files = cached(s.cache.path());
    assert_eq!(
        files.len(),
        1,
        "one cached file and no temp files: {files:?}"
    );
}

#[tokio::test]
async fn corrupt_svg_and_other_kinds_are_404() {
    let s = spawn(|_| {}).await;
    s.write("bad.png", b"this is not a png at all");
    s.write(
        "bad.jpg",
        &encoded(&rgb(100, 100), ImageFormat::Jpeg)[..200],
    );
    s.write(
        "pic.svg",
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#,
    );
    s.write("photo.heic", b"\0\0\0\x18ftypheic");
    s.write("notes.txt", b"hello");
    s.mkdir("folder");
    for p in [
        "/bad.png",
        "/bad.jpg",
        "/pic.svg",
        "/photo.heic",
        "/notes.txt",
        "/folder/",
        "/missing.png",
    ] {
        assert_404(&s, p, 128).await;
    }
    assert!(cached(s.cache.path()).is_empty());
}

#[tokio::test]
async fn bad_size_is_400() {
    let s = spawn(|_| {}).await;
    s.write("a.png", &encoded(&rgb(50, 50), ImageFormat::Png));
    for q in [
        "path=/a.png&size=100",
        "path=/a.png&size=0",
        "path=/a.png&size=abc",
        "path=/a.png&size=",
        "path=/a.png",
        "size=128",
    ] {
        let res = s.get(&format!("/__serv/thumb?{q}")).await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST, "{q}");
        let body: serde_json::Value = res.json().await.unwrap();
        assert_eq!(body["error"], "bad_request");
    }
}

#[tokio::test]
async fn no_thumbs_is_always_404() {
    let s = spawn(|c| c.thumbs = false).await;
    s.write("a.png", &encoded(&rgb(50, 50), ImageFormat::Png));
    assert_404(&s, "/a.png", 128).await;
    assert_404(&s, "/a.png", 100).await;
    assert!(cached(s.cache.path()).is_empty());
}

#[tokio::test]
async fn traversal_is_rejected() {
    let s = spawn(|_| {}).await;
    s.write("a.png", &encoded(&rgb(50, 50), ImageFormat::Png));
    for p in [
        "/../a.png",
        "/%2e%2e/etc/passwd",
        "%2F..%2F..%2Fetc%2Fpasswd",
    ] {
        let res = thumb(&s, p, 128).await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST, "{p}");
    }
    // A percent-encoded path resolves normally.
    s.write("with space.png", &encoded(&rgb(50, 50), ImageFormat::Png));
    let (_, t, _) = fetch(&s, "/with%20space.png", 128).await;
    assert_eq!(t.width(), 50);
}

#[cfg(unix)]
#[tokio::test]
async fn symlink_escape_is_forbidden() {
    let s = spawn(|_| {}).await;
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("x.png");
    std::fs::write(&target, encoded(&rgb(50, 50), ImageFormat::Png)).unwrap();
    std::os::unix::fs::symlink(&target, s.path("link.png")).unwrap();
    let res = thumb(&s, "/link.png", 128).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn video_thumbnail_from_ffmpeg() {
    if which::which("ffmpeg").is_err() {
        eprintln!("skipping video_thumbnail_from_ffmpeg: ffmpeg is not on PATH");
        return;
    }
    let s = spawn(|_| {}).await;
    let out = s.path("clip.mp4");
    let status = std::process::Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=duration=2:size=320x240:rate=25",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&out)
        .status()
        .expect("run ffmpeg");
    assert!(status.success());
    let (ctype, t, _) = fetch(&s, "/clip.mp4", 128).await;
    assert_eq!(ctype, "image/jpeg");
    assert_eq!((t.width(), t.height()), (128, 96));
    assert_eq!(cached(s.cache.path()).len(), 1);

    // A broken video is a 404, not a 500.
    s.write("broken.mp4", b"not really a video");
    assert_404(&s, "/broken.mp4", 128).await;
}

/// Runs ffmpeg with `args`, writing `out`.
fn ffmpeg(args: &[&str], out: &Path) {
    let status = std::process::Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error"])
        .args(args)
        .arg(out)
        .status()
        .expect("run ffmpeg");
    assert!(status.success(), "ffmpeg failed for {}", out.display());
}

/// Writes a second of audio to `out` with a `w` x `h` JPEG as its embedded cover art.
fn audio_with_cover(out: &Path, w: u32, h: u32) {
    audio_with_pictures(out, &[(w, h, "Cover (front)")]);
}

/// Writes a second of audio to `out` with a JPEG per `(w, h, picture type)`, embedded in order.
fn audio_with_pictures(out: &Path, pictures: &[(u32, u32, &str)]) {
    let dir = tempfile::tempdir().unwrap();
    let mut args: Vec<String> = ["-f", "lavfi", "-t", "1", "-i", "sine=frequency=440"]
        .map(String::from)
        .to_vec();
    for (i, &(w, h, _)) in pictures.iter().enumerate() {
        let file = dir.path().join(format!("{i}.jpg"));
        std::fs::write(&file, encoded(&rgb(w, h), ImageFormat::Jpeg)).unwrap();
        args.extend(["-i".into(), file.to_str().unwrap().into()]);
    }
    args.extend(["-map".into(), "0:a".into()]);
    for (i, &(.., kind)) in pictures.iter().enumerate() {
        args.extend(["-map".into(), format!("{}:v", i + 1)]);
        args.extend([format!("-metadata:s:v:{i}"), format!("comment={kind}")]);
    }
    args.extend(["-c:v", "copy", "-disposition:v", "attached_pic"].map(String::from));
    ffmpeg(&args.iter().map(String::as_str).collect::<Vec<_>>(), out);
}

#[tokio::test]
async fn audio_cover_thumbnail_from_ffmpeg() {
    if which::which("ffmpeg").is_err() {
        eprintln!("skipping audio_cover_thumbnail_from_ffmpeg: ffmpeg is not on PATH");
        return;
    }
    let s = spawn(|_| {}).await;
    for name in ["song.flac", "song.m4a"] {
        audio_with_cover(&s.path(name), 600, 400);
        let path = format!("/{name}");
        let (ctype, t, etag) = fetch(&s, &path, 128).await;
        assert_eq!(ctype, "image/jpeg", "{name}");
        assert_eq!(t.width(), 128, "{name}");
        assert!(matches!(t.height(), 85 | 86), "{name}: {}", t.height());
        // Fitted inside the square, not upscaled past the 600 px source.
        let (_, t, _) = fetch(&s, &path, 512).await;
        assert_eq!(t.width(), 512, "{name}");
        let (_, _, again) = fetch(&s, &path, 128).await;
        assert_eq!(again, etag, "{name}");
    }
    assert_eq!(cached(s.cache.path()).len(), 4);
}

/// An ID3v2.3 tag with `png` as the front cover, padded past the 1 MiB that ffmpeg looks at
/// to tell a format from the content.
fn large_id3_tag(png: &[u8]) -> Vec<u8> {
    // Text encoding, MIME type, picture type 3 (front cover), no description, the picture.
    let picture = [b"\0image/png\0\x03\0".as_slice(), png].concat();
    let mut frames = b"APIC".to_vec();
    frames.extend((picture.len() as u32).to_be_bytes());
    frames.extend([0, 0]);
    frames.extend(picture);
    // Padding, which the format allows after the last frame.
    frames.resize(frames.len() + 2 * 1024 * 1024, 0);
    // The size is written 7 bits to a byte.
    let size = frames.len() as u32;
    let mut tag = b"ID3\x03\0\0".to_vec();
    tag.extend([21, 14, 7, 0].map(|shift| (size >> shift & 0x7f) as u8));
    tag.extend(frames);
    tag
}

#[tokio::test]
async fn audio_cover_behind_a_large_id3_tag_is_found() {
    if which::which("ffmpeg").is_err() {
        eprintln!("skipping audio_cover_behind_a_large_id3_tag_is_found: ffmpeg is not on PATH");
        return;
    }
    let s = spawn(|_| {}).await;
    // An AAC stream has its cover in the tag. FLAC has a picture of its own, which every
    // ffmpeg version reads.
    ffmpeg(
        &["-f", "lavfi", "-t", "1", "-i", "sine=frequency=440"],
        &s.path("song.aac"),
    );
    audio_with_cover(&s.path("song.flac"), 90, 60);
    let tag = large_id3_tag(&encoded(&rgb(90, 60), ImageFormat::Png));
    for name in ["song.aac", "song.flac"] {
        let audio = std::fs::read(s.path(name)).unwrap();
        s.write(name, &[tag.as_slice(), &audio].concat());
        let (ctype, t, _) = fetch(&s, &format!("/{name}"), 128).await;
        assert_eq!(ctype, "image/jpeg", "{name}");
        assert_eq!((t.width(), t.height()), (90, 60), "{name}");
    }
}

#[tokio::test]
async fn audio_cover_is_not_upscaled() {
    if which::which("ffmpeg").is_err() {
        eprintln!("skipping audio_cover_is_not_upscaled: ffmpeg is not on PATH");
        return;
    }
    let s = spawn(|_| {}).await;
    audio_with_cover(&s.path("small.flac"), 90, 60);
    let (_, t, _) = fetch(&s, "/small.flac", 128).await;
    assert_eq!((t.width(), t.height()), (90, 60));
}

#[tokio::test]
async fn audio_thumbnail_prefers_the_front_cover() {
    if which::which("ffmpeg").is_err() {
        eprintln!("skipping audio_thumbnail_prefers_the_front_cover: ffmpeg is not on PATH");
        return;
    }
    let s = spawn(|_| {}).await;
    // The back cover comes first and is portrait; the front one is landscape.
    let back = (60, 90, "Cover (back)");
    let front = (90, 60, "Cover (front)");
    for ext in ["mp3", "flac"] {
        for (stem, pictures) in [
            ("two", &[back, front][..]),
            // Two pictures tagged as the front cover: the first of them.
            ("three", &[back, front, (40, 40, "Cover (front)")][..]),
        ] {
            let name = format!("{stem}.{ext}");
            audio_with_pictures(&s.path(&name), pictures);
            let (_, t, _) = fetch(&s, &format!("/{name}"), 128).await;
            assert_eq!((t.width(), t.height()), (90, 60), "{name}");
        }
        // Without a front cover, the first picture.
        let name = format!("back.{ext}");
        audio_with_pictures(&s.path(&name), &[back]);
        let (_, t, _) = fetch(&s, &format!("/{name}"), 128).await;
        assert_eq!((t.width(), t.height()), (60, 90), "{name}");
    }
}

#[tokio::test]
async fn audio_without_cover_art_is_404() {
    if which::which("ffmpeg").is_err() {
        eprintln!("skipping audio_without_cover_art_is_404: ffmpeg is not on PATH");
        return;
    }
    let s = spawn(|_| {}).await;
    ffmpeg(
        &["-f", "lavfi", "-t", "1", "-i", "sine=frequency=440"],
        &s.path("plain.wav"),
    );
    s.write("broken.mp3", b"not really audio");
    for _ in 0..2 {
        assert_404(&s, "/plain.wav", 128).await;
    }
    assert_404(&s, "/broken.mp3", 128).await;
    assert!(cached(s.cache.path()).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_identical_requests_generate_once() {
    use serv::config::Config;
    use serv::safe_path::{ResolveOpts, Root, resolve};
    use serv::thumbs::Thumbs;
    use std::sync::Arc;

    let root = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("big.png"),
        encoded(&rgb(2000, 1500), ImageFormat::Png),
    )
    .unwrap();
    let mut config = Config::for_root(root.path());
    config.cache_dir = cache.path().to_path_buf();
    let thumbs = Arc::new(Thumbs::new(&config));
    let src = resolve(
        &Root::new(root.path()).unwrap(),
        "/big.png",
        &ResolveOpts {
            names: Default::default(),
            follow_external_symlinks: config.follow_external_symlinks,
        },
    )
    .unwrap();

    let mut tasks = Vec::new();
    for _ in 0..12 {
        let thumbs = thumbs.clone();
        let src = src.clone();
        tasks.push(tokio::spawn(async move {
            let source = thumbs.source(&src, None).await.expect("source");
            thumbs.get(source, 256, None, None).await
        }));
    }
    let mut keys = Vec::new();
    for t in tasks {
        keys.push(t.await.unwrap().expect("thumbnail").key);
    }
    assert!(keys.iter().all(|k| *k == keys[0]));
    assert_eq!(thumbs.generated(), 1);
    assert_eq!(cached(cache.path()).len(), 1);
}

#[tokio::test]
async fn form_encoded_plus_is_a_space_in_path() {
    let s = spawn(|_| {}).await;
    s.write("with space.png", &encoded(&rgb(50, 50), ImageFormat::Png));
    s.write("a+b.png", &encoded(&rgb(40, 40), ImageFormat::Png));
    let (_, t, _) = fetch(&s, "%2Fwith+space.png", 128).await;
    assert_eq!(t.width(), 50);
    // A literal plus still arrives as %2B.
    let (_, t, _) = fetch(&s, "/a%2Bb.png", 128).await;
    assert_eq!(t.width(), 40);
}

#[tokio::test]
async fn oversized_png_header_returns_no_thumbnail() {
    let s = spawn(|_| {}).await;
    // PNG signature and a 60,000 x 60,000 RGB IHDR, with no pixel data.
    let header = [
        0x89, b'P', b'N', b'G', 13, 10, 26, 10, 0, 0, 0, 13, b'I', b'H', b'D', b'R', 0, 0, 0xea,
        0x60, 0, 0, 0xea, 0x60, 8, 2, 0, 0, 0, 0x0f, 0xb0, 0xe2, 0x15,
    ];
    s.write("oversized.png", &header);
    tokio::time::timeout(
        Duration::from_secs(5),
        assert_404(&s, "/oversized.png", 128),
    )
    .await
    .expect("oversized PNG is refused promptly");
    assert!(cached(s.cache.path()).is_empty());
}

async fn in_root_cache() -> TestServer {
    let s = spawn(|c| {
        c.cache_dir = c.root.join("private-cache");
        c.webdav = true;
        c.write = true;
    })
    .await;
    s.write("visible.png", &encoded(&rgb(50, 50), ImageFormat::Png));
    fetch(&s, "/visible.png", 128).await;
    s
}

#[tokio::test]
async fn in_root_cache_file_is_404() {
    let s = in_root_cache().await;
    let files = cached(&s.path("private-cache"));
    assert_eq!(files.len(), 1);
    let name = files[0].file_name().unwrap().to_str().unwrap();
    let res = s.get(&format!("/private-cache/thumbs/{name}")).await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn in_root_cache_is_omitted_from_listing() {
    let s = in_root_cache().await;
    let res = s.get("/__serv/api/list?hidden=1").await;
    assert_eq!(res.status(), StatusCode::OK);
    let body: serde_json::Value = res.json().await.unwrap();
    let entries = body["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0]["name"], "visible.png");
}

#[tokio::test]
async fn in_root_cache_is_omitted_from_search() {
    let s = in_root_cache().await;
    for _ in 0..100 {
        let res = s.get("/__serv/api/search?q=private-cache").await;
        assert_eq!(res.status(), StatusCode::OK);
        let body: serde_json::Value = res.json().await.unwrap();
        if body["indexing"] != true {
            assert!(body["results"].as_array().unwrap().is_empty(), "{body}");
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("index never finished building");
}

#[tokio::test]
async fn in_root_cache_is_omitted_from_folder_zip() {
    let s = in_root_cache().await;
    let res = s.get("/__serv/download?path=/&format=zip").await;
    assert_eq!(res.status(), StatusCode::OK);
    let bytes = res.bytes().await.unwrap();
    let zip = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let names: Vec<_> = zip.file_names().map(|n| n.unwrap().into_owned()).collect();
    assert!(
        names.iter().any(|n| n.ends_with("visible.png")),
        "{names:?}"
    );
    assert!(
        names.iter().all(|n| !n.contains("private-cache")),
        "{names:?}"
    );
}

#[tokio::test]
async fn in_root_cache_created_with_other_case_is_omitted_from_folder_zip() {
    use serv::access::FileRule;

    let s = spawn(|c| {
        c.cache_dir = c.root.join("private-cache");
        std::fs::create_dir(c.root.join("CaseProbe")).unwrap();
        std::fs::create_dir(c.root.join("private")).unwrap();
        c.auth = vec!["alice:pw-a".to_owned()];
        c.file_access = vec![
            FileRule::new("/", &[("anyone", "read")]),
            FileRule::new("/private", &[("alice", "read")]),
        ];
    })
    .await;
    if !s.path("caseprobe").is_dir() {
        eprintln!("skipping alternate-case cache test: the temp filesystem is case-sensitive");
        return;
    }
    // Complete a request so the server has reserved the location before it exists.
    assert_eq!(s.get("/__serv/api/list").await.status(), StatusCode::OK);
    assert!(!s.path("private-cache").exists());
    s.mkdir("PRIVATE-CACHE");
    s.write("visible.txt", b"public");
    s.write(
        "private/photo.png",
        &encoded(&rgb(50, 50), ImageFormat::Png),
    );
    assert_eq!(
        s.get("/private/photo.png").await.status(),
        StatusCode::UNAUTHORIZED
    );
    let res = s
        .client
        .get(s.at("/__serv/thumb?path=/private/photo.png&size=128"))
        .basic_auth("alice", Some("pw-a"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert!(!res.bytes().await.unwrap().is_empty());
    assert_eq!(cached(&s.path("PRIVATE-CACHE")).len(), 1);

    let res = s.get("/__serv/download?path=/&format=zip").await;
    assert_eq!(res.status(), StatusCode::OK);
    let bytes = res.bytes().await.unwrap();
    let zip = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let names: Vec<_> = zip.file_names().map(|n| n.unwrap().into_owned()).collect();
    assert!(
        names.iter().any(|n| n.ends_with("visible.txt")),
        "{names:?}"
    );
    assert!(
        names
            .iter()
            .all(|n| !n.to_ascii_lowercase().starts_with("private-cache/")),
        "{names:?}"
    );
}

#[tokio::test]
async fn in_root_cache_is_omitted_from_propfind() {
    let s = in_root_cache().await;
    let res = s
        .client
        .request(
            reqwest::Method::from_bytes(b"PROPFIND").unwrap(),
            s.at("/dav/"),
        )
        .header("Depth", "1")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::MULTI_STATUS);
    let body = res.text().await.unwrap();
    assert!(body.contains("visible.png"), "{body}");
    assert!(!body.contains("private-cache"), "{body}");
}

#[tokio::test]
async fn in_root_cache_refuses_uploads() {
    let s = in_root_cache().await;
    let res = s
        .client
        .put(s.at("/__serv/api/fs/upload?path=/&name=private-cache/file.txt"))
        .header("X-Serv-Write", "1")
        .body("file contents")
        .send()
        .await
        .unwrap();
    assert!(matches!(
        res.status(),
        StatusCode::FORBIDDEN | StatusCode::NOT_FOUND
    ));
    assert!(!s.path("private-cache/file.txt").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn in_root_cache_and_its_alias_are_hidden_at_the_real_location() {
    let s = spawn(|c| {
        let real = c.root.join("private-cache");
        std::fs::create_dir(&real).unwrap();
        c.cache_dir = c.root.join("cache-alias");
        std::os::unix::fs::symlink(&real, &c.cache_dir).unwrap();
    })
    .await;
    s.write("visible.png", &encoded(&rgb(50, 50), ImageFormat::Png));
    fetch(&s, "/visible.png", 128).await;
    let files = cached(&s.path("private-cache"));
    assert_eq!(files.len(), 1);
    let name = files[0].file_name().unwrap().to_str().unwrap();
    for dir in ["private-cache", "cache-alias"] {
        let res = s.get(&format!("/{dir}/thumbs/{name}")).await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "{dir}");
    }
    let body: serde_json::Value = s.get("/__serv/api/list").await.json().await.unwrap();
    let entries = body["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0]["name"], "visible.png");
}

#[cfg(unix)]
#[tokio::test]
async fn in_root_cache_is_reserved_before_its_symlink_target_exists() {
    for spelling in ["cache-alias", "cache-alias/"] {
        let s = spawn(|c| {
            std::os::unix::fs::symlink("private-cache", c.root.join("cache-alias")).unwrap();
            c.cache_dir = c.root.join(spelling);
        })
        .await;
        assert_eq!(s.get("/__serv/api/list").await.status(), StatusCode::OK);
        assert!(!s.path("private-cache").exists());
        s.mkdir("private-cache");

        let body: serde_json::Value = s.get("/__serv/api/list").await.json().await.unwrap();
        assert!(
            body["entries"].as_array().unwrap().is_empty(),
            "{spelling}: {body}"
        );

        s.write("visible.png", &encoded(&rgb(50, 50), ImageFormat::Png));
        fetch(&s, "/visible.png", 128).await;
        assert_eq!(cached(&s.path("private-cache")).len(), 1);
    }
}

#[tokio::test]
async fn in_root_cache_and_its_parent_cannot_be_moved_or_deleted() {
    let s = spawn(|c| {
        c.cache_dir = c.root.join("parent/private-cache");
        c.webdav = true;
        c.write = true;
    })
    .await;
    s.write("visible.png", &encoded(&rgb(50, 50), ImageFormat::Png));
    fetch(&s, "/visible.png", 128).await;
    s.mkdir("destination");

    for path in ["/parent/private-cache", "/parent"] {
        for (verb, body) in [
            (
                "delete",
                serde_json::json!({"path": path, "recursive": true}),
            ),
            (
                "rename",
                serde_json::json!({"path": path, "newName": "renamed"}),
            ),
            (
                "move",
                serde_json::json!({"path": path, "dest": "/destination"}),
            ),
        ] {
            let res = s
                .client
                .post(s.at(&format!("/__serv/api/fs/{verb}")))
                .header("X-Serv-Write", "1")
                .json(&body)
                .send()
                .await
                .unwrap();
            assert!(
                matches!(res.status(), StatusCode::FORBIDDEN | StatusCode::NOT_FOUND),
                "{verb} {path}: {}",
                res.status()
            );
        }
    }
    assert_eq!(cached(&s.path("parent/private-cache")).len(), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn in_root_cache_is_hidden_when_only_the_thumbnail_dir_resolves_inside() {
    let s = spawn(|c| {
        let target = c.root.join("private-cache");
        std::fs::create_dir(&target).unwrap();
        std::os::unix::fs::symlink(&target, c.cache_dir.join("thumbs")).unwrap();
    })
    .await;
    s.write("visible.png", &encoded(&rgb(50, 50), ImageFormat::Png));
    fetch(&s, "/visible.png", 128).await;
    let files = cached(s.cache.path());
    assert_eq!(files.len(), 1);
    let name = files[0].file_name().unwrap().to_str().unwrap();
    let res = s.get(&format!("/private-cache/{name}")).await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
}

/// The alternate spelling is on the root itself, before the cache's own components.
#[tokio::test]
async fn equivalent_root_spellings_reserve_existing_and_future_caches() {
    use serv::config::Config;

    for (multi, existed) in [(false, false), (false, true), (true, false), (true, true)] {
        let s = spawn(|c| {
            let root = c.root.join("Share");
            std::fs::create_dir(&root).unwrap();
            let other = c.root.join("Other");
            std::fs::create_dir(&other).unwrap();
            // On case-insensitive filesystems use another case. Else exercise a portable
            // equivalent spelling. Where supported, also test a directory alias below.
            let alternate = c.root.join("share");
            let alternate = if alternate.is_dir() {
                alternate
            } else {
                #[cfg(unix)]
                {
                    let link = c.root.join("LinkedShare");
                    std::os::unix::fs::symlink(&root, &link).unwrap();
                    link
                }
                #[cfg(not(unix))]
                root.join(".")
            };
            let cache = alternate.join("cache");
            if existed {
                std::fs::create_dir(&cache).unwrap();
                std::fs::write(cache.join("thumbnail.txt"), "internal").unwrap();
            }
            std::fs::create_dir(other.join("cache")).unwrap();
            std::fs::write(other.join("cache/thumbnail.txt"), "ordinary share data").unwrap();
            if multi {
                *c = Config::for_roots(&[(Some("share"), &root), (Some("other"), &other)]);
            } else {
                c.root = root;
            }
            c.cache_dir = cache;
            c.write = true;
        })
        .await;

        let prefix = if multi { "/share" } else { "" };
        assert_eq!(s.get(&format!("{prefix}/")).await.status(), StatusCode::OK);
        if !existed {
            assert!(!s.path("Share/cache").exists());
            s.write("Share/cache/thumbnail.txt", b"internal");
        }
        let listing = s.get(&format!("/__serv/api/list?path={prefix}/")).await;
        assert_eq!(listing.status(), StatusCode::OK);
        let listing: serde_json::Value = listing.json().await.unwrap();
        assert!(
            listing["entries"]
                .as_array()
                .unwrap()
                .iter()
                .all(|entry| entry["name"] != "cache")
        );
        let path = format!("{prefix}/cache/thumbnail.txt");
        assert_eq!(s.get(&path).await.status(), StatusCode::NOT_FOUND);
        let blocked = s
            .client
            .post(s.at("/__serv/api/fs/mkdir"))
            .header("X-Serv-Write", "1")
            .json(&serde_json::json!({"path": format!("{prefix}/cache/"), "name": "new"}))
            .send()
            .await
            .unwrap();
        assert_eq!(blocked.status(), StatusCode::NOT_FOUND);
        assert!(!s.path("Share/cache/new").exists());
        if multi {
            let ordinary = s.get("/other/cache/thumbnail.txt").await;
            assert_eq!(ordinary.status(), StatusCode::OK);
            assert_eq!(ordinary.text().await.unwrap(), "ordinary share data");
        }
    }
}
