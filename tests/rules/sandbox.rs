//! `Content-Security-Policy: sandbox` on raw files where a limited caller can upload: a page
//! planted in a drop box must not run script on this origin. The same default applies to
//! writable shares with uniform rights, where browser upload state also needs isolation.

use std::io::{Cursor, Write};

use reqwest::Method;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use super::{ALICE, common, get_as, request_as, rule, spawn_with, standard};

fn sandbox(r: &reqwest::Response) -> Option<&str> {
    r.headers()
        .get("content-security-policy")
        .map(|v| v.to_str().unwrap())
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

/// The standard tree plus one file of each kind in `/drop/` and `/pub/`.
async fn tree() -> common::TestServer {
    let srv = standard(|c| c.trusted_static_site = true).await;
    for dir in ["drop", "pub"] {
        srv.write(&format!("{dir}/x.html"), b"<script>1</script>");
        srv.write(&format!("{dir}/x.png"), b"png");
        srv.write(&format!("{dir}/x.pdf"), b"pdf");
        srv.write(&format!("{dir}/x.svg"), b"<svg/>");
        srv.write(&format!("{dir}/x.mp4"), b"mp4");
        srv.write(&format!("{dir}/x.txt"), b"text");
    }
    srv
}

#[tokio::test]
async fn a_drop_box_page_is_sandboxed_for_every_caller() {
    let srv = tree().await;
    for who in [None, Some(ALICE)] {
        let r = get_as(&srv, "/drop/x.html", who).await;
        // Anonymous can upload to /drop but not read it: only alice sees the file.
        if who.is_some() {
            assert_eq!(r.status(), 200);
            assert_eq!(sandbox(&r), Some("sandbox"));
        } else {
            assert_eq!(r.status(), 401);
        }
    }
    let r = get_as(&srv, "/drop/x.txt", Some(ALICE)).await;
    assert_eq!(sandbox(&r), Some("sandbox"));
}

#[tokio::test]
async fn vtt_uses_the_subtitle_folders_sandbox_rule() {
    let srv = standard(|c| c.trusted_static_site = true).await;
    for (dir, expected) in [("drop", Some("sandbox")), ("pub", None)] {
        let path = format!("{dir}/clip.srt");
        srv.write(&path, b"1\n00:00:01,000 --> 00:00:02,000\nhello\n");
        let r = get_as(&srv, &format!("/__serv/vtt?path=/{path}"), Some(ALICE)).await;
        assert_eq!(r.status(), 200);
        assert_eq!(sandbox(&r), expected, "{path}");
    }
}

#[tokio::test]
async fn folders_where_no_one_is_limited_are_not_sandboxed() {
    let srv = tree().await;
    // `/` gives anyone `read` and alice `all`: nobody holds upload without holding everything.
    for path in ["/a.txt", "/pub/p.txt", "/pub/x.html", "/private/s.txt"] {
        let r = get_as(&srv, path, Some(ALICE)).await;
        assert_eq!(r.status(), 200, "{path}");
        assert_eq!(sandbox(&r), None, "{path}");
    }
}

#[tokio::test]
async fn types_that_cannot_run_script_are_left_alone() {
    let srv = tree().await;
    for path in ["/drop/x.png", "/drop/x.pdf", "/drop/x.mp4"] {
        let r = get_as(&srv, path, Some(ALICE)).await;
        assert_eq!(r.status(), 200, "{path}");
        assert_eq!(sandbox(&r), None, "{path}");
    }
    // SVG carries script.
    let r = get_as(&srv, "/drop/x.svg", Some(ALICE)).await;
    assert_eq!(sandbox(&r), Some("sandbox"));
}

#[tokio::test]
async fn the_header_is_on_every_status_of_the_file() {
    let srv = tree().await;
    let url = "/drop/x.html";

    let head = request_as(&srv, Method::HEAD, url, Some(ALICE))
        .send()
        .await
        .unwrap();
    assert_eq!(head.status(), 200);
    assert_eq!(sandbox(&head), Some("sandbox"));

    let range = request_as(&srv, Method::GET, url, Some(ALICE))
        .header("range", "bytes=0-3")
        .send()
        .await
        .unwrap();
    assert_eq!(range.status(), 206);
    assert_eq!(sandbox(&range), Some("sandbox"));

    let full = get_as(&srv, url, Some(ALICE)).await;
    let etag = full.headers().get("etag").unwrap().clone();
    let cached = request_as(&srv, Method::GET, url, Some(ALICE))
        .header("if-none-match", etag)
        .send()
        .await
        .unwrap();
    assert_eq!(cached.status(), 304);
    assert_eq!(sandbox(&cached), Some("sandbox"));

    let download = get_as(&srv, "/drop/x.html?download", Some(ALICE)).await;
    assert_eq!(download.status(), 200);
    assert_eq!(sandbox(&download), Some("sandbox"));

    // `?hash` is a hex digest, not the file.
    let hash = get_as(&srv, "/drop/x.html?hash", Some(ALICE)).await;
    assert_eq!(hash.status(), 200);
    assert_eq!(sandbox(&hash), None);
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_into_the_drop_box_is_judged_at_its_real_location() {
    let srv = tree().await;
    std::os::unix::fs::symlink(srv.path("drop/x.html"), srv.path("pub/link.html")).unwrap();
    let r = get_as(&srv, "/pub/link.html", Some(ALICE)).await;
    assert_eq!(r.status(), 200);
    assert_eq!(sandbox(&r), Some("sandbox"));
}

#[tokio::test]
async fn a_default_extension_page_is_sandboxed() {
    let srv = standard(|c| c.ext = "html".into()).await;
    srv.write("drop/page.html", b"<p>hi</p>");
    let r = get_as(&srv, "/drop/page", Some(ALICE)).await;
    assert_eq!(r.status(), 200);
    assert_eq!(sandbox(&r), Some("sandbox"));
}

#[tokio::test]
async fn an_index_page_is_sandboxed() {
    let srv = standard(|c| c.index = true).await;
    srv.write("drop/index.html", b"<p>hi</p>");
    let r = get_as(&srv, "/drop/", Some(ALICE)).await;
    assert_eq!(r.status(), 200);
    assert_eq!(sandbox(&r), Some("sandbox"));
}

#[tokio::test]
async fn a_zip_in_the_drop_box_sandboxes_its_entries() {
    let srv = tree().await;
    let zip = zip_of(&[("evil.html", b"<script>1</script>"), ("n.png", b"png")]);
    srv.write("drop/z.zip", &zip);
    srv.write("pub/z.zip", &zip);

    let r = get_as(
        &srv,
        "/__serv/zip/entry?path=/drop/z.zip&entry=evil.html",
        Some(ALICE),
    )
    .await;
    assert_eq!(r.status(), 200);
    assert_eq!(sandbox(&r), Some("sandbox"));

    // The entry's type is judged too: an image can't run script.
    let r = get_as(
        &srv,
        "/__serv/zip/entry?path=/drop/z.zip&entry=n.png",
        Some(ALICE),
    )
    .await;
    assert_eq!(r.status(), 200);
    assert_eq!(sandbox(&r), None);

    // A zip in a folder nobody is limited in is not sandboxed.
    let r = get_as(
        &srv,
        "/__serv/zip/entry?path=/pub/z.zip&entry=evil.html",
        Some(ALICE),
    )
    .await;
    assert_eq!(r.status(), 200);
    assert_eq!(sandbox(&r), None);
}

/// `/`: anyone reads, signed-in users may upload. Everything under it is limited.
async fn limited_root(f: impl FnOnce(&mut serv::config::Config)) -> common::TestServer {
    spawn_with(
        &[],
        vec![rule("/", &[("anyone", "read"), ("users", "upload")])],
        f,
    )
    .await
}

#[tokio::test]
async fn the_spa_file_and_404_html_follow_the_root_rule() {
    let srv = limited_root(|c| c.spa = Some("app.html".into())).await;
    srv.write("app.html", b"<script>1</script>");
    let r = srv
        .client
        .get(srv.at("/nowhere"))
        .header("accept", "text/html")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(sandbox(&r), Some("sandbox"));

    let srv = limited_root(|_| {}).await;
    srv.write("404.html", b"<script>1</script>");
    let r = srv
        .client
        .get(srv.at("/nowhere"))
        .header("accept", "text/html")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404);
    assert_eq!(sandbox(&r), Some("sandbox"));

    // The built-in 404 page is generated text, not a file anyone planted.
    let srv = limited_root(|_| {}).await;
    let r = srv
        .client
        .get(srv.at("/nowhere"))
        .header("accept", "text/html")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404);
    assert_eq!(sandbox(&r), None);
}

#[tokio::test]
async fn the_spa_file_is_not_sandboxed_when_nobody_is_limited() {
    let srv = standard(|c| {
        c.spa = Some("app.html".into());
        c.trusted_static_site = true;
    })
    .await;
    srv.write("app.html", b"<script>1</script>");
    let r = srv
        .client
        .get(srv.at("/nowhere"))
        .header("accept", "text/html")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(sandbox(&r), None);
}

#[tokio::test]
async fn anonymous_writable_shares_sandbox_raw_pages_with_uniform_rights() {
    // `serv --allow-upload`, no users: every caller holds the same rights everywhere.
    let srv = common::spawn(|c| {
        c.allow_upload = true;
        c.webdav = true;
    })
    .await;
    srv.write("x.html", b"<p>hello</p>");
    srv.write("image.svg", b"<svg xmlns='http://www.w3.org/2000/svg'/>");
    for path in ["/x.html", "/x.html?raw", "/dav/x.html", "/image.svg"] {
        let r = srv.get(path).await;
        assert_eq!(r.status(), 200, "{path}");
        assert_eq!(sandbox(&r), Some("sandbox"), "{path}");
    }
    let viewer = srv
        .client
        .get(srv.at("/x.html?view"))
        .header("accept", "text/html")
        .send()
        .await
        .unwrap();
    assert_eq!(viewer.status(), 200);
    assert!(sandbox(&viewer).unwrap().contains("script-src"));
    assert_ne!(sandbox(&viewer), Some("sandbox"));
    assert!(viewer.text().await.unwrap().contains("__serv"));
}

#[tokio::test]
async fn anonymous_read_with_signed_in_upload_is_sandboxed() {
    // `--auth a:pw --anonymous --allow-upload`: anyone reads, users read and upload.
    let srv = spawn_with(&[], vec![], |c| {
        c.anonymous = true;
        c.allow_upload = true;
    })
    .await;
    srv.write("x.html", b"<script>1</script>");
    for who in [None, Some(ALICE)] {
        let r = get_as(&srv, "/x.html", who).await;
        assert_eq!(r.status(), 200);
        assert_eq!(sandbox(&r), Some("sandbox"));
    }
}

#[tokio::test]
async fn signed_in_writers_need_explicit_trust_for_static_pages() {
    for (trusted, expected) in [(false, Some("sandbox")), (true, None)] {
        let srv = spawn_with(&[], vec![], |c| {
            c.write = true;
            c.trusted_static_site = trusted;
        })
        .await;
        srv.write("index.html", b"<p>site</p>");
        for path in ["/", "/index.html"] {
            let r = get_as(&srv, path, Some(ALICE)).await;
            assert_eq!(r.status(), 200);
            assert_eq!(sandbox(&r), expected);
            assert_eq!(r.text().await.unwrap(), "<p>site</p>");
        }
    }
}

/// The drop-box config: `/` is for signed-in users only and `/drop` lets anyone read and upload.
async fn drop_box_config() -> common::TestServer {
    let srv = spawn_with(
        &["drop"],
        vec![
            rule("/", &[("users", "all")]),
            rule("/drop", &[("anyone", "read"), ("anyone", "upload")]),
        ],
        |c| c.trusted_static_site = true,
    )
    .await;
    srv.write("drop/x.html", b"<script>1</script>");
    srv.write("drop/x.png", b"png");
    srv.write("x.html", b"<script>1</script>");
    srv
}

#[tokio::test]
async fn a_drop_box_beside_signed_in_only_rights_is_sandboxed() {
    let srv = drop_box_config().await;
    for who in [None, Some(ALICE)] {
        let r = get_as(&srv, "/drop/x.html", who).await;
        assert_eq!(r.status(), 200);
        assert_eq!(sandbox(&r), Some("sandbox"), "{who:?}");
    }
    // Types that can't run script stay alone.
    let r = get_as(&srv, "/drop/x.png", None).await;
    assert_eq!(sandbox(&r), None);
    // At the root every signed-in user holds the same, and anonymous callers can't open it.
    let r = get_as(&srv, "/x.html", Some(ALICE)).await;
    assert_eq!(r.status(), 200);
    assert_eq!(sandbox(&r), None);
}

#[tokio::test]
async fn a_folder_where_a_limited_caller_holds_only_edit_is_sandboxed() {
    let srv = spawn_with(
        &["notes"],
        vec![
            rule("/", &[("anyone", "read")]),
            rule("/notes", &[("anyone", "read"), ("users", "edit")]),
        ],
        |c| c.trusted_static_site = true,
    )
    .await;
    srv.write("notes/x.html", b"<script>1</script>");
    srv.write("x.html", b"<script>1</script>");
    let r = get_as(&srv, "/notes/x.html", None).await;
    assert_eq!(r.status(), 200);
    assert_eq!(sandbox(&r), Some("sandbox"));
    // Where nobody can edit or upload, nothing can be planted.
    let r = get_as(&srv, "/x.html", None).await;
    assert_eq!(sandbox(&r), None);
}

#[tokio::test]
async fn a_folder_where_a_limited_caller_holds_rename_is_sandboxed() {
    let srv = spawn_with(
        &["inbox"],
        vec![
            rule("/", &[("alice", "read")]),
            rule("/inbox", &[("alice", "read"), ("bob", "rename")]),
        ],
        |c| c.trusted_static_site = true,
    )
    .await;
    srv.write("inbox/x.html", b"<p>hi</p>");
    srv.write("x.html", b"<p>trusted page</p>");
    let trusted = get_as(&srv, "/x.html", Some(ALICE)).await;
    assert_eq!(trusted.status(), 200);
    assert_eq!(sandbox(&trusted), None);
    let r = get_as(&srv, "/inbox/x.html", Some(ALICE)).await;
    assert_eq!(r.status(), 200);
    assert_eq!(sandbox(&r), Some("sandbox"));
}

#[tokio::test]
async fn a_folder_where_anyone_holds_everything_is_sandboxed_when_others_hold_more_elsewhere() {
    let srv = spawn_with(
        &["inbox"],
        vec![
            rule("/", &[("anyone", "read"), ("users", "all")]),
            rule("/inbox", &[("anyone", "all")]),
        ],
        |c| c.trusted_static_site = true,
    )
    .await;
    srv.write("inbox/evil.html", b"<script>1</script>");
    srv.write("pub.html", b"<script>1</script>");
    for who in [None, Some(ALICE)] {
        let r = get_as(&srv, "/inbox/evil.html", who).await;
        assert_eq!(r.status(), 200);
        assert_eq!(sandbox(&r), Some("sandbox"), "{who:?}");
    }
    // The root: only signed-in users upload there, and they hold everything.
    let r = get_as(&srv, "/pub.html", Some(ALICE)).await;
    assert_eq!(sandbox(&r), None);
}

#[tokio::test]
async fn read_only_index_and_fallback_can_host_a_static_site() {
    let srv = common::spawn(|c| c.spa = Some("index.html".into())).await;
    let page = "<p>static page</p>";
    srv.write("index.html", page.as_bytes());
    for path in ["/", "/client-route"] {
        let response = srv
            .client
            .get(srv.at(path))
            .header("accept", "text/html")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(sandbox(&response), None);
        assert_eq!(response.text().await.unwrap(), page);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_precompressed_page_keeps_the_rule_of_the_representation() {
    use flate2::{Compression, write::GzEncoder};

    let srv = standard(|c| {
        c.gzip = true;
        c.trusted_static_site = true;
    })
    .await;
    srv.write("pub/page.html", b"<p>ordinary</p>");
    let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
    gzip.write_all(b"<p>compressed</p>").unwrap();
    srv.write("drop/page.gz", &gzip.finish().unwrap());
    std::os::unix::fs::symlink(srv.path("drop/page.gz"), srv.path("pub/page.html.gz")).unwrap();
    let compressed = request_as(&srv, Method::GET, "/pub/page.html", Some(ALICE))
        .header("accept-encoding", "gzip")
        .send()
        .await
        .unwrap();
    assert_eq!(compressed.status(), 200);
    assert_eq!(sandbox(&compressed), Some("sandbox"));
}
