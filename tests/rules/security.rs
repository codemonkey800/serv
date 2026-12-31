//! Cross-cutting security sweep: every read route against the ways a caller can try to reach a
//! folder it can't read (links, missing names, `..`, case, a path prefix, a single file,
//! `--follow-external-symlinks`, wrong credentials, a cache shared between callers).

#[cfg(unix)]
use std::os::unix::fs::symlink;

use base64::Engine;
use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use reqwest::{Method, StatusCode};
use serde_json::Value;
use serv::prefix::PathPrefix;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::{ALICE, BOB, common, common::TestServer, request_as, rule, standard};

type Who = Option<(&'static str, &'static str)>;

/// One request to a read route.
struct Probe {
    name: String,
    method: &'static str,
    url: String,
    accept: Option<&'static str>,
    depth: Option<&'static str>,
    destination: Option<&'static str>,
}

fn probe(name: &str, method: &'static str, url: String) -> Probe {
    Probe {
        name: name.to_owned(),
        method,
        url,
        accept: None,
        depth: None,
        destination: None,
    }
}

impl Probe {
    fn accept(mut self, v: &'static str) -> Probe {
        self.accept = Some(v);
        self
    }
    fn depth(mut self, v: &'static str) -> Probe {
        self.depth = Some(v);
        self
    }
    fn destination(mut self, v: &'static str) -> Probe {
        self.destination = Some(v);
        self
    }
}

async fn send(srv: &TestServer, p: &Probe, who: Who) -> reqwest::Response {
    let method = Method::from_bytes(p.method.as_bytes()).unwrap();
    let mut req = request_as(srv, method, &p.url, who);
    if let Some(v) = p.accept {
        req = req.header("accept", v);
    }
    if let Some(v) = p.depth {
        req = req.header("depth", v);
    }
    if let Some(v) = p.destination {
        req = req.header("destination", v);
    }
    req.send().await.expect("send")
}

/// Every read route that takes a file. The arguments are root-relative names, with no leading
/// `/`: a text file, a PNG, a video, a subtitle sidecar and a zip.
fn file_probes(txt: &str, png: &str, mp4: &str, srt: &str, zip: &str) -> Vec<Probe> {
    vec![
        probe("GET", "GET", format!("/{txt}")),
        probe("HEAD", "HEAD", format!("/{txt}")),
        probe("?hash", "GET", format!("/{txt}?hash")),
        probe("?view", "GET", format!("/{txt}?view")),
        probe("?download", "GET", format!("/{txt}?download")),
        probe("meta", "GET", format!("/__serv/api/meta?path=/{png}")),
        probe(
            "thumb",
            "GET",
            format!("/__serv/thumb?path=/{png}&size=128"),
        ),
        probe(
            "subtitles",
            "GET",
            format!("/__serv/api/subtitles?path=/{mp4}"),
        ),
        probe("vtt", "GET", format!("/__serv/vtt?path=/{srt}")),
        probe(
            "zip/list",
            "GET",
            format!("/__serv/api/zip/list?path=/{zip}"),
        ),
        probe(
            "zip/entry",
            "GET",
            format!("/__serv/zip/entry?path=/{zip}&entry=in.txt"),
        ),
        probe("dav GET", "GET", format!("/dav/{txt}")),
        probe("dav PROPFIND file", "PROPFIND", format!("/dav/{txt}")).depth("0"),
    ]
}

/// Every read route that takes a folder, for `dir` (root-relative, no slashes at the ends).
fn dir_probes(dir: &str) -> Vec<Probe> {
    vec![
        probe("folder page", "GET", format!("/{dir}/")),
        probe("?browse", "GET", format!("/{dir}/?browse")),
        probe("?raw", "GET", format!("/{dir}/?raw")),
        probe("?simple", "GET", format!("/{dir}/?simple")),
        probe("JSON folder", "GET", format!("/{dir}/")).accept("application/json"),
        probe("list", "GET", format!("/__serv/api/list?path=/{dir}/")),
        probe("size", "GET", format!("/__serv/api/size?path=/{dir}/")),
        probe(
            "download zip",
            "GET",
            format!("/__serv/download?path=/{dir}/&format=zip"),
        ),
        probe(
            "download tar",
            "GET",
            format!("/__serv/download?path=/{dir}/&format=tar"),
        ),
        probe(
            "download tar.gz",
            "GET",
            format!("/__serv/download?path=/{dir}/&format=tar.gz"),
        ),
        probe("dav PROPFIND 0", "PROPFIND", format!("/dav/{dir}/")).depth("0"),
        probe("dav PROPFIND 1", "PROPFIND", format!("/dav/{dir}/")).depth("1"),
    ]
}

fn png() -> Vec<u8> {
    let img = DynamicImage::ImageRgb8(RgbImage::from_pixel(8, 8, Rgb([200, 30, 30])));
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Png).unwrap();
    out.into_inner()
}

fn zip_with_entry() -> Vec<u8> {
    use std::io::Write;
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    w.start_file("in.txt", zip::write::SimpleFileOptions::default())
        .unwrap();
    w.write_all(b"inside").unwrap();
    w.finish().unwrap().into_inner()
}

const SRT: &[u8] = b"1\n00:00:01,000 --> 00:00:02,000\nhello\n";

/// The standard tree with `--webdav`, a media set in `/private/` and `/pub/`, and links from
/// `/pub/` into `/private/`.
async fn tree(f: impl FnOnce(&mut serv::config::Config)) -> TestServer {
    let srv = standard(|c| {
        c.webdav = true;
        f(c);
    })
    .await;
    for dir in ["private", "pub"] {
        srv.write(&format!("{dir}/pic.png"), &png());
        srv.write(&format!("{dir}/v.mp4"), b"not really a video");
        srv.write(&format!("{dir}/v.en.srt"), SRT);
        srv.write(&format!("{dir}/z.zip"), &zip_with_entry());
    }
    srv.write("private/sub/deep.txt", b"deep");
    // A link to a folder, and one link per kind of file.
    #[cfg(unix)]
    {
        symlink("../private", srv.path("pub/dlink")).unwrap();
        symlink("../private/s.txt", srv.path("pub/l.txt")).unwrap();
        symlink("../private/pic.png", srv.path("pub/l.png")).unwrap();
        symlink("../private/v.mp4", srv.path("pub/l.mp4")).unwrap();
        symlink("../private/v.en.srt", srv.path("pub/l.srt")).unwrap();
        symlink("../private/z.zip", srv.path("pub/l.zip")).unwrap();
    }
    srv
}

fn ok(status: StatusCode) -> bool {
    status == StatusCode::OK || status == StatusCode::MULTI_STATUS
}

/// Anonymous gets 401, bob 403, alice an answer, on every probe.
async fn refused_for_all_but_alice(srv: &TestServer, probes: &[Probe], what: &str) {
    for p in probes {
        let anon = send(srv, p, None).await;
        assert_eq!(anon.status(), 401, "{what}: {} as anonymous", p.name);
        let bob = send(srv, p, Some(BOB)).await;
        assert_eq!(bob.status(), 403, "{what}: {} as bob", p.name);
        let alice = send(srv, p, Some(ALICE)).await;
        assert!(
            ok(alice.status()),
            "{what}: {} as alice gave {}",
            p.name,
            alice.status()
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_to_a_file_in_a_private_folder_is_refused_on_every_route() {
    let srv = tree(|_| {}).await;
    let probes = file_probes(
        "pub/l.txt",
        "pub/l.png",
        "pub/l.mp4",
        "pub/l.srt",
        "pub/l.zip",
    );
    refused_for_all_but_alice(&srv, &probes, "file link").await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_to_a_private_folder_is_refused_on_every_route() {
    let srv = tree(|_| {}).await;
    let mut probes = file_probes(
        "pub/dlink/s.txt",
        "pub/dlink/pic.png",
        "pub/dlink/v.mp4",
        "pub/dlink/v.en.srt",
        "pub/dlink/z.zip",
    );
    probes.extend(dir_probes("pub/dlink"));
    probes.extend(dir_probes("pub/dlink/sub"));
    refused_for_all_but_alice(&srv, &probes, "folder link").await;
}

#[cfg(unix)]
#[tokio::test]
async fn nothing_below_a_link_to_a_private_folder_is_listed_found_sized_or_archived() {
    let srv = tree(|_| {}).await;
    for who in [None, Some(BOB)] {
        // Listed.
        let res = super::get_as(&srv, "/__serv/api/list?path=/pub/", who).await;
        let body: Value = res.json().await.unwrap();
        let names: Vec<&str> = body["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap())
            .collect();
        for gone in ["dlink", "l.txt", "l.png", "l.mp4", "l.srt", "l.zip"] {
            assert!(!names.contains(&gone), "{who:?} sees {gone} in {names:?}");
        }
        assert!(names.contains(&"p.txt"), "{who:?}: {names:?}");
        // The plain, raw and JSON folder pages.
        for url in ["/pub/?raw", "/pub/?simple"] {
            let text = super::get_as(&srv, url, who).await.text().await.unwrap();
            assert!(!text.contains("dlink"), "{who:?} {url}: {text}");
            assert!(!text.contains("l.txt"), "{who:?} {url}: {text}");
        }
        // Found.
        for q in ["deep", "dlink", "s.txt", "l.png"] {
            let res = super::get_as(&srv, &format!("/__serv/api/search?q={q}"), who).await;
            let body: Value = res.json().await.unwrap();
            let hits: Vec<&str> = body["results"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["path"].as_str().unwrap())
                .collect();
            assert!(
                hits.iter()
                    .all(|h| !h.starts_with("/private/") && !h.contains("dlink")),
                "{who:?} q={q}: {hits:?}"
            );
            assert!(!hits.contains(&"/pub/l.txt"), "{who:?} q={q}: {hits:?}");
        }
        // Found with the closed folder (through the link) as the scope: an empty answer.
        let res = super::get_as(&srv, "/__serv/api/search?q=txt&path=/pub/dlink/", who).await;
        assert_eq!(res.status(), 200, "{who:?}");
        let body: Value = res.json().await.unwrap();
        assert_eq!(body["results"], serde_json::json!([]), "{who:?}");
    }
    // Sized: `/pub/` counts only its own files (links aren't followed).
    let srv_ref = &srv;
    let size = |who| async move {
        let res = super::get_as(srv_ref, "/__serv/api/size?path=/pub/", who).await;
        res.json::<Value>().await.unwrap()
    };
    assert_eq!(size(None).await["files"], size(Some(ALICE)).await["files"]);
}

#[cfg(unix)]
#[tokio::test]
async fn a_folder_download_leaves_out_what_a_link_points_at() {
    let srv = tree(|_| {}).await;
    for format in ["zip", "tar", "tar.gz"] {
        let url = format!("/__serv/download?path=/pub/&format={format}");
        for who in [None, Some(BOB)] {
            let res = super::get_as(&srv, &url, who).await;
            assert_eq!(res.status(), 200, "{format} {who:?}");
            let bytes = res.bytes().await.unwrap().to_vec();
            // Names are stored uncompressed in tar and in a zip's directory, so a byte search
            // is enough here (the download tests list entries properly).
            let hay = if format == "tar.gz" {
                use std::io::Read;
                let mut out = Vec::new();
                flate2::read::GzDecoder::new(&bytes[..])
                    .read_to_end(&mut out)
                    .unwrap();
                out
            } else {
                bytes
            };
            for gone in ["deep.txt", "s.txt", "l.txt"] {
                assert!(
                    !hay.windows(gone.len()).any(|w| w == gone.as_bytes()),
                    "{format} {who:?} holds {gone}"
                );
            }
        }
    }
}

/// The names a missing-path sweep replaces, so a body can be compared with the existing one.
const MISSING_NAMES: [(&str, &str); 6] = [
    ("nope.en.srt", "v.en.srt"),
    ("nope.txt", "s.txt"),
    ("nope.png", "pic.png"),
    ("nope.mp4", "v.mp4"),
    ("nope.zip", "z.zip"),
    ("gone", "sub"),
];

#[cfg(unix)]
#[tokio::test]
async fn a_missing_path_below_a_link_into_a_private_folder_is_refused_not_404() {
    let srv = tree(|_| {}).await;
    let mut probes = file_probes(
        "pub/dlink/nope.txt",
        "pub/dlink/nope.png",
        "pub/dlink/nope.mp4",
        "pub/dlink/nope.en.srt",
        "pub/dlink/nope.zip",
    );
    probes.extend(dir_probes("pub/dlink/gone"));
    for p in &probes {
        let anon = send(&srv, p, None).await;
        assert_eq!(anon.status(), 401, "{} as anonymous", p.name);
        let bob = send(&srv, p, Some(BOB)).await;
        assert_eq!(bob.status(), 403, "{} as bob", p.name);
        let alice = send(&srv, p, Some(ALICE)).await;
        assert_eq!(alice.status(), 404, "{} as alice", p.name);
    }
}

/// The twin of `a_link_into_another_root_never_tells_which_names_exist`, for one served
/// folder: below a link into a closed folder, no read route says which names are there, not
/// even for a path that runs on past a file or a broken link.
#[cfg(unix)]
#[tokio::test]
async fn a_name_below_a_link_into_a_private_folder_answers_the_same_whether_it_exists() {
    // A name that is there, one like it that isn't, and whether a caller who can read there
    // finds nothing at the first.
    let pairs = [
        ("s.txt", "nope.txt", false),
        ("sub", "gone", false),
        ("s.txt/y", "nope.txt/y", true),
        ("sub/deep.txt/y", "sub/nope.txt/y", true),
        ("dangling", "nope", true),
        ("dangling/y", "nope/y", true),
    ];
    // Every read route that takes a path, the two WebDAV write verbs that run the read check on
    // their path or source, and whether it is the search. Bob may write in `/people/bob`, which
    // gets those two past the write guards.
    let probes = |path: &str| {
        let mut all = file_probes(path, path, path, path, path);
        all.extend(dir_probes(path));
        let url = format!("/dav/{path}");
        all.push(probe("dav PROPPATCH", "PROPPATCH", url.clone()));
        all.push(probe("dav COPY", "COPY", url).destination("/dav/people/bob/copy"));
        let mut all: Vec<_> = all.into_iter().map(|p| (p, false)).collect();
        let url = format!("/__serv/api/search?q=txt&path=/{path}");
        all.push((probe("search", "GET", url), true));
        all
    };
    for follow in [false, true] {
        let outside = tempfile::tempdir().unwrap();
        let srv = tree(move |c| c.follow_external_symlinks = follow).await;
        symlink("no-such-target", srv.path("private/dangling")).unwrap();
        let mut links = vec!["pub/dlink"];
        if follow {
            // The same folder again, through a folder outside the served one.
            symlink(srv.path("private"), outside.path().join("back")).unwrap();
            symlink(outside.path(), srv.path("pub/out")).unwrap();
            links.push("pub/out/back");
        }
        for link in links {
            for (there, absent, missing) in pairs {
                let have = probes(&format!("{link}/{there}"));
                let miss = probes(&format!("{link}/{absent}"));
                for ((have, search), (miss, _)) in have.iter().zip(&miss) {
                    let what = format!("{} {link}/{there} ({follow})", have.name);
                    for (who, refused) in [(None, 401), (Some(BOB), 403)] {
                        let a = send(&srv, have, who).await;
                        let b = send(&srv, miss, who).await;
                        // A search of a closed folder is an empty answer, not an error.
                        let status = if *search { 200 } else { refused };
                        assert_eq!(a.status(), status, "{what} {who:?}");
                        assert_eq!(b.status(), status, "{what} {who:?}, missing");
                        let a = a.text().await.unwrap().replace(there, "NAME");
                        let b = b.text().await.unwrap().replace(absent, "NAME");
                        assert_eq!(a, b, "{what} {who:?}");
                    }
                    if missing {
                        let res = send(&srv, have, Some(ALICE)).await;
                        assert_eq!(res.status(), 404, "{what} as alice");
                    }
                }
            }
        }
    }
}

#[tokio::test]
async fn a_missing_path_in_a_private_folder_answers_like_an_existing_one() {
    let srv = tree(|_| {}).await;
    let mut existing = file_probes(
        "private/s.txt",
        "private/pic.png",
        "private/v.mp4",
        "private/v.en.srt",
        "private/z.zip",
    );
    existing.extend(dir_probes("private/sub"));
    let mut missing = file_probes(
        "private/nope.txt",
        "private/nope.png",
        "private/nope.mp4",
        "private/nope.en.srt",
        "private/nope.zip",
    );
    missing.extend(dir_probes("private/gone"));
    assert_eq!(existing.len(), missing.len());
    for (have, miss) in existing.iter().zip(&missing) {
        for who in [None, Some(BOB)] {
            let a = send(&srv, have, who).await;
            let b = send(&srv, miss, who).await;
            assert_eq!(a.status(), b.status(), "{} {who:?}", have.name);
            assert_ne!(b.status(), 404, "{} {who:?}", have.name);
            let a = a.text().await.unwrap();
            let mut b = b.text().await.unwrap();
            for (from, to) in MISSING_NAMES {
                b = b.replace(from, to);
            }
            assert_eq!(a, b, "{} {who:?}", have.name);
        }
    }
}

/// A raw HTTP/1.1 request, so `%2e%2e` and `%2f` reach the server as written.
async fn raw(srv: &TestServer, target: &str, who: Who) -> u16 {
    let host = srv.url.trim_start_matches("http://");
    let auth = who.map_or(String::new(), |(n, p)| {
        let token = base64::engine::general_purpose::STANDARD.encode(format!("{n}:{p}"));
        format!("Authorization: Basic {token}\r\n")
    });
    let req = format!("GET {target} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n{auth}\r\n");
    let mut s = tokio::net::TcpStream::connect(host).await.unwrap();
    s.write_all(req.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    let _ = tokio::time::timeout(std::time::Duration::from_secs(10), s.read_to_end(&mut buf)).await;
    String::from_utf8_lossy(&buf)
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0)
}

#[tokio::test]
async fn dot_dot_and_encoded_separators_never_serve_a_private_file() {
    let srv = tree(|_| {}).await;
    let spellings = [
        "pub/..%2fprivate/s.txt",
        "pub/%2e%2e/private/s.txt",
        "pub/%2e%2e%2fprivate/s.txt",
        "pub/..%5cprivate/s.txt",
        "pub/%252e%252e/private/s.txt",
        "pub/%2e%2e%2f%2e%2e%2fprivate/s.txt",
        "pub/../private/s.txt",
        "pub/./../private/s.txt",
        "pub/%00/../private/s.txt",
    ];
    let mut targets = Vec::new();
    for s in spellings {
        targets.push(format!("/{s}"));
        targets.push(format!("/{s}?hash"));
        targets.push(format!("/__serv/api/meta?path=/{s}"));
        targets.push(format!("/__serv/api/list?path=/{}", s.replace("s.txt", "")));
        targets.push(format!("/__serv/download?path=/{}", s.replace("s.txt", "")));
        targets.push(format!("/dav/{s}"));
    }
    for target in targets {
        for who in [None, Some(BOB), Some(ALICE)] {
            let status = raw(&srv, &target, who).await;
            assert!(
                [400, 401, 403, 404].contains(&status),
                "{target} as {who:?} gave {status}"
            );
        }
    }
}

#[tokio::test]
async fn a_name_in_another_case_is_refused_through_its_real_location() {
    let srv = tree(|_| {}).await;
    srv.write("Probe.txt", b"x");
    let insensitive = srv.path("probe.txt").exists();
    // Only a folder in another case can dodge a rule. A wrong-case file name inside `/private/`
    // is still under its rule, so it is refused whatever the disk does.
    for path in ["/private/S.txt", "/private/nope.txt"] {
        assert_eq!(
            super::get_as(&srv, path, None).await.status(),
            401,
            "{path}"
        );
        assert_eq!(
            super::get_as(&srv, path, Some(BOB)).await.status(),
            403,
            "{path}"
        );
    }
    for path in ["/PRIVATE/s.txt", "/Private/s.txt"] {
        let anon = super::get_as(&srv, path, None).await.status();
        let bob = super::get_as(&srv, path, Some(BOB)).await.status();
        if insensitive {
            // The disk finds `/private/s.txt`, so its rule applies.
            assert_eq!(anon, 401, "{path}");
            assert_eq!(bob, 403, "{path}");
        } else {
            // No such file. `/PRIVATE` falls under the root rule, so a plain 404 is right.
            assert_eq!(anon, 404, "{path}");
            assert_eq!(bob, 404, "{path}");
        }
    }
}

#[tokio::test]
async fn a_rule_covers_the_folder_under_a_path_prefix() {
    let srv = tree(|c| c.path_prefix = PathPrefix::parse("/files").unwrap()).await;
    let get = |p: &'static str, who: Who| {
        let srv = &srv;
        async move { super::get_as(srv, p, who).await.status() }
    };
    assert_eq!(get("/files/private/s.txt", None).await, 401);
    assert_eq!(get("/files/private/s.txt", Some(BOB)).await, 403);
    assert_eq!(get("/files/private/s.txt", Some(ALICE)).await, 200);
    assert_eq!(get("/files/private/", None).await, 401);
    assert_eq!(get("/files/pub/p.txt", None).await, 200);
    // The API's `path` is relative to the served folder, so a prefix isn't part of it.
    assert_eq!(
        get("/files/__serv/api/list?path=/private/", None).await,
        401
    );
    assert_eq!(
        get("/files/__serv/api/list?path=/private/", Some(BOB)).await,
        403
    );
    assert_eq!(get("/files/dav/private/s.txt", Some(BOB)).await, 403);
    // Outside the prefix there is nothing to read.
    assert_eq!(get("/private/s.txt", Some(ALICE)).await, 404);
}

/// A server whose PATH is one file, with users alice and bob.
async fn single(anonymous: bool) -> TestServer {
    common::spawn(move |c| {
        let file = c.root.join("report.txt");
        std::fs::write(&file, b"the report").unwrap();
        c.root = file;
        c.auth = [ALICE, BOB]
            .iter()
            .map(|(n, p)| format!("{n}:{p}"))
            .collect();
        c.anonymous = anonymous;
    })
    .await
}

#[tokio::test]
async fn a_single_file_is_readable_by_anonymous_with_anonymous_on() {
    let srv = single(true).await;
    for path in ["/", "/report.txt", "/report.txt?hash", "/__serv/api/info"] {
        let res = super::get_as(&srv, path, None).await;
        assert_eq!(res.status(), 200, "{path}");
    }
    let res = super::get_as(&srv, "/report.txt", None).await;
    assert_eq!(res.text().await.unwrap(), "the report");
    // Wrong credentials are still refused.
    let res = super::get_as(&srv, "/report.txt", Some(("alice", "nope"))).await;
    assert_eq!(res.status(), 401);
}

#[tokio::test]
async fn a_single_file_with_auth_alone_is_401() {
    let srv = single(false).await;
    for path in ["/", "/report.txt", "/__serv/api/info"] {
        let res = super::get_as(&srv, path, None).await;
        assert_eq!(res.status(), 401, "{path}");
        assert!(res.headers().contains_key("www-authenticate"), "{path}");
        let res = super::get_as(&srv, path, Some(ALICE)).await;
        assert_eq!(res.status(), 200, "{path} signed in");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_out_of_the_root_follows_the_rule_of_the_folder_holding_it() {
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("x.txt"), b"outside").unwrap();
    std::fs::create_dir(outside.path().join("dir")).unwrap();
    std::fs::write(outside.path().join("dir/y.txt"), b"outside-dir").unwrap();
    let target = outside.path().to_path_buf();
    let srv = tree(move |c| c.follow_external_symlinks = true).await;
    symlink(target.join("x.txt"), srv.path("pub/ext.txt")).unwrap();
    symlink(target.join("x.txt"), srv.path("private/ext.txt")).unwrap();
    symlink(target.join("dir"), srv.path("pub/extdir")).unwrap();
    symlink(target.join("dir"), srv.path("private/extdir")).unwrap();
    for (path, body) in [
        ("/pub/ext.txt", "outside"),
        ("/pub/extdir/y.txt", "outside-dir"),
    ] {
        let res = super::get_as(&srv, path, None).await;
        assert_eq!(res.status(), 200, "{path}");
        assert_eq!(res.text().await.unwrap(), body, "{path}");
    }
    for path in [
        "/private/ext.txt",
        "/private/extdir/y.txt",
        "/private/extdir/",
    ] {
        assert_eq!(
            super::get_as(&srv, path, None).await.status(),
            401,
            "{path}"
        );
        assert_eq!(
            super::get_as(&srv, path, Some(BOB)).await.status(),
            403,
            "{path}"
        );
        assert_eq!(
            super::get_as(&srv, path, Some(ALICE)).await.status(),
            200,
            "{path}"
        );
    }
    // A missing name below a link out of a private folder is refused too.
    let res = super::get_as(&srv, "/private/extdir/nope.txt", None).await;
    assert_eq!(res.status(), 401);
}

#[tokio::test]
async fn wrong_credentials_are_401_on_every_route_never_anonymous_access() {
    let mut probes = file_probes(
        "pub/p.txt",
        "pub/pic.png",
        "pub/v.mp4",
        "pub/v.en.srt",
        "pub/z.zip",
    );
    probes.extend(dir_probes("pub"));
    probes.push(probe("info", "GET", "/__serv/api/info".into()));
    probes.push(probe("search", "GET", "/__serv/api/search?q=txt".into()));
    probes.push(probe("root", "GET", "/".into()));
    probes.push(probe("login", "GET", "/__serv?login".into()));
    probes.push(probe("assets", "GET", "/__serv/assets/none.js".into()));
    for who in [
        Some(("alice", "wrong")),
        Some(("mallory", "pw-a")),
        Some(("", "")),
    ] {
        // Keep this route coverage within each server's sign-in failure allowance.
        for batch in probes.chunks(10) {
            let srv = tree(|_| {}).await;
            for p in batch {
                let res = send(&srv, p, who).await;
                assert_eq!(res.status(), 401, "{} as {who:?}", p.name);
            }
        }
    }
    // Without a name, the same public file is open.
    let srv = tree(|_| {}).await;
    assert_eq!(send(&srv, &probes[0], None).await.status(), 200);
}

#[tokio::test]
async fn a_response_for_one_caller_is_never_reused_for_another() {
    let srv = tree(|_| {}).await;
    let probes = [
        probe("file", "GET", "/private/s.txt".into()),
        probe("hash", "GET", "/private/s.txt?hash".into()),
        probe(
            "thumb",
            "GET",
            "/__serv/thumb?path=/private/pic.png&size=128".into(),
        ),
        probe(
            "meta",
            "GET",
            "/__serv/api/meta?path=/private/pic.png".into(),
        ),
        probe("size", "GET", "/__serv/api/size?path=/private/".into()),
        probe("list", "GET", "/__serv/api/list?path=/private/".into()),
        probe(
            "zip/list",
            "GET",
            "/__serv/api/zip/list?path=/private/z.zip".into(),
        ),
        probe(
            "zip/entry",
            "GET",
            "/__serv/zip/entry?path=/private/z.zip&entry=in.txt".into(),
        ),
        probe(
            "download",
            "GET",
            "/__serv/download?path=/private/&format=zip".into(),
        ),
        probe("dav", "GET", "/dav/private/s.txt".into()),
    ];
    for p in &probes {
        let first = send(&srv, p, Some(ALICE)).await;
        assert_eq!(first.status(), 200, "alice {}", p.name);
        // Read the body so a cache is filled before the next caller asks.
        let _ = first.bytes().await.unwrap();
    }
    for p in &probes {
        assert_eq!(send(&srv, p, None).await.status(), 401, "anon {}", p.name);
        assert_eq!(
            send(&srv, p, Some(BOB)).await.status(),
            403,
            "bob {}",
            p.name
        );
    }
    // And the numbers: alice's size of `/` isn't what anonymous gets afterwards.
    let srv_ref = &srv;
    let size = |who| async move {
        super::get_as(srv_ref, "/__serv/api/size?path=/", who)
            .await
            .json::<Value>()
            .await
            .unwrap()["files"]
            .as_u64()
            .unwrap()
    };
    let alice = size(Some(ALICE)).await;
    let anon = size(None).await;
    assert!(
        anon < alice,
        "anonymous {anon} must see less than alice {alice}"
    );
}

/// With `anyone = read` the gate is open and anonymous callers read, and `anyone = upload` lets
/// the API take their uploads. A raw `PUT` is never an anonymous write: there
/// is nothing that binds such a request to this origin, so it is a 401 with the challenge, and
/// the UI's own calls get the 401 without the login dialog.
#[tokio::test]
async fn an_anonymous_raw_put_is_a_401_even_at_an_open_gate() {
    // `anyone = upload` is what makes the refusal itself the only thing in the way: without it
    // an anonymous `PUT` is a 401 for lack of the operation, whatever the door does.
    let srv = super::spawn_with(
        &[],
        vec![rule(
            "/",
            &[("anyone", "read"), ("anyone", "upload"), ("alice", "all")],
        )],
        |_| {},
    )
    .await;
    srv.write("a.txt", b"a");
    // The open gate does let an anonymous read through.
    assert_eq!(super::get_as(&srv, "/a.txt", None).await.status(), 200);

    for path in ["/new.txt", "/a.txt", "/sub/deep/new.txt"] {
        let r = request_as(&srv, Method::PUT, path, None)
            .body("PWNED")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(
            r.headers()["www-authenticate"].to_str().unwrap(),
            "Basic realm=\"serv\"",
            "{path}"
        );
        let v: Value = r.json().await.unwrap();
        assert_eq!(v["error"], "unauthorized", "{path}");

        let r = request_as(&srv, Method::PUT, path, None)
            .header("X-Serv-UI", "1")
            .body("PWNED")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED, "{path} from the UI");
        assert!(
            !r.headers().contains_key("www-authenticate"),
            "{path} from the UI"
        );
    }
    assert_eq!(std::fs::read(srv.path("a.txt")).unwrap(), b"a");
    assert!(!srv.path("new.txt").exists());
    assert!(!srv.path("sub").exists());

    // A signed-in caller is let in as usual.
    let r = request_as(&srv, Method::PUT, "/new.txt", Some(ALICE))
        .body("fine")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
}

/// A rebinding page reaches an open gate as an anonymous caller with a hostname `Host`, a
/// matching `Origin` and no `Sec-Fetch-Site` problem. It is still a 401.
#[tokio::test]
async fn an_anonymous_raw_put_with_a_rebound_host_is_a_401() {
    // `anyone = upload` is what makes the refusal itself the only thing in the way: without it
    // an anonymous `PUT` is a 401 for lack of the operation, whatever the door does.
    let srv = super::spawn_with(
        &[],
        vec![rule(
            "/",
            &[("anyone", "read"), ("anyone", "upload"), ("alice", "all")],
        )],
        |_| {},
    )
    .await;
    let addr = srv.url.trim_start_matches("http://").to_string();
    let port = addr.rsplit(':').next().unwrap();
    for host in [
        "evil.example".to_string(),
        format!("evil.example:{port}"),
        format!("127.0.0.1.nip.io:{port}"),
        // A literal host takes the other branch of the old guard. Still a 401.
        addr.clone(),
    ] {
        let req = format!(
            "PUT /rebound.txt HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\n\
             Sec-Fetch-Site: same-origin\r\nConnection: close\r\nContent-Length: 5\r\n\r\nPWNED"
        );
        let mut s = tokio::net::TcpStream::connect(&addr).await.unwrap();
        s.write_all(req.as_bytes()).await.unwrap();
        let mut buf = Vec::new();
        let _ =
            tokio::time::timeout(std::time::Duration::from_secs(10), s.read_to_end(&mut buf)).await;
        let text = String::from_utf8_lossy(&buf);
        let status: u16 = text
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        assert_eq!(status, 401, "Host {host}: {text}");
        assert!(!srv.path("rebound.txt").exists(), "Host {host}");
    }
}
