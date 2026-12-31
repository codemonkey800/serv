//! Moves and copies with several roots: inside one root, between two, and between two that are on
//! different filesystems.

mod multi_root_common;

use std::fs;
use std::path::Path;

use multi_root_common::{RootsServer, spawn_roots};
#[cfg(unix)]
use multi_root_common::{serve, tree};
use reqwest::{Method, RequestBuilder, StatusCode};
use serde_json::{Value, json};
use serv::config::Config;

/// One user with a password, who may do everything, and WebDAV.
fn writable(config: &mut Config) {
    config.auth = vec!["alice:pw".into()];
    config.write = true;
    config.webdav = true;
}

fn put(base: &Path, rel: &str, bytes: &str) {
    let path = base.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn read(base: &Path, rel: &str) -> String {
    fs::read_to_string(base.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

async fn spawn(files: &[(&str, &str)]) -> RootsServer {
    spawn_roots(&["A", "B"], |base, c| {
        writable(c);
        for (rel, bytes) in files {
            put(base, rel, bytes);
        }
    })
    .await
}

fn request(url: &str, method: Method, target: &str) -> RequestBuilder {
    reqwest::Client::new()
        .request(method, format!("{url}{target}"))
        .basic_auth("alice", Some("pw"))
        .header("X-Serv-Write", "1")
}

async fn answer(request: RequestBuilder) -> (StatusCode, Value) {
    let response = request.send().await.expect("request");
    let status = response.status();
    let body = response.text().await.expect("body");
    (status, serde_json::from_str(&body).unwrap_or(Value::Null))
}

/// `POST fs/<route>`.
async fn api(server: &RootsServer, route: &str, body: Value) -> (StatusCode, Value) {
    let target = format!("/__serv/api/fs/{route}");
    answer(request(&server.url, Method::POST, &target).json(&body)).await
}

/// A WebDAV `MOVE` or `COPY` of `from` to `to`, both paths under `/dav`.
async fn dav(url: &str, verb: &str, from: &str, to: &str, overwrite: bool) -> StatusCode {
    let method = Method::from_bytes(verb.as_bytes()).unwrap();
    let response = request(url, method, &format!("/dav{from}"))
        .header("Destination", format!("/dav{to}"))
        .header("Overwrite", if overwrite { "T" } else { "F" })
        .send()
        .await
        .expect("request");
    response.status()
}

#[tokio::test]
async fn a_move_inside_one_root_is_unchanged() {
    let server = spawn(&[("A/a.txt", "a"), ("A/in/keep", "")]).await;
    let (status, entry) = api(
        &server,
        "move",
        json!({"path": "/A/a.txt", "dest": "/A/in"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{entry}");
    assert_eq!(entry["path"], "/A/in/a.txt");
    assert!(!server.path("A/a.txt").exists());
    assert_eq!(read(&server.base, "A/in/a.txt"), "a");
    // Back to the root itself.
    let (status, entry) = api(
        &server,
        "move",
        json!({"path": "/A/in/a.txt", "dest": "/A"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{entry}");
    assert_eq!(entry["path"], "/A/a.txt");
}

#[cfg(unix)]
#[tokio::test]
async fn a_move_between_roots_on_one_filesystem_is_a_rename() {
    use std::os::unix::fs::MetadataExt;

    let server = spawn(&[("A/a.txt", "a"), ("A/b.txt", "b"), ("B/in/keep", "")]).await;
    let inode = |rel: &str| fs::metadata(server.path(rel)).unwrap().ino();

    let before = inode("A/a.txt");
    let (status, entry) = api(
        &server,
        "move",
        json!({"path": "/A/a.txt", "dest": "/B/in/"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{entry}");
    assert_eq!(entry["path"], "/B/in/a.txt");
    assert_eq!(inode("B/in/a.txt"), before);
    assert!(!server.path("A/a.txt").exists());

    // WebDAV renames and moves in one, into the other root's own folder.
    let before = inode("A/b.txt");
    let status = dav(&server.url, "MOVE", "/A/b.txt", "/B/c.txt", false).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(inode("B/c.txt"), before);
    assert!(!server.path("A/b.txt").exists());
}

// Windows won't rename a folder while the finished request still holds its partial open.
#[cfg(unix)]
#[tokio::test]
async fn a_folder_moves_between_roots_with_its_partials_rekeyed() {
    let server = spawn(&[("A/d/f.txt", "f")]).await;
    let upload = "/__serv/api/fs/upload";
    let patch = |path: &str, offset: &str, body: &'static str| {
        let target = format!("{upload}?path={path}&name=big.bin");
        request(&server.url, Method::PATCH, &target)
            .header("Upload-Offset", offset.to_owned())
            .header("Upload-Length", "10")
            .body(body)
            .send()
    };
    let started = patch("/A/d", "0", "01234").await.expect("PATCH");
    assert_eq!(started.status(), StatusCode::NO_CONTENT);

    let (status, entry) = api(&server, "move", json!({"path": "/A/d", "dest": "/B"})).await;
    assert_eq!(status, StatusCode::OK, "{entry}");
    assert_eq!(entry["path"], "/B/d/");
    assert_eq!(read(&server.base, "B/d/f.txt"), "f");
    assert!(!server.path("A/d").exists());

    let target = format!("{upload}?path=/B/d&name=big.bin");
    let held = request(&server.url, Method::HEAD, &target)
        .send()
        .await
        .expect("HEAD");
    assert_eq!(held.headers()["upload-offset"], "5");
    let finished = patch("/B/d", "5", "56789").await.expect("PATCH");
    assert!(finished.status().is_success(), "{}", finished.status());
    assert_eq!(read(&server.base, "B/d/big.bin"), "0123456789");
}

#[tokio::test]
async fn a_copy_between_roots_leaves_the_source() {
    let server = spawn(&[("A/d/f.txt", "f"), ("A/d/sub/g.txt", "g")]).await;
    let (status, out) = api(&server, "copy", json!({"path": "/A/d", "dest": "/B"})).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(out["entry"]["path"], "/B/d/");
    assert_eq!(out["copied"], json!({"files": 2, "folders": 2}));
    for root in ["A", "B"] {
        assert_eq!(read(&server.base, &format!("{root}/d/f.txt")), "f");
        assert_eq!(read(&server.base, &format!("{root}/d/sub/g.txt")), "g");
    }

    let status = dav(&server.url, "COPY", "/A/d/f.txt", "/B/copy.txt", false).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(read(&server.base, "B/copy.txt"), "f");
    assert_eq!(read(&server.base, "A/d/f.txt"), "f");
}

#[tokio::test]
async fn a_root_can_be_copied_into_another_root() {
    let server = spawn(&[
        ("A/a.txt", "a"),
        ("A/sub/b.txt", "b"),
        // serv's own names stay where they are.
        ("A/.serv-trash/old", "gone"),
        ("A/.serv-upload-0123.part", "half"),
    ])
    .await;
    let (status, out) = api(&server, "copy", json!({"path": "/A", "dest": "/B"})).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(out["entry"]["path"], "/B/A/");
    assert_eq!(read(&server.base, "B/A/a.txt"), "a");
    assert_eq!(read(&server.base, "B/A/sub/b.txt"), "b");
    assert!(!server.path("B/A/.serv-trash").exists());
    assert!(!server.path("B/A/.serv-upload-0123.part").exists());

    let status = dav(&server.url, "COPY", "/A/", "/B/again/", false).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(read(&server.base, "B/again/sub/b.txt"), "b");
    // Not into itself.
    for dest in ["/A", "/A/sub"] {
        let (status, out) = api(&server, "copy", json!({"path": "/A", "dest": dest})).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{dest}: {out}");
    }
    assert!(!server.path("A/A").exists());
}

#[tokio::test]
async fn overwrite_and_name_clash_rules_hold_across_roots() {
    let server = spawn(&[
        ("A/f.txt", "from A"),
        ("A/d/x", "x"),
        ("B/f.txt", "in B"),
        ("B/d/y", "y"),
    ])
    .await;
    // Neither `move` nor `copy` replaces.
    for path in ["/A/f.txt", "/A/d"] {
        for route in ["move", "copy"] {
            let (status, out) = api(&server, route, json!({"path": path, "dest": "/B"})).await;
            assert_eq!(status, StatusCode::CONFLICT, "{route} {path}: {out}");
        }
    }
    for verb in ["MOVE", "COPY"] {
        let status = dav(&server.url, verb, "/A/f.txt", "/B/f.txt", false).await;
        assert_eq!(status, StatusCode::PRECONDITION_FAILED, "{verb}");
    }
    assert_eq!(read(&server.base, "B/f.txt"), "in B");
    assert_eq!(read(&server.base, "A/f.txt"), "from A");

    let body = json!({"path": "/A/f.txt", "dest": "/B", "onConflict": "rename"});
    let (status, out) = api(&server, "copy", body).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(out["entry"]["path"], "/B/f (1).txt");

    let status = dav(&server.url, "COPY", "/A/f.txt", "/B/f%20%281%29.txt", true).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let status = dav(&server.url, "MOVE", "/A/d", "/B/d", true).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(read(&server.base, "B/d/x"), "x");
    assert!(!server.path("B/d/y").exists());
    let status = dav(&server.url, "MOVE", "/A/f.txt", "/B/f.txt", true).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(read(&server.base, "B/f.txt"), "from A");
    assert_eq!(fs::read_dir(server.path("A")).unwrap().count(), 0);
    // Nothing moved aside is left behind. Off Unix the replaced folder stays, under a partial's
    // name.
    let left = if cfg!(unix) { 3 } else { 4 };
    assert_eq!(fs::read_dir(server.path("B")).unwrap().count(), left);
}

/// Serves `A` from the temp folder and `B` from `/dev/shm`, which is another filesystem on most
/// Linux machines; elsewhere there is nothing to test this with.
#[cfg(unix)]
#[tokio::test]
async fn a_move_between_filesystems_is_a_400_and_moves_nothing() {
    use std::os::unix::fs::MetadataExt;

    let (_tmp, base) = tree(&["A"]);
    let Ok(other) = tempfile::tempdir_in("/dev/shm") else {
        eprintln!("skipped: no /dev/shm");
        return;
    };
    let shm = other.path().canonicalize().expect("canonical temp folder");
    if fs::metadata(&base).unwrap().dev() == fs::metadata(&shm).unwrap().dev() {
        eprintln!("skipped: /dev/shm is on the temp folder's filesystem");
        return;
    }
    put(&base, "A/f.txt", "from A");
    put(&base, "A/d/x", "x");
    put(&shm, "f.txt", "in B");
    put(&shm, "d/y", "y");
    fs::create_dir(shm.join("in")).unwrap();

    let cache = tempfile::tempdir().unwrap();
    let a = base.join("A");
    let mut config = Config::for_roots(&[(None, &a), (Some("B"), &shm)]);
    config.cache_dir = cache.path().to_path_buf();
    writable(&mut config);
    let url = serve(config).await;

    for path in ["/A/f.txt", "/A/d"] {
        let target = "/__serv/api/fs/move";
        let body = json!({"path": path, "dest": "/B/in"});
        let (status, out) = answer(request(&url, Method::POST, target).json(&body)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}: {out}");
        assert_eq!(out["message"], "can't move between filesystems");
    }
    // Nor in place of something, which is left as it was.
    for (from, to) in [
        ("/A/f.txt", "/B/new.txt"),
        ("/A/f.txt", "/B/f.txt"),
        ("/A/f.txt", "/B/d"),
        ("/A/d", "/B/d"),
        ("/A/d", "/B/f.txt"),
    ] {
        let status = dav(&url, "MOVE", from, to, true).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{from} {to}");
    }
    assert_eq!(read(&base, "A/f.txt"), "from A");
    assert_eq!(read(&base, "A/d/x"), "x");
    assert_eq!(read(&shm, "f.txt"), "in B");
    assert_eq!(read(&shm, "d/y"), "y");
    assert_eq!(fs::read_dir(&shm).unwrap().count(), 3);
    assert_eq!(fs::read_dir(shm.join("in")).unwrap().count(), 0);

    // A copy writes in the destination folder, so it crosses filesystems.
    let body = json!({"path": "/A/d", "dest": "/B/in"});
    let target = "/__serv/api/fs/copy";
    let (status, out) = answer(request(&url, Method::POST, target).json(&body)).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    let status = dav(&url, "COPY", "/A/f.txt", "/B/f.txt", true).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(read(&shm, "in/d/x"), "x");
    assert_eq!(read(&shm, "f.txt"), "from A");
    assert_eq!(read(&base, "A/f.txt"), "from A");
}
