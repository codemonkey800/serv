//! Folder downloads as tar and tar.gz: `GET /__serv/download?format=tar|tar.gz`.

mod common;

use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::time::Duration;

use common::{TestServer, spawn};
use futures_util::StreamExt;
use serde_json::Value;
use tar::{Archive, EntryType};

/// What a tar entry carries: its bytes, permission bits and entry type.
type Entries = BTreeMap<String, (Vec<u8>, u32, EntryType)>;

async fn json(s: &TestServer, path: &str) -> (u16, Value) {
    let res = s.get(path).await;
    let status = res.status().as_u16();
    (status, res.json().await.expect("json body"))
}

fn untar(bytes: &[u8]) -> Entries {
    let mut out = BTreeMap::new();
    let mut a = Archive::new(Cursor::new(bytes));
    for e in a.entries().expect("valid tar") {
        let mut e = e.expect("entry");
        let name = e.path().expect("path").to_string_lossy().into_owned();
        let mode = e.header().mode().expect("mode");
        let kind = e.header().entry_type();
        let mut buf = Vec::new();
        e.read_to_end(&mut buf).expect("read entry");
        out.insert(name, (buf, mode, kind));
    }
    out
}

fn gunzip(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(bytes)
        .read_to_end(&mut out)
        .expect("valid gzip");
    out
}

fn names(e: &Entries) -> Vec<&str> {
    e.keys().map(String::as_str).collect()
}

fn root_name(s: &TestServer) -> String {
    s.root_path()
        .canonicalize()
        .expect("canon")
        .file_name()
        .expect("name")
        .to_string_lossy()
        .into_owned()
}

fn random() -> Vec<u8> {
    (0..200_000u64)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect()
}

/// The `proj` fixture: files, nested and empty folders, hidden files and links.
/// Returns the random file's bytes and the folder the outside links point at.
fn fixture(s: &TestServer) -> (Vec<u8>, tempfile::TempDir) {
    let random = random();
    s.write("proj/a.txt", &b"hello ".repeat(1000));
    s.write("proj/sub/b.bin", &random);
    s.write("proj/sub/deep/c.png", b"png-ish");
    s.write("proj/.secret", b"hidden");
    s.write("proj/.git/config", b"hidden too");
    s.mkdir("proj/empty");
    s.write("other/inside.txt", b"inside the root");
    let outside = tempfile::tempdir().expect("outside dir");
    std::fs::write(outside.path().join("x.txt"), b"outside").expect("write outside");

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(outside.path(), s.path("proj/out_dir")).expect("symlink");
        symlink(outside.path().join("x.txt"), s.path("proj/out_file.txt")).expect("symlink");
        symlink(s.path("other/inside.txt"), s.path("proj/in_link.txt")).expect("symlink");
    }
    (random, outside)
}

fn proj_names() -> Vec<&'static str> {
    let mut want = vec![
        "proj/",
        "proj/a.txt",
        "proj/empty/",
        "proj/sub/",
        "proj/sub/b.bin",
        "proj/sub/deep/",
        "proj/sub/deep/c.png",
    ];
    if cfg!(unix) {
        want.push("proj/in_link.txt");
    }
    want.sort();
    want
}

fn check_proj(files: &Entries, random: &[u8]) {
    assert_eq!(names(files), proj_names());
    assert_eq!(files["proj/a.txt"].0, b"hello ".repeat(1000));
    assert_eq!(files["proj/sub/b.bin"].0, random);
    assert_eq!(files["proj/sub/deep/c.png"].0, b"png-ish");
    assert_eq!(files["proj/a.txt"].2, EntryType::Regular);
    assert_eq!(files["proj/empty/"].2, EntryType::Directory);
    if cfg!(unix) {
        assert_eq!(files["proj/in_link.txt"].0, b"inside the root");
        assert_eq!(files["proj/in_link.txt"].2, EntryType::Regular);
    }
}

#[tokio::test]
async fn tar_download_round_trips() {
    let s = spawn(|c| c.dotfiles = false).await;
    let (random, _outside) = fixture(&s);

    let res = s.get("/__serv/download?path=/proj/&format=tar").await;
    assert_eq!(res.status(), 200);
    let h = res.headers().clone();
    assert_eq!(h["content-type"], "application/x-tar");
    assert_eq!(
        h["content-disposition"],
        "attachment; filename=\"proj.tar\""
    );
    assert!(h.get("content-length").is_none(), "{h:?}");
    assert_eq!(h["cache-control"], "no-store");
    let body = res.bytes().await.expect("body");
    check_proj(&untar(&body), &random);
}

#[tokio::test]
async fn tar_gz_download_round_trips() {
    let s = spawn(|c| c.dotfiles = false).await;
    let (random, _outside) = fixture(&s);

    let res = s.get("/__serv/download?path=/proj/&format=tar.gz").await;
    assert_eq!(res.status(), 200);
    let h = res.headers().clone();
    assert_eq!(h["content-type"], "application/gzip");
    assert_eq!(
        h["content-disposition"],
        "attachment; filename=\"proj.tar.gz\""
    );
    assert!(h.get("content-length").is_none(), "{h:?}");
    assert_eq!(h["cache-control"], "no-store");
    assert!(h.get("content-encoding").is_none(), "{h:?}");
    let body = res.bytes().await.expect("body");
    assert_eq!(&body[..2], &[0x1f, 0x8b]);
    check_proj(&untar(&gunzip(&body)), &random);
}

#[tokio::test]
async fn hidden_names_are_left_out_of_tar_and_tar_gz() {
    let s = spawn(|c| {
        c.hide = vec!["*.log".parse().unwrap(), "node_modules".parse().unwrap()];
    })
    .await;
    s.write("d/a.log", b"x");
    s.write("d/node_modules/pkg/index.js", b"x");
    s.write("d/sub/deep/b.LOG", b"x");
    s.write("d/sub/deep/c.txt", b"x");
    s.write("d/v.txt", b"v");
    for format in ["tar", "tar.gz"] {
        let res = s
            .get(&format!("/__serv/download?path=/d&format={format}"))
            .await;
        assert_eq!(res.status(), 200, "{format}");
        let body = res.bytes().await.expect("body");
        let tar = if format == "tar" {
            body.to_vec()
        } else {
            gunzip(&body)
        };
        let files = untar(&tar);
        let got: Vec<&str> = names(&files)
            .into_iter()
            .filter(|n| !n.ends_with('/'))
            .collect();
        assert_eq!(got, ["d/sub/deep/c.txt", "d/v.txt"], "{format}");
        assert!(
            names(&files).iter().all(|n| !n.contains("node_modules")),
            "{format}: {:?}",
            names(&files)
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn tar_keeps_unix_modes() {
    use std::os::unix::fs::PermissionsExt;

    let s = spawn(|_| {}).await;
    s.write("m/private.txt", b"p");
    s.mkdir("m/dir");
    s.write("m/dir/x", b"x");
    let set = |rel: &str, mode: u32| {
        std::fs::set_permissions(s.path(rel), std::fs::Permissions::from_mode(mode))
            .expect("chmod");
    };
    set("m/private.txt", 0o640);
    set("m/dir", 0o750);

    let res = s.get("/__serv/download?path=/m/&format=tar").await;
    let files = untar(&res.bytes().await.expect("body"));
    assert_eq!(files["m/private.txt"].1 & 0o7777, 0o640);
    assert_eq!(files["m/dir/"].1 & 0o7777, 0o750);
}

#[tokio::test]
async fn the_root_downloads_under_its_own_name() {
    let s = spawn(|_| {}).await;
    s.write("a/one.txt", b"1");
    s.write("two.txt", b"2");
    let root = root_name(&s);

    let res = s.get("/__serv/download?path=/&format=tar").await;
    assert_eq!(res.status(), 200);
    assert_eq!(
        res.headers()["content-disposition"],
        format!("attachment; filename=\"{root}.tar\"")
    );
    let files = untar(&res.bytes().await.expect("body"));
    assert!(
        files.contains_key(&format!("{root}/")),
        "{:?}",
        names(&files)
    );
    assert_eq!(files[&format!("{root}/a/one.txt")].0, b"1");
    assert_eq!(files[&format!("{root}/two.txt")].0, b"2");
    assert!(files.keys().all(|k| k.starts_with(&format!("{root}/"))));
}

#[tokio::test]
async fn format_values_are_exact() {
    let s = spawn(|_| {}).await;
    s.write("d/a.txt", b"a");

    let res = s.get("/__serv/download?path=/d/&format=zip").await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()["content-type"], "application/zip");
    assert_eq!(
        res.headers()["content-disposition"],
        "attachment; filename=\"d.zip\""
    );
    let bytes = res.bytes().await.expect("body");
    let zip = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).expect("readable zip");
    assert_eq!(zip.len(), 1);

    for bad in ["rar", "", "TAR", "tgz", "tar.GZ", "zip%20"] {
        let (status, v) = json(&s, &format!("/__serv/download?path=/d/&format={bad}")).await;
        assert_eq!(status, 400, "format={bad:?}");
        assert_eq!(v["error"], "bad_request", "format={bad:?}");
        assert_eq!(
            v["message"], "format must be zip, tar or tar.gz",
            "format={bad:?}"
        );
    }
}

#[tokio::test]
async fn other_errors_are_unchanged() {
    let s = spawn(|_| {}).await;
    s.write("d/a.txt", b"a");
    for f in ["tar", "tar.gz", "zip"] {
        let (status, v) = json(&s, &format!("/__serv/download?path=/d/a.txt&format={f}")).await;
        assert_eq!(
            (status, v["error"].as_str()),
            (400, Some("bad_request")),
            "{f}"
        );
        let (status, _) = json(&s, &format!("/__serv/download?path=/nope/&format={f}")).await;
        assert_eq!(status, 404, "{f}");
    }
}

#[tokio::test]
async fn show_dir_false_hides_every_format() {
    let s = spawn(|c| c.show_dir = false).await;
    s.write("private/secret.txt", b"shh");
    for f in ["zip", "tar", "tar.gz", "bogus", ""] {
        let (status, v) = json(&s, &format!("/__serv/download?path=/private/&format={f}")).await;
        assert_eq!(status, 404, "format={f:?}");
        assert_eq!(v["error"], "not_found", "format={f:?}");
    }
}

#[tokio::test]
async fn archives_are_never_compressed_in_transit() {
    let s = spawn(|_| {}).await;
    s.write("t/big.txt", &b"compressible text ".repeat(5000));
    s.write("t/small.txt", &b"x".repeat(2000));

    for f in ["tar", "tar.gz"] {
        let res = s
            .client
            .get(s.at(&format!("/__serv/download?path=/t/&format={f}")))
            .header("accept-encoding", "gzip, br")
            .send()
            .await
            .expect("GET");
        assert_eq!(res.status(), 200);
        assert!(res.headers().get("content-encoding").is_none(), "{f}");
        let body = res.bytes().await.expect("body");
        let tar = if f == "tar.gz" {
            gunzip(&body)
        } else {
            body.to_vec()
        };
        let files = untar(&tar);
        assert_eq!(files["t/big.txt"].0, b"compressible text ".repeat(5000));
        assert_eq!(files["t/small.txt"].0.len(), 2000);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn links_leaving_the_root_are_not_archived() {
    use std::os::unix::fs::symlink;

    let s = spawn(|_| {}).await;
    let outside = tempfile::tempdir().expect("outside dir");
    let sentinel = "SENTINEL-outside-the-root-9f3a";
    std::fs::write(outside.path().join("secret.txt"), sentinel).expect("write");
    s.write("l/ok.txt", b"ok");
    symlink(outside.path().join("secret.txt"), s.path("l/leak.txt")).expect("symlink");
    symlink(outside.path(), s.path("l/leak_dir")).expect("symlink");

    for f in ["tar", "tar.gz"] {
        let res = s
            .get(&format!("/__serv/download?path=/l/&format={f}"))
            .await;
        let body = res.bytes().await.expect("body");
        let tar = if f == "tar.gz" {
            gunzip(&body)
        } else {
            body.to_vec()
        };
        assert!(!String::from_utf8_lossy(&tar).contains(sentinel), "{f}");
        assert_eq!(names(&untar(&tar)), ["l/", "l/ok.txt"], "{f}");
    }
}

#[tokio::test]
async fn aborting_a_large_tar_download_leaves_the_server_healthy() {
    let s = spawn(|_| {}).await;
    let chunk = vec![7u8; 8 * 1024 * 1024];
    for i in 0..8 {
        s.write(&format!("big/clip{i}.mp4"), &chunk);
    }
    for _ in 0..3 {
        let res = s.get("/__serv/download?path=/big/&format=tar").await;
        assert_eq!(res.status(), 200);
        let mut stream = res.bytes_stream();
        let mut got = 0usize;
        while got < 512 * 1024 {
            got += stream
                .next()
                .await
                .expect("some bytes")
                .expect("chunk")
                .len();
        }
        drop(stream);
    }
    tokio::time::sleep(Duration::from_millis(200)).await;

    let res = s.get("/__serv/download?path=/big/&format=tar").await;
    let files = untar(&res.bytes().await.expect("body"));
    assert_eq!(files.len(), 9);
    assert!(
        files
            .iter()
            .filter(|(k, _)| k.ends_with(".mp4"))
            .all(|(_, v)| v.0.len() == chunk.len())
    );
    let (status, _) = json(&s, "/__serv/api/zip/list?path=/missing.zip").await;
    assert_eq!(status, 404);
}

#[cfg(unix)]
#[tokio::test]
async fn tar_download_sanitizes_entry_names() {
    // The served root name is also used as the top-level tar entry.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("tar\\root");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("a\\b\u{0085}.txt"), b"hello").unwrap();
    let s = spawn(|c| c.root = root.clone()).await;

    let res = s.get("/__serv/download?path=/&format=tar").await;
    assert_eq!(res.status(), 200);
    let files = untar(&res.bytes().await.expect("body"));
    assert_eq!(names(&files), ["tar_root/", "tar_root/a_b_.txt"]);
    assert_eq!(files["tar_root/a_b_.txt"].0, b"hello");
}

#[cfg(unix)]
#[tokio::test]
async fn folder_downloads_error_beyond_the_depth_limit() {
    let s = spawn(|_| {}).await;
    let folder = format!("proj/{}", "d/".repeat(256));
    s.mkdir(&folder);
    for format in ["zip", "tar", "tar.gz"] {
        let route = format!("/__serv/download?path=/proj&format={format}");
        let res = s.get(&route).await;
        assert_eq!(res.status(), 200);
        assert!(res.bytes().await.is_ok(), "{format} at the limit");
    }
    s.write(&format!("{folder}file"), b"too deep");
    for format in ["zip", "tar", "tar.gz"] {
        let route = format!("/__serv/download?path=/proj&format={format}");
        // A fast body error can close the connection before HTTP/1 flushes the headers.
        if let Ok(res) = s.client.get(s.at(&route)).send().await {
            assert_eq!(res.status(), 200);
            assert!(res.bytes().await.is_err(), "{format} beyond the limit");
        }
    }
}

#[tokio::test]
async fn folder_downloads_refuse_a_folder_over_the_entry_bound() {
    let s = spawn(|c| c.conn_limits.max_dir_children = 3).await;
    s.mkdir("small");
    s.write("small/f", b"hi");
    s.mkdir("full");
    s.mkdir("big");
    for n in ["a", "b", "c"] {
        s.write(&format!("full/{n}"), b"x");
        s.write(&format!("big/{n}"), b"x");
    }
    s.write("big/d", b"x");
    for format in ["zip", "tar", "tar.gz"] {
        let res = s
            .get(&format!("/__serv/download?path=/big&format={format}"))
            .await;
        assert_eq!(res.status(), 507, "{format}");
        let body: Value = res.json().await.unwrap();
        assert_eq!(body["error"], "too_many_entries", "{format}");
        assert_eq!(body["message"], "the folder has more than 3 entries");

        // The stream slot was released, and a folder at the bound downloads completely.
        let res = s
            .get(&format!("/__serv/download?path=/small&format={format}"))
            .await;
        assert_eq!(res.status(), 200, "{format}");
        assert!(res.bytes().await.is_ok(), "{format}");
        let res = s
            .get(&format!("/__serv/download?path=/full&format={format}"))
            .await;
        assert_eq!(res.status(), 200, "{format}");
        assert!(res.bytes().await.unwrap().len() > 100, "{format}");
    }
}

#[tokio::test]
async fn folder_downloads_fail_on_a_nested_folder_over_the_entry_bound() {
    let s = spawn(|c| c.conn_limits.max_dir_children = 3).await;
    s.mkdir("proj/big");
    for n in ["a", "b", "c", "d"] {
        s.write(&format!("proj/big/{n}"), b"x");
    }
    for format in ["zip", "tar", "tar.gz"] {
        let route = format!("/__serv/download?path=/proj&format={format}");
        // A fast body error can close the connection before HTTP/1 flushes the headers.
        if let Ok(res) = s.client.get(s.at(&route)).send().await {
            assert_eq!(res.status(), 200, "{format}");
            assert!(res.bytes().await.is_err(), "{format}");
        }
    }
}
