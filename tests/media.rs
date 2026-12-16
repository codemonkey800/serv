mod common;

use std::io::Cursor;

use common::{TestServer, spawn};
use image::{DynamicImage, ImageFormat, RgbImage};
use reqwest::StatusCode;
use serde_json::{Value, json};

/// An 8x6 JPEG with hand-built EXIF: Canon EOS R5, EF50mm f/1.8 STM, 1/250 s, f/2.8,
/// ISO 400, 50 mm, 2024:05:06 07:08:09, orientation 6, GPS 37°46'30"N 122°25'0"W.
const EXIF_JPEG: &[u8] = include_bytes!("fixtures/exif.jpg");

async fn json_of(s: &TestServer, path: &str) -> (StatusCode, Value) {
    let res = s.get(path).await;
    let status = res.status();
    let body = res.json::<Value>().await.expect("json body");
    (status, body)
}

fn png(w: u32, h: u32) -> Vec<u8> {
    let img = DynamicImage::ImageRgb8(RgbImage::new(w, h));
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .expect("encode png");
    out
}

// ---------------------------------------------------------------------------------------------
// meta
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn meta_image_dimensions_and_exif() {
    let s = spawn(|_| {}).await;
    s.write("pics/photo.jpg", EXIF_JPEG);
    let (status, body) = json_of(&s, "/__serv/api/meta?path=/pics/photo.jpg").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["width"], 8);
    assert_eq!(body["height"], 6);
    assert_eq!(body["orientation"], 6);
    let exif = &body["exif"];
    assert_eq!(exif["Camera"], "Canon EOS R5");
    assert_eq!(exif["Lens"], "EF50mm f/1.8 STM");
    assert_eq!(exif["Date taken"], "2024-05-06 07:08:09");
    assert_eq!(exif["Exposure"], "1/250 s");
    assert_eq!(exif["Aperture"], "f/2.8");
    assert_eq!(exif["ISO"], "400");
    assert_eq!(exif["Focal length"], "50 mm");
    assert_eq!(exif["GPS"], "37.775000, -122.416667");
    assert!(body.get("video").is_none());
}

#[tokio::test]
async fn meta_image_without_exif() {
    let s = spawn(|_| {}).await;
    s.write("plain.png", &png(5, 3));
    let (status, body) = json_of(&s, "/__serv/api/meta?path=/plain.png").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({ "width": 5, "height": 3, "exif": null }));
}

#[tokio::test]
async fn meta_large_tiff_skips_exif() {
    let s = spawn(|_| {}).await;
    // The TIFF payload of the JPEG fixture has camera metadata near the start.
    let app1_end = 4 + usize::from(u16::from_be_bytes([EXIF_JPEG[4], EXIF_JPEG[5]]));
    let mut tiff = EXIF_JPEG[12..app1_end].to_vec();
    s.write("small.tiff", &tiff);
    let (status, body) = json_of(&s, "/__serv/api/meta?path=/small.tiff").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["exif"]["Camera"], "Canon EOS R5");
    assert_eq!(body["orientation"], 6);

    tiff.resize(20 * 1024 * 1024, 0);
    s.write("large.tiff", &tiff);
    let (status, body) = json_of(&s, "/__serv/api/meta?path=/large.tiff").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["exif"], Value::Null);
    assert!(body.get("orientation").is_none());
}

#[tokio::test]
async fn meta_other_kinds_are_empty() {
    let s = spawn(|_| {}).await;
    s.write("notes.txt", b"hello");
    s.mkdir("folder");
    s.write("broken.jpg", b"not a jpeg");
    let (status, body) = json_of(&s, "/__serv/api/meta?path=/notes.txt").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({}));
    let (status, body) = json_of(&s, "/__serv/api/meta?path=/folder/").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({}));
    // An undecodable image still answers, with no dimensions and no EXIF.
    let (status, body) = json_of(&s, "/__serv/api/meta?path=/broken.jpg").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({ "exif": null }));
}

#[tokio::test]
async fn meta_errors() {
    let s = spawn(|_| {}).await;
    let (status, body) = json_of(&s, "/__serv/api/meta").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "bad_request");
    let (status, body) = json_of(&s, "/__serv/api/meta?path=/missing.jpg").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"], "not_found");
}

#[tokio::test]
async fn meta_video_from_ffprobe() {
    if which::which("ffmpeg").is_err() || which::which("ffprobe").is_err() {
        eprintln!("skipping meta_video_from_ffprobe: ffmpeg/ffprobe is not on PATH");
        return;
    }
    let s = spawn(|_| {}).await;
    s.mkdir("vids");
    let status = std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=64x48:rate=10:duration=1",
            "-c:v",
            "mpeg4",
        ])
        .arg(s.path("vids/clip.mp4"))
        .status()
        .expect("run ffmpeg");
    assert!(status.success(), "ffmpeg failed to make the test clip");
    let (status, body) = json_of(&s, "/__serv/api/meta?path=/vids/clip.mp4").await;
    assert_eq!(status, StatusCode::OK);
    let video = &body["video"];
    assert_eq!(video["codec"], "mpeg4");
    assert_eq!(video["width"], 64);
    assert_eq!(video["height"], 48);
    let ms = video["durationMs"].as_u64().expect("durationMs");
    assert!((900..=1100).contains(&ms), "durationMs was {ms}");
    assert!(body.get("exif").is_none());
}

#[tokio::test]
async fn meta_video_garbage_is_empty() {
    let s = spawn(|_| {}).await;
    s.write("fake.mp4", b"definitely not a video");
    let (status, body) = json_of(&s, "/__serv/api/meta?path=/fake.mp4").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({}));
}

// ---------------------------------------------------------------------------------------------
// subtitles
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn subtitle_sidecars_across_naming_variants() {
    let s = spawn(|_| {}).await;
    let dir = "my films";
    s.write(&format!("{dir}/movie.mp4"), b"video");
    for name in [
        "movie.vtt",
        "movie.srt",
        "movie.en.srt",
        "movie.pt-BR.vtt",
        "movie.de.forced.srt",
        "movie.es.sdh.vtt",
        "movie.xx.srt",
        // None of these match.
        "movie.final.cut.srt",
        "movie.en.extended.srt",
        "movie.en.txt",
        "movie2.srt",
        "other.srt",
        "movie.mp4.bak",
    ] {
        s.write(&format!("{dir}/{name}"), b"WEBVTT\n");
    }
    s.mkdir(&format!("{dir}/movie.fr.srt"));
    let (status, body) = json_of(&s, "/__serv/api/subtitles?path=/my%20films/movie.mp4").await;
    assert_eq!(status, StatusCode::OK);
    let tracks = body["tracks"].as_array().expect("tracks");
    let got: Vec<(&str, &str, Value, &str, &str)> = tracks
        .iter()
        .map(|t| {
            (
                t["path"].as_str().unwrap(),
                t["src"].as_str().unwrap(),
                t["lang"].clone(),
                t["label"].as_str().unwrap(),
                t["format"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        got,
        vec![
            (
                "/my%20films/movie.srt",
                "/__serv/vtt?path=/my%20films/movie.srt",
                Value::Null,
                "Subtitles",
                "srt"
            ),
            (
                "/my%20films/movie.vtt",
                "/my%20films/movie.vtt",
                Value::Null,
                "Subtitles",
                "vtt"
            ),
            (
                "/my%20films/movie.de.forced.srt",
                "/__serv/vtt?path=/my%20films/movie.de.forced.srt",
                json!("de"),
                "German (Forced)",
                "srt"
            ),
            (
                "/my%20films/movie.en.srt",
                "/__serv/vtt?path=/my%20films/movie.en.srt",
                json!("en"),
                "English",
                "srt"
            ),
            (
                "/my%20films/movie.es.sdh.vtt",
                "/my%20films/movie.es.sdh.vtt",
                json!("es"),
                "Spanish (SDH)",
                "vtt"
            ),
            (
                "/my%20films/movie.pt-BR.vtt",
                "/my%20films/movie.pt-BR.vtt",
                json!("pt-BR"),
                "Portuguese",
                "vtt"
            ),
            (
                "/my%20films/movie.xx.srt",
                "/__serv/vtt?path=/my%20films/movie.xx.srt",
                json!("xx"),
                "xx",
                "srt"
            ),
        ]
    );
    // Every src is fetchable.
    for (_, src, ..) in &got {
        assert_eq!(s.get(src).await.status(), StatusCode::OK, "{src}");
    }
}

#[tokio::test]
async fn subtitle_sidecars_are_case_insensitive() {
    let s = spawn(|_| {}).await;
    s.write("Show.S01E01.MKV", b"video");
    s.write("show.s01e01.ENG.SRT", b"1\n");
    s.write("SHOW.S01E01.Fr.Forced.Vtt", b"WEBVTT\n");
    let (status, body) = json_of(&s, "/__serv/api/subtitles?path=/Show.S01E01.MKV").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({ "tracks": [
            {
                "path": "/show.s01e01.ENG.SRT",
                "src": "/__serv/vtt?path=/show.s01e01.ENG.SRT",
                "lang": "ENG",
                "label": "English",
                "format": "srt"
            },
            {
                "path": "/SHOW.S01E01.Fr.Forced.Vtt",
                "src": "/SHOW.S01E01.Fr.Forced.Vtt",
                "lang": "Fr",
                "label": "French (Forced)",
                "format": "vtt"
            }
        ]})
    );
}

#[tokio::test]
async fn subtitles_none_and_errors() {
    let s = spawn(|_| {}).await;
    s.write("solo.mp4", b"video");
    let (status, body) = json_of(&s, "/__serv/api/subtitles?path=/solo.mp4").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({ "tracks": [] }));
    let (status, body) = json_of(&s, "/__serv/api/subtitles").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "bad_request");
    let (status, _) = json_of(&s, "/__serv/api/subtitles?path=/nope.mp4").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    s.mkdir("dir");
    let (status, _) = json_of(&s, "/__serv/api/subtitles?path=/dir/").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn subtitles_skip_dotfiles_when_disabled() {
    let s = spawn(|c| c.dotfiles = false).await;
    s.write(".movie.mp4", b"video");
    s.write("movie.mp4", b"video");
    s.write("movie.srt", b"1\n");
    let (_, body) = json_of(&s, "/__serv/api/subtitles?path=/movie.mp4").await;
    assert_eq!(body["tracks"].as_array().map(Vec::len), Some(1));
    let (status, _) = json_of(&s, "/__serv/api/subtitles?path=/.movie.mp4").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn subtitles_skip_hidden_names() {
    let s = spawn(|c| c.hide = vec!["*.srt".parse().unwrap()]).await;
    s.write("movie.mp4", b"video");
    s.write("movie.srt", b"1\n");
    s.write("movie.en.SRT", b"1\n");
    s.write("movie.vtt", b"WEBVTT\n");
    let (_, body) = json_of(&s, "/__serv/api/subtitles?path=/movie.mp4").await;
    let tracks = body["tracks"].as_array().expect("tracks");
    assert_eq!(tracks.len(), 1, "{body}");
    assert_eq!(tracks[0]["path"], "/movie.vtt");
}

#[tokio::test]
async fn subtitle_src_carries_the_path_prefix() {
    let prefix = serv::prefix::PathPrefix::parse("/files").unwrap();
    let s = spawn(move |c| c.path_prefix = prefix).await;
    s.write("v/a.mp4", b"video");
    s.write("v/a.vtt", b"WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nhi\n");
    s.write("v/a.en.srt", b"1\n00:00:01,000 --> 00:00:02,000\nhi\n");
    let (status, body) = json_of(&s, "/files/__serv/api/subtitles?path=/v/a.mp4").await;
    assert_eq!(status, StatusCode::OK);
    let tracks = body["tracks"].as_array().expect("tracks");
    assert_eq!(tracks.len(), 2);
    let by_path = |p: &str| tracks.iter().find(|t| t["path"] == p).expect(p);
    assert_eq!(by_path("/v/a.vtt")["src"], "/files/v/a.vtt");
    assert_eq!(
        by_path("/v/a.en.srt")["src"],
        "/files/__serv/vtt?path=/v/a.en.srt"
    );
    for t in tracks {
        let src = t["src"].as_str().unwrap();
        let res = s.get(src).await;
        assert_eq!(res.status(), StatusCode::OK, "{src}");
    }
}

// ---------------------------------------------------------------------------------------------
// vtt
// ---------------------------------------------------------------------------------------------

async fn vtt_text(s: &TestServer, path: &str) -> String {
    let res = s.get(&format!("/__serv/vtt?path={path}")).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        res.headers()["content-type"].to_str().unwrap(),
        "text/vtt; charset=utf-8"
    );
    res.text().await.expect("text")
}

#[tokio::test]
async fn srt_converts_bom_crlf_ass_and_multiline() {
    let s = spawn(|_| {}).await;
    let srt = "\u{feff}1\r\n00:00:01,000 --> 00:00:02,500\r\n{\\an8}<i>Hello</i> {\\c&H00FF00&}there\r\nsecond <B>line</B> & <font color=\"red\">more</font>\r\n\r\n\r\n2\r\n00:01:02,003 --> 01:00:00,100 X1:10 X2:20\r\n<u>Bye</u>\r\n";
    s.write("a.srt", srt.as_bytes());
    let got = vtt_text(&s, "/a.srt").await;
    assert_eq!(
        got,
        "WEBVTT\n\n\
         1\n\
         00:00:01.000 --> 00:00:02.500\n\
         <i>Hello</i> there\n\
         second <b>line</b> &amp; more\n\
         \n\
         2\n\
         00:01:02.003 --> 01:00:00.100\n\
         <u>Bye</u>\n\
         \n"
    );
}

#[tokio::test]
async fn srt_decodes_windows_1252() {
    let s = spawn(|_| {}).await;
    // "Café" with é as the single Windows-1252 byte 0xE9.
    let mut srt = b"1\n00:00:00,500 --> 00:00:01,000\nCaf".to_vec();
    srt.push(0xE9);
    srt.extend_from_slice(b"\n");
    s.write("latin.srt", &srt);
    let got = vtt_text(&s, "/latin.srt").await;
    assert_eq!(got, "WEBVTT\n\n1\n00:00:00.500 --> 00:00:01.000\nCafé\n\n");
}

#[tokio::test]
async fn vtt_converts_long_srt_line() {
    let s = spawn(|_| {}).await;
    let srt = format!(
        "1\n00:00:01,000 --> 00:00:02,000\n{}\n",
        "a".repeat(1024 * 1024)
    );
    s.write("long.srt", srt.as_bytes());
    let text = vtt_text(&s, "/long.srt").await;
    assert_eq!(text.lines().nth(4).unwrap().len(), 8 * 1024);
}

#[tokio::test]
async fn srt_keeps_utf8_and_uppercase_extension() {
    let s = spawn(|_| {}).await;
    s.write(
        "u.SRT",
        "1\n00:00:00,000 --> 00:00:01,000\nnaïve 日本\n".as_bytes(),
    );
    let got = vtt_text(&s, "/u.SRT").await;
    assert!(got.contains("naïve 日本\n"), "{got}");
}

#[tokio::test]
async fn vtt_passes_through() {
    let s = spawn(|_| {}).await;
    let body = "WEBVTT\n\n00:00.000 --> 00:01.000\n<c.yellow>hi</c>\n";
    s.write("v.vtt", body.as_bytes());
    assert_eq!(vtt_text(&s, "/v.vtt").await, body);
}

#[tokio::test]
async fn vtt_rejects_other_extensions_and_missing() {
    let s = spawn(|_| {}).await;
    s.write("notes.txt", b"hi");
    let (status, body) = json_of(&s, "/__serv/vtt?path=/notes.txt").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "bad_request");
    let (status, _) = json_of(&s, "/__serv/vtt?path=/missing.srt").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = json_of(&s, "/__serv/vtt").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

// ---------------------------------------------------------------------------------------------
// traversal
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn traversal_is_rejected_everywhere() {
    let s = spawn(|_| {}).await;
    s.mkdir("a");
    for route in ["/__serv/api/meta", "/__serv/api/subtitles", "/__serv/vtt"] {
        for path in [
            "/../outside.srt",
            "/%2e%2e/outside.srt",
            "/a/%2E%2E%2F..%2Foutside.srt",
        ] {
            let res = s.get(&format!("{route}?path={path}")).await;
            assert_eq!(res.status(), StatusCode::BAD_REQUEST, "{route}?path={path}");
            let body: Value = res.json().await.expect("json");
            assert_eq!(body["error"], "bad_request");
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn symlink_escape_is_forbidden() {
    let s = spawn(|_| {}).await;
    let outside = tempfile::tempdir().expect("outside dir");
    std::fs::write(
        outside.path().join("x.srt"),
        b"1\n00:00:00,000 --> 00:00:01,000\nsecret\n",
    )
    .expect("write outside");
    std::os::unix::fs::symlink(outside.path().join("x.srt"), s.path("x.srt")).expect("symlink");
    let (status, body) = json_of(&s, "/__serv/vtt?path=/x.srt").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], "forbidden");
    // A sidecar that escapes is still listed by name, but its src stays forbidden.
    s.write("m.mp4", b"video");
    std::os::unix::fs::symlink(outside.path().join("x.srt"), s.path("m.srt")).expect("symlink");
    let (_, body) = json_of(&s, "/__serv/api/subtitles?path=/m.mp4").await;
    let src = body["tracks"][0]["src"].as_str().expect("src").to_string();
    assert_eq!(s.get(&src).await.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn form_encoded_plus_is_a_space_in_path() {
    let s = spawn(|_| {}).await;
    s.write("my pics/a b.png", &png(4, 3));
    s.write("my movie.mp4", b"video");
    s.write("my movie.srt", b"1\n00:00:01,000 --> 00:00:02,000\nHi\n");

    let (status, body) = json_of(&s, "/__serv/api/meta?path=%2Fmy+pics%2Fa+b.png").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["width"], 4);
    let (status, body) = json_of(&s, "/__serv/api/subtitles?path=%2Fmy+movie.mp4").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["tracks"].as_array().map(Vec::len), Some(1));
    assert!(vtt_text(&s, "%2Fmy+movie.srt").await.contains("Hi"));
}
