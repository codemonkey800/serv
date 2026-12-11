//! `?hash`: the SHA-256 of a file as 64 lowercase hex characters.

mod common;

use std::fs::{File, FileTimes};
use std::time::Duration;

use reqwest::header::HeaderMap;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use common::TestServer;

fn hex_of(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn hv<'a>(h: &'a HeaderMap, name: &str) -> &'a str {
    h.get(name)
        .unwrap_or_else(|| panic!("missing header {name}"))
        .to_str()
        .unwrap()
}

fn is_digest(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

async fn get_with(srv: &TestServer, path: &str, headers: &[(&str, &str)]) -> reqwest::Response {
    let mut req = srv.client.get(srv.at(path));
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    req.send().await.unwrap()
}

/// Sends a request line byte-for-byte, bypassing URL normalization. Returns (status, body).
async fn raw_get(srv: &TestServer, path: &str) -> (u16, Vec<u8>) {
    let addr = srv.url.trim_start_matches("http://");
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let req = format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut out = Vec::new();
    stream.read_to_end(&mut out).await.unwrap();
    let text = String::from_utf8_lossy(&out);
    let status = text
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let body = match out.windows(4).position(|w| w == b"\r\n\r\n") {
        Some(i) => out[i + 4..].to_vec(),
        None => Vec::new(),
    };
    (status, body)
}

fn set_mtime(srv: &TestServer, rel: &str, t: std::time::SystemTime) {
    let f = File::options().write(true).open(srv.path(rel)).unwrap();
    f.set_times(FileTimes::new().set_modified(t)).unwrap();
}

/// Non-repeating bytes, so a misplaced chunk changes the digest.
fn noise(len: usize) -> Vec<u8> {
    let mut x: u32 = 0x1234_5678;
    (0..len)
        .map(|_| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 24) as u8
        })
        .collect()
}

async fn text(res: reqwest::Response) -> String {
    String::from_utf8(res.bytes().await.unwrap().to_vec()).unwrap()
}

// ---------- the digest and its headers ----------

#[tokio::test]
async fn returns_the_digest_with_exact_headers() {
    let srv = common::spawn(|_| {}).await;
    srv.write("a/file.txt", b"abc");
    let res = srv.get("/a/file.txt?hash").await;
    assert_eq!(res.status(), 200);
    let h = res.headers().clone();
    assert_eq!(hv(&h, "content-type"), "text/plain; charset=utf-8");
    assert_eq!(hv(&h, "content-length"), "64");
    assert_eq!(hv(&h, "cache-control"), "no-store");
    assert_eq!(hv(&h, "x-content-type-options"), "nosniff");
    assert!(!h.contains_key("content-disposition"));
    let body = text(res).await;
    assert!(is_digest(&body), "{body:?}");
    assert_eq!(
        body,
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[tokio::test]
async fn empty_file_has_the_empty_digest() {
    let srv = common::spawn(|_| {}).await;
    srv.write("empty", b"");
    let body = text(srv.get("/empty?hash").await).await;
    assert_eq!(
        body,
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
}

#[tokio::test]
async fn download_and_hash_is_never_an_attachment() {
    let srv = common::spawn(|_| {}).await;
    srv.write("a.txt", b"abc");
    for path in ["/a.txt?download&hash", "/a.txt?hash&download"] {
        let res = srv.get(path).await;
        assert_eq!(res.status(), 200, "{path}");
        assert!(!res.headers().contains_key("content-disposition"), "{path}");
        assert_eq!(hv(res.headers(), "content-length"), "64", "{path}");
        assert_eq!(text(res).await, hex_of(b"abc"), "{path}");
    }
}

#[tokio::test]
async fn multi_megabyte_file_matches_sha2() {
    let srv = common::spawn(|_| {}).await;
    let bytes = noise(5 * 1024 * 1024 + 123);
    srv.write("big.bin", &bytes);
    assert_eq!(text(srv.get("/big.bin?hash").await).await, hex_of(&bytes));
}

#[tokio::test]
async fn range_is_ignored() {
    let srv = common::spawn(|_| {}).await;
    srv.write("a.txt", b"abc");
    let res = get_with(&srv, "/a.txt?hash", &[("range", "bytes=0-1")]).await;
    assert_eq!(res.status(), 200);
    assert_eq!(text(res).await, hex_of(b"abc"));
}

// ---------- HEAD ----------

#[tokio::test]
async fn head_has_the_headers_and_no_body() {
    let srv = common::spawn(|_| {}).await;
    srv.write("a.txt", b"abc");
    let res = srv.client.head(srv.at("/a.txt?hash")).send().await.unwrap();
    assert_eq!(res.status(), 200);
    let h = res.headers().clone();
    assert_eq!(hv(&h, "content-length"), "64");
    assert_eq!(hv(&h, "content-type"), "text/plain; charset=utf-8");
    assert_eq!(hv(&h, "cache-control"), "no-store");
    assert_eq!(hv(&h, "x-content-type-options"), "nosniff");
    assert!(res.bytes().await.unwrap().is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn head_does_not_read_the_file() {
    use std::os::unix::fs::PermissionsExt;
    let srv = common::spawn(|_| {}).await;
    srv.write("a.txt", b"abc");
    // Unreadable, so any attempt to hash it would fail. Skip when running as root.
    std::fs::set_permissions(srv.path("a.txt"), std::fs::Permissions::from_mode(0o000)).unwrap();
    if File::open(srv.path("a.txt")).is_ok() {
        return;
    }
    let res = srv.client.head(srv.at("/a.txt?hash")).send().await.unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(hv(res.headers(), "content-length"), "64");
}

// ---------- only the bare key ----------

#[tokio::test]
async fn hash_with_a_value_serves_the_file() {
    let srv = common::spawn(|_| {}).await;
    srv.write("app.js", b"console.log(1)");
    for path in ["/app.js?hash=abc", "/app.js?hash=", "/app.js?hash=3f2a1"] {
        let res = srv.get(path).await;
        assert_eq!(res.status(), 200, "{path}");
        assert_eq!(
            hv(res.headers(), "content-type"),
            "text/javascript; charset=utf-8",
            "{path}"
        );
        assert_eq!(
            res.bytes().await.unwrap().as_ref(),
            b"console.log(1)",
            "{path}"
        );
    }
}

#[tokio::test]
async fn view_with_html_accept_keeps_the_ui_shell() {
    let srv = common::spawn(|_| {}).await;
    srv.write("note.txt", b"RAW-NOTE-BYTES");
    let res = get_with(
        &srv,
        "/note.txt?view&hash",
        &[("accept", "text/html,*/*;q=0.8")],
    )
    .await;
    assert_ne!(
        res.headers()
            .get("content-type")
            .map(|v| v.to_str().unwrap()),
        Some("text/plain; charset=utf-8")
    );
    let body = text(res).await;
    assert!(!is_digest(&body));
    assert!(!body.contains("RAW-NOTE-BYTES"));
}

// ---------- folders and missing paths ----------

#[tokio::test]
async fn folder_is_400_with_and_without_the_slash() {
    let srv = common::spawn(|_| {}).await;
    srv.mkdir("a");
    srv.write("withindex/index.html", b"<h1>INDEX</h1>");
    for path in ["/a/?hash", "/a?hash", "/withindex/?hash", "/withindex?hash"] {
        let res = srv.get(path).await;
        assert_eq!(res.status(), 400, "{path}");
        assert!(!res.headers().contains_key("location"), "{path}");
        let body = text(res).await;
        assert!(body.contains("bad_request"), "{path}: {body}");
        assert!(!body.contains("INDEX"), "{path}: {body}");
    }
    // Without the flag the same path still redirects.
    assert_eq!(srv.get("/a").await.status(), 301);
}

#[tokio::test]
async fn root_folder_is_400() {
    let srv = common::spawn(|_| {}).await;
    assert_eq!(srv.get("/?hash").await.status(), 400);
}

#[tokio::test]
async fn missing_path_is_404() {
    let srv = common::spawn(|_| {}).await;
    assert_eq!(srv.get("/missing?hash").await.status(), 404);
}

#[tokio::test]
async fn missing_path_goes_through_the_spa_fallback() {
    let srv = common::spawn(|c| c.spa = Some("index.html".into())).await;
    srv.write("index.html", b"<h1>SPA</h1>");
    let res = get_with(&srv, "/missing?hash", &[("accept", "text/html")]).await;
    assert_eq!(res.status(), 200);
    assert!(text(res).await.contains("SPA"));
}

#[tokio::test]
async fn default_extension_is_hashed() {
    let srv = common::spawn(|c| c.ext = "html".into()).await;
    srv.write("page.html", b"<p>hi</p>");
    assert_eq!(
        text(srv.get("/page?hash").await).await,
        hex_of(b"<p>hi</p>")
    );
}

// ---------- the same checks as reading the file ----------

#[tokio::test]
async fn dotfile_without_dotfiles_is_404() {
    let srv = common::spawn(|c| c.dotfiles = false).await;
    srv.write(".env", b"SECRET=1");
    let res = srv.get("/.env?hash").await;
    assert_eq!(res.status(), 404);
    assert!(!is_digest(&text(res).await));

    let open = common::spawn(|_| {}).await;
    open.write(".env", b"SECRET=1");
    assert_eq!(
        text(open.get("/.env?hash").await).await,
        hex_of(b"SECRET=1")
    );
}

#[tokio::test]
async fn hidden_name_is_404() {
    let srv = common::spawn(|c| c.hide = vec!["*.key".parse().unwrap()]).await;
    srv.write("a.key", b"SECRET=1");
    srv.write("a.txt", b"abc");
    let res = srv.get("/a.key?hash").await;
    assert_eq!(res.status(), 404);
    assert!(!is_digest(&text(res).await));
    assert_eq!(text(srv.get("/a.txt?hash").await).await, hex_of(b"abc"));
}

#[tokio::test]
async fn dot_dot_is_400() {
    let srv = common::spawn(|_| {}).await;
    srv.write("x", b"x");
    let (status, body) = raw_get(&srv, "/%2e%2e/x?hash").await;
    assert_eq!(status, 400);
    assert!(!is_digest(&String::from_utf8_lossy(&body)));
}

#[cfg(unix)]
#[tokio::test]
async fn escaping_symlink_is_403() {
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.txt"), b"TOP-SECRET").unwrap();
    let srv = common::spawn(|_| {}).await;
    std::os::unix::fs::symlink(outside.path().join("secret.txt"), srv.path("link.txt")).unwrap();
    let res = srv.get("/link.txt?hash").await;
    assert_eq!(res.status(), 403);
    assert!(!is_digest(&text(res).await));
}

#[cfg(unix)]
#[tokio::test]
async fn symlink_inside_the_root_is_hashed() {
    let srv = common::spawn(|_| {}).await;
    srv.write("real.txt", b"abc");
    std::os::unix::fs::symlink(srv.path("real.txt"), srv.path("link.txt")).unwrap();
    assert_eq!(text(srv.get("/link.txt?hash").await).await, hex_of(b"abc"));
}

#[tokio::test]
async fn basic_auth_is_required() {
    let srv = common::spawn(|c| {
        c.username = Some("alice".into());
        c.password = Some("s3cret".into());
    })
    .await;
    srv.write("a.txt", b"abc");
    let none = srv.get("/a.txt?hash").await;
    assert_eq!(none.status(), 401);
    assert!(!is_digest(&text(none).await));

    let bad = srv
        .client
        .get(srv.at("/a.txt?hash"))
        .basic_auth("alice", Some("wrong"))
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), 401);

    let ok = srv
        .client
        .get(srv.at("/a.txt?hash"))
        .basic_auth("alice", Some("s3cret"))
        .send()
        .await
        .unwrap();
    assert_eq!(ok.status(), 200);
    assert_eq!(text(ok).await, hex_of(b"abc"));
}

// ---------- the digest follows the file ----------

#[tokio::test]
async fn digest_follows_the_file() {
    let srv = common::spawn(|_| {}).await;
    srv.write("a.txt", b"old bytes");
    let old_mtime = std::fs::metadata(srv.path("a.txt"))
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(
        text(srv.get("/a.txt?hash").await).await,
        hex_of(b"old bytes")
    );
    // Asking again is served from the cache and agrees.
    assert_eq!(
        text(srv.get("/a.txt?hash").await).await,
        hex_of(b"old bytes")
    );

    srv.write("a.txt", b"a longer file now");
    assert_eq!(
        text(srv.get("/a.txt?hash").await).await,
        hex_of(b"a longer file now")
    );

    srv.write("a.txt", b"SAME LENGTH, DIFFERENT");
    let t = old_mtime + Duration::from_secs(120);
    set_mtime(&srv, "a.txt", t);
    let first = text(srv.get("/a.txt?hash").await).await;
    assert_eq!(first, hex_of(b"SAME LENGTH, DIFFERENT"));

    srv.write("a.txt", b"same length, different");
    set_mtime(&srv, "a.txt", t + Duration::from_secs(120));
    assert_eq!(
        text(srv.get("/a.txt?hash").await).await,
        hex_of(b"same length, different")
    );
}

// ---------- the file on disk, whatever else is configured ----------

#[tokio::test]
async fn live_reload_does_not_change_the_digest() {
    let srv = common::spawn(|c| c.live_reload = true).await;
    let html = b"<html><body>hi</body></html>";
    srv.write("a.html", html);
    assert_eq!(text(srv.get("/a.html?hash").await).await, hex_of(html));
}

#[tokio::test]
async fn precompressed_sibling_does_not_change_the_digest() {
    let srv = common::spawn(|c| c.gzip = true).await;
    srv.write("a.txt", b"plain text");
    srv.write("a.txt.gz", b"not really gzip");
    let res = get_with(&srv, "/a.txt?hash", &[("accept-encoding", "gzip")]).await;
    assert_eq!(res.status(), 200);
    assert!(!res.headers().contains_key("content-encoding"));
    assert_eq!(text(res).await, hex_of(b"plain text"));
}

// ---------- WebDAV and other methods ----------

#[tokio::test]
async fn webdav_ignores_the_flag() {
    let srv = common::spawn(|c| c.webdav = true).await;
    srv.write("a.txt", b"inside dav");
    let res = srv.get("/dav/a.txt?hash").await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.bytes().await.unwrap().as_ref(), b"inside dav");
}

#[tokio::test]
async fn post_is_405() {
    let srv = common::spawn(|_| {}).await;
    srv.write("a.txt", b"abc");
    let res = srv
        .client
        .post(srv.at("/a.txt?hash"))
        .body("x")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 405);
    assert_eq!(hv(res.headers(), "allow"), "GET, HEAD");
}
