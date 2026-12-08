//! Write mode: `/__serv/api/fs/*` upload, mkdir, rename and delete.

mod common;

use std::time::Duration;

use common::{TestServer, spawn};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

async fn writable() -> TestServer {
    spawn(|c| c.write = true).await
}

/// A request that carries the `X-Serv-Write: 1` header.
fn req(t: &TestServer, method: Method, path: &str) -> reqwest::RequestBuilder {
    t.client
        .request(method, t.at(path))
        .header("X-Serv-Write", "1")
}

async fn post(t: &TestServer, op: &str, body: Value) -> reqwest::Response {
    req(t, Method::POST, &format!("/__serv/api/fs/{op}"))
        .json(&body)
        .send()
        .await
        .expect("POST")
}

async fn upload(t: &TestServer, query: &str, body: &'static [u8]) -> reqwest::Response {
    req(t, Method::PUT, &format!("/__serv/api/fs/upload?{query}"))
        .body(body)
        .send()
        .await
        .expect("PUT")
}

async fn error_code(r: reqwest::Response) -> String {
    let v: Value = r.json().await.expect("error JSON");
    assert!(v["message"].is_string(), "error shape: {v}");
    v["error"].as_str().expect("error code").to_string()
}

/// The files in `dir` whose names look like upload part files.
fn part_files(dir: &std::path::Path) -> Vec<String> {
    walkdir_names(dir)
        .into_iter()
        .filter(|n| n.contains(".serv-upload-"))
        .collect()
}

fn walkdir_names(dir: &std::path::Path) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in rd.flatten() {
        let p = e.path();
        out.push(p.display().to_string());
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            out.extend(walkdir_names(&p));
        }
    }
    out
}

fn assert_entry_shape(v: &Value) {
    let obj = v.as_object().expect("Entry object");
    let mut keys: Vec<&str> = obj.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "hidden",
            "isDir",
            "isSymlink",
            "kind",
            "mime",
            "mtime",
            "name",
            "path",
            "size"
        ]
    );
    assert!(v["name"].is_string());
    assert!(v["path"].as_str().is_some_and(|p| p.starts_with('/')));
    assert!(v["kind"].is_string());
    assert!(v["mime"].is_string());
    assert!(v["size"].is_u64());
    assert!(v["mtime"].as_u64().is_some_and(|m| m > 0));
    assert!(v["isDir"].is_boolean());
    assert!(v["isSymlink"].is_boolean());
    assert!(v["hidden"].is_boolean());
}

// ---- guards ----

#[tokio::test]
async fn disabled_without_write_flag() {
    let t = spawn(|_| {}).await;
    t.mkdir("a");
    t.write("f.txt", b"x");
    for (op, body) in [
        ("mkdir", json!({"path": "/", "name": "n"})),
        ("rename", json!({"path": "/f.txt", "newName": "g.txt"})),
        ("delete", json!({"path": "/a/", "recursive": true})),
    ] {
        let r = post(&t, op, body).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{op}");
        assert_eq!(error_code(r).await, "write_disabled");
    }
    let r = upload(&t, "path=/&name=u.txt", b"hi").await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "write_disabled");
    assert!(!t.path("n").exists());
    assert!(t.path("f.txt").exists());
    assert!(t.path("a").exists());
    assert!(!t.path("u.txt").exists());
}

#[tokio::test]
async fn missing_header_is_refused() {
    let t = writable().await;
    let r = t
        .client
        .post(t.at("/__serv/api/fs/mkdir"))
        .json(&json!({"path": "/", "name": "n"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "write_disabled");
    let r = t
        .client
        .put(t.at("/__serv/api/fs/upload?path=/&name=u.txt"))
        .header("X-Serv-Write", "0")
        .body("x")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert!(!t.path("n").exists());
    assert!(!t.path("u.txt").exists());
}

#[tokio::test]
async fn foreign_origin_is_refused_and_same_origin_allowed() {
    let t = writable().await;
    for origin in [
        "http://evil.example",
        "http://127.0.0.1:1",
        "null",
        "https://localhost",
    ] {
        let r = req(&t, Method::POST, "/__serv/api/fs/mkdir")
            .header("Origin", origin)
            .json(&json!({"path": "/", "name": "n"}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{origin}");
        assert_eq!(error_code(r).await, "write_disabled");
    }
    assert!(!t.path("n").exists());
    let r = req(&t, Method::POST, "/__serv/api/fs/mkdir")
        .header("Origin", t.url.clone())
        .json(&json!({"path": "/", "name": "n"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert!(t.path("n").is_dir());
}

#[tokio::test]
async fn write_routes_get_no_cors_headers() {
    let t = spawn(|c| {
        c.write = true;
        c.cors = Some(vec![]);
    })
    .await;
    let r = req(&t, Method::POST, "/__serv/api/fs/mkdir")
        .json(&json!({"path": "/", "name": "n"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert!(r.headers().get("access-control-allow-origin").is_none());
}

// ---- mkdir ----

#[tokio::test]
async fn mkdir_happy_path_and_conflict() {
    let t = writable().await;
    t.mkdir("sub");
    let r = post(&t, "mkdir", json!({"path": "/sub/", "name": "new folder"})).await;
    assert_eq!(r.status(), StatusCode::OK);
    let v: Value = r.json().await.unwrap();
    assert_entry_shape(&v);
    assert_eq!(v["name"], "new folder");
    assert_eq!(v["path"], "/sub/new folder/");
    assert_eq!(v["kind"], "directory");
    assert_eq!(v["isDir"], true);
    assert_eq!(v["size"], 0);
    assert!(t.path("sub/new folder").is_dir());

    let r = post(&t, "mkdir", json!({"path": "/sub/", "name": "new folder"})).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(r).await, "conflict");

    t.write("sub/file.txt", b"x");
    let r = post(&t, "mkdir", json!({"path": "/sub/", "name": "file.txt"})).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);

    let r = post(&t, "mkdir", json!({"path": "/missing/", "name": "x"})).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

fn bad_names() -> Vec<String> {
    vec![
        "..".into(),
        ".".into(),
        "a/b".into(),
        "/abs".into(),
        "a\0b".into(),
        "".into(),
        "x".repeat(256),
    ]
}

#[tokio::test]
async fn mkdir_rejects_bad_names() {
    let t = writable().await;
    for name in bad_names() {
        let r = post(&t, "mkdir", json!({"path": "/", "name": name})).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{name:?}");
        assert_eq!(error_code(r).await, "bad_request");
    }
    let r = post(&t, "mkdir", json!({"path": "/", "name": "x".repeat(255)})).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(std::fs::read_dir(t.root_path()).unwrap().count(), 1);
}

#[tokio::test]
async fn bad_bodies_are_bad_requests() {
    let t = writable().await;
    let r = req(&t, Method::POST, "/__serv/api/fs/mkdir")
        .body("not json")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(error_code(r).await, "bad_request");
    let r = post(&t, "rename", json!({"path": "/x"})).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let r = post(&t, "mkdir", json!({"path": "/../", "name": "x"})).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn no_dotfiles_refuses_dot_names() {
    let t = spawn(|c| {
        c.write = true;
        c.dotfiles = false;
    })
    .await;
    t.mkdir(".hidden");
    t.write("f.txt", b"x");
    let r = post(&t, "mkdir", json!({"path": "/", "name": ".git"})).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = post(&t, "mkdir", json!({"path": "/.hidden/", "name": "x"})).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = upload(&t, "path=/&name=a/.env", b"x").await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = post(&t, "rename", json!({"path": "/f.txt", "newName": ".f"})).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = post(
        &t,
        "delete",
        json!({"path": "/.hidden/", "recursive": true}),
    )
    .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert!(t.path(".hidden").is_dir());
    assert!(!t.path(".git").exists());
    assert!(!t.path("a").exists());
}

// ---- rename ----

#[tokio::test]
async fn rename_happy_path() {
    let t = writable().await;
    t.write("docs/old name.txt", b"hello");
    let r = post(
        &t,
        "rename",
        json!({"path": "/docs/old%20name.txt", "newName": "new.md"}),
    )
    .await;
    assert_eq!(r.status(), StatusCode::OK);
    let v: Value = r.json().await.unwrap();
    assert_entry_shape(&v);
    assert_eq!(v["name"], "new.md");
    assert_eq!(v["path"], "/docs/new.md");
    assert_eq!(v["kind"], "markdown");
    assert_eq!(v["size"], 5);
    assert_eq!(v["isDir"], false);
    assert!(!t.path("docs/old name.txt").exists());
    assert_eq!(std::fs::read(t.path("docs/new.md")).unwrap(), b"hello");

    // Folders too.
    let r = post(&t, "rename", json!({"path": "/docs/", "newName": "papers"})).await;
    assert_eq!(r.status(), StatusCode::OK);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["path"], "/papers/");
    assert!(t.path("papers/new.md").exists());
}

#[tokio::test]
async fn rename_conflict_root_and_missing() {
    let t = writable().await;
    t.write("a.txt", b"a");
    t.write("b.txt", b"b");
    let r = post(&t, "rename", json!({"path": "/a.txt", "newName": "b.txt"})).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(r).await, "conflict");
    assert_eq!(std::fs::read(t.path("b.txt")).unwrap(), b"b");
    for root in ["/", "", "//"] {
        let r = post(&t, "rename", json!({"path": root, "newName": "x"})).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{root:?}");
    }
    let r = post(&t, "rename", json!({"path": "/nope", "newName": "x"})).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn rename_rejects_bad_names() {
    let t = writable().await;
    t.write("a.txt", b"a");
    for name in bad_names() {
        let r = post(&t, "rename", json!({"path": "/a.txt", "newName": name})).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{name:?}");
        assert_eq!(error_code(r).await, "bad_request");
    }
    assert!(t.path("a.txt").exists());
    let r = post(&t, "rename", json!({"path": "/../a.txt", "newName": "b"})).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

#[cfg(unix)]
#[tokio::test]
async fn rename_symlink_renames_the_link() {
    let t = writable().await;
    t.write("target.txt", b"t");
    std::os::unix::fs::symlink(t.path("target.txt"), t.path("link")).unwrap();
    let r = post(&t, "rename", json!({"path": "/link", "newName": "link2"})).await;
    assert_eq!(r.status(), StatusCode::OK);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["isSymlink"], true);
    assert!(t.path("target.txt").is_file());
    assert!(!t.path("link").exists());
    let m = std::fs::symlink_metadata(t.path("link2")).unwrap();
    assert!(m.file_type().is_symlink());
}

// ---- delete ----

#[tokio::test]
async fn delete_file_and_folders() {
    let t = writable().await;
    t.write("f.txt", b"x");
    t.mkdir("empty");
    t.write("full/deep/x.txt", b"x");
    let r = post(&t, "delete", json!({"path": "/f.txt"})).await;
    assert_eq!(r.status(), StatusCode::OK);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v, json!({"ok": true}));
    assert!(!t.path("f.txt").exists());

    let r = post(&t, "delete", json!({"path": "/empty/", "recursive": false})).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(!t.path("empty").exists());

    let r = post(&t, "delete", json!({"path": "/full/", "recursive": false})).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(r).await, "conflict");
    assert!(t.path("full/deep/x.txt").exists());

    let r = post(&t, "delete", json!({"path": "/full/", "recursive": true})).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(!t.path("full").exists());

    let r = post(&t, "delete", json!({"path": "/gone.txt"})).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn delete_root_is_refused() {
    let t = writable().await;
    t.write("keep.txt", b"x");
    for root in ["/", "", "/./"] {
        let r = post(&t, "delete", json!({"path": root, "recursive": true})).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{root:?}");
        assert_eq!(error_code(r).await, "bad_request");
    }
    assert!(t.path("keep.txt").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn delete_symlink_keeps_target() {
    let t = writable().await;
    t.write("real/inner.txt", b"x");
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("o.txt"), b"o").unwrap();
    std::os::unix::fs::symlink(t.path("real"), t.path("dirlink")).unwrap();
    std::os::unix::fs::symlink(t.path("real/inner.txt"), t.path("filelink")).unwrap();
    std::os::unix::fs::symlink(outside.path(), t.path("outlink")).unwrap();

    for link in ["/dirlink/", "/filelink", "/outlink"] {
        let r = post(&t, "delete", json!({"path": link, "recursive": true})).await;
        assert_eq!(r.status(), StatusCode::OK, "{link}");
    }
    assert!(std::fs::symlink_metadata(t.path("dirlink")).is_err());
    assert!(std::fs::symlink_metadata(t.path("filelink")).is_err());
    assert!(std::fs::symlink_metadata(t.path("outlink")).is_err());
    assert!(t.path("real/inner.txt").is_file());
    assert!(outside.path().join("o.txt").is_file());
}

// ---- upload ----

#[tokio::test]
async fn upload_happy_path() {
    let t = writable().await;
    t.mkdir("in");
    let r = upload(&t, "path=/in/&name=photo%20one.jpg", b"jpegbytes").await;
    assert_eq!(r.status(), StatusCode::OK);
    let v: Value = r.json().await.unwrap();
    assert_entry_shape(&v);
    assert_eq!(v["name"], "photo one.jpg");
    assert_eq!(v["path"], "/in/photo one.jpg");
    assert_eq!(v["kind"], "image");
    assert_eq!(v["mime"], "image/jpeg");
    assert_eq!(v["size"], 9);
    assert_eq!(v["isDir"], false);
    assert_eq!(v["isSymlink"], false);
    assert_eq!(v["hidden"], false);
    assert_eq!(
        std::fs::read(t.path("in/photo one.jpg")).unwrap(),
        b"jpegbytes"
    );
    assert!(part_files(t.root_path()).is_empty());

    // The file is served right away.
    let r = t.get("/in/photo%20one.jpg").await;
    assert_eq!(r.bytes().await.unwrap().as_ref(), b"jpegbytes");
}

#[tokio::test]
async fn upload_folder_subpaths_create_folders() {
    let t = writable().await;
    let r = upload(&t, "path=/&name=album/2024/a.txt", b"a").await;
    assert_eq!(r.status(), StatusCode::OK);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["name"], "a.txt");
    assert_eq!(v["path"], "/album/2024/a.txt");
    let r = upload(&t, "path=/album/&name=2024%2Fb.txt", b"b").await;
    assert_eq!(r.status(), StatusCode::OK);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["path"], "/album/2024/b.txt");
    assert!(t.path("album/2024/a.txt").is_file());
    assert!(t.path("album/2024/b.txt").is_file());

    // An intermediate that is a file can't become a folder.
    let r = upload(&t, "path=/&name=album/2024/a.txt/c.txt", b"c").await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn upload_overwrite_needs_the_flag() {
    let t = writable().await;
    t.write("f.txt", b"old");
    let r = upload(&t, "path=/&name=f.txt", b"new").await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(r).await, "conflict");
    assert_eq!(std::fs::read(t.path("f.txt")).unwrap(), b"old");

    let r = upload(&t, "path=/&name=f.txt&overwrite=1", b"newer").await;
    assert_eq!(r.status(), StatusCode::OK);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["size"], 5);
    assert_eq!(std::fs::read(t.path("f.txt")).unwrap(), b"newer");

    // A folder is never overwritten.
    t.mkdir("d");
    let r = upload(&t, "path=/&name=d&overwrite=1", b"x").await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert!(t.path("d").is_dir());
    assert!(part_files(t.root_path()).is_empty());
}

#[tokio::test]
async fn upload_rejects_bad_names() {
    let t = writable().await;
    let long = "x".repeat(256);
    for name in [
        "..",
        "a/../b",
        "%2E%2E",
        "",
        "a%00b",
        "/abs",
        "trail/",
        "a//b",
        long.as_str(),
    ] {
        let r = upload(&t, &format!("path=/&name={name}"), b"x").await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{name:?}");
        assert_eq!(error_code(r).await, "bad_request");
    }
    let r = upload(&t, "path=/", b"x").await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let r = upload(&t, "path=/../&name=x", b"x").await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(std::fs::read_dir(t.root_path()).unwrap().count(), 0);
}

#[tokio::test]
async fn upload_over_max_is_413_and_leaves_nothing() {
    let t = spawn(|c| {
        c.write = true;
        c.max_upload = Some("1K".into());
    })
    .await;
    static BIG: [u8; 4096] = [7; 4096];
    // Known length: refused before the body is read.
    let r = upload(&t, "path=/&name=big.bin", &BIG).await;
    assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(error_code(r).await, "too_large");

    // Unknown length: refused mid-stream, and the part file is deleted.
    let chunks: Vec<Result<Vec<u8>, std::io::Error>> = (0..8).map(|_| Ok(vec![7u8; 512])).collect();
    let r = req(
        &t,
        Method::PUT,
        "/__serv/api/fs/upload?path=/&name=big2.bin",
    )
    .body(reqwest::Body::wrap_stream(futures_util::stream::iter(
        chunks,
    )))
    .send()
    .await;
    if let Ok(r) = r {
        assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);
    }
    wait_until(|| part_files(t.root_path()).is_empty()).await;
    assert!(!t.path("big.bin").exists());
    assert!(!t.path("big2.bin").exists());
    assert_eq!(std::fs::read_dir(t.root_path()).unwrap().count(), 0);

    // At the limit is fine.
    static OK: [u8; 1024] = [1; 1024];
    let r = upload(&t, "path=/&name=ok.bin", &OK).await;
    assert_eq!(r.status(), StatusCode::OK);
}

async fn wait_until(mut f: impl FnMut() -> bool) {
    for _ in 0..100 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(f(), "condition not met in time");
}

#[tokio::test]
async fn aborted_upload_leaves_nothing() {
    use tokio::io::AsyncWriteExt;
    let t = writable().await;
    t.mkdir("in");
    let addr = t.url.trim_start_matches("http://").to_string();
    let mut sock = tokio::net::TcpStream::connect(&addr).await.unwrap();
    let head = format!(
        "PUT /__serv/api/fs/upload?path=/in/&name=cut.bin HTTP/1.1\r\nHost: {addr}\r\n\
         X-Serv-Write: 1\r\nContent-Length: 100000\r\n\r\n"
    );
    sock.write_all(head.as_bytes()).await.unwrap();
    sock.write_all(&[0u8; 1000]).await.unwrap();
    sock.flush().await.unwrap();
    // Let the server start streaming into the part file, then hang up.
    wait_until(|| !part_files(t.root_path()).is_empty()).await;
    drop(sock);
    wait_until(|| part_files(t.root_path()).is_empty()).await;
    assert!(!t.path("in/cut.bin").exists());
}

#[tokio::test]
async fn concurrent_uploads_of_one_name_one_wins() {
    let t = writable().await;
    let (tx1, rx1) = tokio::sync::mpsc::channel::<Result<Vec<u8>, std::io::Error>>(4);
    let (tx2, rx2) = tokio::sync::mpsc::channel::<Result<Vec<u8>, std::io::Error>>(4);
    let send = |rx: tokio::sync::mpsc::Receiver<Result<Vec<u8>, std::io::Error>>| {
        let body = reqwest::Body::wrap_stream(tokio_stream(rx));
        req(
            &t,
            Method::PUT,
            "/__serv/api/fs/upload?path=/&name=same.txt",
        )
        .body(body)
        .send()
    };
    let f1 = tokio::spawn(send(rx1));
    let f2 = tokio::spawn(send(rx2));
    tx1.send(Ok(b"one-".to_vec())).await.unwrap();
    tx2.send(Ok(b"two-".to_vec())).await.unwrap();
    // Both are mid-stream before either finishes.
    wait_until(|| part_files(t.root_path()).len() == 2).await;
    tx1.send(Ok(b"first".to_vec())).await.unwrap();
    tx2.send(Ok(b"second".to_vec())).await.unwrap();
    drop(tx1);
    drop(tx2);
    let r1 = f1.await.unwrap().unwrap();
    let r2 = f2.await.unwrap().unwrap();
    let mut statuses = [r1.status(), r2.status()];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::OK, StatusCode::CONFLICT]);
    let body = std::fs::read(t.path("same.txt")).unwrap();
    assert!(body == b"one-first" || body == b"two-second", "{body:?}");
    wait_until(|| part_files(t.root_path()).is_empty()).await;
}

fn tokio_stream<T: Send + 'static>(
    mut rx: tokio::sync::mpsc::Receiver<T>,
) -> impl futures_util::Stream<Item = T> + Send + 'static {
    futures_util::stream::poll_fn(move |cx| rx.poll_recv(cx))
}

// ---- symlink escapes ----

#[cfg(unix)]
#[tokio::test]
async fn writes_through_external_symlink_are_refused_even_with_follow() {
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("victim.txt"), b"v").unwrap();
    std::fs::create_dir(outside.path().join("sub")).unwrap();
    let t = spawn(|c| {
        c.write = true;
        c.follow_external_symlinks = true;
    })
    .await;
    std::os::unix::fs::symlink(outside.path(), t.path("out")).unwrap();

    // Reads through it work with the follow flag.
    let r = t.get("/out/victim.txt").await;
    assert_eq!(r.status(), StatusCode::OK);

    let r = upload(&t, "path=/out/&name=x.txt", b"x").await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN, "upload into link");
    let r = upload(&t, "path=/&name=out/x.txt", b"x").await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN, "upload via name");
    let r = upload(&t, "path=/out/&name=victim.txt&overwrite=1", b"x").await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN, "overwrite");
    let r = post(&t, "mkdir", json!({"path": "/out/", "name": "d"})).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN, "mkdir");
    let r = post(
        &t,
        "rename",
        json!({"path": "/out/victim.txt", "newName": "v2"}),
    )
    .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN, "rename");
    let r = post(&t, "delete", json!({"path": "/out/victim.txt"})).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN, "delete");
    let r = post(
        &t,
        "delete",
        json!({"path": "/out/sub/", "recursive": true}),
    )
    .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN, "delete folder");

    assert_eq!(
        std::fs::read(outside.path().join("victim.txt")).unwrap(),
        b"v"
    );
    assert!(outside.path().join("sub").is_dir());
    let names: Vec<_> = std::fs::read_dir(outside.path())
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert_eq!(names.len(), 2, "{names:?}");
}

// ---- per-operation switches ----

/// A server with exactly one write switch on.
async fn only(op: &str) -> TestServer {
    spawn(|c| match op {
        "upload" => c.allow_upload = true,
        "mkdir" => c.allow_mkdir = true,
        "rename" => c.allow_rename = true,
        "delete" => c.allow_delete = true,
        _ => unreachable!(),
    })
    .await
}

/// Runs the route for `op` against a fixture made by [`seed`].
async fn call(t: &TestServer, op: &str) -> reqwest::Response {
    match op {
        "upload" => upload(t, "path=/&name=u.txt", b"hi").await,
        "mkdir" => post(t, "mkdir", json!({"path": "/", "name": "n"})).await,
        "rename" => post(t, "rename", json!({"path": "/f.txt", "newName": "g.txt"})).await,
        "delete" => post(t, "delete", json!({"path": "/f.txt"})).await,
        _ => unreachable!(),
    }
}

fn seed(t: &TestServer) {
    t.write("f.txt", b"keep");
}

/// Every path under the root with its content, to compare before and after a refusal.
fn tree(t: &TestServer) -> Vec<(String, Option<Vec<u8>>)> {
    let mut v: Vec<_> = walkdir_names(t.root_path())
        .into_iter()
        .map(|p| {
            let c = std::fs::read(&p).ok();
            (p, c)
        })
        .collect();
    v.sort();
    v
}

const OPS: [&str; 4] = ["upload", "mkdir", "rename", "delete"];

#[tokio::test]
async fn each_switch_allows_only_its_own_route() {
    for allowed in OPS {
        for refused in OPS.iter().copied().filter(|o| *o != allowed) {
            let t = only(allowed).await;
            seed(&t);
            let before = tree(&t);
            let r = call(&t, refused).await;
            assert_eq!(r.status(), StatusCode::FORBIDDEN, "{allowed} on: {refused}");
            let v: Value = r.json().await.unwrap();
            assert_eq!(v["error"], "forbidden", "{allowed} on: {refused}");
            let msg = v["message"].as_str().unwrap();
            assert!(msg.starts_with(refused), "{msg}");
            assert!(msg.contains(&format!("--allow-{refused}")), "{msg}");
            assert!(msg.contains("--write"), "{msg}");
            assert_eq!(tree(&t), before, "{allowed} on: {refused} changed the disk");
        }
        let t = only(allowed).await;
        seed(&t);
        let r = call(&t, allowed).await;
        assert_eq!(r.status(), StatusCode::OK, "{allowed} on its own route");
    }
}

#[tokio::test]
async fn one_switch_still_needs_the_header_and_a_same_origin() {
    for allowed in OPS {
        let t = only(allowed).await;
        seed(&t);
        let before = tree(&t);
        let url = |op: &str| t.at(&format!("/__serv/api/fs/{op}"));
        let send = |origin: Option<&str>, header: bool| {
            let mut b = match allowed {
                "upload" => t
                    .client
                    .put(format!("{}?path=/&name=u.txt", url("upload")))
                    .body("hi"),
                "mkdir" => t
                    .client
                    .post(url("mkdir"))
                    .json(&json!({"path": "/", "name": "n"})),
                "rename" => t
                    .client
                    .post(url("rename"))
                    .json(&json!({"path": "/f.txt", "newName": "g.txt"})),
                _ => t
                    .client
                    .post(url("delete"))
                    .json(&json!({"path": "/f.txt"})),
            };
            if header {
                b = b.header("X-Serv-Write", "1");
            }
            if let Some(o) = origin {
                b = b.header("Origin", o);
            }
            b.send()
        };
        for (origin, header) in [(None, false), (Some("http://evil.example"), true)] {
            let r = send(origin, header).await.expect("request");
            assert_eq!(r.status(), StatusCode::FORBIDDEN, "{allowed}");
            assert_eq!(error_code(r).await, "write_disabled", "{allowed}");
            assert_eq!(tree(&t), before, "{allowed}");
        }
    }
}

#[tokio::test]
async fn upload_into_a_new_folder_needs_mkdir() {
    let t = only("upload").await;
    let r = upload(&t, "path=/&name=a/b/c.txt", b"x").await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["error"], "forbidden");
    assert_eq!(
        v["message"],
        "this upload needs a new folder, and mkdir is not allowed"
    );
    assert!(!t.path("a").exists());
    assert!(part_files(t.root_path()).is_empty());

    // Folders that already exist need no mkdir.
    t.mkdir("a/b");
    let r = upload(&t, "path=/&name=a/b/c.txt", b"x").await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(t.path("a/b/c.txt").is_file());

    // Only the missing one is refused.
    let r = upload(&t, "path=/&name=a/new/d.txt", b"x").await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert!(!t.path("a/new").exists());

    let t = spawn(|c| {
        c.allow_upload = true;
        c.allow_mkdir = true;
    })
    .await;
    let r = upload(&t, "path=/&name=a/b/c.txt", b"x").await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(t.path("a/b/c.txt").is_file());
}

#[tokio::test]
async fn overwrite_needs_delete() {
    let t = only("upload").await;
    t.write("f.txt", b"old");
    let r = upload(&t, "path=/&name=f.txt&overwrite=1", b"new").await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(r).await, "conflict");
    assert_eq!(std::fs::read(t.path("f.txt")).unwrap(), b"old");
    assert!(part_files(t.root_path()).is_empty());

    let t = spawn(|c| {
        c.allow_upload = true;
        c.allow_delete = true;
    })
    .await;
    t.write("f.txt", b"old");
    let r = upload(&t, "path=/&name=f.txt&overwrite=1", b"new").await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(std::fs::read(t.path("f.txt")).unwrap(), b"new");
}
