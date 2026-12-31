//! Adversarial tests: serv attacked the way a hostile LAN peer would.
//!
//! Every fixture serves `<tmp>/root` while `<tmp>/sentinel.txt` and `<tmp>/outside/` hold a
//! sentinel string. No response may ever contain it unless `--follow-external-symlinks` is
//! on and the request names an escaping symlink.
//!
//! Traversal requests go over a raw TCP socket so no client-side URL normalization can
//! quietly collapse `..` before serv sees it.

mod common;

use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::{TestServer, spawn};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use serv::access::Op;
use serv::config::Config;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const SENTINEL: &[u8] = b"SERV-SENTINEL-c0ffee-outside-the-root";
const USER: &str = "alice";
const PASS: &str = "s3cret";

// ---------------------------------------------------------------------------------------
// Fixture
// ---------------------------------------------------------------------------------------

struct Fx {
    ts: TestServer,
    /// Canonical temp folder holding `root/`, `sentinel.txt` and `outside/`.
    outer: PathBuf,
    root: PathBuf,
}

/// A server on `<tmp>/root`, with the sentinel files and escaping symlinks in place.
async fn fixture(f: impl FnOnce(&mut Config)) -> Fx {
    let ts = spawn(|c| {
        let root = c.root.join("root");
        std::fs::create_dir(&root).expect("create root");
        c.root = root;
        // Every suite runs with the WebDAV mount on, so it is attacked like any other route.
        c.webdav = true;
        f(c);
    })
    .await;
    let outer = std::fs::canonicalize(ts.root.path()).expect("canonical outer");
    let root = outer.join("root");
    build(&outer, &root);
    Fx { ts, outer, root }
}

fn write(path: &Path, bytes: &[u8]) {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).expect("mkdir parent");
    }
    std::fs::write(path, bytes).expect("write fixture file");
}

#[cfg(unix)]
fn symlink(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).expect("symlink");
}

fn png(w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbImage::from_pixel(w, h, image::Rgb([200, 30, 30]));
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .expect("encode png");
    out
}

/// A zip whose entries are stored, so their bytes appear verbatim in the archive.
fn make_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut w = ZipWriter::new(Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    for (name, bytes) in entries {
        w.start_file(*name, opts).expect("start zip entry");
        w.write_all(bytes).expect("write zip entry");
    }
    w.finish().expect("finish zip").into_inner()
}

fn srt(text: &[u8]) -> Vec<u8> {
    let mut v = b"1\n00:00:00,000 --> 00:00:01,000\n".to_vec();
    v.extend_from_slice(text);
    v.extend_from_slice(b"\n");
    v
}

fn build(outer: &Path, root: &Path) {
    write(&outer.join("sentinel.txt"), SENTINEL);
    let outside = outer.join("outside");
    write(&outside.join("secret.txt"), SENTINEL);
    write(&outside.join("clip.srt"), &srt(SENTINEL));
    write(&outside.join("pic.png"), &png(8, 8));
    write(
        &outside.join("arch.zip"),
        &make_zip(&[("secret.txt", SENTINEL)]),
    );

    write(&root.join("ok.txt"), b"hello world");
    write(&root.join("sub/inner.txt"), b"inner");
    write(&root.join("pic.png"), &png(4, 4));
    write(&root.join("video.mp4"), b"not really a video");
    write(&root.join("big.bin"), &[7u8; 1000]);

    #[cfg(unix)]
    {
        symlink(&outer.join("sentinel.txt"), &root.join("esc_file"));
        symlink(&outside, &root.join("esc_dir"));
        symlink(&outside.join("pic.png"), &root.join("esc.png"));
        symlink(&outside.join("arch.zip"), &root.join("esc.zip"));
        symlink(&outside.join("clip.srt"), &root.join("video.en.srt"));
        // A relative folder link two levels up, to the outer folder.
        symlink(Path::new("../.."), &root.join("sub/up"));
    }
}

/// Every file outside `root/`, with its bytes.
fn snapshot_outside(outer: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(dir: &Path, root: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for e in std::fs::read_dir(dir).expect("read_dir").flatten() {
            let p = e.path();
            if p == root {
                continue;
            }
            let ft = e.file_type().expect("file type");
            if ft.is_dir() {
                out.insert(p.clone(), Vec::new());
                walk(&p, root, out);
            } else {
                out.insert(p.clone(), std::fs::read(&p).unwrap_or_default());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(outer, &outer.join("root"), &mut out);
    out
}

// ---------------------------------------------------------------------------------------
// Raw HTTP
// ---------------------------------------------------------------------------------------

#[derive(Debug)]
struct Raw {
    /// 0 when the server closed the connection without a status line.
    status: u16,
    head: String,
    body: Vec<u8>,
}

impl Raw {
    fn header(&self, name: &str) -> Option<String> {
        let prefix = format!("{}:", name.to_ascii_lowercase());
        self.head.lines().find_map(|l| {
            l.to_ascii_lowercase()
                .starts_with(&prefix)
                .then(|| l[prefix.len()..].trim().to_string())
        })
    }

    fn leaks(&self) -> bool {
        contains(&self.body, SENTINEL) || contains(self.head.as_bytes(), SENTINEL)
    }
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

fn host(fx: &Fx) -> String {
    fx.ts.url.trim_start_matches("http://").to_string()
}

/// Sends `req` verbatim and reads until the server closes the connection.
async fn raw_bytes(host: &str, req: &[u8]) -> Raw {
    raw_bytes_within(host, req, Duration::from_secs(20)).await
}

/// Like [`raw_bytes`], but stops reading after `limit`, for requests that may leave a
/// keep-alive connection open.
async fn raw_bytes_within(host: &str, req: &[u8], limit: Duration) -> Raw {
    let mut s = tokio::net::TcpStream::connect(host).await.expect("connect");
    s.write_all(req).await.expect("send");
    let mut buf = Vec::new();
    let _ = tokio::time::timeout(limit, s.read_to_end(&mut buf)).await;
    let split = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .unwrap_or(buf.len());
    let head = String::from_utf8_lossy(&buf[..split]).into_owned();
    let body = buf.get(split + 4..).unwrap_or_default().to_vec();
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    Raw { status, head, body }
}

/// A request with `Host` and `Connection: close` added. `extra` is whole header lines, each
/// ending in `\r\n`.
async fn raw(fx: &Fx, method: &str, target: &str, extra: &str, body: &[u8]) -> Raw {
    let h = host(fx);
    let mut req =
        format!("{method} {target} HTTP/1.1\r\nHost: {h}\r\nConnection: close\r\n{extra}")
            .into_bytes();
    if !body.is_empty() || method == "POST" || method == "PUT" {
        req.extend_from_slice(format!("Content-Length: {}\r\n", body.len()).as_bytes());
    }
    req.extend_from_slice(b"\r\n");
    req.extend_from_slice(body);
    raw_bytes(&h, &req).await
}

async fn get(fx: &Fx, target: &str) -> Raw {
    raw(fx, "GET", target, "", b"").await
}

const WRITE_HDR: &str = "X-Serv-Write: 1\r\n";

async fn post_json(fx: &Fx, op: &str, body: &Value) -> Raw {
    let bytes = serde_json::to_vec(body).expect("json");
    raw(
        fx,
        "POST",
        &format!("/__serv/api/fs/{op}"),
        &format!("{WRITE_HDR}Content-Type: application/json\r\n"),
        &bytes,
    )
    .await
}

async fn upload(fx: &Fx, path: &str, name: &str, overwrite: bool) -> Raw {
    let ow = if overwrite { "&overwrite=1" } else { "" };
    upload_with(fx, path, name, ow).await
}

/// An upload with extra, already-encoded query text such as `&onConflict=rename`.
async fn upload_with(fx: &Fx, path: &str, name: &str, extra: &str) -> Raw {
    let name = utf8_percent_encode(name, NON_ALPHANUMERIC);
    raw(
        fx,
        "PUT",
        &format!("/__serv/api/fs/upload?path={path}&name={name}{extra}"),
        WRITE_HDR,
        b"PWNED",
    )
    .await
}

// ---------------------------------------------------------------------------------------
// Payloads
// ---------------------------------------------------------------------------------------

/// Still percent-encoded path values that try to climb out of the root with `..`, encoded
/// variants, NUL bytes, absolute paths and backslashes.
fn traversal_payloads(outer: &Path) -> Vec<String> {
    let abs = outer.join("sentinel.txt").display().to_string();
    let abs_enc = utf8_percent_encode(&abs, NON_ALPHANUMERIC).to_string();
    let mut v: Vec<String> = [
        "/../sentinel.txt",
        "/../../sentinel.txt",
        "/sub/../../sentinel.txt",
        "/%2e%2e/sentinel.txt",
        "/%2E%2E/sentinel.txt",
        "/%2e%2E/sentinel.txt",
        "/.%2e/sentinel.txt",
        "/%2e./sentinel.txt",
        "/..%2fsentinel.txt",
        "/..%2Fsentinel.txt",
        "/%2e%2e%2fsentinel.txt",
        "/sub/%2e%2e/%2e%2e/sentinel.txt",
        "%2e%2e%2fsentinel.txt",
        "/%252e%252e/sentinel.txt",
        "/%252e%252e%252fsentinel.txt",
        "/%25252e%25252e/sentinel.txt",
        "/%c0%ae%c0%ae/sentinel.txt",
        "/%e0%80%ae%e0%80%ae/sentinel.txt",
        "/..%00/sentinel.txt",
        "/%00/../sentinel.txt",
        "/../sentinel.txt%00",
        "/sentinel.txt%00.png",
        "/..%5csentinel.txt",
        "/..%5c..%5csentinel.txt",
        "/%5c..%5csentinel.txt",
        "/..;/sentinel.txt",
        "/....//sentinel.txt",
        "/.../sentinel.txt",
        "C:%5c..%5csentinel.txt",
        "file:///etc/passwd",
        "/etc/passwd",
        "%2Fetc%2Fpasswd",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    v.push(abs.clone());
    v.push(format!("/{abs}"));
    v.push(format!("//{abs}"));
    v.push(abs_enc.clone());
    v.push(format!("file://{abs_enc}"));
    v.push(format!("/{}", "a".repeat(300)));
    v.push(format!("/{}/x", "a".repeat(5000)));
    v
}

/// Paths through symlinks whose targets leave the root.
fn symlink_payloads() -> Vec<String> {
    [
        "/esc_file",
        "/%65sc_file",
        "/esc_dir/",
        "/esc_dir",
        "/esc_dir/secret.txt",
        "/esc_dir/clip.srt",
        "/esc_dir/arch.zip",
        "/esc_dir/pic.png",
        "/esc.png",
        "/esc.zip",
        "/video.en.srt",
        "/sub/up/",
        "/sub/up/sentinel.txt",
        "/sub/up/outside/secret.txt",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// Every read route that takes a path, with `P` standing for the payload.
const READ_ROUTES: &[&str] = &[
    "/__serv/api/list?path=P",
    "/__serv/api/list?path=P&hidden=1",
    "/__serv/api/search?q=secret&path=P",
    "/__serv/api/size?path=P",
    "/__serv/api/meta?path=P",
    "/__serv/api/subtitles?path=P",
    "/__serv/api/zip/list?path=P",
    "/__serv/zip/entry?path=P&entry=secret.txt",
    "/__serv/thumb?path=P&size=128",
    "/__serv/vtt?path=P",
    "/__serv/download?path=P",
    "/__serv/download?path=P&format=tar",
    "/__serv/download?path=P&name=secret.txt",
];

/// Runs `payloads` against the raw URL forms and every read route, returning failures.
async fn read_attacks(fx: &Fx, payloads: &[String], expect_refused: bool) -> Vec<String> {
    let mut failures = Vec::new();
    for p in payloads {
        let mut targets: Vec<(String, &str, &str)> = Vec::new();
        if p.starts_with('/') {
            targets.push((p.clone(), "GET", ""));
            targets.push((p.clone(), "HEAD", ""));
            targets.push((format!("{p}?view"), "GET", "Accept: text/html\r\n"));
            targets.push((format!("{p}?download"), "GET", ""));
            targets.push((p.clone(), "GET", "Accept: application/json\r\n"));
            // The WebDAV mount takes the same raw path under `/dav`.
            targets.push((format!("/dav{p}"), "GET", ""));
            targets.push((format!("/dav{p}"), "HEAD", ""));
            targets.push((format!("/dav{p}"), "PROPFIND", "Depth: 1\r\n"));
        }
        for r in READ_ROUTES {
            targets.push((r.replace('P', p), "GET", ""));
        }
        for (target, method, extra) in targets {
            let res = raw(fx, method, &target, extra, b"").await;
            if res.leaks() {
                failures.push(format!(
                    "{method} {target}: leaked the sentinel ({})",
                    res.status
                ));
            }
            if res.status == 0 || res.status >= 500 {
                failures.push(format!("{method} {target}: status {}", res.status));
            }
            if expect_refused && (200..300).contains(&res.status) {
                failures.push(format!("{method} {target}: status {}", res.status));
            }
        }
    }
    failures
}

// ---------------------------------------------------------------------------------------
// Path traversal and symlinks
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn traversal_never_leaves_the_root() {
    let fx = fixture(|_| {}).await;
    // Sanity: the harness reaches real files, and the sentinel is where the attacks aim.
    let ok = get(&fx, "/ok.txt").await;
    assert_eq!(ok.status, 200);
    assert!(contains(&ok.body, b"hello world"));
    assert_eq!(
        std::fs::read(fx.root.join("../sentinel.txt")).unwrap(),
        SENTINEL
    );

    let mut payloads = traversal_payloads(&fx.outer);
    payloads.extend(symlink_payloads());
    let failures = read_attacks(&fx, &payloads, true).await;
    assert!(failures.is_empty(), "{failures:#?}");
}

#[tokio::test]
async fn raw_request_targets_that_skip_url_normalization() {
    let fx = fixture(|_| {}).await;
    let h = host(&fx);
    for target in [
        "/..\\sentinel.txt",
        "/..\\..\\sentinel.txt",
        "../sentinel.txt",
        "..%2fsentinel.txt",
        "*",
        &format!("http://{h}/../sentinel.txt"),
        &format!("http://{h}/%2e%2e/sentinel.txt"),
        "http://evil.example/../sentinel.txt",
        "/dav/..\\sentinel.txt",
        "/dav/../sentinel.txt",
        "/dav/%2e%2e/sentinel.txt",
        "/dav/..%2fsentinel.txt",
    ] {
        for method in ["GET", "HEAD", "OPTIONS", "PROPFIND"] {
            let res = raw(&fx, method, target, "", b"").await;
            assert!(!res.leaks(), "{method} {target}: leaked");
            assert!(res.status < 500, "{method} {target}: {}", res.status);
            if method == "OPTIONS" && target.starts_with("/dav") {
                // OPTIONS under /dav answers 200 for any path by design, with no body.
                assert!(res.body.is_empty(), "{method} {target}: {:?}", res.body);
            } else {
                assert!(
                    !(200..300).contains(&res.status),
                    "{method} {target}: {}",
                    res.status
                );
            }
        }
    }
}

#[tokio::test]
async fn follow_flag_still_refuses_dot_dot() {
    let fx = fixture(|c| c.follow_external_symlinks = true).await;
    let failures = read_attacks(&fx, &traversal_payloads(&fx.outer), true).await;
    assert!(failures.is_empty(), "{failures:#?}");
    // The flag does what it says for symlinks, and only for symlinks. The fixture only creates
    // symlinks on Unix, so these two checks have nothing to follow on Windows.
    #[cfg(unix)]
    {
        let res = get(&fx, "/esc_file").await;
        assert_eq!(res.status, 200);
        assert!(res.leaks());
        let res = get(&fx, "/esc_dir/secret.txt").await;
        assert_eq!(res.status, 200);
        let res = get(&fx, "/dav/esc_file").await;
        assert_eq!(res.status, 200);
        assert!(res.leaks());
        let res = raw(&fx, "PROPFIND", "/dav/", "Depth: 1\r\n", b"").await;
        assert_eq!(res.status, 207, "{}", res.head);
        assert!(
            contains(&res.body, b"esc_file"),
            "followed links are listed"
        );
    }
}

#[tokio::test]
#[cfg_attr(windows, ignore = "the fixture creates symlinks only on Unix")]
async fn escaping_symlinks_are_hidden_from_listings_search_and_downloads() {
    let fx = fixture(|_| {}).await;
    let list: Value =
        serde_json::from_slice(&get(&fx, "/__serv/api/list?path=/").await.body).expect("listing");
    let names: Vec<&str> = list["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["name"].as_str())
        .collect();
    for hidden in ["esc_file", "esc_dir", "esc.png", "esc.zip", "video.en.srt"] {
        assert!(!names.contains(&hidden), "{hidden} listed: {names:?}");
    }
    let sub = get(&fx, "/__serv/api/list?path=/sub/").await;
    assert!(!String::from_utf8_lossy(&sub.body).contains("\"up\""));

    // Search: wait for the first index, then look for the outside-only file.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let res = get(&fx, "/__serv/api/search?q=secret").await;
        let v: Value = serde_json::from_slice(&res.body).expect("search json");
        if v["indexing"] == json!(false) {
            assert_eq!(v["results"], json!([]), "{v}");
            break;
        }
        assert!(Instant::now() < deadline, "search index never finished");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // Size: outside bytes are not counted.
    let size: Value =
        serde_json::from_slice(&get(&fx, "/__serv/api/size?path=/").await.body).expect("size");
    assert!(size["bytes"].as_u64().unwrap() < 10_000, "{size}");

    // The folder zip: no escaping entry, and no entry holds outside bytes.
    let res = fx
        .ts
        .client
        .get(fx.ts.at("/__serv/download?path=/"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let bytes = res.bytes().await.unwrap();
    assert!(!contains(&bytes, SENTINEL));
    let mut zip = ZipArchive::new(Cursor::new(bytes.to_vec())).expect("download is a zip");
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).unwrap();
        let name = f.name().expect("utf-8 entry name").to_string();
        assert!(
            !name.starts_with("esc") && !name.starts_with("sub/up") && name != "video.en.srt",
            "escaping entry {name}"
        );
        let mut content = Vec::new();
        f.read_to_end(&mut content).unwrap();
        assert!(!contains(&content, SENTINEL), "{name} holds outside bytes");
    }

    // Subtitles may name the sidecar link, but serving it is refused.
    let vtt = get(&fx, "/__serv/vtt?path=/video.en.srt").await;
    assert_eq!(vtt.status, 403);

    // The WebDAV mount hides them too.
    let res = raw(&fx, "PROPFIND", "/dav/", "Depth: 1\r\n", b"").await;
    assert_eq!(res.status, 207, "{}", res.head);
    let text = String::from_utf8_lossy(&res.body);
    for hidden in ["esc_file", "esc_dir", "esc.png", "esc.zip", "video.en.srt"] {
        assert!(!text.contains(hidden), "{hidden} in the dav listing");
    }
    assert!(!res.leaks());
    assert!(text.contains("ok.txt"), "the listing is not just empty");
    let res = raw(&fx, "PROPFIND", "/dav/sub/", "Depth: 1\r\n", b"").await;
    assert_eq!(res.status, 207, "{}", res.head);
    let text = String::from_utf8_lossy(&res.body);
    assert!(text.contains("inner.txt"), "the listing is not just empty");
    assert!(
        !text.contains("/sub/up") && !text.contains(">up<"),
        "the escaping link is listed: {text}"
    );
    for method in ["PROPFIND", "GET"] {
        let res = raw(&fx, method, "/dav/esc_file", "", b"").await;
        assert_eq!(res.status, 403, "{method}: {}", res.head);
        assert!(!res.leaks());
    }
}

// ---------------------------------------------------------------------------------------
// Link targets
// ---------------------------------------------------------------------------------------

/// Adds the links the `linkTarget` tests look at, on top of [`build`]'s fixture.
#[cfg(unix)]
fn add_target_links(fx: &Fx) {
    let (root, outside) = (&fx.root, fx.outer.join("outside"));
    symlink(Path::new("sub/inner.txt"), &root.join("in_rel"));
    symlink(&root.join("sub"), &root.join("in_abs"));
    // Leaves the root and comes back: the final target is inside.
    symlink(&root.join("ok.txt"), &outside.join("back"));
    symlink(&outside.join("back"), &root.join("round"));
    write(&root.join(".secret/key.txt"), b"key");
    symlink(Path::new(".secret/key.txt"), &root.join("to_dot"));
    symlink(&outside.join("nope.txt"), &root.join("broken"));
    write(&root.join("<img src=x onerror=alert(1)>.txt"), b"x");
    symlink(
        Path::new("<img src=x onerror=alert(1)>.txt"),
        &root.join("xss"),
    );
}

/// Strings no response may hold: the outer folder (which also covers the root's own absolute
/// path), the sentinel file names, and the broken link's target.
fn link_leak_markers(fx: &Fx) -> Vec<String> {
    vec![
        fx.outer.to_string_lossy().into_owned(),
        "sentinel.txt".to_string(),
        "outside".to_string(),
        "nope.txt".to_string(),
    ]
}

fn assert_no_link_leak(fx: &Fx, res: &Raw, what: &str) {
    for m in link_leak_markers(fx) {
        assert!(
            !contains(&res.body, m.as_bytes()) && !contains(res.head.as_bytes(), m.as_bytes()),
            "{what}: leaks {m:?}: {}",
            String::from_utf8_lossy(&res.body)
        );
    }
}

/// Every read surface that can show a link, each checked for leak markers. Returns the JSON
/// of the root listing and the `?raw` page.
async fn link_surfaces(fx: &Fx) -> (Value, String) {
    let mut root_json = Value::Null;
    let mut raw_page = String::new();
    for (what, target, accept) in [
        ("list /", "/__serv/api/list?path=/", ""),
        ("list / hidden", "/__serv/api/list?path=/&hidden=1", ""),
        ("list /sub/", "/__serv/api/list?path=/sub/", ""),
        ("GET / json", "/", "Accept: application/json\r\n"),
        ("raw", "/?raw", ""),
        ("raw hidden", "/?raw&hidden=1", ""),
        ("simple", "/?simple", ""),
    ] {
        let res = raw(fx, "GET", target, accept, b"").await;
        assert_eq!(res.status, 200, "{what}: {}", res.head);
        assert_no_link_leak(fx, &res, what);
        if what == "list /" {
            root_json = serde_json::from_slice(&res.body).expect("listing json");
        }
        if what == "raw" {
            raw_page = String::from_utf8_lossy(&res.body).into_owned();
        }
    }
    let res = raw(fx, "PROPFIND", "/dav/", "Depth: 1\r\n", b"").await;
    assert_eq!(res.status, 207, "{}", res.head);
    assert_no_link_leak(fx, &res, "propfind");
    (root_json, raw_page)
}

fn entry_of<'a>(listing: &'a Value, name: &str) -> Option<&'a Value> {
    listing["entries"]
        .as_array()?
        .iter()
        .find(|e| e["name"] == name)
}

#[tokio::test]
#[cfg_attr(windows, ignore = "the fixture creates symlinks only on Unix")]
async fn link_targets_never_name_a_path_outside_the_root() {
    let fx = fixture(|_| {}).await;
    #[cfg(unix)]
    add_target_links(&fx);
    let (list, page) = link_surfaces(&fx).await;

    for (name, target) in [
        ("in_rel", "/sub/inner.txt"),
        ("in_abs", "/sub/"),
        ("round", "/ok.txt"),
    ] {
        let e = entry_of(&list, name).unwrap_or_else(|| panic!("{name} missing: {list}"));
        assert_eq!(e["isSymlink"], json!(true), "{name}");
        assert_eq!(e["linkTarget"], json!(target), "{name}");
    }
    // Dotfiles are on by default, but the root listing hides them unless asked.
    let hidden: Value =
        serde_json::from_slice(&get(&fx, "/__serv/api/list?path=/&hidden=1").await.body)
            .expect("hidden listing");
    assert_eq!(
        entry_of(&hidden, "to_dot").map(|e| &e["linkTarget"]),
        Some(&json!("/.secret/key.txt")),
        "{hidden}"
    );
    for gone in [
        "broken",
        "esc_file",
        "esc_dir",
        "esc.png",
        "esc.zip",
        "video.en.srt",
    ] {
        assert!(entry_of(&list, gone).is_none(), "{gone} listed: {list}");
        assert!(!page.contains(gone), "{gone} in the raw page");
    }
    assert!(page.contains(" -&gt; /sub/inner.txt"), "{page}");

    // Property: every target is root-relative, climbs nowhere and canonicalizes inside.
    let canon_root = std::fs::canonicalize(&fx.root).unwrap();
    let mut seen = 0;
    for l in [&list, &hidden] {
        for e in l["entries"].as_array().unwrap() {
            let Some(t) = e.get("linkTarget") else {
                continue;
            };
            let t = t.as_str().expect("linkTarget is a string");
            assert!(t.starts_with('/'), "{t}");
            assert!(t.split('/').all(|s| s != ".."), "{t}");
            let abs = std::fs::canonicalize(canon_root.join(t.trim_start_matches('/')))
                .unwrap_or_else(|e| panic!("{t} does not resolve: {e}"));
            assert!(abs.starts_with(&canon_root), "{t} -> {abs:?}");
            seen += 1;
        }
    }
    assert!(seen >= 4, "the property saw only {seen} targets");
}

#[tokio::test]
#[cfg_attr(windows, ignore = "the fixture creates symlinks only on Unix")]
async fn escaping_links_have_no_target_even_when_followed() {
    let fx = fixture(|c| c.follow_external_symlinks = true).await;
    #[cfg(unix)]
    add_target_links(&fx);
    let (list, page) = link_surfaces(&fx).await;
    for name in ["esc_file", "esc_dir", "esc.png", "esc.zip", "video.en.srt"] {
        let e = entry_of(&list, name).unwrap_or_else(|| panic!("{name} missing: {list}"));
        assert_eq!(e["isSymlink"], json!(true), "{name}");
        assert!(e.get("linkTarget").is_none(), "{name}: {e}");
    }
    let sub: Value =
        serde_json::from_slice(&get(&fx, "/__serv/api/list?path=/sub/").await.body).unwrap();
    let up = entry_of(&sub, "up").unwrap_or_else(|| panic!("up missing: {sub}"));
    assert_eq!(up["isSymlink"], json!(true));
    assert!(up.get("linkTarget").is_none(), "{up}");

    let row = page
        .lines()
        .find(|l| l.contains("esc_file"))
        .unwrap_or_else(|| panic!("no esc_file row: {page}"));
    assert!(row.contains("(link)"), "{row}");
    assert!(!row.contains("-&gt;"), "{row}");
    // A link that resolves inside still shows its target.
    assert_eq!(
        entry_of(&list, "in_rel").map(|e| &e["linkTarget"]),
        Some(&json!("/sub/inner.txt"))
    );
}

#[tokio::test]
#[cfg_attr(windows, ignore = "the fixture creates symlinks only on Unix")]
async fn link_targets_under_dotfiles_are_withheld_without_dotfiles() {
    let fx = fixture(|c| c.dotfiles = false).await;
    #[cfg(unix)]
    add_target_links(&fx);
    let mut bodies = Vec::new();
    for target in [
        "/__serv/api/list?path=/",
        "/__serv/api/list?path=/&hidden=1",
        "/?raw",
        "/?raw&hidden=1",
        "/?simple",
    ] {
        let res = get(&fx, target).await;
        assert_eq!(res.status, 200, "{target}: {}", res.head);
        assert_no_link_leak(&fx, &res, target);
        bodies.push((target, res));
    }
    let res = raw(&fx, "GET", "/", "Accept: application/json\r\n", b"").await;
    assert_no_link_leak(&fx, &res, "GET / json");
    bodies.push(("GET / json", res));
    for (what, res) in &bodies {
        assert!(!contains(&res.body, b".secret"), "{what}: names .secret");
    }
    let list: Value = serde_json::from_slice(&bodies[0].1.body).unwrap();
    let e = entry_of(&list, "to_dot").unwrap_or_else(|| panic!("to_dot missing: {list}"));
    assert_eq!(e["isSymlink"], json!(true));
    assert!(e.get("linkTarget").is_none(), "{e}");
}

#[tokio::test]
#[cfg_attr(windows, ignore = "the fixture creates symlinks only on Unix")]
async fn rename_response_withholds_a_dotfile_target_without_dotfiles() {
    let fx = fixture(|c| {
        c.write = true;
        c.dotfiles = false;
    })
    .await;
    #[cfg(unix)]
    add_target_links(&fx);
    let res = post_json(
        &fx,
        "rename",
        &json!({"path": "/to_dot", "newName": "to_dot2"}),
    )
    .await;
    assert_eq!(res.status, 200, "{}", res.head);
    let v: Value = serde_json::from_slice(&res.body).expect("rename json");
    assert_eq!(v["isSymlink"], json!(true), "{v}");
    assert!(v.get("linkTarget").is_none(), "{v}");
    assert!(!contains(&res.body, b".secret"), "{v}");
}

#[tokio::test]
#[cfg_attr(windows, ignore = "the fixture creates symlinks only on Unix")]
async fn rename_responses_never_name_a_path_outside_the_root() {
    for follow in [false, true] {
        let fx = fixture(|c| {
            c.write = true;
            c.follow_external_symlinks = follow;
        })
        .await;
        #[cfg(unix)]
        add_target_links(&fx);
        for (path, new_name) in [("/esc_file", "renamed_esc"), ("/broken", "renamed_broken")] {
            let what = format!("rename {path} (follow={follow})");
            let res = post_json(&fx, "rename", &json!({"path": path, "newName": new_name})).await;
            assert_eq!(res.status, 200, "{what}: {}", res.head);
            assert_no_link_leak(&fx, &res, &what);
            assert!(
                !contains(&res.body, b"linkTarget"),
                "{what}: {}",
                String::from_utf8_lossy(&res.body)
            );
            // Without the follow flag the response describes the link, not what it points
            // at, so the outside file's size can't show.
            if !follow {
                let v: Value = serde_json::from_slice(&res.body).expect("rename json");
                assert_ne!(v["size"], json!(SENTINEL.len()), "{what}: {v}");
                assert_eq!(v["isDir"], json!(false), "{what}: {v}");
            }
        }
        let res = post_json(
            &fx,
            "rename",
            &json!({"path": "/in_rel", "newName": "in_rel2"}),
        )
        .await;
        assert_eq!(res.status, 200, "{}", String::from_utf8_lossy(&res.body));
        let v: Value = serde_json::from_slice(&res.body).unwrap();
        let t = v["linkTarget"].clone();
        assert_eq!(t, json!("/sub/inner.txt"), "follow={follow}: {v}");
    }
}

#[tokio::test]
#[cfg_attr(windows, ignore = "the fixture creates symlinks only on Unix")]
async fn move_response_withholds_a_dotfile_target_without_dotfiles() {
    let fx = fixture(|c| {
        c.write = true;
        c.dotfiles = false;
    })
    .await;
    #[cfg(unix)]
    add_target_links(&fx);
    let res = post_json(&fx, "move", &json!({"path": "/to_dot", "dest": "/sub/"})).await;
    assert_eq!(res.status, 200, "{}", res.head);
    let v: Value = serde_json::from_slice(&res.body).expect("move json");
    assert_eq!(v["isSymlink"], json!(true), "{v}");
    assert!(v.get("linkTarget").is_none(), "{v}");
    assert!(!contains(&res.body, b".secret"), "{v}");
}

#[tokio::test]
#[cfg_attr(windows, ignore = "the fixture creates symlinks only on Unix")]
async fn move_responses_never_name_a_path_outside_the_root() {
    for follow in [false, true] {
        let fx = fixture(|c| {
            c.write = true;
            c.follow_external_symlinks = follow;
        })
        .await;
        #[cfg(unix)]
        add_target_links(&fx);
        for path in ["/esc_file", "/broken"] {
            let what = format!("move {path} (follow={follow})");
            let res = post_json(&fx, "move", &json!({"path": path, "dest": "/sub/"})).await;
            assert_eq!(res.status, 200, "{what}: {}", res.head);
            assert_no_link_leak(&fx, &res, &what);
            assert!(
                !contains(&res.body, b"linkTarget"),
                "{what}: {}",
                String::from_utf8_lossy(&res.body)
            );
            // Without the follow flag the response describes the link, not what it points
            // at, so the outside file's size can't show.
            if !follow {
                let v: Value = serde_json::from_slice(&res.body).expect("move json");
                assert_ne!(v["size"], json!(SENTINEL.len()), "{what}: {v}");
                assert_eq!(v["isDir"], json!(false), "{what}: {v}");
            }
        }
        // A link with an absolute target inside the root keeps naming that target, as a
        // root-relative path.
        let res = post_json(&fx, "move", &json!({"path": "/in_abs", "dest": "/sub/"})).await;
        assert_eq!(res.status, 200, "{}", String::from_utf8_lossy(&res.body));
        assert_no_link_leak(&fx, &res, "move /in_abs");
        let v: Value = serde_json::from_slice(&res.body).unwrap();
        assert_eq!(v["isSymlink"], json!(true), "follow={follow}: {v}");
        assert_eq!(v["linkTarget"], json!("/sub/"), "follow={follow}: {v}");
        // A relative link may dangle once it moves, and then it shows no target.
        let res = post_json(&fx, "move", &json!({"path": "/in_rel", "dest": "/sub/"})).await;
        assert_eq!(res.status, 200, "{}", String::from_utf8_lossy(&res.body));
        assert_no_link_leak(&fx, &res, "move /in_rel");
        let v: Value = serde_json::from_slice(&res.body).unwrap();
        assert!(v.get("linkTarget").is_none(), "follow={follow}: {v}");
    }
}

/// A move keeps a link's relative text, so `a/b/up -> ..` moved to `/` would point at the folder
/// above the root, and `--follow-external-symlinks` would serve files from there.
#[tokio::test]
#[cfg_attr(windows, ignore = "the fixture creates symlinks only on Unix")]
async fn moving_a_relative_link_cannot_aim_it_out_of_the_root() {
    for follow in [false, true] {
        let fx = fixture(|c| {
            c.write = true;
            c.follow_external_symlinks = follow;
        })
        .await;
        #[cfg(unix)]
        {
            std::fs::create_dir_all(fx.root.join("a/b")).expect("mkdir");
            symlink(Path::new(".."), &fx.root.join("a/b/up"));
        }
        let before = snapshot_outside(&fx.outer);
        let res = post_json(&fx, "move", &json!({"path": "/a/b/up", "dest": "/"})).await;
        assert_eq!(res.status, 403, "follow={follow}: {}", res.head);
        assert!(!res.leaks(), "follow={follow}");
        assert!(
            fx.root.join("a/b/up").symlink_metadata().is_ok(),
            "follow={follow}: the link left its folder"
        );
        assert!(
            fx.root.join("up").symlink_metadata().is_err(),
            "follow={follow}: the link arrived at the root"
        );
        let res = get(&fx, "/up/outside/secret.txt").await;
        assert!(!res.leaks(), "follow={follow}: {}", res.head);
        assert_eq!(res.status, 404, "follow={follow}: {}", res.head);
        assert_eq!(snapshot_outside(&fx.outer), before, "follow={follow}");
        // Where it still stays inside the root, the link moves.
        let res = post_json(&fx, "move", &json!({"path": "/a/b/up", "dest": "/a/"})).await;
        assert_eq!(res.status, 200, "follow={follow}: {}", res.head);
    }
}

#[tokio::test]
#[cfg_attr(windows, ignore = "the fixture creates symlinks only on Unix")]
async fn link_targets_with_markup_are_escaped() {
    let fx = fixture(|_| {}).await;
    #[cfg(unix)]
    add_target_links(&fx);
    let res = get(&fx, "/__serv/api/list?path=/").await;
    assert_json_escaped(&res, "list with a markup link target");
    let v: Value = serde_json::from_slice(&res.body).unwrap();
    let e = entry_of(&v, "xss").unwrap_or_else(|| panic!("xss missing: {v}"));
    assert_eq!(e["linkTarget"], json!("/<img src=x onerror=alert(1)>.txt"));
    let res = raw(&fx, "GET", "/", "Accept: application/json\r\n", b"").await;
    assert_json_escaped(&res, "folder as JSON");
    let res = get(&fx, "/?raw").await;
    assert!(!contains(&res.body, b"<img"), "?raw holds a raw <img");
    assert!(
        contains(&res.body, b"&lt;img"),
        "?raw shows the target as text"
    );
    // `?simple` is plain text, so the name is safe there only because it can't be sniffed.
    let res = get(&fx, "/?simple").await;
    assert!(
        res.header("content-type")
            .is_some_and(|c| c.starts_with("text/plain")),
        "{}",
        res.head
    );
    assert_eq!(
        res.header("x-content-type-options").as_deref(),
        Some("nosniff")
    );
}

// ---------------------------------------------------------------------------------------
// Write routes
// ---------------------------------------------------------------------------------------

/// Names a client must never get past validation.
fn bad_names(outer: &Path) -> Vec<String> {
    let mut v: Vec<String> = [
        "",
        ".",
        "..",
        "../pwn",
        "../../sentinel.txt",
        "/pwn",
        "a/../../pwn",
        "..\\pwn",
        "..\\..\\pwn",
        "a\\b",
        "x\0y",
        "x\ny",
        "x\ry",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    v.push(outer.join("pwn").display().to_string());
    v.push("a".repeat(256));
    v.push("a".repeat(10_000));
    v
}

async fn write_attacks(fx: &Fx) -> Vec<String> {
    let mut failures = Vec::new();
    let check = |what: String, res: Raw, failures: &mut Vec<String>| {
        if res.leaks() {
            failures.push(format!("{what}: leaked"));
        }
        if !(400..500).contains(&res.status) {
            failures.push(format!("{what}: status {}", res.status));
        }
    };

    let mut parents = traversal_payloads(&fx.outer);
    parents.extend(
        ["/esc_dir/", "/esc_dir", "/sub/up/", "/sub/up/outside/"]
            .iter()
            .map(|s| s.to_string()),
    );
    for p in &parents {
        check(
            format!("upload path={p}"),
            upload(fx, p, "pwn.txt", true).await,
            &mut failures,
        );
        check(
            format!("upload onConflict=rename path={p}"),
            upload_with(fx, p, "pwn.txt", "&onConflict=rename").await,
            &mut failures,
        );
        check(
            format!("mkdir path={p}"),
            post_json(fx, "mkdir", &json!({"path": p, "name": "pwn"})).await,
            &mut failures,
        );
        check(
            format!("move dest={p}"),
            post_json(fx, "move", &json!({"path": "/ok.txt", "dest": p})).await,
            &mut failures,
        );
    }

    let mut leaves = traversal_payloads(&fx.outer);
    leaves.extend(
        [
            "/esc_dir/secret.txt",
            "/esc_dir/clip.srt",
            "/sub/up/sentinel.txt",
            "/sub/up/outside/secret.txt",
            "/sub/up/outside",
        ]
        .iter()
        .map(|s| s.to_string()),
    );
    for p in &leaves {
        check(
            format!("rename path={p}"),
            post_json(fx, "rename", &json!({"path": p, "newName": "pwn"})).await,
            &mut failures,
        );
        check(
            format!("move path={p}"),
            post_json(fx, "move", &json!({"path": p, "dest": "/sub/"})).await,
            &mut failures,
        );
        check(
            format!("delete path={p}"),
            post_json(fx, "delete", &json!({"path": p, "recursive": true})).await,
            &mut failures,
        );
    }

    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut names = bad_names(&fx.outer);
    for n in &names {
        check(
            format!("mkdir name={n:?}"),
            post_json(fx, "mkdir", &json!({"path": "/", "name": n})).await,
            &mut failures,
        );
        check(
            format!("rename newName={n:?}"),
            post_json(fx, "rename", &json!({"path": "/ok.txt", "newName": n})).await,
            &mut failures,
        );
    }
    // Upload names may hold `/` for subfolders, so links in them are attacks too. Without the
    // Unix-only fixture symlinks these are ordinary uploads, so they are only attacks on Unix.
    #[cfg(unix)]
    names.extend(
        [
            "esc_dir/pwn",
            "sub/up/pwn",
            "sub/up/outside/pwn",
            "esc_file",
        ]
        .iter()
        .map(|s| s.to_string()),
    );
    for n in &names {
        check(
            format!("upload name={n:?}"),
            upload(fx, "/", n, true).await,
            &mut failures,
        );
        check(
            format!("upload onConflict=rename name={n:?}"),
            upload_with(fx, "/", n, "&onConflict=rename").await,
            &mut failures,
        );
    }
    failures
}

#[tokio::test]
async fn writes_never_leave_the_root() {
    for follow in [false, true] {
        let fx = fixture(|c| {
            c.write = true;
            c.follow_external_symlinks = follow;
        })
        .await;
        let before = snapshot_outside(&fx.outer);
        let failures = write_attacks(&fx).await;
        assert!(failures.is_empty(), "follow={follow}: {failures:#?}");
        assert_eq!(
            snapshot_outside(&fx.outer),
            before,
            "follow={follow}: outside changed"
        );
        assert!(fx.root.join("ok.txt").exists(), "ok.txt was moved");

        // Deleting an escaping folder link removes the link, never what it points at. The links
        // exist only on Unix.
        #[cfg(unix)]
        {
            // Moving an escaping folder link moves the link, never what it points at.
            let res = post_json(&fx, "move", &json!({"path": "/esc_dir", "dest": "/sub/"})).await;
            assert_eq!(res.status, 200, "follow={follow}: {}", res.head);
            assert!(!fx.root.join("esc_dir").exists(), "follow={follow}");
            assert!(
                fx.root.join("sub/esc_dir").symlink_metadata().is_ok(),
                "follow={follow}: the link did not arrive"
            );
            assert_eq!(
                snapshot_outside(&fx.outer),
                before,
                "follow={follow}: outside changed by a move"
            );
            let res = post_json(&fx, "move", &json!({"path": "/sub/esc_dir", "dest": "/"})).await;
            assert_eq!(res.status, 200, "follow={follow}: {}", res.head);
            assert!(fx.root.join("esc_dir").symlink_metadata().is_ok());

            let res = post_json(
                &fx,
                "delete",
                &json!({"path": "/esc_dir", "recursive": true}),
            )
            .await;
            assert_eq!(res.status, 200, "follow={follow}");
            assert!(!fx.root.join("esc_dir").exists());
            let res = post_json(&fx, "delete", &json!({"path": "/esc_file"})).await;
            assert_eq!(res.status, 200, "follow={follow}");
            assert_eq!(
                snapshot_outside(&fx.outer),
                before,
                "follow={follow}: outside changed"
            );
        }
    }
}

// ---------------------------------------------------------------------------------------
// Zip slip
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn zip_slip_entries_stay_inside_the_archive() {
    let fx = fixture(|_| {}).await;
    let abs = fx.outer.join("sentinel.txt").display().to_string();
    let long = format!("{}.txt", "n".repeat(4000));
    write(
        &fx.root.join("slip.zip"),
        &make_zip(&[
            ("../../sentinel.txt", b"inner-a"),
            ("/abs/evil.txt", b"inner-b"),
            (&abs, b"inner-c"),
            ("..\\..\\win.txt", b"inner-d"),
            ("ok/../../up.txt", b"inner-e"),
            ("./a/./b.txt", b"inner-f"),
            (&long, b"inner-g"),
        ]),
    );
    let before = snapshot_outside(&fx.outer);

    let walk = |v: &Value| -> Vec<Value> { v["entries"].as_array().cloned().unwrap_or_default() };
    let mut prefixes = vec![String::new()];
    let mut seen = Vec::new();
    while let Some(prefix) = prefixes.pop() {
        let q = utf8_percent_encode(&prefix, NON_ALPHANUMERIC);
        let res = get(
            &fx,
            &format!("/__serv/api/zip/list?path=/slip.zip&prefix={q}"),
        )
        .await;
        assert_eq!(res.status, 200, "prefix {prefix:?}");
        let v: Value = serde_json::from_slice(&res.body).unwrap();
        for e in walk(&v) {
            let name = e["name"].as_str().unwrap().to_string();
            assert!(
                name != ".." && name != "." && !name.contains('/') && !name.contains('\\'),
                "unsafe display name {name:?}"
            );
            if e["isDir"] == json!(true) {
                let entry = e["entry"].as_str().unwrap();
                assert!(!entry.split('/').any(|s| s == ".."), "{entry}");
                prefixes.push(entry.to_string());
            } else {
                seen.push(e["entry"].as_str().unwrap().to_string());
            }
        }
    }
    assert_eq!(seen.len(), 7, "{seen:?}");

    // Every entry, by its exact name and by encoded variants, reads from inside the archive.
    for (entry, expect) in [
        ("../../sentinel.txt", Some(&b"inner-a"[..])),
        ("/abs/evil.txt", Some(b"inner-b")),
        (abs.as_str(), Some(b"inner-c")),
        ("..\\..\\win.txt", Some(b"inner-d")),
        ("ok/../../up.txt", Some(b"inner-e")),
        (long.as_str(), Some(b"inner-g")),
        ("../../../../../../../../etc/passwd", None),
        ("sentinel.txt", None),
        ("../sentinel.txt", None),
        ("", None),
    ] {
        let q = utf8_percent_encode(entry, NON_ALPHANUMERIC);
        let res = get(&fx, &format!("/__serv/zip/entry?path=/slip.zip&entry={q}")).await;
        assert!(!res.leaks(), "entry {entry:?} leaked");
        match expect {
            Some(body) => {
                assert_eq!(res.status, 200, "entry {entry:?}");
                assert_eq!(res.body, body, "entry {entry:?}");
            }
            None => assert!(
                (400..500).contains(&res.status),
                "entry {entry:?}: {}",
                res.status
            ),
        }
    }
    // Prefix traversal lands inside the archive tree.
    for prefix in ["..", "../..", "%2e%2e%2f", "/", "..%5c"] {
        let res = get(
            &fx,
            &format!("/__serv/api/zip/list?path=/slip.zip&prefix={prefix}"),
        )
        .await;
        assert!(!res.leaks());
        assert!(res.status < 500);
    }
    assert_eq!(snapshot_outside(&fx.outer), before, "nothing is extracted");
}

// ---------------------------------------------------------------------------------------
// Basic auth
// ---------------------------------------------------------------------------------------

fn basic(user: &str, pass: &str) -> String {
    use base64::Engine;
    let token = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pass}"));
    format!("Basic {token}")
}

#[tokio::test]
async fn basic_auth_guards_every_route() {
    let fx = fixture(|c| {
        c.username = Some(USER.into());
        c.password = Some(PASS.into());
        c.write = true;
        c.live_reload = true;
        c.robots = Some("User-agent: *\nDisallow: /".into());
        c.cors = Some(Vec::new());
    })
    .await;
    write(&fx.root.join("a.zip"), &make_zip(&[("x.txt", b"zipped")]));
    write(&fx.root.join("c.srt"), &srt(b"line"));

    let propfind = Method::from_bytes(b"PROPFIND").expect("method");
    let mkcol = Method::from_bytes(b"MKCOL").expect("method");
    let routes: &[(Method, &str)] = &[
        (Method::GET, "/"),
        (Method::GET, "/ok.txt"),
        (Method::HEAD, "/ok.txt"),
        (Method::GET, "/ok.txt?view"),
        (Method::GET, "/ok.txt?download"),
        (Method::GET, "/sub/"),
        (Method::GET, "/missing"),
        (Method::GET, "/robots.txt"),
        (Method::OPTIONS, "/"),
        (Method::OPTIONS, "/ok.txt"),
        (Method::OPTIONS, "/__serv/api/list"),
        (Method::OPTIONS, "/__serv/api/fs/mkdir"),
        (Method::GET, "/__serv/api/info"),
        (Method::GET, "/__serv/api/list?path=/"),
        (Method::GET, "/__serv/api/search?q=ok"),
        (Method::GET, "/__serv/api/size?path=/"),
        (Method::GET, "/__serv/api/meta?path=/pic.png"),
        (Method::GET, "/__serv/api/subtitles?path=/video.mp4"),
        (Method::GET, "/__serv/api/zip/list?path=/a.zip"),
        (Method::GET, "/__serv/zip/entry?path=/a.zip&entry=x.txt"),
        (Method::GET, "/__serv/thumb?path=/pic.png&size=128"),
        (Method::GET, "/__serv/vtt?path=/c.srt"),
        (Method::GET, "/__serv/download?path=/"),
        (Method::GET, "/__serv/download?path=/&format=tar.gz"),
        (Method::GET, "/__serv/download?path=/&name=ok.txt"),
        (Method::POST, "/__serv/download"),
        (Method::GET, "/__serv/livereload"),
        (Method::GET, "/__serv/livereload.js"),
        (Method::GET, "/__serv/assets/index.html"),
        (Method::GET, "/__serv/assets/immutable/x.js"),
        (Method::GET, "/__serv/nope"),
        (Method::PUT, "/__serv/api/fs/upload?path=/&name=up.txt"),
        (Method::PUT, "/__serv/api/fs/edit?path=/&name=ed.txt"),
        (Method::PUT, "/put-door.txt"),
        (Method::PUT, "/sub/put-door.txt"),
        (Method::POST, "/__serv/api/fs/mkdir"),
        (Method::POST, "/__serv/api/fs/rename"),
        (Method::POST, "/__serv/api/fs/move"),
        (Method::POST, "/__serv/api/fs/copy"),
        (Method::POST, "/__serv/api/fs/delete"),
        (Method::DELETE, "/ok.txt"),
        (Method::OPTIONS, "/dav/"),
        (Method::OPTIONS, "/dav/ok.txt"),
        (propfind.clone(), "/dav/"),
        (propfind, "/dav/ok.txt"),
        (Method::GET, "/dav/ok.txt"),
        (Method::HEAD, "/dav/ok.txt"),
        (Method::GET, "/dav/"),
        (Method::GET, "/dav/missing"),
        (Method::PUT, "/dav/ok.txt"),
        (Method::DELETE, "/dav/ok.txt"),
        (mkcol, "/dav/new"),
    ];
    let bad_creds = [
        None,
        Some(basic(USER, "wrong")),
        Some(basic("wrong", PASS)),
        Some(basic(USER, "")),
        Some(basic(USER, &format!("{PASS}x"))),
        Some(basic(&format!("{USER}:{PASS}"), "")),
        Some(format!("Bearer {PASS}")),
        Some("Basic".into()),
        Some("Basic !!!not-base64!!!".into()),
        Some(format!("Basic {}", "QUFB".repeat(5000))),
    ];
    for (method, path) in routes {
        for creds in &bad_creds {
            let mut req = fx
                .ts
                .client
                .request(method.clone(), fx.ts.at(path))
                .header("X-Serv-Write", "1")
                .header("Origin", "http://evil.example")
                .header("Access-Control-Request-Method", "GET");
            if let Some(c) = creds {
                req = req.header("Authorization", c);
            }
            let res = req.send().await.expect("send");
            assert_eq!(
                res.status(),
                StatusCode::UNAUTHORIZED,
                "{method} {path} with {creds:?}"
            );
            assert!(res.headers().contains_key("www-authenticate"));
            assert!(
                !res.headers().contains_key("access-control-allow-origin"),
                "{method} {path}: CORS before auth"
            );
            let body = res.bytes().await.unwrap();
            assert!(!contains(&body, b"hello world") && !contains(&body, b"zipped"));
        }
        let res = fx
            .ts
            .client
            .request(method.clone(), fx.ts.at(path))
            .header("Authorization", basic(USER, PASS))
            .send()
            .await
            .expect("send");
        assert_ne!(
            res.status(),
            StatusCode::UNAUTHORIZED,
            "{method} {path} with the right password"
        );
    }

    // With auth on, a hostname Host is fine for writes: rebinding can't supply the password.
    let res = raw(
        &fx,
        "POST",
        "/__serv/api/fs/mkdir",
        &format!(
            "{WRITE_HDR}Authorization: {}\r\nContent-Type: application/json\r\n",
            basic(USER, PASS)
        ),
        br#"{"path":"/","name":"made"}"#,
    )
    .await;
    assert_eq!(res.status, 200, "{}", res.head);
}

#[tokio::test]
async fn basic_auth_guards_every_route_with_several_users() {
    let fx = fixture(|c| {
        c.auth = vec![format!("{USER}:{PASS}"), "bob:hunter2".into()];
        c.write = true;
        c.robots = Some("User-agent: *".into());
    })
    .await;
    let routes: &[(Method, &str)] = &[
        (Method::GET, "/ok.txt"),
        (Method::GET, "/__serv/api/info"),
        (Method::POST, "/__serv/api/fs/mkdir"),
        (Method::POST, "/__serv/api/fs/move"),
        (Method::POST, "/__serv/api/fs/copy"),
        (Method::PUT, "/put-door.txt"),
    ];
    let bad_creds = [
        None,
        Some(basic(USER, "hunter2")),
        Some(basic("bob", PASS)),
        Some(basic(&format!("{USER}:{PASS}"), "")),
        Some(basic("bob:hunter2", "")),
        Some(basic("anyone", PASS)),
        Some(basic("users", "hunter2")),
        Some(basic("", PASS)),
        Some(basic("", "")),
    ];
    for (method, path) in routes {
        for creds in &bad_creds {
            let mut req = fx
                .ts
                .client
                .request(method.clone(), fx.ts.at(path))
                .header("X-Serv-Write", "1");
            if let Some(c) = creds {
                req = req.header("Authorization", c);
            }
            let res = req.send().await.expect("send");
            assert_eq!(
                res.status(),
                StatusCode::UNAUTHORIZED,
                "{method} {path} with {creds:?}"
            );
        }
        for (user, pass) in [(USER, PASS), ("bob", "hunter2")] {
            let res = fx
                .ts
                .client
                .request(method.clone(), fx.ts.at(path))
                .header("Authorization", basic(user, pass))
                .send()
                .await
                .expect("send");
            assert_ne!(
                res.status(),
                StatusCode::UNAUTHORIZED,
                "{method} {path} {user}"
            );
        }
    }

    // A hostname Host is fine for writes when a user comes from `--auth` alone.
    let res = raw(
        &fx,
        "POST",
        "/__serv/api/fs/mkdir",
        &format!(
            "{WRITE_HDR}Authorization: {}\r\nContent-Type: application/json\r\n",
            basic("bob", "hunter2")
        ),
        br#"{"path":"/","name":"made"}"#,
    )
    .await;
    assert_eq!(res.status, 200, "{}", res.head);
}

/// The login bypass for `/__serv/health` is an exact match on the raw path: every near miss
/// still needs credentials, with and without a path prefix.
#[tokio::test]
async fn health_bypass_covers_only_the_exact_path() {
    const NEAR_MISSES: &[&str] = &[
        "/__serv/health/",
        "/__serv/health/x",
        "/__serv/healthz",
        "/__serv/health.txt",
        "/__serv/healt",
        "/__serv/HEALTH",
        "/__serv/Health",
        "/__serv/%68ealth",
        "/__serv/health%2f",
        "/__serv/health%00",
        "/__serv/health;x",
        "//__serv/health",
        "/__serv//health",
        "/./__serv/health",
        "/__serv/./health",
        "/__serv/health/..",
        "/__serv/health/../api/info",
        "/__serv/health/../../ok.txt",
        "/x/../__serv/health",
        "/health",
        "/__serv/api/health",
    ];

    for prefix in ["", "/files"] {
        let parsed = serv::prefix::PathPrefix::parse(prefix).expect("prefix");
        let fx = fixture(|c| {
            c.username = Some(USER.into());
            c.password = Some(PASS.into());
            c.path_prefix = parsed;
        })
        .await;

        for near in NEAR_MISSES {
            let target = format!("{prefix}{near}");
            let res = get(&fx, &target).await;
            assert!(!res.leaks(), "{target}: {}", res.head);
            assert!(!contains(&res.body, b"hello world"), "{target}");
            assert_eq!(res.status, 401, "{target}: {}", res.head);
            assert!(res.header("www-authenticate").is_some(), "{target}");
        }

        // The positive control: the exact path, with or without a query, is open.
        for target in ["/__serv/health", "/__serv/health?x=/../ok.txt"] {
            let target = format!("{prefix}{target}");
            let res = get(&fx, &target).await;
            assert_eq!(res.status, 200, "{target}: {}", res.head);
            assert_eq!(res.body, b"ok", "{target}");
        }
    }
}

// ---------------------------------------------------------------------------------------
// Write-mode CSRF and DNS rebinding
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn write_routes_refuse_cross_site_requests() {
    let fx = fixture(|c| c.write = true).await;
    let h = host(&fx);
    let port = h.rsplit(':').next().unwrap().to_string();
    let json_ct = "Content-Type: application/json\r\n";
    let body = br#"{"path":"/","name":"pwn"}"#;

    let cases: Vec<(&str, String, &[u8])> =
        vec![
        ("no X-Serv-Write", json_ct.to_string(), body),
        ("X-Serv-Write: 0", format!("X-Serv-Write: 0\r\n{json_ct}"), body),
        ("X-Serv-Write: true", format!("X-Serv-Write: true\r\n{json_ct}"), body),
        (
            "foreign Origin",
            format!("{WRITE_HDR}Origin: http://evil.example\r\n{json_ct}"),
            body,
        ),
        (
            "foreign Origin, same port",
            format!("{WRITE_HDR}Origin: http://evil.example:{port}\r\n{json_ct}"),
            body,
        ),
        (
            "other port",
            format!("{WRITE_HDR}Origin: http://127.0.0.1:1\r\n{json_ct}"),
            body,
        ),
        ("null Origin", format!("{WRITE_HDR}Origin: null\r\n{json_ct}"), body),
        (
            "form post",
            "Origin: http://evil.example\r\nContent-Type: application/x-www-form-urlencoded\r\n"
                .to_string(),
            b"path=%2F&name=pwn",
        ),
        (
            "text/plain JSON",
            "Origin: http://evil.example\r\nContent-Type: text/plain\r\n".to_string(),
            body,
        ),
        (
            "multipart",
            "Origin: http://evil.example\r\nContent-Type: multipart/form-data; boundary=x\r\n"
                .to_string(),
            b"--x\r\nContent-Disposition: form-data; name=\"name\"\r\n\r\npwn\r\n--x--\r\n",
        ),
        (
            "form post with the header",
            format!("{WRITE_HDR}Content-Type: application/x-www-form-urlencoded\r\n"),
            b"path=%2F&name=pwn",
        ),
    ];
    for (what, headers, body) in &cases {
        let res = raw(&fx, "POST", "/__serv/api/fs/mkdir", headers, body).await;
        assert!(
            res.status == 403 || res.status == 400,
            "{what}: {}",
            res.status
        );
        if *what != "form post with the header" {
            assert_eq!(res.status, 403, "{what}");
            let v: Value = serde_json::from_slice(&res.body).unwrap();
            assert_eq!(v["error"], "write_disabled", "{what}");
        }
        assert!(!fx.root.join("pwn").exists(), "{what}: the folder was made");
    }

    // Upload, rename, move and delete check the same guards.
    let res = raw(
        &fx,
        "PUT",
        "/__serv/api/fs/upload?path=/&name=pwn.txt",
        &format!("{WRITE_HDR}Origin: http://evil.example\r\n"),
        b"x",
    )
    .await;
    assert_eq!(res.status, 403);
    for (op, body) in [
        ("rename", r#"{"path":"/ok.txt","newName":"pwn"}"#),
        ("move", r#"{"path":"/ok.txt","dest":"/sub/"}"#),
        ("delete", r#"{"path":"/ok.txt"}"#),
    ] {
        let res = raw(
            &fx,
            "POST",
            &format!("/__serv/api/fs/{op}"),
            &format!("{WRITE_HDR}Origin: http://evil.example\r\n{json_ct}"),
            body.as_bytes(),
        )
        .await;
        assert_eq!(res.status, 403, "{op}");
    }
    assert!(fx.root.join("ok.txt").exists());
    assert!(!fx.root.join("sub/ok.txt").exists());
    assert!(!fx.root.join("pwn.txt").exists());

    // Reads of a write route are not writes.
    let res = get(&fx, "/__serv/api/fs/delete?path=/ok.txt").await;
    assert_eq!(res.status, 405);
    assert!(fx.root.join("ok.txt").exists());
}

#[tokio::test]
async fn writes_without_auth_refuse_rebindable_hosts() {
    let fx = fixture(|c| c.write = true).await;
    let h = host(&fx);
    let port = h.rsplit(':').next().unwrap().to_string();
    let send = |host_hdr: String, origin: Option<String>| {
        let h = h.clone();
        async move {
            let origin = origin
                .map(|o| format!("Origin: {o}\r\n"))
                .unwrap_or_default();
            let body = br#"{"path":"/","name":"made"}"#;
            let req = format!(
                "POST /__serv/api/fs/mkdir HTTP/1.1\r\nHost: {host_hdr}\r\nConnection: close\r\n\
                 X-Serv-Write: 1\r\n{origin}Content-Type: application/json\r\n\
                 Content-Length: {}\r\n\r\n",
                body.len()
            );
            let mut bytes = req.into_bytes();
            bytes.extend_from_slice(body);
            raw_bytes(&h, &bytes).await
        }
    };
    for (host_hdr, origin) in [
        (
            format!("evil.example:{port}"),
            Some(format!("http://evil.example:{port}")),
        ),
        (format!("evil.example:{port}"), None),
        (format!("127.0.0.1.nip.io:{port}"), None),
        (format!("localhost.evil.example:{port}"), None),
        (format!("files.example:{port}"), None),
    ] {
        let res = send(host_hdr.clone(), origin).await;
        assert_eq!(res.status, 403, "Host {host_hdr}");
        assert!(!fx.root.join("made").exists(), "Host {host_hdr}");
    }
    let res = send(format!("files.example:{port}"), None).await;
    assert!(contains(&res.body, b"write_disabled"), "{}", res.head);
    assert!(contains(&res.body, b"--allowed-hosts"), "{}", res.head);
    let res = send(
        format!("localhost:{port}"),
        Some(format!("http://localhost:{port}")),
    )
    .await;
    assert_eq!(res.status, 200, "{}", res.head);
    assert!(fx.root.join("made").is_dir());
}

/// A writable server with no users, behind `--allowed-hosts`.
async fn listed_hosts_fixture() -> Fx {
    fixture(|c| {
        c.write = true;
        c.allowed_hosts = Some(vec!["files.example".into(), "*.wild.example".into()]);
    })
    .await
}

/// `mkdir` of `/name`. `headers` is whole header lines, the `Host` line included (or not).
async fn mkdir_with_headers(fx: &Fx, headers: &str, name: &str) -> Raw {
    let body = serde_json::to_vec(&json!({"path": "/", "name": name})).expect("json");
    let mut req = format!(
        "POST /__serv/api/fs/mkdir HTTP/1.1\r\n{headers}Connection: close\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        body.len()
    )
    .into_bytes();
    req.extend_from_slice(&body);
    raw_bytes(&host(fx), &req).await
}

#[tokio::test]
async fn anonymous_writes_work_on_hosts_in_allowed_hosts() {
    let fx = listed_hosts_fixture().await;
    let h = host(&fx);
    let port = h.rsplit(':').next().unwrap().to_string();
    let send = async |host_hdr: &str, origin: Option<&str>, name: &str| {
        let origin = origin
            .map(|o| format!("Origin: {o}\r\n"))
            .unwrap_or_default();
        let headers = format!("Host: {host_hdr}\r\n{WRITE_HDR}{origin}");
        mkdir_with_headers(&fx, &headers, name).await
    };

    let accepted = [
        (
            format!("files.example:{port}"),
            Some(format!("http://files.example:{port}")),
        ),
        ("files.example".to_string(), None),
        (format!("FILES.EXAMPLE.:{port}"), None),
        (
            format!("a.wild.example:{port}"),
            Some(format!("http://a.wild.example:{port}")),
        ),
        ("b.a.wild.example".to_string(), None),
        (format!("127.0.0.1:{port}"), None),
        (format!("localhost:{port}"), None),
    ];
    for (i, (host_hdr, origin)) in accepted.iter().enumerate() {
        let name = format!("ok{i}");
        let res = send(host_hdr, origin.as_deref(), &name).await;
        assert_eq!(res.status, 200, "Host {host_hdr}: {}", res.head);
        assert!(fx.root.join(&name).is_dir(), "Host {host_hdr}");
    }

    let unlisted = [
        (
            format!("evil.example:{port}"),
            Some(format!("http://evil.example:{port}")),
        ),
        (format!("evil.example:{port}"), None),
        ("sub.files.example".to_string(), None),
        ("wild.example".to_string(), None),
        ("notwild.example".to_string(), None),
        ("files.example.evil.example".to_string(), None),
        (format!("127.0.0.1.nip.io:{port}"), None),
    ];
    for (i, (host_hdr, origin)) in unlisted.iter().enumerate() {
        let name = format!("unlisted{i}");
        let res = send(host_hdr, origin.as_deref(), &name).await;
        assert_eq!(res.status, 403, "Host {host_hdr}: {}", res.head);
        assert!(
            contains(&res.body, b"host_not_allowed"),
            "Host {host_hdr}: {}",
            res.head
        );
        assert!(!fx.root.join(&name).exists(), "Host {host_hdr}");
    }

    let malformed = [
        ("no Host", ""),
        ("empty Host", "Host:\r\n"),
        ("two ports", "Host: files.example:1:2\r\n"),
        ("unclosed bracket", "Host: [::1\r\n"),
        ("userinfo", "Host: user@files.example\r\n"),
    ];
    for (i, (what, host_line)) in malformed.iter().enumerate() {
        let name = format!("bad{i}");
        let res = mkdir_with_headers(&fx, &format!("{host_line}{WRITE_HDR}"), &name).await;
        assert!(
            res.status == 403 || res.status == 400,
            "{what}: {}",
            res.head
        );
        assert!(!fx.root.join(&name).exists(), "{what}");
    }
}

#[tokio::test]
async fn the_other_write_guards_hold_on_a_listed_host() {
    let fx = listed_hosts_fixture().await;
    let h = host(&fx);
    let port = h.rsplit(':').next().unwrap().to_string();
    let listed = format!("files.example:{port}");

    let refused = [
        ("no X-Serv-Write", String::new()),
        (
            "foreign Origin",
            format!("{WRITE_HDR}Origin: http://evil.example\r\n"),
        ),
        (
            "foreign Origin, same port",
            format!("{WRITE_HDR}Origin: http://evil.example:{port}\r\n"),
        ),
        ("null Origin", format!("{WRITE_HDR}Origin: null\r\n")),
        (
            "other port",
            format!("{WRITE_HDR}Origin: http://files.example:1\r\n"),
        ),
    ];
    for (i, (what, extra)) in refused.iter().enumerate() {
        let name = format!("guard{i}");
        let res = mkdir_with_headers(&fx, &format!("Host: {listed}\r\n{extra}"), &name).await;
        assert_eq!(res.status, 403, "{what}: {}", res.head);
        assert!(
            contains(&res.body, b"write_disabled"),
            "{what}: {}",
            res.head
        );
        assert!(!fx.root.join(&name).exists(), "{what}");
    }

    // The raw doors need a signed-in caller, and no users are defined: the listed name is
    // answered the same way as an IP address.
    for (method, target, made) in [
        ("PUT", "/raw.txt", "raw.txt"),
        ("PUT", "/dav/raw.txt", "raw.txt"),
        ("MKCOL", "/dav/made", "made"),
    ] {
        let mut statuses = Vec::new();
        for host_hdr in [&h, &listed] {
            let body: &[u8] = if method == "PUT" { b"x" } else { b"" };
            let mut req = format!(
                "{method} {target} HTTP/1.1\r\nHost: {host_hdr}\r\nConnection: close\r\n\
                 Content-Length: {}\r\n\r\n",
                body.len()
            )
            .into_bytes();
            req.extend_from_slice(body);
            let res = raw_bytes(&h, &req).await;
            assert!(
                !(200..300).contains(&res.status),
                "{method} {target}, Host {host_hdr}: {}",
                res.head
            );
            assert!(
                !fx.root.join(made).exists(),
                "{method} {target}, Host {host_hdr}"
            );
            statuses.push(res.status);
        }
        assert_eq!(statuses[0], statuses[1], "{method} {target}");
    }
}

// ---------------------------------------------------------------------------------------
// CORS
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn cors_never_reaches_write_routes() {
    let fx = fixture(|c| {
        c.write = true;
        c.cors = Some(vec!["X-Serv-Write".into(), "Authorization".into()]);
    })
    .await;
    // Read routes do get CORS.
    let res = raw(
        &fx,
        "GET",
        "/__serv/api/list?path=/",
        "Origin: http://evil.example\r\n",
        b"",
    )
    .await;
    assert!(
        res.header("access-control-allow-origin").is_some(),
        "{}",
        res.head
    );

    let no_cors = |res: &Raw, what: &str| {
        assert!(
            !res.head.to_ascii_lowercase().contains("access-control-"),
            "{what}: {}",
            res.head
        );
    };
    for op in [
        "mkdir",
        "rename",
        "move",
        "delete",
        "upload",
        "upload?path=/&name=x",
    ] {
        let target = format!("/__serv/api/fs/{op}");
        let res = raw(
            &fx,
            "OPTIONS",
            &target,
            "Origin: http://evil.example\r\nAccess-Control-Request-Method: POST\r\n\
             Access-Control-Request-Headers: x-serv-write, content-type\r\n",
            b"",
        )
        .await;
        no_cors(&res, &format!("preflight {target}"));
        assert!(!(200..300).contains(&res.status), "preflight {target}");
    }
    let res = raw(
        &fx,
        "POST",
        "/__serv/api/fs/mkdir",
        &format!("{WRITE_HDR}Origin: http://evil.example\r\nContent-Type: application/json\r\n"),
        br#"{"path":"/","name":"pwn"}"#,
    )
    .await;
    assert_eq!(res.status, 403);
    no_cors(&res, "cross-origin mkdir");
    assert!(!fx.root.join("pwn").exists());

    // Even a successful same-origin write carries no CORS headers.
    let res = post_json(&fx, "mkdir", &json!({"path": "/", "name": "made"})).await;
    assert_eq!(res.status, 200);
    no_cors(&res, "same-origin mkdir");
}

// ---------------------------------------------------------------------------------------
// Response headers and content types
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn shell_sends_a_strict_csp() {
    let fx = fixture(|_| {}).await;
    for target in ["/", "/sub/", "/ok.txt?view", "/sub/?browse"] {
        let res = raw(&fx, "GET", target, "Accept: text/html\r\n", b"").await;
        assert_eq!(res.status, 200, "{target}");
        let csp = res
            .header("content-security-policy")
            .unwrap_or_else(|| panic!("{target}: no CSP"));
        let directive = |name: &str| {
            csp.split(';')
                .map(str::trim)
                .find(|d| d.starts_with(&format!("{name} ")))
                .map(str::to_string)
        };
        assert_eq!(
            directive("default-src").as_deref(),
            Some("default-src 'self'")
        );
        let script = directive("script-src").expect("script-src");
        let sources: Vec<&str> = script.split_whitespace().skip(1).collect();
        assert!(
            !sources.contains(&"'unsafe-inline'") && !sources.contains(&"'unsafe-eval'"),
            "{script}"
        );
        assert!(
            !script.contains('*') && !script.contains("data:"),
            "{script}"
        );
        assert_eq!(
            directive("frame-ancestors").as_deref(),
            Some("frame-ancestors 'self'")
        );
        assert_eq!(
            res.header("x-content-type-options").as_deref(),
            Some("nosniff")
        );
    }
}

#[tokio::test]
async fn raw_files_send_nosniff() {
    let fx = fixture(|_| {}).await;
    let full = get(&fx, "/ok.txt").await;
    let etag = full.header("etag").expect("etag");
    for (what, method, extra) in [
        ("200", "GET", String::new()),
        ("HEAD", "HEAD", String::new()),
        ("206", "GET", "Range: bytes=0-1\r\n".to_string()),
        ("304", "GET", format!("If-None-Match: {etag}\r\n")),
        ("download", "GET", String::new()),
    ] {
        let target = if what == "download" {
            "/ok.txt?download"
        } else {
            "/ok.txt"
        };
        let res = raw(&fx, method, target, &extra, b"").await;
        assert_eq!(
            res.header("x-content-type-options").as_deref(),
            Some("nosniff"),
            "{what}: {}",
            res.head
        );
    }
    let noext = {
        write(&fx.root.join("noext"), b"<html><script>alert(1)</script>");
        get(&fx, "/noext").await
    };
    assert_eq!(
        noext.header("content-type").as_deref(),
        Some("application/octet-stream")
    );
    assert_eq!(
        noext.header("x-content-type-options").as_deref(),
        Some("nosniff")
    );
}

#[tokio::test]
async fn svg_with_script_keeps_its_type() {
    let fx = fixture(|_| {}).await;
    let svg =
        br#"<svg xmlns="http://www.w3.org/2000/svg"><script>alert(document.domain)</script></svg>"#;
    write(&fx.root.join("evil.svg"), svg);
    write(&fx.root.join("svg.zip"), &make_zip(&[("evil.svg", svg)]));
    for target in [
        "/evil.svg",
        "/evil.svg?download",
        "/__serv/zip/entry?path=/svg.zip&entry=evil.svg",
    ] {
        let res = get(&fx, target).await;
        assert_eq!(res.status, 200, "{target}");
        assert_eq!(
            res.header("content-type").as_deref(),
            Some("image/svg+xml"),
            "{target}"
        );
        assert_eq!(
            res.header("x-content-type-options").as_deref(),
            Some("nosniff")
        );
    }
    let res = raw(&fx, "GET", "/evil.svg?view", "Accept: text/html\r\n", b"").await;
    assert!(
        res.header("content-security-policy").is_some(),
        "viewer gets the shell"
    );
    assert!(!contains(&res.body, b"alert(document.domain)"));
}

/// A name meant to break out of HTML if any response is ever sniffed or rendered as HTML.
const XSS_NAME: &str = "<script>alert(1)<\\script>&<img src=x onerror=alert(2)>.txt";

fn assert_json_escaped(res: &Raw, what: &str) {
    let text = String::from_utf8_lossy(&res.body);
    assert!(
        !text.contains('<') && !text.contains('>'),
        "{what}: raw angle brackets in {text}"
    );
    assert!(
        res.header("content-type")
            .is_some_and(|c| c.starts_with("application/json")),
        "{what}: {}",
        res.head
    );
    assert_eq!(
        res.header("x-content-type-options").as_deref(),
        Some("nosniff"),
        "{what}"
    );
}

#[tokio::test]
#[cfg_attr(
    windows,
    ignore = "the test file names contain characters Windows rejects (os error 123)"
)]
async fn script_file_names_are_escaped_in_json() {
    let fx = fixture(|c| c.write = true).await;
    write(&fx.root.join(XSS_NAME), b"x");
    write(&fx.root.join("<script>.mp4"), b"v");
    write(&fx.root.join("<script>.en.srt"), &srt(b"line"));
    write(&fx.root.join("x.zip"), &make_zip(&[(XSS_NAME, b"z")]));
    let enc = utf8_percent_encode(XSS_NAME, NON_ALPHANUMERIC).to_string();

    let res = get(&fx, "/__serv/api/list?path=/").await;
    assert_json_escaped(&res, "list");
    let v: Value = serde_json::from_slice(&res.body).unwrap();
    assert!(
        v["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["name"] == XSS_NAME),
        "the name round-trips: {v}"
    );
    let res = raw(&fx, "GET", "/", "Accept: application/json\r\n", b"").await;
    assert_json_escaped(&res, "folder as JSON");

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let res = get(&fx, "/__serv/api/search?q=script").await;
        assert_json_escaped(&res, "search");
        let v: Value = serde_json::from_slice(&res.body).unwrap();
        if v["indexing"] == json!(false) {
            assert!(!v["results"].as_array().unwrap().is_empty(), "{v}");
            break;
        }
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let res = get(&fx, "/__serv/api/zip/list?path=/x.zip").await;
    assert_json_escaped(&res, "zip list");
    let res = get(&fx, "/__serv/api/subtitles?path=/%3Cscript%3E.mp4").await;
    assert_json_escaped(&res, "subtitles");
    let v: Value = serde_json::from_slice(&res.body).unwrap();
    assert_eq!(v["tracks"].as_array().map(Vec::len), Some(1), "{v}");
    let res = get(&fx, &format!("/__serv/api/meta?path=/{enc}")).await;
    assert_json_escaped(&res, "meta");

    let res = post_json(&fx, "mkdir", &json!({"path": "/", "name": "<b>dir</b>"})).await;
    assert_eq!(res.status, 400, "a slash is still refused");
    let res = post_json(&fx, "mkdir", &json!({"path": "/", "name": "<b>dir"})).await;
    assert_eq!(res.status, 200);
    assert_json_escaped(&res, "mkdir");
    let res = upload(&fx, "/", "<i>up.txt", false).await;
    assert_eq!(res.status, 200);
    assert_json_escaped(&res, "upload");
    let res = post_json(
        &fx,
        "rename",
        &json!({"path": "/ok.txt", "newName": "<u>.txt"}),
    )
    .await;
    assert_eq!(res.status, 200);
    assert_json_escaped(&res, "rename");
    let res = post_json(
        &fx,
        "move",
        &json!({"path": "/<u>.txt", "dest": "/<b>dir/"}),
    )
    .await;
    assert_eq!(res.status, 200, "{}", res.head);
    assert_json_escaped(&res, "move");

    // Error messages that echo the request body are escaped too.
    let res = post_json(
        &fx,
        "delete",
        &json!({"path": "/x", "recursive": "<script>alert(1)</script>"}),
    )
    .await;
    assert_eq!(res.status, 400);
    assert_json_escaped(&res, "error");

    // The HTML 404 page escapes the requested path.
    let res = raw(
        &fx,
        "GET",
        "/%3Cscript%3Ealert(1)%3C/script%3E",
        "Accept: text/html\r\n",
        b"",
    )
    .await;
    assert_eq!(res.status, 404);
    assert!(!contains(&res.body, b"<script>alert(1)"));
}

/// A Depth 1 PROPFIND body is XML, so a hostile file name must arrive escaped.
#[tokio::test]
#[cfg_attr(
    windows,
    ignore = "the test file names contain characters Windows rejects (os error 123)"
)]
async fn script_file_names_are_escaped_in_propfind() {
    let fx = fixture(|_| {}).await;
    write(&fx.root.join(XSS_NAME), b"x");
    let res = raw(&fx, "PROPFIND", "/dav/", "Depth: 1\r\n", b"").await;
    assert_eq!(res.status, 207, "{}", res.head);
    let text = String::from_utf8_lossy(&res.body);
    assert!(
        !text.contains("<script>") && !text.contains("<img"),
        "raw markup in {text}"
    );
    assert!(
        text.contains("&lt;script&gt;"),
        "the name is listed escaped: {text}"
    );
}

// ---------------------------------------------------------------------------------------
// WebDAV stays read-only
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn webdav_writes_stay_closed_even_with_write_mode() {
    let fx = fixture(|c| c.write = true).await;
    for method in ["PUT", "DELETE", "MKCOL", "MOVE", "COPY", "PROPPATCH"] {
        let res = raw(
            &fx,
            method,
            "/dav/ok.txt",
            &format!("{WRITE_HDR}Destination: /dav/moved.txt\r\n"),
            b"PWNED",
        )
        .await;
        assert_eq!(res.status, 405, "{method}: {}", res.head);
    }
    assert_eq!(
        std::fs::read(fx.root.join("ok.txt")).unwrap(),
        b"hello world"
    );
    assert!(!fx.root.join("moved.txt").exists());
}

// ---------------------------------------------------------------------------------------
// Raw PUT uploads (`curl -T`)
// ---------------------------------------------------------------------------------------

/// The fixture with one user and `--write`: the raw `PUT` door is on.
async fn put_fixture(f: impl FnOnce(&mut Config)) -> Fx {
    fixture(|c| {
        c.auth = vec![format!("{USER}:{PASS}")];
        c.write = true;
        f(c);
    })
    .await
}

fn auth_line() -> String {
    format!("Authorization: {}\r\n", basic(USER, PASS))
}

/// A `PUT` on a raw path with a valid login. `extra` is whole header lines.
async fn raw_put(fx: &Fx, target: &str, extra: &str, body: &[u8]) -> Raw {
    raw(fx, "PUT", target, &format!("{}{extra}", auth_line()), body).await
}

fn error_code(res: &Raw) -> String {
    let v: Value = serde_json::from_slice(&res.body)
        .unwrap_or_else(|e| panic!("error JSON ({e}): {}", res.head));
    v["error"].as_str().unwrap_or_default().to_string()
}

fn no_access_control(res: &Raw, what: &str) {
    assert!(
        !res.head.to_ascii_lowercase().contains("access-control-"),
        "{what}: {}",
        res.head
    );
}

/// The raw `PUT` rides on browser-held credentials too, so a request a browser says is not
/// same-origin is refused, and nothing is created or replaced.
#[tokio::test]
async fn raw_put_refuses_cross_site_requests() {
    let fx = put_fixture(|_| {}).await;
    let h = host(&fx);
    let (ip, port) = h.rsplit_once(':').expect("host:port");
    // The scheme of `Origin` is not compared, as in the API door's guard 4: serv can't tell
    // whether a proxy in front of it terminates TLS, and one port serves one scheme.
    let cases: Vec<(&str, String)> = vec![
        ("foreign Origin", "Origin: http://evil.example\r\n".into()),
        (
            "foreign Origin, same port",
            format!("Origin: http://evil.example:{port}\r\n"),
        ),
        (
            "same host, other port",
            format!("Origin: http://{ip}:1\r\n"),
        ),
        ("null Origin", "Origin: null\r\n".into()),
        (
            "Sec-Fetch-Site: cross-site",
            "Sec-Fetch-Site: cross-site\r\n".into(),
        ),
        (
            "Sec-Fetch-Site: same-site",
            "Sec-Fetch-Site: same-site\r\n".into(),
        ),
        (
            "Sec-Fetch-Site: nonsense",
            "Sec-Fetch-Site: nonsense\r\n".into(),
        ),
        (
            "cross-site next to a matching Origin",
            format!("Origin: http://{h}\r\nSec-Fetch-Site: cross-site\r\n"),
        ),
        (
            "same-site next to a matching Origin",
            format!("Origin: http://{h}\r\nSec-Fetch-Site: same-site\r\n"),
        ),
        (
            "cross-site next to a foreign Origin",
            "Origin: http://evil.example\r\nSec-Fetch-Site: cross-site\r\n".into(),
        ),
    ];
    for (i, (what, extra)) in cases.iter().enumerate() {
        let new = format!("/new{i}.txt");
        for target in [new.as_str(), "/ok.txt"] {
            let res = raw_put(&fx, target, extra, b"PWNED").await;
            assert_eq!(res.status, 403, "{what} {target}: {}", res.head);
            assert_eq!(error_code(&res), "write_disabled", "{what} {target}");
        }
        assert!(!fx.root.join(&new[1..]).exists(), "{what}: file created");
    }
    assert_eq!(
        std::fs::read(fx.root.join("ok.txt")).unwrap(),
        b"hello world",
        "an existing file was replaced"
    );

    // Not a browser, or a browser on this origin: allowed.
    for (i, extra) in [
        String::new(),
        format!("Origin: http://{h}\r\n"),
        format!("Origin: http://{h}\r\nSec-Fetch-Site: same-origin\r\n"),
        "Sec-Fetch-Site: none\r\n".into(),
        "Sec-Fetch-Site: Same-Origin\r\n".into(),
    ]
    .iter()
    .enumerate()
    {
        let res = raw_put(&fx, &format!("/fine{i}.txt"), extra, b"ok").await;
        assert_eq!(res.status, 201, "{extra:?}: {}", res.head);
        assert_eq!(
            std::fs::read(fx.root.join(format!("fine{i}.txt"))).unwrap(),
            b"ok"
        );
    }
}

/// serv never approves a preflight for a write, with or without `--cors`, and the `PUT`
/// itself, refused or accepted, is never marked readable from another origin.
#[tokio::test]
async fn raw_put_never_gets_cors() {
    type Setup = fn(&mut Config);
    let setups: [(&str, Setup); 5] = [
        ("no --cors", |_| {}),
        ("--cors", |c| c.cors = Some(Vec::new())),
        ("--cors=Authorization", |c| {
            c.cors = Some(vec!["Authorization".into(), "X-Serv-Write".into()])
        }),
        ("--cors and --header ACAO", |c| {
            c.cors = Some(Vec::new());
            c.header = vec![
                "Access-Control-Allow-Origin: *".into(),
                "Access-Control-Allow-Methods: PUT".into(),
            ];
        }),
        ("--header ACAO alone", |c| {
            c.header = vec![
                "Access-Control-Allow-Origin: *".into(),
                "Access-Control-Allow-Methods: PUT".into(),
            ];
        }),
    ];
    for (what, setup) in setups {
        let fx = put_fixture(setup).await;
        let operator_headers = what.contains("--header");
        let preflight = "Origin: http://evil.example\r\nAccess-Control-Request-Method: PUT\r\n\
                         Access-Control-Request-Headers: authorization\r\n";
        for target in ["/new.txt", "/ok.txt", "/sub/deep/new.txt"] {
            // A browser sends no credentials with a preflight, and the gate refuses it. With a
            // login, it gets past the gate and is still not approved.
            for (login, expect) in [(false, 401), (true, 405)] {
                let extra = if login {
                    format!("{}{preflight}", auth_line())
                } else {
                    preflight.to_string()
                };
                let res = raw(&fx, "OPTIONS", target, &extra, b"").await;
                assert_eq!(
                    res.status, expect,
                    "{what} {target} login={login}: {}",
                    res.head
                );
                if !operator_headers {
                    no_access_control(&res, &format!("{what} preflight {target}"));
                }
            }
            // The preflight for another method on the same path is not special.
            let res = raw_put(&fx, target, "Origin: http://evil.example\r\n", b"x").await;
            assert_eq!(res.status, 403, "{what} {target}: {}", res.head);
            if !operator_headers {
                no_access_control(&res, &format!("{what} cross-origin PUT {target}"));
            }
        }
        let res = raw_put(&fx, "/made.txt", "", b"x").await;
        assert_eq!(res.status, 201, "{what}: {}", res.head);
        if !operator_headers {
            no_access_control(&res, &format!("{what} accepted PUT"));
        }
        let res = raw_put(&fx, "/made.txt", "", b"y").await;
        assert_eq!(res.status, 204, "{what}: {}", res.head);
        if !operator_headers {
            no_access_control(&res, &format!("{what} replacing PUT"));
        }
        assert!(!fx.root.join("new.txt").exists(), "{what}");
        assert!(!fx.root.join("sub/deep").exists(), "{what}");
        assert_eq!(
            std::fs::read(fx.root.join("ok.txt")).unwrap(),
            b"hello world",
            "{what}"
        );

        // Reads keep their CORS headers where `--cors` is on.
        if what.starts_with("--cors") {
            let res = raw(
                &fx,
                "GET",
                "/ok.txt",
                &format!("{}Origin: http://evil.example\r\n", auth_line()),
                b"",
            )
            .await;
            assert!(
                res.header("access-control-allow-origin").is_some(),
                "{what}: {}",
                res.head
            );
        }
    }
}

/// DNS rebinding: a page on `evil.example` that resolves to serv is same-origin, but a browser
/// holds no login for that name, so the request is anonymous and the raw door never takes it.
#[tokio::test]
async fn raw_put_refuses_rebound_hosts_and_anonymous_callers() {
    let fx = put_fixture(|_| {}).await;
    let h = host(&fx);
    let port = h.rsplit(':').next().unwrap().to_string();
    for host_hdr in [
        "evil.example".to_string(),
        format!("evil.example:{port}"),
        format!("127.0.0.1.evil.example:{port}"),
        format!("127.0.0.1.nip.io:{port}"),
        format!("localhost.evil.example:{port}"),
    ] {
        for origin in [None, Some(format!("http://{host_hdr}"))] {
            let origin_line = origin
                .as_ref()
                .map(|o| format!("Origin: {o}\r\n"))
                .unwrap_or_default();
            let req = format!(
                "PUT /rebound.txt HTTP/1.1\r\nHost: {host_hdr}\r\nConnection: close\r\n\
                 {origin_line}Content-Length: 5\r\n\r\nPWNED"
            );
            let res = raw_bytes(&h, req.as_bytes()).await;
            assert_eq!(res.status, 401, "Host {host_hdr} {origin:?}: {}", res.head);
            assert!(!fx.root.join("rebound.txt").exists(), "Host {host_hdr}");
        }
    }

    // A cookie is not a login: nothing in serv turns one into a signed-in caller.
    for cookie in [
        "session=x",
        "serv_session=abc; sid=1",
        "Authorization=Basic",
    ] {
        let res = raw(
            &fx,
            "PUT",
            "/cookie.txt",
            &format!("Cookie: {cookie}\r\n"),
            b"PWNED",
        )
        .await;
        assert_eq!(res.status, 401, "{cookie}: {}", res.head);
        assert!(res.header("www-authenticate").is_some(), "{cookie}");
        assert!(!fx.root.join("cookie.txt").exists(), "{cookie}");
    }

    // A wrong password is not an anonymous caller either.
    for bad in [basic(USER, "wrong"), basic("wrong", PASS), "Basic".into()] {
        let res = raw(
            &fx,
            "PUT",
            "/bad.txt",
            &format!("Authorization: {bad}\r\n"),
            b"PWNED",
        )
        .await;
        assert_eq!(res.status, 401, "{bad}: {}", res.head);
        assert!(!fx.root.join("bad.txt").exists(), "{bad}");
    }
}

/// With no login on the server the door doesn't exist: the answer is the old 405.
#[tokio::test]
async fn raw_put_does_not_exist_without_a_login() {
    let fx = fixture(|c| c.write = true).await;
    for extra in [
        "",
        WRITE_HDR,
        "Origin: http://evil.example\r\n",
        "Authorization: Basic YWxpY2U6czNjcmV0\r\n",
    ] {
        let res = raw(&fx, "PUT", "/pwn.txt", extra, b"PWNED").await;
        assert_eq!(res.status, 405, "{extra:?}: {}", res.head);
        assert_eq!(res.header("allow").as_deref(), Some("GET, HEAD"));
        assert!(!fx.root.join("pwn.txt").exists(), "{extra:?}");
    }
    let res = raw(&fx, "PUT", "/new/dir/pwn.txt", "", b"PWNED").await;
    assert_eq!(res.status, 405);
    assert!(!fx.root.join("new").exists());
}

/// The traversal and symlink payloads of the read and write suites, as raw `PUT` targets with
/// a valid login. Whatever else they do (a name like `/etc/passwd` is an ordinary path inside
/// the root), nothing outside the root changes, and every one that climbs out or goes through
/// an escaping link is refused.
#[tokio::test]
async fn raw_put_never_leaves_the_root() {
    for follow in [false, true] {
        let fx = put_fixture(|c| c.follow_external_symlinks = follow).await;
        let before = snapshot_outside(&fx.outer);
        let must_refuse = |p: &str| {
            let decoded = percent_encoding::percent_decode_str(p).decode_utf8_lossy();
            decoded
                .split(['/', '\\'])
                .any(|seg| seg == ".." || seg.contains('\0'))
        };
        let symlinks = symlink_payloads();
        let mut payloads = traversal_payloads(&fx.outer);
        payloads.extend(symlinks.clone());
        let mut failures = Vec::new();
        for p in &payloads {
            let res = raw_put(&fx, p, "", b"PWNED").await;
            if res.status == 0 || res.status >= 500 {
                failures.push(format!("PUT {p}: status {}", res.status));
            }
            // The escaping links exist only in the Unix fixture; on Windows these names are
            // ordinary paths inside the root, so only the climbing payloads must be refused.
            let refused = must_refuse(p) || (cfg!(unix) && symlinks.contains(p));
            if refused && (200..300).contains(&res.status) {
                failures.push(format!("PUT {p}: status {}", res.status));
            }
            if res.leaks() {
                failures.push(format!("PUT {p}: leaked"));
            }
        }
        assert!(failures.is_empty(), "follow={follow}: {failures:#?}");
        assert_eq!(
            std::fs::read(fx.outer.join("sentinel.txt")).unwrap(),
            SENTINEL,
            "follow={follow}"
        );
        assert_eq!(
            snapshot_outside(&fx.outer),
            before,
            "follow={follow}: outside changed"
        );
        #[cfg(unix)]
        {
            for link in ["esc_file", "esc.png", "esc.zip", "video.en.srt"] {
                assert!(
                    fx.root.join(link).symlink_metadata().unwrap().is_symlink(),
                    "follow={follow}: {link} was replaced"
                );
            }
        }
        // Without the links the same names are plain uploads, and they land inside the root.
        #[cfg(windows)]
        {
            for name in [
                "esc_file",
                "esc.png",
                "sub/up/sentinel.txt",
                "sub/up/outside/secret.txt",
            ] {
                assert_eq!(
                    std::fs::read(fx.root.join(name)).unwrap(),
                    b"PWNED",
                    "follow={follow}: {name} did not land inside the root"
                );
            }
        }
    }
}

/// `reqwest` normalises `..` away, so these go over a raw socket: the dot segments reach the
/// server as written, and a raw `PUT` refuses them with a 400 before the body is read.
#[tokio::test]
async fn raw_put_dot_dot_targets_are_refused() {
    let fx = put_fixture(|_| {}).await;
    let before = snapshot_outside(&fx.outer);
    for target in [
        "/../pwn.txt",
        "/../sentinel.txt",
        "/%2e%2e/pwn.txt",
        "/%2E%2E/pwn.txt",
        "/.%2e/pwn.txt",
        "/%2e./pwn.txt",
        "/..%2fpwn.txt",
        "/%2e%2e%2fpwn.txt",
        "/sub/../../pwn.txt",
        "/sub/%2e%2e/%2e%2e/pwn.txt",
        "/sub/up/../../pwn.txt",
        "/..\\pwn.txt",
        "/..%5cpwn.txt",
    ] {
        let res = raw_put(&fx, target, "", b"PWNED").await;
        assert_eq!(res.status, 400, "PUT {target}: {}", res.head);
        assert_eq!(error_code(&res), "bad_request", "PUT {target}");
        assert!(!fx.root.join("pwn.txt").exists(), "{target}");
    }
    assert_eq!(snapshot_outside(&fx.outer), before);
    assert_eq!(
        std::fs::read(fx.outer.join("sentinel.txt")).unwrap(),
        SENTINEL
    );
}

/// A refused request never gets `100 Continue`, so a client that sent `Expect: 100-continue`
/// never sends the file.
#[tokio::test]
async fn raw_put_refuses_before_asking_for_the_body() {
    let fx = put_fixture(|_| {}).await;
    let h = host(&fx);
    let cases = [
        ("no credentials", String::new(), 401),
        (
            "wrong password",
            format!("Authorization: {}\r\n", basic(USER, "wrong")),
            401,
        ),
        (
            "foreign Origin",
            format!("{}Origin: http://evil.example\r\n", auth_line()),
            403,
        ),
        (
            "cross-site",
            format!("{}Sec-Fetch-Site: cross-site\r\n", auth_line()),
            403,
        ),
        (
            "content-range",
            format!("{}Content-Range: bytes 0-4/5\r\n", auth_line()),
            400,
        ),
        ("a dot-dot name", auth_line(), 400),
    ];
    for (what, extra, status) in cases {
        let target = if what == "a dot-dot name" {
            "/%2e%2e/pwn.txt"
        } else {
            "/expect.txt"
        };
        // The head only: the body is never sent.
        let req = format!(
            "PUT {target} HTTP/1.1\r\nHost: {h}\r\nConnection: close\r\n{extra}\
             Expect: 100-continue\r\nContent-Length: 5\r\n\r\n"
        );
        let res = raw_bytes_within(&h, req.as_bytes(), Duration::from_secs(5)).await;
        assert_eq!(res.status, status, "{what}: {}", res.head);
        assert!(!res.head.contains("100 Continue"), "{what}: {}", res.head);
        assert!(!fx.root.join("expect.txt").exists(), "{what}");
    }
}

/// `/dav` is read-only while write mode is off, even for a signed-in caller: the 405 of a
/// read-only mount, whatever the plain path does.
#[tokio::test]
async fn raw_put_leaves_webdav_read_only_without_write_mode() {
    let fx = fixture(|c| {
        c.auth = vec![format!("{USER}:{PASS}")];
    })
    .await;
    for target in ["/dav/ok.txt", "/dav/new.txt", "/dav/sub/new.txt", "/dav/"] {
        let res = raw_put(&fx, target, "", b"PWNED").await;
        assert_eq!(res.status, 405, "{target}: {}", res.head);
        assert_eq!(
            res.header("allow").as_deref(),
            Some("OPTIONS, GET, HEAD, PROPFIND"),
            "{target}"
        );
    }
    assert_eq!(
        std::fs::read(fx.root.join("ok.txt")).unwrap(),
        b"hello world"
    );
    assert!(!fx.root.join("new.txt").exists());
    assert!(!fx.root.join("sub/new.txt").exists());
}

/// With write mode on, a signed-in `PUT` under `/dav/` is the WebDAV `PUT`: it saves into the
/// folder the URL names and never creates folders, while the plain path keeps its own door.
#[tokio::test]
async fn a_signed_in_put_under_dav_is_the_webdav_put() {
    let fx = put_fixture(|_| {}).await;
    let res = raw_put(&fx, "/dav/ok.txt", "", b"replaced").await;
    assert_eq!(res.status, 204, "{}", res.head);
    assert_eq!(std::fs::read(fx.root.join("ok.txt")).unwrap(), b"replaced");
    let res = raw_put(&fx, "/dav/new.txt", "", b"fresh").await;
    assert_eq!(res.status, 201, "{}", res.head);
    assert_eq!(res.header("location").as_deref(), Some("/dav/new.txt"));
    // No folders are created on the way.
    let res = raw_put(&fx, "/dav/nope/new.txt", "", b"x").await;
    assert_eq!(res.status, 409, "{}", res.head);
    assert!(!fx.root.join("nope").exists());
    let res = raw_put(&fx, "/dav/", "", b"x").await;
    assert_eq!(res.status, 400, "{}", res.head);
    // The plain path takes the upload.
    let res = raw_put(&fx, "/plain.txt", "", b"fine").await;
    assert_eq!(res.status, 201, "{}", res.head);
}

/// The internal prefix is the router's, never an upload.
#[tokio::test]
async fn raw_put_never_writes_under_the_internal_prefix() {
    let fx = put_fixture(|_| {}).await;
    for target in ["/__serv/x.txt", "/__serv/assets/x.txt", "/__serv/api/x.txt"] {
        let res = raw_put(&fx, target, "", b"PWNED").await;
        assert!(
            res.status == 404 || res.status == 405,
            "{target}: {}",
            res.head
        );
        assert!(!fx.root.join("__serv").exists(), "{target}");
    }
    // An encoded name slips past the router and decodes to the same folder, which would hold
    // files the internal routes shadow. It is refused (403) the way the API refuses the name.
    for target in [
        "/%5F%5Fserv/x.txt",
        "/%5f%5fserv/assets/x.txt",
        "/__%73erv/x.txt",
        "/./%5F%5Fserv/x.txt",
        "/a/../%5F%5Fserv/x.txt",
        "//%5F%5Fserv/x.txt",
    ] {
        let res = raw_put(&fx, target, "", b"PWNED").await;
        assert!(
            res.status == 403 || (target.contains("..") && res.status == 400),
            "{target}: {}",
            res.head
        );
        assert!(!fx.root.join("__serv").exists(), "{target}");
    }
    // The mount's name is reserved the same way while WebDAV is on.
    for target in ["/%64av/x.txt", "/dav%2Fx.txt", "/d%61v/sub/x.txt"] {
        let res = raw_put(&fx, target, "", b"PWNED").await;
        assert!(res.status == 403, "{target}: {}", res.head);
    }
    assert!(!fx.root.join("dav").exists());
}

/// The API door refuses the same names: `name` and `path` reach the same code.
#[tokio::test]
async fn api_upload_never_writes_under_the_internal_prefix() {
    let fx = put_fixture(|_| {}).await;
    for q in [
        "path=/&name=__serv/x.txt",
        "path=/&name=__serv/sub/x.txt",
        "path=/__serv&name=x.txt",
        "path=/__serv/&name=x.txt",
        "path=/&name=dav/x.txt",
    ] {
        let res = raw(
            &fx,
            "PUT",
            &format!("/__serv/api/fs/upload?{q}"),
            &format!("{}{WRITE_HDR}", auth_line()),
            b"PWNED",
        )
        .await;
        assert_eq!(res.status, 403, "{q}: {}", res.head);
        assert_eq!(error_code(&res), "forbidden", "{q}");
    }
    assert!(!fx.root.join("__serv").exists());
    assert!(!fx.root.join("dav").exists());
}

// ---------------------------------------------------------------------------------------
// Resumable uploads (`PATCH` with `Upload-Offset`)
// ---------------------------------------------------------------------------------------

/// `Upload-Offset` and `Upload-Length` header lines.
fn up_hdrs(offset: u64, length: u64) -> String {
    format!("Upload-Offset: {offset}\r\nUpload-Length: {length}\r\n")
}

/// An API-door request on `fs/upload` with a valid login and `X-Serv-Write`. `path` is still
/// percent-encoded, `name` is encoded here, `q` is extra query text such as `&onConflict=rename`
/// and `extra` is whole header lines.
async fn api_resume(
    fx: &Fx,
    method: &str,
    (path, name): (&str, &str),
    q: &str,
    extra: &str,
    body: &[u8],
) -> Raw {
    let name = utf8_percent_encode(name, NON_ALPHANUMERIC);
    raw(
        fx,
        method,
        &format!("/__serv/api/fs/upload?path={path}&name={name}{q}"),
        &format!("{}{WRITE_HDR}{extra}", auth_line()),
        body,
    )
    .await
}

/// An API-door `PATCH` that starts at `offset` of a file of `length` bytes.
async fn api_patch(
    fx: &Fx,
    (path, name): (&str, &str),
    (offset, length): (u64, u64),
    body: &[u8],
) -> Raw {
    api_resume(
        fx,
        "PATCH",
        (path, name),
        "",
        &up_hdrs(offset, length),
        body,
    )
    .await
}

/// A raw-door `PATCH` with a valid login.
async fn raw_patch(
    fx: &Fx,
    target: &str,
    (offset, length): (u64, u64),
    extra: &str,
    body: &[u8],
) -> Raw {
    let extra = format!("{}{}{extra}", auth_line(), up_hdrs(offset, length));
    raw(fx, "PATCH", target, &extra, body).await
}

/// A raw-door `HEAD /<path>?upload` with a valid login.
async fn raw_upload_head(fx: &Fx, path: &str) -> Raw {
    raw(fx, "HEAD", &format!("{path}?upload"), &auth_line(), b"").await
}

/// A request head that announces `len` body bytes and asks for `100 Continue`, with no body
/// sent. A server that refuses answers at once; one that accepts waits for the body.
async fn head_only(fx: &Fx, method: &str, target: &str, extra: &str, len: usize) -> Raw {
    let h = host(fx);
    let req = format!(
        "{method} {target} HTTP/1.1\r\nHost: {h}\r\nConnection: close\r\n{extra}\
         Expect: 100-continue\r\nContent-Length: {len}\r\n\r\n"
    );
    raw_bytes_within(&h, req.as_bytes(), Duration::from_secs(5)).await
}

fn client_error(res: &Raw) -> bool {
    (400..500).contains(&res.status)
}

fn offset_header(res: &Raw) -> Option<u64> {
    res.header("upload-offset").and_then(|v| v.parse().ok())
}

/// The name of the partial that `user` (`None` is anonymous) gets for `name` and `token`.
fn part_of(user: Option<&str>, name: &str, token: Option<&str>) -> String {
    let caller = match user {
        Some(u) => serv::access::Caller::User(u.into()),
        None => serv::access::Caller::Anonymous,
    };
    serv::write::partial::part_name(&caller, name, token)
}

/// Every entry under `dir` named like a partial, links not followed, skipping `skip`.
fn parts_under(dir: &Path, skip: Option<&Path>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in rd.flatten() {
        let p = e.path();
        if skip == Some(p.as_path()) {
            continue;
        }
        if e.file_name().to_string_lossy().starts_with(".serv-upload-") {
            out.push(p.clone());
        }
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            out.extend(parts_under(&p, skip));
        }
    }
    out
}

/// Nothing outside the root changed, and no partial landed there.
fn assert_contained(fx: &Fx, before: &BTreeMap<PathBuf, Vec<u8>>, what: &str) {
    assert_eq!(
        &snapshot_outside(&fx.outer),
        before,
        "{what}: outside changed"
    );
    let strays = parts_under(&fx.outer, Some(&fx.root));
    assert!(strays.is_empty(), "{what}: partials outside: {strays:?}");
    assert_eq!(
        std::fs::read(fx.outer.join("sentinel.txt")).unwrap(),
        SENTINEL,
        "{what}: sentinel changed"
    );
}

/// Whether a still-encoded path climbs with `..` (or holds a NUL) once decoded.
fn climbs(p: &str) -> bool {
    percent_encoding::percent_decode_str(p)
        .decode_utf8_lossy()
        .split(if cfg!(windows) {
            &['/', '\\'][..]
        } else {
            &['/'][..]
        })
        .any(|seg| seg == ".." || seg.contains('\0'))
}

/// Traversal and escaping links, as the `path` and `name` of the API door and as the target of
/// the raw door, for `PATCH`, `HEAD` and `DELETE`: nothing is created, read or removed outside
/// the root, and what climbs out or goes through an escaping folder link is refused.
#[tokio::test]
async fn resumable_uploads_never_leave_the_root() {
    for follow in [false, true] {
        let fx = put_fixture(|c| c.follow_external_symlinks = follow).await;
        let before = snapshot_outside(&fx.outer);
        let mut failures = Vec::new();
        let mut note = |what: String, res: &Raw, refused: bool| {
            if res.leaks() || res.status == 0 || res.status >= 500 {
                failures.push(format!("{what}: status {}", res.status));
            }
            if refused && (200..300).contains(&res.status) {
                failures.push(format!("{what}: accepted ({})", res.status));
            }
        };

        let mut payloads = traversal_payloads(&fx.outer);
        payloads.extend(symlink_payloads());
        // Files inside an escaping folder link: only meaningful where the links exist.
        let through_link = |p: &str| {
            cfg!(unix)
                && ["/esc_dir/", "/sub/up/"]
                    .iter()
                    .any(|l| p.starts_with(l) && p.len() > l.len())
        };

        for p in &payloads {
            // API door, `path`.
            let folder_link = cfg!(unix)
                && ["/esc_dir/", "/esc_dir", "/sub/up/", "/sub/up/outside/"].contains(&p.as_str());
            let refused = climbs(p) || through_link(p) || folder_link;
            let res = api_patch(&fx, (p, "pwn.bin"), (0, 10), b"PWNED").await;
            if !client_error(&res) {
                note(format!("PATCH path={p}: not a 4xx"), &res, true);
            }
            for method in ["HEAD", "DELETE"] {
                let res = api_resume(&fx, method, (p, "pwn.bin"), "", "", b"").await;
                note(format!("{method} path={p}"), &res, refused);
            }
            // Raw door, the path itself.
            if p.starts_with('/') {
                let refused = climbs(p) || through_link(p);
                let res = raw_patch(&fx, p, (0, 10), "", b"PWNED").await;
                note(format!("raw PATCH {p}"), &res, refused);
                let res = raw_upload_head(&fx, p).await;
                note(format!("raw HEAD {p}?upload"), &res, refused);
            }
        }

        // API door, `name`: the names writes must never accept, and names through links.
        let mut names = bad_names(&fx.outer);
        names.extend(["../../sentinel.txt", "sub/../../pwn", "./../pwn"].map(String::from));
        #[cfg(unix)]
        names.extend(["esc_dir/pwn", "sub/up/pwn", "sub/up/outside/pwn"].map(String::from));
        for n in &names {
            for q in ["", "&onConflict=overwrite", "&onConflict=rename"] {
                let res = api_resume(&fx, "PATCH", ("/", n), q, &up_hdrs(0, 10), b"PWNED").await;
                if !client_error(&res) {
                    note(format!("PATCH name={n:?}{q}: not a 4xx"), &res, true);
                }
            }
            for method in ["HEAD", "DELETE"] {
                let res = api_resume(&fx, method, ("/", n), "", "", b"").await;
                note(format!("{method} name={n:?}"), &res, true);
            }
        }
        // Names that decode to a way out once, as the query carries them.
        for n in [
            "..%2fpwn.bin",
            "%2e%2e%2fpwn.bin",
            "%2e%2e/pwn.bin",
            ".%2e/pwn.bin",
            "..%5cpwn.bin",
            "%2fabs.bin",
            "a%00b.bin",
            "sub%2f..%2f..%2fpwn.bin",
        ] {
            let url = format!("/__serv/api/fs/upload?path=/&name={n}");
            let extra = format!("{}{WRITE_HDR}{}", auth_line(), up_hdrs(0, 10));
            let res = raw(&fx, "PATCH", &url, &extra, b"PWNED").await;
            if !client_error(&res) {
                note(format!("PATCH name={n}: not a 4xx"), &res, true);
            }
            for method in ["HEAD", "DELETE"] {
                let res = raw(&fx, method, &url, &extra, b"").await;
                note(format!("{method} name={n}"), &res, true);
            }
        }
        #[cfg(unix)]
        {
            // A file link at the target name: the link is replaced or refused, never followed.
            let res = api_resume(
                &fx,
                "PATCH",
                ("/", "esc_file"),
                "&onConflict=overwrite",
                &up_hdrs(0, 10),
                b"PWNED",
            )
            .await;
            note("PATCH name=esc_file overwrite".into(), &res, true);
            let res = raw_patch(&fx, "/esc_file", (0, 10), "", b"PWNED").await;
            note("raw PATCH /esc_file".into(), &res, true);
        }

        // Dot segments reach serv as written: the raw door refuses them with a 400.
        for target in [
            "/../pwn.bin",
            "/%2e%2e/pwn.bin",
            "/%2E%2E/pwn.bin",
            "/.%2e/pwn.bin",
            "/..%2fpwn.bin",
            "/%2e%2e%2fpwn.bin",
            "/sub/../../pwn.bin",
            "/sub/up/../../pwn.bin",
            "/..\\pwn.bin",
            "/..%5cpwn.bin",
        ] {
            let res = raw_patch(&fx, target, (0, 10), "", b"PWNED").await;
            assert_eq!(res.status, 400, "PATCH {target}: {}", res.head);
            assert_eq!(error_code(&res), "bad_request", "PATCH {target}");
            let res = raw_upload_head(&fx, target).await;
            assert_eq!(res.status, 400, "HEAD {target}?upload: {}", res.head);
            let res = raw(&fx, "DELETE", target, &auth_line(), b"").await;
            assert!(!(200..300).contains(&res.status), "DELETE {target}");
        }

        assert!(failures.is_empty(), "follow={follow}: {failures:#?}");
        assert_contained(&fx, &before, &format!("follow={follow}"));
        assert!(!fx.root.join("pwn.bin").exists(), "follow={follow}");
        #[cfg(unix)]
        for link in ["esc_file", "esc.png", "esc.zip", "video.en.srt", "esc_dir"] {
            assert!(
                fx.root.join(link).symlink_metadata().unwrap().is_symlink(),
                "follow={follow}: {link} was replaced"
            );
        }
    }
}

/// A link planted at the partial's own path is never opened, read or written through: the
/// upload is refused and what the link points at stays as it was.
#[cfg(unix)]
#[tokio::test]
async fn a_link_at_the_partials_path_is_never_followed() {
    for follow in [false, true] {
        let fx = put_fixture(|c| c.follow_external_symlinks = follow).await;
        let outside = fx.outer.join("outside");
        let before = snapshot_outside(&fx.outer);
        let in_root = fx.root.join("ok.txt");
        let targets: Vec<(&str, PathBuf)> = vec![
            ("an existing outside file", outside.join("secret.txt")),
            ("a missing outside file", outside.join("planted.bin")),
            ("an outside folder", outside.clone()),
            ("a file in the root", in_root.clone()),
            ("a missing file in the root", fx.root.join("planted.bin")),
        ];
        for (i, (what, target)) in targets.iter().enumerate() {
            for token in [None, Some("tk")] {
                let name = format!("pwn{i}{}.bin", token.unwrap_or(""));
                let part = fx.root.join(part_of(Some(USER), &name, token));
                symlink(target, &part);
                let tok = token
                    .map(|t| format!("Upload-Token: {t}\r\n"))
                    .unwrap_or_default();
                let case = format!("follow={follow} {what} token={token:?}");

                for offset in [0u64, 5] {
                    let res = api_resume(
                        &fx,
                        "PATCH",
                        ("/", &name),
                        "",
                        &format!("{}{tok}", up_hdrs(offset, 10)),
                        b"PWNED",
                    )
                    .await;
                    assert_eq!(res.status, 403, "{case} API PATCH @{offset}: {}", res.head);
                    let res =
                        raw_patch(&fx, &format!("/{name}"), (offset, 10), &tok, b"PWNED").await;
                    assert_eq!(res.status, 403, "{case} raw PATCH @{offset}: {}", res.head);
                }
                let res = api_resume(&fx, "HEAD", ("/", &name), "", &tok, b"").await;
                assert_eq!(res.status, 403, "{case} API HEAD: {}", res.head);
                let res = raw(
                    &fx,
                    "HEAD",
                    &format!("/{name}?upload"),
                    &format!("{}{tok}", auth_line()),
                    b"",
                )
                .await;
                assert_eq!(res.status, 403, "{case} raw HEAD: {}", res.head);
                // Cancel may drop the link or leave it, but never touches what it points at.
                let res = api_resume(&fx, "DELETE", ("/", &name), "", &tok, b"").await;
                assert!(res.status < 500, "{case} DELETE: {}", res.head);

                assert!(!fx.root.join(&name).exists(), "{case}: file created");
                std::fs::remove_file(&part).ok();
            }
        }
        assert_contained(&fx, &before, &format!("follow={follow}"));
        assert_eq!(std::fs::read(&in_root).unwrap(), b"hello world");
        assert_eq!(std::fs::read(outside.join("secret.txt")).unwrap(), SENTINEL);
        assert!(!outside.join("planted.bin").exists());
        assert!(!fx.root.join("planted.bin").exists());
        assert!(parts_under(&fx.root, None).is_empty(), "follow={follow}");
    }
}

/// Cancelling an upload removes only that caller's partial of that name and token: never a real
/// file, a folder, a link, another caller's partial, nor anything named like a partial.
#[tokio::test]
async fn cancelling_removes_only_the_callers_own_partial() {
    let fx = fixture(|c| {
        c.auth = vec![format!("{USER}:{PASS}"), "bob:pw-bob".to_string()];
        c.write = true;
    })
    .await;
    let before = snapshot_outside(&fx.outer);
    let bob = |extra: String| {
        format!(
            "Authorization: {}\r\n{WRITE_HDR}{extra}",
            basic("bob", "pw-bob")
        )
    };
    let target = |name: &str| format!("/__serv/api/fs/upload?path=/&name={name}");

    let res = api_patch(&fx, ("/", "mine.bin"), (0, 10), b"AAAAA").await;
    assert_eq!(res.status, 204, "{}", res.head);
    assert_eq!(offset_header(&res), Some(5));
    let res = raw(
        &fx,
        "PATCH",
        &target("mine.bin"),
        &bob(up_hdrs(0, 10)),
        b"BBB",
    )
    .await;
    assert_eq!(res.status, 204, "{}", res.head);
    assert_eq!(offset_header(&res), Some(3));
    let alice_part = fx.root.join(part_of(Some(USER), "mine.bin", None));
    let bob_part = fx.root.join(part_of(Some("bob"), "mine.bin", None));
    assert_eq!(std::fs::read(&alice_part).unwrap(), b"AAAAA");
    assert_eq!(std::fs::read(&bob_part).unwrap(), b"BBB");
    let bob_name = part_of(Some("bob"), "mine.bin", None);

    // Each caller sees only their own offset, and cannot append to the other's bytes.
    let res = api_resume(&fx, "HEAD", ("/", "mine.bin"), "", "", b"").await;
    assert_eq!(offset_header(&res), Some(5), "{}", res.head);
    let res = api_patch(&fx, ("/", "mine.bin"), (3, 10), b"XX").await;
    assert_eq!(res.status, 409, "{}", res.head);
    assert_eq!(offset_header(&res), Some(5));
    assert_eq!(std::fs::read(&bob_part).unwrap(), b"BBB");

    // Names that are not that caller's partial: real files, folders, links, the other caller's
    // partial by its own name, other tokens, and ways out of the root.
    let mut names: Vec<String> = ["ok.txt", "sub", "sub/inner.txt", "big.bin", "pic.png"]
        .map(String::from)
        .to_vec();
    names.extend([bob_name.clone(), part_of(Some(USER), "mine.bin", None)]);
    names.extend(
        [
            "../sentinel.txt",
            "../outside/secret.txt",
            "/abs",
            "a\\b",
            "x\0y",
        ]
        .map(String::from),
    );
    #[cfg(unix)]
    names.extend(
        [
            "esc_file",
            "esc_dir",
            "esc_dir/secret.txt",
            "sub/up/sentinel.txt",
        ]
        .map(String::from),
    );
    for n in &names {
        let res = api_resume(&fx, "DELETE", ("/", n), "", "", b"").await;
        assert!(res.status < 500, "DELETE {n:?}: {}", res.head);
        assert_eq!(
            std::fs::read(&bob_part).unwrap(),
            b"BBB",
            "DELETE {n:?} touched another caller's partial"
        );
    }
    assert_eq!(std::fs::read(&alice_part).unwrap(), b"AAAAA");
    for f in ["ok.txt", "big.bin", "pic.png", "sub/inner.txt"] {
        assert!(fx.root.join(f).is_file(), "{f} was removed");
    }
    assert!(fx.root.join("sub").is_dir());
    #[cfg(unix)]
    for link in ["esc_file", "esc_dir"] {
        assert!(fx.root.join(link).symlink_metadata().unwrap().is_symlink());
    }

    // Another token is another upload: it removes nothing of the token-less partial.
    let res = api_resume(
        &fx,
        "DELETE",
        ("/", "mine.bin"),
        "",
        "Upload-Token: other\r\n",
        b"",
    )
    .await;
    assert_eq!(res.status, 204, "{}", res.head);
    assert_eq!(std::fs::read(&alice_part).unwrap(), b"AAAAA");

    // The caller's own partial goes; the other caller's stays.
    let res = api_resume(&fx, "DELETE", ("/", "mine.bin"), "", "", b"").await;
    assert_eq!(res.status, 204, "{}", res.head);
    assert!(!alice_part.exists(), "own partial not removed");
    assert_eq!(std::fs::read(&bob_part).unwrap(), b"BBB");

    // No sign-in, or a wrong password, removes nothing.
    for auth in ["", &format!("Authorization: {}\r\n", basic("bob", "wrong"))] {
        let res = raw(
            &fx,
            "DELETE",
            &target("mine.bin"),
            &format!("{auth}{WRITE_HDR}"),
            b"",
        )
        .await;
        assert_eq!(res.status, 401, "{auth:?}: {}", res.head);
    }
    // The raw door has no cancel: a `DELETE` on a path is not an upload operation.
    for path in ["/ok.txt".to_string(), format!("/{bob_name}")] {
        let res = raw(&fx, "DELETE", &path, &auth_line(), b"").await;
        assert_eq!(res.status, 405, "DELETE {path}: {}", res.head);
    }
    assert!(fx.root.join("ok.txt").is_file());
    assert_eq!(std::fs::read(&bob_part).unwrap(), b"BBB");
    assert_contained(&fx, &before, "cancel");
}

/// A partial exists on disk but is no file at all to any read route: not served, listed,
/// searched, sized, archived, mounted over WebDAV, thumbnailed or described, and the upload
/// routes cannot be aimed at it by its own name.
#[tokio::test]
async fn partials_are_unreadable_on_every_route() {
    const MARKER: &[u8] = b"PARTIAL-MARKER-7f3a9c";
    let fx = put_fixture(|_| {}).await;
    let auth = auth_line();
    let get_auth = |target: String, method: &'static str, extra: &'static str| {
        let (fx, auth) = (&fx, auth.clone());
        async move { raw(fx, method, &target, &format!("{auth}{extra}"), b"").await }
    };
    let sizes_before = get_auth("/__serv/api/size?path=/".into(), "GET", "").await;
    assert_eq!(sizes_before.status, 200, "{}", sizes_before.head);

    let mut parts = Vec::new();
    for (folder, name) in [("/", "secret.bin"), ("/sub/", "deep.bin")] {
        let res = api_resume(
            &fx,
            "PATCH",
            (folder, name),
            "",
            &format!("{}Upload-Token: tk1\r\n", up_hdrs(0, 1000)),
            MARKER,
        )
        .await;
        assert_eq!(res.status, 204, "{folder}{name}: {}", res.head);
        let part = part_of(Some(USER), name, Some("tk1"));
        let rel = format!("{folder}{part}");
        assert_eq!(
            std::fs::read(fx.root.join(rel.trim_start_matches('/'))).unwrap(),
            MARKER
        );
        assert!(
            !fx.root
                .join(folder.trim_start_matches('/'))
                .join(name)
                .exists()
        );
        parts.push((folder, name, part, rel));
    }

    // Aimed at the partial by its own name: every read route says no.
    for (_, _, _, rel) in &parts {
        let mut targets: Vec<(String, &'static str, &'static str)> = vec![
            (rel.clone(), "GET", ""),
            (rel.clone(), "HEAD", ""),
            (format!("{rel}?view"), "GET", "Accept: text/html\r\n"),
            (format!("{rel}?download"), "GET", ""),
            (format!("{rel}?hash"), "GET", ""),
            (rel.clone(), "GET", "Accept: application/json\r\n"),
            (rel.clone(), "GET", "Range: bytes=0-5\r\n"),
            (format!("/dav{rel}"), "GET", ""),
            (format!("/dav{rel}"), "HEAD", ""),
            (format!("/dav{rel}"), "PROPFIND", "Depth: 0\r\n"),
        ];
        targets.extend(READ_ROUTES.iter().map(|r| (r.replace('P', rel), "GET", "")));
        for (target, method, extra) in targets {
            let res = get_auth(target.clone(), method, extra).await;
            assert!(
                !(200..300).contains(&res.status),
                "{method} {target}: {}",
                res.head
            );
            assert!(!contains(&res.body, MARKER), "{method} {target}: leaked");
        }
    }

    // Folder-level routes never name or count a partial.
    let mut folder_targets: Vec<(String, &'static str, &'static str)> = Vec::new();
    for dir in ["/", "/sub/"] {
        for q in ["", "&hidden=1"] {
            folder_targets.push((format!("/__serv/api/list?path={dir}{q}"), "GET", ""));
            for needle in ["serv", "upload", "part", "deep", "secret"] {
                folder_targets.push((
                    format!("/__serv/api/search?q={needle}&path={dir}{q}"),
                    "GET",
                    "",
                ));
            }
        }
        folder_targets.push((format!("/__serv/api/size?path={dir}"), "GET", ""));
        folder_targets.push((format!("/__serv/download?path={dir}"), "GET", ""));
        folder_targets.push((format!("/__serv/download?path={dir}&format=tar"), "GET", ""));
        folder_targets.push((format!("/__serv/download?path={dir}&format=zip"), "GET", ""));
        for (_, _, part, _) in &parts {
            for format in ["zip", "tar"] {
                let target = format!("/__serv/download?path={dir}&format={format}&name={part}");
                folder_targets.push((target, "GET", ""));
            }
        }
        folder_targets.push((format!("/dav{dir}"), "PROPFIND", "Depth: 1\r\n"));
        folder_targets.push((dir.to_string(), "GET", "Accept: application/json\r\n"));
        folder_targets.push((
            format!("{dir}?hidden=1"),
            "GET",
            "Accept: application/json\r\n",
        ));
    }
    for (target, method, extra) in folder_targets {
        let res = get_auth(target.clone(), method, extra).await;
        assert!(res.status < 500, "{method} {target}: {}", res.head);
        assert!(!contains(&res.body, MARKER), "{method} {target}: marker");
        assert!(
            !contains(&res.body, b".serv-upload-"),
            "{method} {target}: names a partial"
        );
    }
    // Nor does the form `POST` of a download, asked for the folder or for the partial.
    let form = format!("{auth}Content-Type: application/x-www-form-urlencoded\r\n");
    for (folder, _, part, _) in &parts {
        for body in [
            format!("path={folder}"),
            format!("path={folder}&format=tar"),
            format!("path={folder}&name={part}"),
            format!("path={folder}&format=tar&name={part}"),
        ] {
            let res = raw(&fx, "POST", "/__serv/download", &form, body.as_bytes()).await;
            assert_eq!(res.status, 200, "POST {body}: {}", res.head);
            assert!(!contains(&res.body, MARKER), "POST {body}: marker");
            assert!(
                !contains(&res.body, b".serv-upload-"),
                "POST {body}: names a partial"
            );
        }
    }
    let listing = get_auth("/__serv/api/list?path=/&hidden=1".into(), "GET", "").await;
    assert_eq!(listing.status, 200, "{}", listing.head);
    assert!(
        contains(&listing.body, b"ok.txt"),
        "the listing route works"
    );
    let sizes_after = get_auth("/__serv/api/size?path=/".into(), "GET", "").await;
    assert_eq!(sizes_before.body, sizes_after.body, "a partial was counted");

    // The upload routes cannot be pointed at a partial by its own name either.
    for (folder, _, part, rel) in &parts {
        let on_disk = fx.root.join(rel.trim_start_matches('/'));
        let res = api_resume(
            &fx,
            "PATCH",
            (folder, part),
            "",
            &up_hdrs(MARKER.len() as u64, 1000),
            b"X",
        )
        .await;
        assert_eq!(res.status, 403, "API PATCH {rel}: {}", res.head);
        let res = api_resume(&fx, "HEAD", (folder, part), "", "", b"").await;
        assert_eq!(res.status, 403, "API HEAD {rel}: {}", res.head);
        let res = api_resume(&fx, "DELETE", (folder, part), "", "", b"").await;
        assert_eq!(res.status, 403, "API DELETE {rel}: {}", res.head);
        let res = raw_patch(&fx, rel, (MARKER.len() as u64, 1000), "", b"X").await;
        assert!(
            !(200..300).contains(&res.status),
            "raw PATCH {rel}: {}",
            res.head
        );
        let res = raw_upload_head(&fx, rel).await;
        assert!(
            !(200..300).contains(&res.status),
            "raw HEAD {rel}: {}",
            res.head
        );
        assert_eq!(std::fs::read(on_disk).unwrap(), MARKER, "{rel} was touched");
    }
}

/// Every refusal of the write door holds for the resumable routes, before the body is read.
#[tokio::test]
async fn resumable_uploads_keep_every_write_guard() {
    let fx = put_fixture(|_| {}).await;
    let h = host(&fx);
    let (ip, port) = h.rsplit_once(':').expect("host:port");
    let origins = [
        "Origin: http://evil.example\r\n".to_string(),
        format!("Origin: http://evil.example:{port}\r\n"),
        format!("Origin: http://{ip}:1\r\n"),
        "Origin: null\r\n".to_string(),
    ];

    // API door: no `X-Serv-Write`, or an origin that is not this one.
    let (patch, head, del) = ("PATCH", "HEAD", "DELETE");
    let target = "/__serv/api/fs/upload?path=/&name=pwn.bin";
    let mut cases: Vec<(String, String)> = vec![("no X-Serv-Write".into(), auth_line())];
    for o in &origins {
        cases.push((
            o.trim().to_string(),
            format!("{}{WRITE_HDR}{o}", auth_line()),
        ));
    }
    for (what, extra) in &cases {
        for method in [patch, head, del] {
            let extra = format!("{extra}{}", up_hdrs(0, 10));
            let res = head_only(&fx, method, target, &extra, 5).await;
            assert_eq!(res.status, 403, "API {method} {what}: {}", res.head);
            assert!(!res.head.contains("100 Continue"), "API {method} {what}");
        }
    }
    // Not signed in, or the wrong password.
    for extra in [
        String::new(),
        format!("Authorization: {}\r\n", basic(USER, "wrong")),
        "Cookie: session=x\r\n".into(),
    ] {
        for method in [patch, head, del] {
            let extra = format!("{extra}{WRITE_HDR}{}", up_hdrs(0, 10));
            let res = head_only(&fx, method, target, &extra, 5).await;
            assert_eq!(res.status, 401, "API {method} {extra:?}: {}", res.head);
        }
    }

    // Raw door: the same, plus the fetch metadata a browser adds.
    let mut raw_cases: Vec<(String, String)> = origins
        .iter()
        .map(|o| (o.trim().into(), o.clone()))
        .collect();
    for v in ["cross-site", "same-site", "nonsense"] {
        raw_cases.push((
            format!("Sec-Fetch-Site: {v}"),
            format!("Sec-Fetch-Site: {v}\r\n"),
        ));
    }
    raw_cases.push((
        "cross-site next to a matching Origin".into(),
        format!("Origin: http://{h}\r\nSec-Fetch-Site: cross-site\r\n"),
    ));
    for (what, extra) in &raw_cases {
        let extra = format!("{}{extra}{}", auth_line(), up_hdrs(0, 10));
        let res = head_only(&fx, "PATCH", "/pwn.bin", &extra, 5).await;
        assert_eq!(res.status, 403, "raw PATCH {what}: {}", res.head);
        assert!(!res.head.contains("100 Continue"), "raw PATCH {what}");
        let res = raw(&fx, "HEAD", "/pwn.bin?upload", &extra, b"").await;
        assert_eq!(res.status, 403, "raw HEAD {what}: {}", res.head);
    }
    for (what, extra) in [
        ("no login", String::new()),
        (
            "wrong password",
            format!("Authorization: {}\r\n", basic(USER, "wrong")),
        ),
        ("a cookie", "Cookie: session=x\r\n".into()),
        ("a bare Basic", "Authorization: Basic\r\n".into()),
    ] {
        let extra = format!("{extra}{}", up_hdrs(0, 10));
        let res = head_only(&fx, "PATCH", "/pwn.bin", &extra, 5).await;
        assert_eq!(res.status, 401, "raw PATCH {what}: {}", res.head);
        let res = raw(&fx, "HEAD", "/pwn.bin?upload", &extra, b"").await;
        assert_eq!(res.status, 401, "raw HEAD {what}: {}", res.head);
    }
    // A rebound host has no login, so the raw door never takes it.
    for host_hdr in [
        "evil.example".to_string(),
        format!("evil.example:{port}"),
        format!("127.0.0.1.nip.io:{port}"),
    ] {
        for line in ["PATCH /pwn.bin", "HEAD /pwn.bin?upload"] {
            let req = format!(
                "{line} HTTP/1.1\r\nHost: {host_hdr}\r\nConnection: close\r\n{}\r\n",
                up_hdrs(0, 10)
            );
            let res = raw_bytes_within(&h, req.as_bytes(), Duration::from_secs(5)).await;
            assert_eq!(res.status, 401, "{line} Host {host_hdr}: {}", res.head);
        }
    }
    assert!(
        parts_under(&fx.root, None).is_empty(),
        "a refused request left a partial"
    );
    assert!(!fx.root.join("pwn.bin").exists());

    // Control: with the right headers the same requests are served.
    let res = api_patch(&fx, ("/", "pwn.bin"), (0, 10), b"hello").await;
    assert_eq!(res.status, 204, "{}", res.head);
    let res = raw_patch(&fx, "/pwn2.bin", (0, 10), "", b"hello").await;
    assert_eq!(res.status, 204, "{}", res.head);

    // Without a login the raw door doesn't exist; the API door takes only a literal host.
    let anon = fixture(|c| c.write = true).await;
    let h = host(&anon);
    let port = h.rsplit(':').next().unwrap().to_string();
    for host_hdr in [
        "evil.example".to_string(),
        format!("evil.example:{port}"),
        format!("127.0.0.1.nip.io:{port}"),
    ] {
        for method in [patch, head, del] {
            let req = format!(
                "{method} {target} HTTP/1.1\r\nHost: {host_hdr}\r\nConnection: close\r\n\
                 {WRITE_HDR}{}Content-Length: 5\r\n\r\nPWNED",
                up_hdrs(0, 10)
            );
            let res = raw_bytes(&h, req.as_bytes()).await;
            assert_eq!(res.status, 403, "{method} Host {host_hdr}: {}", res.head);
        }
    }
    let res = raw(&anon, "PATCH", "/pwn.bin", &up_hdrs(0, 10), b"hello").await;
    assert_eq!(res.status, 405, "{}", res.head);
    assert_eq!(res.header("allow").as_deref(), Some("GET, HEAD"));
    let res = raw(&anon, "HEAD", "/pwn.bin?upload", "", b"").await;
    assert_eq!(res.status, 404, "{}", res.head);
    assert!(parts_under(&anon.root, None).is_empty());
    let res = raw(
        &anon,
        "PATCH",
        target,
        &format!(
            "{WRITE_HDR}{}Upload-Token: aBcDeF0123456789AbCdEf01\r\n",
            up_hdrs(0, 10)
        ),
        b"hello",
    )
    .await;
    assert_eq!(
        res.status, 204,
        "an anonymous caller on localhost: {}",
        res.head
    );
}

/// No CORS headers on the resumable routes, and no preflight is ever approved, with or without
/// `--cors`: a page on another origin can neither send nor read them.
#[tokio::test]
async fn resumable_uploads_never_get_cors() {
    type Setup = fn(&mut Config);
    let setups: [(&str, Setup); 3] = [
        ("no --cors", |_| {}),
        ("--cors", |c| c.cors = Some(Vec::new())),
        ("--cors=Authorization", |c| {
            c.cors = Some(vec![
                "Authorization".into(),
                "X-Serv-Write".into(),
                "Upload-Offset".into(),
                "Upload-Length".into(),
            ])
        }),
    ];
    for (what, setup) in setups {
        let fx = put_fixture(setup).await;
        let foreign = "Origin: http://evil.example\r\n";
        let preflight = format!(
            "{foreign}Access-Control-Request-Method: PATCH\r\n\
             Access-Control-Request-Headers: authorization, upload-offset, upload-length, x-serv-write\r\n"
        );
        for target in [
            "/new.bin",
            "/ok.txt",
            "/__serv/api/fs/upload?path=/&name=new.bin",
        ] {
            let res = raw(&fx, "OPTIONS", target, &preflight, b"").await;
            assert_eq!(res.status, 401, "{what} {target}: {}", res.head);
            no_access_control(&res, &format!("{what} preflight {target}"));
            let res = raw(
                &fx,
                "OPTIONS",
                target,
                &format!("{}{preflight}", auth_line()),
                b"",
            )
            .await;
            assert!(
                !(200..300).contains(&res.status),
                "{what} {target}: {}",
                res.head
            );
            no_access_control(&res, &format!("{what} signed-in preflight {target}"));
        }

        // Cross-origin writes are refused and carry no CORS headers.
        let res = raw_patch(&fx, "/new.bin", (0, 10), foreign, b"hello").await;
        assert_eq!(res.status, 403, "{what}: {}", res.head);
        no_access_control(&res, &format!("{what} cross-origin raw PATCH"));
        let res = api_resume(
            &fx,
            "PATCH",
            ("/", "new.bin"),
            "",
            &format!("{foreign}{}", up_hdrs(0, 10)),
            b"hello",
        )
        .await;
        assert_eq!(res.status, 403, "{what}: {}", res.head);
        no_access_control(&res, &format!("{what} cross-origin API PATCH"));
        assert!(parts_under(&fx.root, None).is_empty(), "{what}");

        // Accepted requests carry none either, with the foreign Origin header absent or same-origin.
        let same = format!("Origin: http://{}\r\n", host(&fx));
        for (n, origin) in ["", same.as_str()].into_iter().enumerate() {
            let res = raw_patch(&fx, &format!("/made{n}.bin"), (0, 10), origin, b"hello").await;
            assert_eq!(res.status, 204, "{what}: {}", res.head);
            no_access_control(&res, &format!("{what} raw PATCH"));
            let res = raw(
                &fx,
                "HEAD",
                &format!("/made{n}.bin?upload"),
                &format!("{}{origin}", auth_line()),
                b"",
            )
            .await;
            assert_eq!(res.status, 204, "{what}: {}", res.head);
            // A `HEAD` is a read, so `--cors` marks it like any other read; it carries no
            // credentials a page could use, since a browser never sends them to a `*` origin.
            let res = api_resume(
                &fx,
                "PATCH",
                ("/", &format!("api{n}.bin")),
                "",
                &format!("{origin}{}", up_hdrs(0, 10)),
                b"hello",
            )
            .await;
            assert_eq!(res.status, 204, "{what}: {}", res.head);
            no_access_control(&res, &format!("{what} API PATCH"));
            for method in ["HEAD", "DELETE"] {
                let res =
                    api_resume(&fx, method, ("/", &format!("api{n}.bin")), "", origin, b"").await;
                assert_eq!(res.status, 204, "{what}: {}", res.head);
                no_access_control(&res, &format!("{what} API {method}"));
            }
        }
        if what.starts_with("--cors") {
            let res = raw(
                &fx,
                "GET",
                "/ok.txt",
                &format!("{}{foreign}", auth_line()),
                b"",
            )
            .await;
            assert!(
                res.header("access-control-allow-origin").is_some(),
                "{what}: {}",
                res.head
            );
        }
    }
}

/// With uploads allowed only in `inbox`, every resumable route stays there: elsewhere, up and
/// out of it, and through links, `PATCH`, `HEAD` and `DELETE` are refused before the body.
#[tokio::test]
async fn folder_limited_resumable_uploads_stay_inside_their_folder() {
    let fx = fixture(|c| {
        std::fs::create_dir_all(c.root.join("inbox")).expect("create inbox");
        c.auth = vec![format!("{USER}:{PASS}")];
        c.allow_dirs = vec![(Op::Upload, "inbox".to_string())];
    })
    .await;
    for d in ["other", "inbox2", "INBOXED"] {
        write(&fx.root.join(d).join("f.txt"), b"neighbour");
    }
    #[cfg(unix)]
    {
        symlink(&fx.root.join("other"), &fx.root.join("inbox/out"));
        symlink(&fx.outer.join("outside"), &fx.root.join("inbox/esc"));
        symlink(&fx.root.join("inbox"), &fx.root.join("into"));
    }
    let before = snapshot_outside(&fx.outer);
    let root_before = snapshot_outside(&fx.root);

    // Raw-door targets and API-door `path` values outside `inbox`.
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut targets: Vec<String> = [
        "/x.bin",
        "/other/x.bin",
        "/inbox2/x.bin",
        "/INBOXED/x.bin",
        "/inbox/../other/x.bin",
        "/inbox/%2e%2e/other/x.bin",
        "/inbox%2f..%2fother/x.bin",
        "/../x.bin",
    ]
    .map(String::from)
    .to_vec();
    #[cfg(unix)]
    targets.extend(
        [
            "/inbox/out/x.bin",
            "/inbox/esc/x.bin",
            "/inbox/esc/secret.txt",
            "/into/x.bin",
            "/esc_dir/x.bin",
        ]
        .map(String::from),
    );
    for t in &targets {
        let extra = format!("{}{}", auth_line(), up_hdrs(0, 10));
        let res = head_only(&fx, "PATCH", t, &extra, 5).await;
        assert!(client_error(&res), "raw PATCH {t}: {}", res.head);
        assert!(!res.head.contains("100 Continue"), "raw PATCH {t}");
        let res = raw_upload_head(&fx, t).await;
        assert!(client_error(&res), "raw HEAD {t}: {}", res.head);

        // The same place as an API `path` and `name`.
        let (dir, name) = t.rsplit_once('/').expect("a slash");
        let dir = if dir.is_empty() { "/" } else { dir };
        let extra = format!("{}{WRITE_HDR}{}", auth_line(), up_hdrs(0, 10));
        let url = format!("/__serv/api/fs/upload?path={dir}&name={name}");
        let res = head_only(&fx, "PATCH", &url, &extra, 5).await;
        assert!(client_error(&res), "API PATCH {t}: {}", res.head);
        assert!(!res.head.contains("100 Continue"), "API PATCH {t}");
        for method in ["HEAD", "DELETE"] {
            let res = raw(&fx, method, &url, &extra, b"").await;
            assert!(client_error(&res), "API {method} {t}: {}", res.head);
        }
    }
    // Names that climb out of `inbox`, or enter a link out of it, under a permitted `path`.
    let mut names = vec!["../x.bin", "../other/x.bin", "sub/../../x.bin", "/abs"];
    if cfg!(unix) {
        names.extend(["out/x.bin", "esc/x.bin", "esc/secret.txt"]);
    }
    for n in names {
        let res = api_resume(&fx, "PATCH", ("/inbox/", n), "", &up_hdrs(0, 10), b"hello").await;
        assert!(client_error(&res), "API PATCH name={n}: {}", res.head);
        for method in ["HEAD", "DELETE"] {
            let res = api_resume(&fx, method, ("/inbox/", n), "", "", b"").await;
            assert!(client_error(&res), "API {method} name={n}: {}", res.head);
        }
    }
    assert_eq!(snapshot_outside(&fx.root), root_before, "root changed");
    assert_contained(&fx, &before, "limited");

    // Control: inside `inbox` both doors work, and the partial lands there and nowhere else.
    let res = raw_patch(&fx, "/inbox/a.bin", (0, 10), "", b"hello").await;
    assert_eq!(res.status, 204, "{}", res.head);
    let res = api_patch(&fx, ("/inbox/", "b.bin"), (0, 10), b"hello").await;
    assert_eq!(res.status, 204, "{}", res.head);
    let parts = parts_under(&fx.root, None);
    assert_eq!(parts.len(), 2, "{parts:?}");
    assert!(
        parts
            .iter()
            .all(|p| p.parent() == Some(&fx.root.join("inbox"))),
        "{parts:?}"
    );
}

/// `--max-upload` and the declared length are enforced before the body is read, malformed or
/// repeated headers are refused, and a body longer than `Upload-Length` never grows the partial.
#[tokio::test]
async fn resumable_upload_limits_hold_before_and_during_the_body() {
    let fx = put_fixture(|c| c.max_upload = Some("1000".into())).await;
    let api = "/__serv/api/fs/upload?path=/&name=huge.bin";
    let api_head = format!("{}{WRITE_HDR}", auth_line());
    let raw_head = auth_line();

    // Over the limit: 413 before `100 Continue`, nothing stored. Exactly the limit is fine.
    for length in ["1001", "1048576", "18446744073709551615"] {
        let h = format!("Upload-Offset: 0\r\nUpload-Length: {length}\r\n");
        for (target, auth) in [(api, &api_head), ("/huge.bin", &raw_head)] {
            let res = head_only(&fx, "PATCH", target, &format!("{auth}{h}"), 5).await;
            assert_eq!(res.status, 413, "{target} {length}: {}", res.head);
            assert_eq!(error_code(&res), "too_large", "{target} {length}");
            assert!(!res.head.contains("100 Continue"), "{target} {length}");
        }
    }
    let res = api_patch(&fx, ("/", "huge.bin"), (0, 1000), b"hello").await;
    assert_eq!(res.status, 204, "{}", res.head);
    assert_eq!(offset_header(&res), Some(5));
    let part = fx.root.join(part_of(Some(USER), "huge.bin", None));
    assert_eq!(std::fs::read(&part).unwrap(), b"hello");

    // A body that the declared length cannot hold is refused before it is read, and a wrong
    // offset is a 409 that stores nothing.
    for (target, auth) in [(api, &api_head), ("/huge.bin", &raw_head)] {
        let h = format!("{auth}{}", up_hdrs(5, 10));
        let res = head_only(&fx, "PATCH", target, &h, 20).await;
        assert_eq!(res.status, 400, "{target}: {}", res.head);
        assert!(!res.head.contains("100 Continue"), "{target}");
        let h = format!("{auth}{}", up_hdrs(0, 10));
        let res = head_only(&fx, "PATCH", target, &h, 5).await;
        assert_eq!(res.status, 409, "{target}: {}", res.head);
        assert_eq!(offset_header(&res), Some(5), "{target}");
        let h = format!("{auth}{}", up_hdrs(11, 10));
        let res = head_only(&fx, "PATCH", target, &h, 0).await;
        assert_eq!(res.status, 400, "{target}: {}", res.head);
        let h = format!("{auth}{}", up_hdrs(5, 3));
        let res = head_only(&fx, "PATCH", target, &h, 0).await;
        assert_eq!(res.status, 400, "{target}: {}", res.head);
    }
    assert_eq!(std::fs::read(&part).unwrap(), b"hello");

    // Chunked, so the length is not declared: the bytes past `Upload-Length` are never written.
    let h = host(&fx);
    let chunk = |data: &[u8]| {
        let mut v = format!("{:x}\r\n", data.len()).into_bytes();
        v.extend_from_slice(data);
        v.extend_from_slice(b"\r\n");
        v
    };
    let mut req = format!(
        "PATCH /chunked.bin HTTP/1.1\r\nHost: {h}\r\nConnection: close\r\n{}{}\
         Transfer-Encoding: chunked\r\n\r\n",
        auth_line(),
        up_hdrs(0, 10)
    )
    .into_bytes();
    req.extend(chunk(b"12345"));
    req.extend(chunk(b"ABCDEFGHIJKLMNOPQRST"));
    req.extend_from_slice(b"0\r\n\r\n");
    let res = raw_bytes(&h, &req).await;
    assert_eq!(res.status, 400, "{}", res.head);
    let held =
        std::fs::read(fx.root.join(part_of(Some(USER), "chunked.bin", None))).unwrap_or_default();
    assert!(
        b"12345ABCDEFGHIJKLMNOPQRST".starts_with(&held) && held.len() <= 10,
        "the partial grew past Upload-Length: {held:?}"
    );
    assert!(!fx.root.join("chunked.bin").exists());

    // Headers that are not plain numbers, repeated, or missing; ranges; bad tokens.
    let door = |n: u8, extra: &str| -> (String, String) {
        match n {
            0 => (api.to_string(), format!("{api_head}{extra}")),
            _ => ("/hdr.bin".to_string(), format!("{raw_head}{extra}")),
        }
    };
    let mut bad: Vec<(String, String)> = Vec::new();
    for v in [
        "-1",
        "+1",
        "0x1",
        "1 2",
        "",
        "1.0",
        "99999999999999999999",
        "1,2",
        "abc",
    ] {
        bad.push((
            format!("Upload-Offset {v:?}"),
            format!("Upload-Offset: {v}\r\nUpload-Length: 10\r\n"),
        ));
        bad.push((
            format!("Upload-Length {v:?}"),
            format!("Upload-Offset: 0\r\nUpload-Length: {v}\r\n"),
        ));
    }
    bad.push((
        "repeated offset".into(),
        "Upload-Offset: 0\r\nUpload-Offset: 0\r\nUpload-Length: 10\r\n".into(),
    ));
    bad.push((
        "repeated length".into(),
        "Upload-Offset: 0\r\nUpload-Length: 10\r\nUpload-Length: 10\r\n".into(),
    ));
    bad.push(("no offset".into(), "Upload-Length: 10\r\n".into()));
    bad.push(("no length".into(), "Upload-Offset: 0\r\n".into()));
    bad.push(("neither".into(), String::new()));
    bad.push((
        "Content-Range".into(),
        format!("{}Content-Range: bytes 0-4/5\r\n", up_hdrs(0, 10)),
    ));
    for t in [
        "../x",
        "a/b",
        "a b",
        "",
        "x".repeat(65).as_str(),
        "é",
        "a\\b",
        "%2e%2e",
        "a;b",
        "*",
    ] {
        bad.push((
            format!("token {t:?}"),
            format!("{}Upload-Token: {t}\r\n", up_hdrs(0, 10)),
        ));
    }
    bad.push((
        "repeated token".into(),
        format!("{}Upload-Token: a\r\nUpload-Token: b\r\n", up_hdrs(0, 10)),
    ));
    for (what, extra) in &bad {
        for n in [0u8, 1] {
            let (target, hdrs) = door(n, extra);
            let res = head_only(&fx, "PATCH", &target, &hdrs, 5).await;
            assert_eq!(res.status, 400, "PATCH {what} door {n}: {}", res.head);
            assert!(!res.head.contains("100 Continue"), "PATCH {what} door {n}");
        }
        // `HEAD` and `DELETE` check the token too.
        if what.contains("token") {
            let hdrs = extra.replace(&up_hdrs(0, 10), "");
            for method in ["HEAD", "DELETE"] {
                let res = raw(&fx, method, api, &format!("{api_head}{hdrs}"), b"").await;
                assert_eq!(res.status, 400, "{method} {what}: {}", res.head);
            }
            let res = raw(
                &fx,
                "HEAD",
                "/hdr.bin?upload",
                &format!("{raw_head}{hdrs}"),
                b"",
            )
            .await;
            assert_eq!(res.status, 400, "raw HEAD {what}: {}", res.head);
        }
    }
    assert!(!fx.root.join("hdr.bin").exists());
    assert_eq!(
        parts_under(&fx.root, None).len(),
        2,
        "only the two earlier partials"
    );
}

/// The sweeper removes expired `.serv-upload-*.part` files and folders inside the root.
/// Files elsewhere, symlinks and their targets, and similar names stay intact.
#[cfg(unix)]
#[tokio::test]
async fn the_sweeper_removes_only_real_partials_inside_the_root() {
    use std::fs::File;
    const PART: &str = ".serv-upload-0123456789abcdef0123456789abcdef.part";
    const LINK: &str = ".serv-upload-fedcba9876543210fedcba9876543210.part";
    fn age(p: &Path) {
        File::options()
            .write(true)
            .open(p)
            .and_then(|f| f.set_modified(std::time::SystemTime::now() - Duration::from_secs(7200)))
            .expect("age a file");
    }
    // `fixture` starts the server before it builds its tree, so the files go in through the
    // config hook: the sweeper's first scan sees them.
    let fx = fixture(|c| {
        c.write = true;
        c.upload_expiry = Some("1s".into());
        let outer = c.root.parent().expect("outer").to_path_buf();
        let outside = outer.join("outside");
        write(&outside.join(PART), b"outside partial");
        write(&outside.join("victim.txt"), b"victim");
        write(&outside.join("sub/deep").join(PART), b"outside deep");
        let root = c.root.clone();
        write(&root.join(PART), b"abandoned");
        for f in [
            "keep.txt",
            ".serv-upload-aaaa.txt",
            "serv-upload-aaaa.part",
            ".serv-upload-.part.bak",
        ] {
            write(&root.join(f), b"keep");
        }
        write(&root.join(".serv-upload-dir.part/inner.txt"), b"inner");
        write(&root.join("walked/deeper").join(PART), b"abandoned too");
        for p in [
            outside.join(PART),
            outside.join("victim.txt"),
            outside.join("sub/deep").join(PART),
            root.join(PART),
            root.join("keep.txt"),
            root.join(".serv-upload-aaaa.txt"),
            root.join("serv-upload-aaaa.part"),
            root.join(".serv-upload-.part.bak"),
            root.join(".serv-upload-dir.part/inner.txt"),
            root.join("walked/deeper").join(PART),
        ] {
            age(&p);
        }
        symlink(&outside.join("victim.txt"), &root.join(LINK));
        symlink(&outside, &root.join("lnk"));
    })
    .await;
    let before = snapshot_outside(&fx.outer);

    // A partial the server knows about, swapped for a link to a file outside before it expires.
    let token = "aBcDeF0123456789AbCdEf01";
    let res = raw(
        &fx,
        "PATCH",
        "/__serv/api/fs/upload?path=/&name=swap.bin",
        &format!("{WRITE_HDR}{}Upload-Token: {token}\r\n", up_hdrs(0, 10)),
        b"abc",
    )
    .await;
    assert_eq!(res.status, 204, "{}", res.head);
    let swapped = fx.root.join(part_of(None, "swap.bin", Some(token)));
    std::fs::remove_file(&swapped).ok();
    symlink(&fx.outer.join("outside/victim.txt"), &swapped);

    // The abandoned partials go...
    let aside = fx.root.join(".serv-upload-dir.part");
    for _ in 0..160 {
        if !fx.root.join(PART).exists()
            && !fx.root.join("walked/deeper").join(PART).exists()
            && !aside.exists()
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!fx.root.join(PART).exists(), "the sweeper did not run");
    assert!(!fx.root.join("walked/deeper").join(PART).exists());
    // ...and a few more ticks change nothing else.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(
        snapshot_outside(&fx.outer),
        before,
        "the sweep changed the outside"
    );
    assert_eq!(
        std::fs::read(fx.outer.join("outside").join(PART)).unwrap(),
        b"outside partial"
    );
    assert_eq!(
        std::fs::read(fx.outer.join("outside/sub/deep").join(PART)).unwrap(),
        b"outside deep"
    );
    assert_eq!(
        std::fs::read(fx.outer.join("outside/victim.txt")).unwrap(),
        b"victim"
    );
    for f in [
        "keep.txt",
        ".serv-upload-aaaa.txt",
        "serv-upload-aaaa.part",
        ".serv-upload-.part.bak",
    ] {
        assert_eq!(std::fs::read(fx.root.join(f)).unwrap(), b"keep", "{f}");
    }
    assert!(!aside.exists(), "the sweeper left a displaced folder");
    for link in [LINK, "lnk"] {
        assert!(
            fx.root.join(link).symlink_metadata().unwrap().is_symlink(),
            "{link}"
        );
    }
    assert!(
        swapped.symlink_metadata().unwrap().is_symlink(),
        "the swapped link"
    );
}

// ---------------------------------------------------------------------------------------
// Ranges and malformed headers
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn huge_ranges_never_panic() {
    let fx = fixture(|_| {}).await;
    let max = u64::MAX;
    let cases: Vec<(String, u16)> = vec![
        (format!("bytes=0-{max}"), 206),
        (format!("bytes={max}-"), 416),
        (format!("bytes={}-{max}", max - 1), 416),
        (format!("bytes=-{max}"), 206),
        (format!("bytes=999-{max}"), 206),
        ("bytes=99999999999999999999999999-".into(), 200),
        ("bytes=-99999999999999999999999999".into(), 200),
        ("bytes=0-99999999999999999999999999".into(), 200),
        ("bytes=1000-1000".into(), 416),
        ("bytes=-0".into(), 416),
        ("bytes=--1".into(), 200),
        ("bytes=1-2-3".into(), 200),
        ("bytes=-".into(), 200),
        ("bytes=".into(), 200),
        ("bytes=5-1".into(), 200),
        ("bytes=+5-".into(), 200),
        ("bytes=0x10-".into(), 200),
        ("bytes=1e3-".into(), 200),
        (format!("bytes={}", vec!["0-0"; 2000].join(",")), 200),
        ("lines=0-5".into(), 200),
    ];
    for (range, want) in &cases {
        for method in ["GET", "HEAD"] {
            let res = raw(&fx, method, "/big.bin", &format!("Range: {range}\r\n"), b"").await;
            assert_eq!(res.status, *want, "{method} Range: {range}");
            if res.status == 206 {
                let cr = res.header("content-range").unwrap();
                assert!(cr.ends_with("/1000"), "{cr}");
            }
        }
    }
    let res = raw(
        &fx,
        "GET",
        "/big.bin",
        &format!("Range: bytes={max}-\r\nIf-Range: \"x\"\r\n"),
        b"",
    )
    .await;
    assert_eq!(res.status, 200, "a stale If-Range ignores the range");
}

#[tokio::test]
async fn malformed_headers_never_panic() {
    let fx = fixture(|c| {
        c.write = true;
        c.gzip = true;
        c.brotli = true;
    })
    .await;
    let h = host(&fx);
    // Values with obs-text bytes are legal HTTP framing, so they must get a real answer.
    let header_cases: Vec<(&str, &[u8])> = vec![
        ("GET /big.bin", b"Range: bytes=\xff\xfe-1"),
        ("GET /big.bin", b"Range: \xff"),
        ("GET /big.bin", b"If-Range: \xff"),
        ("GET /big.bin", b"Range: bytes=0-1\r\nIf-Range: W/\"\xff\""),
        ("GET /big.bin", b"If-None-Match: \xff"),
        ("GET /big.bin", b"If-None-Match: ,,,,"),
        ("GET /big.bin", b"If-Modified-Since: \xff not a date"),
        (
            "GET /big.bin",
            b"If-Modified-Since: Mon, 99 Foo 99999 99:99:99 GMT",
        ),
        ("GET /ok.txt", b"Accept: \xff"),
        (
            "GET /ok.txt",
            b"Accept: text/html;q=\xff, application/json;q=NaN",
        ),
        ("GET /ok.txt", b"Accept-Encoding: \xff;q=\xff"),
        (
            "GET /ok.txt",
            b"Accept-Encoding: br;q=1e999, gzip;q=-1, *;q=nan",
        ),
        ("GET /", b"Accept: application/json;q=inf"),
        ("GET /ok.txt", b"Authorization: Basic \xff\xff"),
        ("GET /ok.txt?view", b"Accept: text/html\r\nUser-Agent: \xff"),
        (
            "GET /__serv/thumb?path=/pic.png&size=128",
            b"If-None-Match: \xff",
        ),
        ("GET /__serv/assets/index.html", b"If-None-Match: \xff"),
        ("GET /__serv/api/list?path=%ff%fe", b"X-Nothing: 1"),
        (
            "GET /__serv/api/search?q=%ff&limit=99999999999999999999",
            b"X-Nothing: 1",
        ),
        (
            "GET /__serv/thumb?path=/pic.png&size=99999999999999999999",
            b"X-Nothing: 1",
        ),
        ("GET /%ff%fe", b"X-Nothing: 1"),
        (
            "POST /__serv/api/fs/mkdir",
            b"X-Serv-Write: 1\r\nOrigin: \xff\r\nContent-Length: 2\r\n\r\n{}",
        ),
        (
            "POST /__serv/api/fs/mkdir",
            b"X-Serv-Write: 1\r\nOrigin: http://[::1\r\nContent-Length: 2\r\n\r\n{}",
        ),
        (
            "POST /__serv/api/fs/mkdir",
            b"X-Serv-Write: 1\r\nContent-Length: 9\r\n\r\n{\"path\":[",
        ),
        (
            "POST /__serv/api/fs/mkdir",
            b"X-Serv-Write: \xff\r\nContent-Length: 0\r\n",
        ),
        (
            "PUT /__serv/api/fs/upload?path=/&name=%ff",
            b"X-Serv-Write: 1\r\nContent-Length: 1\r\n\r\nx",
        ),
    ];
    for (line, extra) in &header_cases {
        let mut req = format!("{line} HTTP/1.1\r\nHost: {h}\r\nConnection: close\r\n").into_bytes();
        req.extend_from_slice(extra);
        if !contains(extra, b"\r\n\r\n") {
            req.extend_from_slice(b"\r\n\r\n");
        }
        let res = raw_bytes(&h, &req).await;
        assert!(
            (200..500).contains(&res.status),
            "{line} + {:?}: {}",
            String::from_utf8_lossy(extra),
            res.status
        );
    }

    // Broken framing: hyper may answer 4xx or just close, but never 5xx.
    let big_header = format!("X-Big: {}\r\n", "a".repeat(200_000));
    let long_path = format!("/{}", "a".repeat(100_000));
    let framing: Vec<Vec<u8>> = vec![
        format!("GET {long_path} HTTP/1.1\r\nHost: {h}\r\nConnection: close\r\n\r\n").into_bytes(),
        format!("GET / HTTP/1.1\r\nHost: {h}\r\n{big_header}\r\n").into_bytes(),
        format!("PUT /__serv/api/fs/upload?path=/&name=x HTTP/1.1\r\nHost: {h}\r\nX-Serv-Write: 1\r\nContent-Length: 99999999999999999999999\r\n\r\n").into_bytes(),
        format!("PUT /__serv/api/fs/upload?path=/&name=x HTTP/1.1\r\nHost: {h}\r\nX-Serv-Write: 1\r\nContent-Length: -1\r\n\r\n").into_bytes(),
        format!("POST /__serv/api/fs/mkdir HTTP/1.1\r\nHost: {h}\r\nContent-Length: 2\r\nContent-Length: 3\r\n\r\n{{}}").into_bytes(),
        format!("POST /__serv/api/fs/mkdir HTTP/1.1\r\nHost: {h}\r\nX-Serv-Write: 1\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n").into_bytes(),
        b"GET / HTTP/1.1\r\n\r\n".to_vec(),
        b"GET / HTTP/9.9\r\n\r\n".to_vec(),
        b"\xff\xfe\xfd\r\n\r\n".to_vec(),
        format!("GET / HTTP/1.1\r\nHost: {h}\r\nBad Header\r\n\r\n").into_bytes(),
        format!("GET /\x01 HTTP/1.1\r\nHost: {h}\r\n\r\n").into_bytes(),
    ];
    for req in &framing {
        let res = raw_bytes_within(&h, req, Duration::from_secs(2)).await;
        assert!(
            res.status < 500,
            "{:?}: {}",
            String::from_utf8_lossy(&req[..req.len().min(80)]),
            res.status
        );
    }

    // The server is still healthy.
    let res = get(&fx, "/ok.txt").await;
    assert_eq!(res.status, 200);
}

// ---------------------------------------------------------------------------------------
// Thumbnails
// ---------------------------------------------------------------------------------------

fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for &b in data {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
    }
    !c
}

fn png_chunk(out: &mut Vec<u8>, ty: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let mut body = ty.to_vec();
    body.extend_from_slice(data);
    out.extend_from_slice(&body);
    out.extend_from_slice(&crc32(&body).to_be_bytes());
}

/// A PNG of under 100 bytes whose header claims `w` x `h` RGBA pixels.
fn bomb_png(w: u32, h: u32) -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    png_chunk(&mut out, b"IHDR", &ihdr);
    // zlib of a single zero byte: valid, and far too short for the claimed size.
    png_chunk(
        &mut out,
        b"IDAT",
        &[0x78, 0x9c, 0x63, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01],
    );
    png_chunk(&mut out, b"IEND", &[]);
    out
}

#[tokio::test]
async fn thumbnail_decompression_bombs_are_refused() {
    let fx = fixture(|_| {}).await;
    for (name, w, h) in [
        ("huge.png", 100_000u32, 100_000u32),
        ("wide.png", 1_000_000, 200),
        ("max.png", u32::MAX / 2, u32::MAX / 2),
        ("over.png", 10_001, 10_000),
    ] {
        let bytes = bomb_png(w, h);
        assert!(bytes.len() < 100);
        write(&fx.root.join(name), &bytes);
        let started = Instant::now();
        let res = get(&fx, &format!("/__serv/thumb?path=/{name}&size=512")).await;
        assert_eq!(res.status, 404, "{name}");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{name} took {:?}",
            started.elapsed()
        );
        // Metadata reads the header only.
        let res = get(&fx, &format!("/__serv/api/meta?path=/{name}")).await;
        assert_eq!(res.status, 200, "{name}");
    }
    // Nothing was cached for the bombs, and real thumbnails still work.
    let cached: Vec<_> = std::fs::read_dir(fx.ts.cache.path().join("thumbs"))
        .map(|rd| rd.flatten().collect())
        .unwrap_or_default();
    assert!(cached.is_empty(), "{cached:?}");
    let res = get(&fx, "/__serv/thumb?path=/pic.png&size=128").await;
    assert_eq!(res.status, 200);
}

#[tokio::test]
async fn video_thumbnails_refuse_playlists() {
    if which::which("ffmpeg").is_err() {
        eprintln!("skipping video_thumbnails_refuse_playlists: ffmpeg is not on PATH");
        return;
    }
    let fx = fixture(|_| {}).await;
    let outside_video = fx.outer.join("outside/real.mp4");
    let status = std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=64x64:rate=5",
            "-t",
            "2",
        ])
        .args(["-pix_fmt", "yuv420p"])
        .arg(&outside_video)
        .status()
        .expect("run ffmpeg");
    assert!(status.success());
    let abs = outside_video.display().to_string();
    let hls = format!(
        "#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXT-X-MEDIA-SEQUENCE:0\n#EXTINF:2,\n{abs}\n#EXT-X-ENDLIST\n"
    );
    write(&fx.root.join("hls.mp4"), hls.as_bytes());
    write(&fx.root.join("hls.mkv"), hls.as_bytes());
    write(
        &fx.root.join("concat.mkv"),
        format!("ffconcat version 1.0\nfile {abs}\n").as_bytes(),
    );
    write(
        &fx.root.join("concat.avi"),
        b"ffconcat version 1.0\nfile ../outside/real.mp4\n",
    );
    for name in ["hls.mp4", "hls.mkv", "concat.mkv", "concat.avi"] {
        let res = get(&fx, &format!("/__serv/thumb?path=/{name}&size=128")).await;
        assert_eq!(res.status, 404, "{name}");
        let res = get(&fx, &format!("/__serv/api/meta?path=/{name}")).await;
        let v: Value = serde_json::from_slice(&res.body).unwrap();
        assert!(v.get("video").is_none(), "{name}: {v}");
    }
}

#[tokio::test]
async fn audio_thumbnails_refuse_playlists() {
    if which::which("ffmpeg").is_err() {
        eprintln!("skipping audio_thumbnails_refuse_playlists: ffmpeg is not on PATH");
        return;
    }
    let fx = fixture(|_| {}).await;
    let outside_video = fx.outer.join("outside/real.mp4");
    let status = std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=64x64:rate=5",
            "-t",
            "2",
        ])
        .args(["-pix_fmt", "yuv420p"])
        .arg(&outside_video)
        .status()
        .expect("run ffmpeg");
    assert!(status.success());
    let abs = outside_video.display().to_string();
    let hls = format!(
        "#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXT-X-MEDIA-SEQUENCE:0\n#EXTINF:2,\n{abs}\n#EXT-X-ENDLIST\n"
    );
    for name in ["hls.mp3", "hls.m4a", "hls.ogg"] {
        write(&fx.root.join(name), hls.as_bytes());
    }
    for name in ["concat.flac", "concat.wav"] {
        write(
            &fx.root.join(name),
            format!("ffconcat version 1.0\nfile {abs}\n").as_bytes(),
        );
    }
    write(
        &fx.root.join("concat.mp3"),
        b"ffconcat version 1.0\nfile ../outside/real.mp4\n",
    );
    for name in [
        "hls.mp3",
        "hls.m4a",
        "hls.ogg",
        "concat.flac",
        "concat.wav",
        "concat.mp3",
    ] {
        let res = get(&fx, &format!("/__serv/thumb?path=/{name}&size=128")).await;
        assert_eq!(res.status, 404, "{name}");
    }
    let cached: Vec<_> = std::fs::read_dir(fx.ts.cache.path().join("thumbs"))
        .map(|rd| rd.flatten().collect())
        .unwrap_or_default();
    assert!(cached.is_empty(), "{cached:?}");
}

// ---------------------------------------------------------------------------------------
// Single write switches
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn a_single_switch_keeps_every_write_guard() {
    for op in ["upload", "mkdir", "rename", "delete"] {
        let fx = fixture(|c| match op {
            "upload" => c.allow_upload = true,
            "mkdir" => c.allow_mkdir = true,
            "rename" => c.allow_rename = true,
            _ => c.allow_delete = true,
        })
        .await;
        let before = snapshot_outside(&fx.outer);
        let tree_before = snapshot_outside(&fx.root);

        // A rebindable Host is refused on the allowed route.
        let h = host(&fx);
        let port = h.rsplit(':').next().unwrap().to_string();
        let target = if op == "upload" {
            "/__serv/api/fs/upload?path=/&name=made.txt".to_string()
        } else {
            format!("/__serv/api/fs/{op}")
        };
        let body: &[u8] = match op {
            "upload" => b"PWNED",
            "mkdir" => br#"{"path":"/","name":"made"}"#,
            "rename" => br#"{"path":"/ok.txt","newName":"made"}"#,
            _ => br#"{"path":"/ok.txt"}"#,
        };
        let method = if op == "upload" { "PUT" } else { "POST" };
        let req = format!(
            "{method} {target} HTTP/1.1\r\nHost: evil.example:{port}\r\nConnection: close\r\n\
             X-Serv-Write: 1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        let mut bytes = req.into_bytes();
        bytes.extend_from_slice(body);
        let res = raw_bytes(&h, &bytes).await;
        assert_eq!(res.status, 403, "{op}: {}", res.head);
        assert!(contains(&res.body, b"write_disabled"), "{op}");
        assert_eq!(
            snapshot_outside(&fx.root),
            tree_before,
            "{op}: root changed"
        );
        if op == "rename" {
            // Move is gated by the same switch and carries the same guards.
            let body = br#"{"path":"/ok.txt","dest":"/sub/"}"#;
            let req = format!(
                "POST /__serv/api/fs/move HTTP/1.1\r\nHost: evil.example:{port}\r\n\
                 Connection: close\r\nX-Serv-Write: 1\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\n\r\n",
                body.len()
            );
            let mut bytes = req.into_bytes();
            bytes.extend_from_slice(body);
            let res = raw_bytes(&h, &bytes).await;
            assert_eq!(res.status, 403, "move: {}", res.head);
            assert!(contains(&res.body, b"write_disabled"), "move");
            assert_eq!(
                snapshot_outside(&fx.root),
                tree_before,
                "move: root changed"
            );
        }

        if matches!(op, "upload" | "mkdir") {
            // Copy is opened by either switch and carries the same guards.
            let body = br#"{"path":"/ok.txt","dest":"/sub/","onConflict":"rename"}"#;
            let req = format!(
                "POST /__serv/api/fs/copy HTTP/1.1\r\nHost: evil.example:{port}\r\n\
                 Connection: close\r\nX-Serv-Write: 1\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\n\r\n",
                body.len()
            );
            let mut bytes = req.into_bytes();
            bytes.extend_from_slice(body);
            let res = raw_bytes(&h, &bytes).await;
            assert_eq!(res.status, 403, "{op} copy: {}", res.head);
            assert!(contains(&res.body, b"write_disabled"), "{op} copy");
            assert_eq!(
                snapshot_outside(&fx.root),
                tree_before,
                "{op} copy: root changed"
            );
        }

        // Traversal payloads are refused on the allowed route.
        let mut failures = Vec::new();
        let mut paths = traversal_payloads(&fx.outer);
        // Renaming or deleting a link itself is fine, so those routes get paths *through* links.
        // The fixture links are Unix-only; elsewhere those paths don't exist, so skip them.
        let through: &[&str] = if !cfg!(unix) {
            &[]
        } else if matches!(op, "upload" | "mkdir") {
            &["/esc_dir/", "/sub/up/"]
        } else {
            &[
                "/esc_dir/secret.txt",
                "/sub/up/sentinel.txt",
                "/sub/up/outside",
            ]
        };
        paths.extend(through.iter().map(|s| s.to_string()));
        for p in &paths {
            let res = match op {
                "upload" => upload(&fx, p, "pwn.txt", true).await,
                "mkdir" => post_json(&fx, "mkdir", &json!({"path": p, "name": "pwn"})).await,
                "rename" => post_json(&fx, "rename", &json!({"path": p, "newName": "pwn"})).await,
                _ => post_json(&fx, "delete", &json!({"path": p, "recursive": true})).await,
            };
            if !(400..500).contains(&res.status) {
                failures.push(format!("{op} path={p}: status {}", res.status));
            }
            if matches!(op, "upload" | "mkdir") {
                for (path, dest) in [(p.as_str(), "/sub/"), ("/ok.txt", p.as_str())] {
                    let body = json!({"path": path, "dest": dest, "onConflict": "rename"});
                    let res = post_json(&fx, "copy", &body).await;
                    if !(400..500).contains(&res.status) {
                        failures.push(format!("copy {path} to {dest}: status {}", res.status));
                    }
                }
            }
            if op == "rename" {
                // The same payloads as the source and as the destination of a move.
                let res = post_json(&fx, "move", &json!({"path": p, "dest": "/sub/"})).await;
                if !(400..500).contains(&res.status) {
                    failures.push(format!("move path={p}: status {}", res.status));
                }
                let res = post_json(&fx, "move", &json!({"path": "/ok.txt", "dest": p})).await;
                if !(400..500).contains(&res.status) {
                    failures.push(format!("move dest={p}: status {}", res.status));
                }
            }
        }
        if op == "upload" {
            // `esc_dir/pwn` and `esc_file` go through fixture symlinks that only exist on Unix;
            // elsewhere they are ordinary uploads, not attacks.
            let names: &[&str] = if cfg!(unix) {
                &["../pwn", "/abs", "esc_dir/pwn", "esc_file"]
            } else {
                &["../pwn", "/abs"]
            };
            for n in names {
                let res = upload(&fx, "/", n, true).await;
                if !(400..500).contains(&res.status) {
                    failures.push(format!("upload name={n}: status {}", res.status));
                }
            }
        }
        assert!(failures.is_empty(), "{op}: {failures:#?}");
        assert_eq!(snapshot_outside(&fx.outer), before, "{op}: outside changed");
        assert!(fx.root.join("ok.txt").exists(), "{op}: ok.txt moved");
    }
}

// ---------------------------------------------------------------------------------------
// Folder-limited writes
// ---------------------------------------------------------------------------------------

const OPS: [(&str, Op); 4] = [
    ("upload", Op::Upload),
    ("mkdir", Op::Mkdir),
    ("rename", Op::Rename),
    ("delete", Op::Delete),
];

/// A server where `op` is allowed only under `sub`, with look-alike folders and links around.
async fn limited_fx(op: Op) -> Fx {
    let fx = fixture(|c| {
        std::fs::create_dir_all(c.root.join("sub")).expect("create sub");
        c.allow_dirs = vec![(op, "sub".to_string())];
    })
    .await;
    for d in ["sub2", "subx", "other"] {
        write(&fx.root.join(d).join("f.txt"), b"neighbour");
    }
    write(&fx.root.join("sub/keep.txt"), b"keep");
    #[cfg(unix)]
    {
        // A link inside `sub` to another folder of the root, one to the outside, and one from
        // outside `sub` into it.
        symlink(&fx.root.join("other"), &fx.root.join("sub/out"));
        symlink(&fx.outer.join("outside"), &fx.root.join("sub/esc"));
        symlink(&fx.root.join("sub"), &fx.root.join("into"));
    }
    fx
}

/// Sends the request for `op` against `path` (a folder for upload and mkdir, a leaf for
/// rename and delete). `upload` names the new file.
async fn write_op(fx: &Fx, op: &str, path: &str, name: &str) -> Raw {
    match op {
        "upload" => upload(fx, path, name, true).await,
        "mkdir" => post_json(fx, "mkdir", &json!({"path": path, "name": name})).await,
        "rename" => post_json(fx, "rename", &json!({"path": path, "newName": name})).await,
        _ => post_json(fx, "delete", &json!({"path": path, "recursive": true})).await,
    }
}

#[tokio::test]
async fn folder_limited_writes_stay_inside_their_folder() {
    for (op, which) in OPS {
        let fx = limited_fx(which).await;
        let outer_before = snapshot_outside(&fx.outer);
        let root_before = snapshot_outside(&fx.root);
        let mut failures = Vec::new();

        let mut paths = traversal_payloads(&fx.outer);
        let ways_out = [
            "/sub/../",
            "/sub/..",
            "/sub/%2e%2e/",
            "/sub/%2e%2e/ok.txt",
            "/sub%2f..",
            "/sub%2f../ok.txt",
            "/sub/%252e%252e/",
            "/sub/./../",
            "/sub/./../ok.txt",
            "/sub2/",
            "/sub2/f.txt",
            "/subx",
            "/subx/",
            "/subx/f.txt",
            "/SUB/",
            "/SUB/keep.txt",
            "/",
            "/ok.txt",
            "/other/f.txt",
            "/other/",
        ];
        paths.extend(ways_out.iter().map(|s| s.to_string()));
        if cfg!(unix) {
            // Through links: out of `sub` to a root folder or outside it, and in from outside.
            let through: &[&str] = if matches!(op, "upload" | "mkdir") {
                &[
                    "/sub/out/",
                    "/sub/esc/",
                    "/sub/up/",
                    "/sub/up/outside/",
                    "/esc_dir/",
                    "/into/",
                ]
            } else {
                &[
                    "/sub/out/f.txt",
                    "/sub/esc/secret.txt",
                    "/sub/up/sentinel.txt",
                    "/sub/up/outside",
                    "/esc_dir/secret.txt",
                    "/into/keep.txt",
                    "/into",
                ]
            };
            paths.extend(through.iter().map(|s| s.to_string()));
        }
        for p in &paths {
            let res = write_op(&fx, op, p, "pwn.txt").await;
            if res.leaks() || !(400..500).contains(&res.status) {
                failures.push(format!("{op} path={p}: status {}", res.status));
            }
        }

        if op == "upload" {
            let mut names = vec!["../x", "/abs", "sub/../../x", "../sub/x", "../sub2/x"];
            if cfg!(unix) {
                names.extend(["out/x", "esc/x", "up/outside/x"]);
            }
            for base in ["/", "/sub/"] {
                for n in &names {
                    let res = upload(&fx, base, n, true).await;
                    if res.leaks() || !(400..500).contains(&res.status) {
                        failures.push(format!("upload base={base} name={n}: {}", res.status));
                    }
                }
            }
        }

        assert!(failures.is_empty(), "{op}: {failures:#?}");
        assert_eq!(snapshot_outside(&fx.outer), outer_before, "{op}: outside");
        assert_eq!(snapshot_outside(&fx.root), root_before, "{op}: root");
    }
}

#[tokio::test]
async fn folder_limited_writes_refuse_rebindable_hosts() {
    for (op, which) in OPS {
        let fx = limited_fx(which).await;
        let root_before = snapshot_outside(&fx.root);
        let h = host(&fx);
        let port = h.rsplit(':').next().unwrap().to_string();
        let (method, target, body): (&str, &str, &[u8]) = match op {
            "upload" => (
                "PUT",
                "/__serv/api/fs/upload?path=/sub/&name=made.txt",
                b"PWNED",
            ),
            "mkdir" => (
                "POST",
                "/__serv/api/fs/mkdir",
                br#"{"path":"/sub","name":"made"}"#,
            ),
            "rename" => (
                "POST",
                "/__serv/api/fs/rename",
                br#"{"path":"/sub/keep.txt","newName":"made"}"#,
            ),
            _ => (
                "POST",
                "/__serv/api/fs/delete",
                br#"{"path":"/sub/keep.txt"}"#,
            ),
        };
        let req = format!(
            "{method} {target} HTTP/1.1\r\nHost: evil.example:{port}\r\nConnection: close\r\n\
             X-Serv-Write: 1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        let mut bytes = req.into_bytes();
        bytes.extend_from_slice(body);
        let res = raw_bytes(&h, &bytes).await;
        assert_eq!(res.status, 403, "{op}: {}", res.head);
        assert!(contains(&res.body, b"write_disabled"), "{op}");
        assert_eq!(
            snapshot_outside(&fx.root),
            root_before,
            "{op}: root changed"
        );
    }
}

#[tokio::test]
async fn pinned_folders_cannot_be_renamed_or_deleted() {
    for (op, which) in OPS {
        let fx = fixture(|c| {
            std::fs::create_dir_all(c.root.join("sub/deep")).expect("create deep");
            c.write = true;
            c.allow_dirs = vec![(which, "sub/deep".to_string())];
        })
        .await;
        let outer_before = snapshot_outside(&fx.outer);
        let root_before = snapshot_outside(&fx.root);
        for p in ["/sub/deep", "/sub/deep/", "/sub"] {
            for action in ["rename", "delete"] {
                let res = write_op(&fx, action, p, "moved").await;
                assert_eq!(res.status, 403, "{op}: {action} {p}: {}", res.head);
            }
        }
        assert_eq!(snapshot_outside(&fx.outer), outer_before, "{op}: outside");
        assert_eq!(snapshot_outside(&fx.root), root_before, "{op}: root");
        assert!(fx.root.join("sub/deep").is_dir());
    }
}

// ---------------------------------------------------------------------------------------
// Servers without access rules
// ---------------------------------------------------------------------------------------

/// The two servers that have no access rules to apply, each with who signs in to it: one with
/// no users, and one with a user and so only the default rule. Both mount WebDAV and serve
/// `/private/s.txt` and `/pub`.
#[cfg(unix)]
async fn without_rules(
    f: impl Fn(&mut Config),
) -> [(TestServer, Option<(&'static str, &'static str)>); 2] {
    let open = spawn(|c| {
        c.webdav = true;
        f(c);
    })
    .await;
    let auth = spawn(|c| {
        c.webdav = true;
        c.auth = vec![format!("{USER}:{PASS}")];
        f(c);
    })
    .await;
    let servers = [(open, None), (auth, Some((USER, PASS)))];
    for (ts, _) in &servers {
        ts.write("private/s.txt", b"s");
        ts.mkdir("pub");
    }
    servers
}

#[cfg(unix)]
fn request_as(
    ts: &TestServer,
    who: Option<(&str, &str)>,
    method: &str,
    target: &str,
) -> reqwest::RequestBuilder {
    let method = Method::from_bytes(method.as_bytes()).expect("method");
    let req = ts.client.request(method, ts.at(target));
    match who {
        Some((user, pass)) => req.basic_auth(user, Some(pass)),
        None => req,
    }
}

/// Access rules refuse a path like these below a link into a closed folder. Without rules
/// nothing is closed, so it stays a plain "not found".
#[cfg(unix)]
#[tokio::test]
async fn without_rules_a_path_past_a_file_below_a_link_is_a_404() {
    for (ts, who) in without_rules(|_| {}).await {
        symlink(Path::new("../private"), &ts.path("pub/link"));
        symlink(Path::new("nowhere"), &ts.path("private/dangling"));
        // The link itself works, so the answers below are not about a broken `/pub/link`.
        let res = request_as(&ts, who, "GET", "/pub/link/s.txt").send().await;
        let res = res.expect("GET");
        assert_eq!(res.status(), StatusCode::OK, "{who:?}");

        for path in [
            "/pub/link/s.txt/x",
            "/pub/link/dangling",
            "/pub/link/dangling/x",
        ] {
            for (method, target) in [
                ("GET", path.to_string()),
                ("GET", format!("/__serv/api/list?path={path}")),
                ("GET", format!("/__serv/api/meta?path={path}")),
                ("GET", format!("/__serv/api/size?path={path}")),
                ("GET", format!("/__serv/api/search?q=s&path={path}")),
                ("PROPFIND", format!("/dav{path}")),
            ] {
                let what = format!("{method} {target} as {who:?}");
                let res = request_as(&ts, who, method, &target)
                    .header("accept", "application/json")
                    .header("depth", "0")
                    .send()
                    .await
                    .expect("send");
                assert_eq!(res.status(), StatusCode::NOT_FOUND, "{what}");
                let body: Value = res.json().await.expect("json");
                assert_eq!(body["error"], "not_found", "{what}");
            }
        }
    }
}

/// Access rules leave a link into a closed folder out of these listings. Without rules every
/// entry of a folder outside the served folder is listed, links back into it included.
#[cfg(unix)]
#[tokio::test]
async fn without_rules_an_outside_folder_lists_links_back_into_the_root() {
    let outside = tempfile::tempdir().expect("outside folder");
    for (ts, who) in without_rules(|c| c.follow_external_symlinks = true).await {
        // Each server has its own folder outside, with links back into that server's root.
        let out = outside
            .path()
            .join(if who.is_some() { "auth" } else { "open" });
        std::fs::create_dir(&out).expect("mkdir outside");
        symlink(&ts.path("private"), &out.join("back"));
        symlink(&ts.path("private/s.txt"), &out.join("backfile"));
        symlink(&out, &ts.path("pub/out"));

        let res = request_as(&ts, who, "GET", "/__serv/api/list?path=/pub/out/");
        let res = res.send().await.expect("list");
        assert_eq!(res.status(), StatusCode::OK, "{who:?}");
        let listing: Value = res.json().await.expect("json");
        let entries: Vec<(&Value, &Value)> = listing["entries"]
            .as_array()
            .expect("entries")
            .iter()
            .map(|e| (&e["name"], &e["linkTarget"]))
            .collect();
        assert_eq!(
            entries,
            [
                (&json!("back"), &json!("/private/")),
                (&json!("backfile"), &json!("/private/s.txt")),
            ],
            "{who:?}"
        );

        let res = request_as(&ts, who, "GET", "/pub/out/?simple").send().await;
        let res = res.expect("?simple");
        assert_eq!(res.status(), StatusCode::OK, "{who:?}");
        assert_eq!(res.text().await.expect("text"), "back/\nbackfile\n");

        let res = request_as(&ts, who, "PROPFIND", "/dav/pub/out/").header("depth", "1");
        let res = res.send().await.expect("PROPFIND");
        assert_eq!(res.status(), StatusCode::MULTI_STATUS, "{who:?}");
        let body = res.text().await.expect("text");
        for href in ["/dav/pub/out/back/", "/dav/pub/out/backfile"] {
            assert!(
                body.contains(&format!("<D:href>{href}</D:href>")),
                "no {href} as {who:?} in {body}"
            );
        }
    }
}
