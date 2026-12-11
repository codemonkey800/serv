//! `meta`, `thumb`, `subtitles`, `vtt`, zip browsing and `download`: each runs the read check
//! on its `path`, and sidecar subtitles are judged at their own real location.

use std::io::{Cursor, Write};
#[cfg(unix)]
use std::os::unix::fs::symlink;

use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use serde_json::Value;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use super::{ALICE, BOB, common::TestServer, get_as, standard};

fn png() -> Vec<u8> {
    let img = DynamicImage::ImageRgb8(RgbImage::from_fn(40, 30, |x, y| Rgb([x as u8, y as u8, 9])));
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .expect("encode png");
    out
}

fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut w = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in entries {
        w.start_file(*name, SimpleFileOptions::default())
            .expect("start entry");
        w.write_all(bytes).expect("write entry");
    }
    w.finish().expect("finish zip").into_inner()
}

const SRT: &[u8] = b"1\n00:00:01,000 --> 00:00:02,000\nhello\n";

/// The standard tree plus one file of each kind in `/private/` and in `/pub/`.
async fn tree() -> TestServer {
    let srv = standard(|_| {}).await;
    for dir in ["private", "pub"] {
        srv.write(&format!("{dir}/pic.png"), &png());
        srv.write(&format!("{dir}/v.mp4"), b"not really a video");
        srv.write(&format!("{dir}/v.en.srt"), SRT);
        srv.write(&format!("{dir}/z.zip"), &zip_of(&[("in.txt", b"inside")]));
    }
    srv
}

/// Every route in this file that takes a path, as (name, URL for a path in `dir`).
fn routes(dir: &str) -> Vec<(&'static str, String)> {
    vec![
        ("meta", format!("/__serv/api/meta?path=/{dir}/pic.png")),
        (
            "thumb",
            format!("/__serv/thumb?path=/{dir}/pic.png&size=128"),
        ),
        (
            "subtitles",
            format!("/__serv/api/subtitles?path=/{dir}/v.mp4"),
        ),
        ("vtt", format!("/__serv/vtt?path=/{dir}/v.en.srt")),
        (
            "zip/list",
            format!("/__serv/api/zip/list?path=/{dir}/z.zip"),
        ),
        (
            "zip/entry",
            format!("/__serv/zip/entry?path=/{dir}/z.zip&entry=in.txt"),
        ),
        ("download", format!("/__serv/download?path=/{dir}/")),
        (
            "download tar",
            format!("/__serv/download?path=/{dir}/&format=tar"),
        ),
    ]
}

#[tokio::test]
async fn each_route_refuses_what_the_caller_cannot_read() {
    let srv = tree().await;
    for (name, url) in routes("private") {
        let anon = get_as(&srv, &url, None).await;
        assert_eq!(anon.status(), 401, "{name}: anonymous");
        assert!(
            anon.headers().contains_key("www-authenticate"),
            "{name}: a navigation is challenged"
        );
        let bob = get_as(&srv, &url, Some(BOB)).await;
        assert_eq!(bob.status(), 403, "{name}: bob");
        let body: Value = bob.json().await.expect("json error");
        assert_eq!(body["error"], "forbidden", "{name}");
        assert!(
            body["message"]
                .as_str()
                .unwrap()
                .starts_with("read is not allowed at /private"),
            "{name}: {body}"
        );
        let alice = get_as(&srv, &url, Some(ALICE)).await;
        assert_eq!(alice.status(), 200, "{name}: alice");
    }
}

#[tokio::test]
async fn each_route_answers_a_readable_folder_as_before() {
    let srv = tree().await;
    for (name, url) in routes("pub") {
        for who in [None, Some(BOB), Some(ALICE)] {
            let res = get_as(&srv, &url, who).await;
            assert_eq!(res.status(), 200, "{name} as {who:?}");
        }
    }
}

#[tokio::test]
async fn the_ui_marker_header_leaves_the_challenge_off() {
    let srv = tree().await;
    for (name, url) in routes("private") {
        let res = srv
            .client
            .get(srv.at(&url))
            .header("X-Serv-UI", "1")
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 401, "{name}");
        assert!(!res.headers().contains_key("www-authenticate"), "{name}");
    }
}

#[tokio::test]
async fn a_missing_path_in_a_closed_folder_is_refused_not_missing() {
    let srv = tree().await;
    for url in [
        "/__serv/api/meta?path=/private/nope.png",
        "/__serv/thumb?path=/private/nope.png&size=128",
        "/__serv/api/subtitles?path=/private/nope.mp4",
        "/__serv/vtt?path=/private/nope.srt",
        "/__serv/api/zip/list?path=/private/nope.zip",
        "/__serv/download?path=/private/nope/",
    ] {
        assert_eq!(get_as(&srv, url, None).await.status(), 401, "{url}");
        assert_eq!(get_as(&srv, url, Some(BOB)).await.status(), 403, "{url}");
    }
    // Where the caller can read, a missing path is still 404.
    let res = get_as(&srv, "/__serv/api/meta?path=/pub/nope.png", None).await;
    assert_eq!(res.status(), 404);
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_into_a_closed_folder_is_refused_on_every_route() {
    let srv = tree().await;
    symlink(srv.path("private/pic.png"), srv.path("pub/link.png")).unwrap();
    symlink(srv.path("private/v.en.srt"), srv.path("pub/link.srt")).unwrap();
    symlink(srv.path("private/z.zip"), srv.path("pub/link.zip")).unwrap();
    symlink(srv.path("private"), srv.path("pub/dir-link")).unwrap();
    for url in [
        "/__serv/api/meta?path=/pub/link.png",
        "/__serv/thumb?path=/pub/link.png&size=128",
        "/__serv/vtt?path=/pub/link.srt",
        "/__serv/api/zip/list?path=/pub/link.zip",
        "/__serv/zip/entry?path=/pub/link.zip&entry=in.txt",
        "/__serv/download?path=/pub/dir-link/",
    ] {
        assert_eq!(get_as(&srv, url, None).await.status(), 401, "{url}");
        assert_eq!(get_as(&srv, url, Some(BOB)).await.status(), 403, "{url}");
        assert_eq!(get_as(&srv, url, Some(ALICE)).await.status(), 200, "{url}");
    }
}

async fn tracks(srv: &TestServer, who: Option<(&str, &str)>) -> Vec<String> {
    let res = get_as(srv, "/__serv/api/subtitles?path=/pub/v.mp4", who).await;
    assert_eq!(res.status(), 200);
    let body: Value = res.json().await.expect("json");
    let mut paths: Vec<String> = body["tracks"]
        .as_array()
        .expect("tracks")
        .iter()
        .map(|t| t["path"].as_str().unwrap().to_owned())
        .collect();
    paths.sort();
    paths
}

#[cfg(unix)]
#[tokio::test]
async fn a_sidecar_that_is_a_link_into_a_closed_folder_is_not_listed() {
    let srv = standard(|_| {}).await;
    srv.write("pub/v.mp4", b"not really a video");
    srv.write("pub/v.fr.srt", SRT);
    srv.write("private/secret.srt", SRT);
    symlink(srv.path("private/secret.srt"), srv.path("pub/v.en.srt")).unwrap();

    assert_eq!(tracks(&srv, None).await, ["/pub/v.fr.srt"], "anonymous");
    assert_eq!(tracks(&srv, Some(BOB)).await, ["/pub/v.fr.srt"], "bob");
    assert_eq!(
        tracks(&srv, Some(ALICE)).await,
        ["/pub/v.en.srt", "/pub/v.fr.srt"],
        "alice"
    );
    // The track's own URL is refused too, even for the caller who was never told about it.
    let res = get_as(&srv, "/__serv/vtt?path=/pub/v.en.srt", None).await;
    assert_eq!(res.status(), 401);
}

#[tokio::test]
async fn a_thumbnail_made_for_one_caller_is_not_served_to_another() {
    let srv = tree().await;
    let url = "/__serv/thumb?path=/private/pic.png&size=128";
    let res = get_as(&srv, url, Some(ALICE)).await;
    assert_eq!(res.status(), 200);
    assert!(!res.bytes().await.unwrap().is_empty());
    // The cache now holds it, and an `If-None-Match` for its tag changes nothing.
    let etag = {
        let res = get_as(&srv, url, Some(ALICE)).await;
        res.headers()["etag"].to_str().unwrap().to_owned()
    };
    assert_eq!(get_as(&srv, url, None).await.status(), 401);
    assert_eq!(get_as(&srv, url, Some(BOB)).await.status(), 403);
    let res = srv
        .client
        .get(srv.at(url))
        .header("If-None-Match", etag)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 401, "a matching tag must not skip the check");
}

#[tokio::test]
async fn a_zip_opened_by_one_caller_is_not_served_to_another() {
    let srv = tree().await;
    let entry = "/__serv/zip/entry?path=/private/z.zip&entry=in.txt";
    let res = get_as(&srv, entry, Some(ALICE)).await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.text().await.unwrap(), "inside");
    assert_eq!(get_as(&srv, entry, None).await.status(), 401);
    assert_eq!(
        get_as(&srv, "/__serv/api/zip/list?path=/private/z.zip", None)
            .await
            .status(),
        401
    );
}
