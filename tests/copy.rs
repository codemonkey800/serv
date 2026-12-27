//! `POST /__serv/api/fs/copy`: copies a file or a folder tree, never replacing anything.

mod common;

use std::path::Path;

use common::{TestServer, snapshot, spawn};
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

async fn post(t: &TestServer, body: Value) -> reqwest::Response {
    req(t, Method::POST, "/__serv/api/fs/copy")
        .json(&body)
        .send()
        .await
        .expect("POST")
}

/// The status and JSON body of a copy.
async fn copy(t: &TestServer, body: Value) -> (StatusCode, Value) {
    let r = post(t, body).await;
    let status = r.status();
    (status, r.json().await.expect("JSON"))
}

/// Asserts that a copy is refused with `status` and the error `code`, and returns the message.
async fn refused(t: &TestServer, body: Value, status: StatusCode, code: &str) -> String {
    let (got, v) = copy(t, body.clone()).await;
    assert_eq!(got, status, "{body}: {v}");
    assert_eq!(v["error"], code, "{body}: {v}");
    v["message"].as_str().expect("message").to_string()
}

fn read(t: &TestServer, rel: &str) -> String {
    std::fs::read_to_string(t.path(rel)).expect(rel)
}

/// The upload part files anywhere under `dir`.
fn part_files(dir: &Path) -> Vec<std::path::PathBuf> {
    snapshot(dir)
        .into_keys()
        .filter(|p| p.to_string_lossy().contains(".serv-upload-"))
        .collect()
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
}

#[tokio::test]
async fn a_file_is_copied_into_another_folder() {
    let t = writable().await;
    t.write("a.txt", b"hello");
    t.mkdir("d");
    let (status, v) = copy(&t, json!({"path": "/a.txt", "dest": "/d/"})).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_entry_shape(&v["entry"]);
    assert_eq!(v["entry"]["name"], "a.txt");
    assert_eq!(v["entry"]["path"], "/d/a.txt");
    assert_eq!(v["entry"]["size"], 5);
    assert_eq!(v["entry"]["isDir"], false);
    assert_eq!(v["copied"], json!({"files": 1, "folders": 0}));
    assert_eq!(v["failed"], json!([]));
    assert_eq!(v["stopped"], false);
    assert_eq!(read(&t, "a.txt"), "hello");
    assert_eq!(read(&t, "d/a.txt"), "hello");
    assert!(part_files(t.root_path()).is_empty());
}

#[tokio::test]
async fn a_folder_tree_is_copied_whole() {
    let t = writable().await;
    t.write("src/a.txt", b"a");
    t.write("src/one/b.txt", b"b");
    t.write("src/one/two/c.txt", b"c");
    t.write("src/.env", b"e");
    t.write("src/.DS_Store", b"d");
    t.write("src/._a.txt", b"r");
    t.mkdir("src/empty");
    t.mkdir("d");
    let (status, v) = copy(&t, json!({"path": "/src/", "dest": "/d"})).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_entry_shape(&v["entry"]);
    assert_eq!(v["entry"]["path"], "/d/src/");
    assert_eq!(v["entry"]["isDir"], true);
    assert_eq!(v["copied"], json!({"files": 6, "folders": 4}));
    assert_eq!(v["failed"], json!([]));
    for (rel, body) in [
        ("a.txt", "a"),
        ("one/b.txt", "b"),
        ("one/two/c.txt", "c"),
        (".env", "e"),
        // WebDAV leaves these out; this route copies what a listing shows.
        (".DS_Store", "d"),
        ("._a.txt", "r"),
    ] {
        assert_eq!(read(&t, &format!("d/src/{rel}")), body, "{rel}");
        assert_eq!(read(&t, &format!("src/{rel}")), body, "{rel}");
    }
    assert!(t.path("d/src/empty").is_dir());

    // The entry has the folder's time as the copy left it, as the next listing does.
    let listing: Value = t
        .get("/__serv/api/list?path=/d/")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(listing["entries"][0]["mtime"], v["entry"]["mtime"]);
}

#[tokio::test]
async fn names_and_destinations_are_decoded() {
    let t = writable().await;
    t.write("my docs/café 1.txt", b"x");
    t.mkdir("a b/日本");
    let path = "/my%20docs/caf%C3%A9%201.txt";
    for (dest, landed) in [
        ("/a%20b", "a b"),
        ("/a%20b/%E6%97%A5%E6%9C%AC/", "a b/日本"),
        ("/", ""),
    ] {
        let (status, v) = copy(&t, json!({"path": path, "dest": dest})).await;
        assert_eq!(status, StatusCode::OK, "{dest}: {v}");
        assert_eq!(v["entry"]["name"], "café 1.txt");
        let rel = format!("{landed}/café 1.txt");
        assert_eq!(
            v["entry"]["path"],
            format!("/{}", rel.trim_start_matches('/'))
        );
        assert_eq!(read(&t, &rel), "x");
    }
    // `newName` is plain text, not percent-encoded.
    let (status, v) = copy(
        &t,
        json!({"path": path, "dest": "/", "newName": "new %20 name.txt"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["entry"]["path"], "/new %20 name.txt");
    assert_eq!(read(&t, "new %20 name.txt"), "x");
}

#[tokio::test]
async fn a_folder_takes_a_new_name() {
    let t = writable().await;
    t.write("src/a.txt", b"a");
    let body = json!({"path": "/src", "dest": "/", "newName": "other"});
    let (status, v) = copy(&t, body).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["entry"]["path"], "/other/");
    assert_eq!(read(&t, "other/a.txt"), "a");
}

#[tokio::test]
async fn a_taken_name_is_refused_and_left_alone() {
    let t = writable().await;
    t.write("file", b"new");
    t.write("folder/inner.txt", b"new");
    t.write("d/file/keep.txt", b"old");
    t.write("d/folder", b"old");
    t.write("e/file", b"old");
    t.write("e/folder/keep.txt", b"old");
    let before = snapshot(t.root_path());
    for body in [
        // A file over a folder, a folder over a file.
        json!({"path": "/file", "dest": "/d"}),
        json!({"path": "/folder", "dest": "/d"}),
        // A file over a file, a folder over a folder.
        json!({"path": "/file", "dest": "/e"}),
        json!({"path": "/folder", "dest": "/e", "onConflict": "fail"}),
        // Beside itself.
        json!({"path": "/file", "dest": "/"}),
        json!({"path": "/folder", "dest": "/"}),
    ] {
        let message = refused(&t, body.clone(), StatusCode::CONFLICT, "conflict").await;
        assert_eq!(message, "the name is taken in the destination", "{body}");
    }
    assert_eq!(snapshot(t.root_path()), before);
}

#[tokio::test]
async fn rename_numbers_the_copy() {
    let t = writable().await;
    t.write("a.txt", b"a");
    t.write("dir/b.txt", b"b");
    for (path, name, entry_path) in [
        ("/a.txt", "a (1).txt", "/a (1).txt"),
        ("/a.txt", "a (2).txt", "/a (2).txt"),
        ("/dir/", "dir (1)", "/dir (1)/"),
        ("/dir", "dir (2)", "/dir (2)/"),
    ] {
        let body = json!({"path": path, "dest": "/", "onConflict": "rename"});
        let (status, v) = copy(&t, body).await;
        assert_eq!(status, StatusCode::OK, "{v}");
        assert_eq!(v["entry"]["name"], name);
        assert_eq!(v["entry"]["path"], entry_path);
    }
    assert_eq!(read(&t, "a.txt"), "a");
    assert_eq!(read(&t, "a (2).txt"), "a");
    assert_eq!(read(&t, "dir (1)/b.txt"), "b");
    assert_eq!(read(&t, "dir (2)/b.txt"), "b");
    assert!(!t.path("dir (1)/dir").exists());
    assert!(part_files(t.root_path()).is_empty());
}

#[tokio::test]
async fn bad_requests_copy_nothing() {
    let t = writable().await;
    t.write("a.txt", b"a");
    t.write("src/sub/b.txt", b"b");
    t.mkdir("d");
    let before = snapshot(t.root_path());
    for on_conflict in ["overwrite", "x", ""] {
        let body = json!({"path": "/a.txt", "dest": "/d", "onConflict": on_conflict});
        let message = refused(&t, body, StatusCode::BAD_REQUEST, "bad_request").await;
        assert_eq!(message, "onConflict must be fail or rename");
    }
    for body in ["{", "[]", r#"{"dest":"/d"}"#, r#"{"path":"/a.txt"}"#] {
        let r = req(&t, Method::POST, "/__serv/api/fs/copy")
            .body(body)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{body}");
    }
    for name in ["", ".", "..", "x/y", "x\\y"] {
        let body = json!({"path": "/a.txt", "dest": "/d", "newName": name});
        refused(&t, body, StatusCode::BAD_REQUEST, "bad_request").await;
    }
    for (path, dest) in [("/nope", "/d"), ("/a.txt", "/nope"), ("/a.txt/", "/d")] {
        let body = json!({"path": path, "dest": dest});
        refused(&t, body, StatusCode::NOT_FOUND, "not_found").await;
    }
    for dest in ["/a.txt", "/a.txt/"] {
        let body = json!({"path": "/src", "dest": dest});
        let message = refused(&t, body, StatusCode::BAD_REQUEST, "bad_request").await;
        assert_eq!(message, "dest must be a folder");
    }
    for path in ["/", ""] {
        let body = json!({"path": path, "dest": "/d"});
        let message = refused(&t, body, StatusCode::BAD_REQUEST, "bad_request").await;
        assert_eq!(message, "the root can't be copied");
    }
    assert_eq!(snapshot(t.root_path()), before);
}

#[tokio::test]
async fn a_folder_is_not_copied_into_itself() {
    let t = writable().await;
    t.write("src/sub/deeper/a.txt", b"a");
    let before = snapshot(t.root_path());
    for (dest, new_name, on_conflict) in [
        ("/src", None, "fail"),
        ("/src/", None, "rename"),
        ("/src/sub", None, "fail"),
        ("/src/sub/deeper", Some("x"), "rename"),
    ] {
        let mut body = json!({"path": "/src", "dest": dest, "onConflict": on_conflict});
        if let Some(name) = new_name {
            body["newName"] = json!(name);
        }
        let message = refused(&t, body, StatusCode::BAD_REQUEST, "bad_request").await;
        assert_eq!(message, "can't copy a folder into itself", "{dest}");
    }
    assert_eq!(snapshot(t.root_path()), before);
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_in_the_tree_is_a_failed_entry() {
    let t = writable().await;
    t.write("secret.txt", b"secret");
    t.write("src/a.txt", b"a");
    t.write("src/sub/b.txt", b"b");
    std::os::unix::fs::symlink("../secret.txt", t.path("src/link")).unwrap();
    t.mkdir("d");
    let (status, v) = copy(&t, json!({"path": "/src", "dest": "/d"})).await;
    assert_eq!(status, StatusCode::MULTI_STATUS, "{v}");
    assert_eq!(v["entry"]["path"], "/d/src/");
    assert_eq!(v["copied"], json!({"files": 2, "folders": 2}));
    assert_eq!(
        v["failed"],
        json!([{
            "path": "/src/link",
            "isDir": false,
            "status": 403,
            "message": "symlinks are not copied",
        }])
    );
    assert_eq!(v["stopped"], false);
    assert_eq!(read(&t, "d/src/a.txt"), "a");
    assert_eq!(read(&t, "d/src/sub/b.txt"), "b");
    assert!(std::fs::symlink_metadata(t.path("d/src/link")).is_err());
    assert!(part_files(t.root_path()).is_empty());

    // A link as the source is refused outright.
    let body = json!({"path": "/src/link", "dest": "/d"});
    let message = refused(&t, body, StatusCode::FORBIDDEN, "forbidden").await;
    assert_eq!(message, "symlinks can't be copied");
    assert!(std::fs::symlink_metadata(t.path("d/link")).is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn a_broken_link_reads_as_missing() {
    let t = writable().await;
    t.mkdir("d");
    std::os::unix::fs::symlink("nowhere", t.path("broken")).unwrap();
    let body = json!({"path": "/broken", "dest": "/d"});
    refused(&t, body, StatusCode::NOT_FOUND, "not_found").await;
    assert!(std::fs::read_dir(t.path("d")).unwrap().next().is_none());
}

#[tokio::test]
async fn a_file_over_max_upload_is_413_alone_and_failed_in_a_folder() {
    let t = spawn(|c| {
        c.write = true;
        c.max_upload = Some("4".into());
    })
    .await;
    t.write("src/big.txt", b"123456");
    t.write("src/ok.txt", b"ok");
    t.mkdir("d");
    let body = json!({"path": "/src/big.txt", "dest": "/d"});
    let message = refused(&t, body, StatusCode::PAYLOAD_TOO_LARGE, "too_large").await;
    assert_eq!(message, "the file is larger than --max-upload");
    assert!(!t.path("d/big.txt").exists());

    let (status, v) = copy(&t, json!({"path": "/src", "dest": "/d"})).await;
    assert_eq!(status, StatusCode::MULTI_STATUS, "{v}");
    assert_eq!(v["copied"], json!({"files": 1, "folders": 1}));
    assert_eq!(
        v["failed"],
        json!([{
            "path": "/d/src/big.txt",
            "isDir": false,
            "status": 413,
            "message": "the file is larger than --max-upload",
        }])
    );
    assert_eq!(v["stopped"], false);
    assert_eq!(read(&t, "d/src/ok.txt"), "ok");
    assert!(!t.path("d/src/big.txt").exists());
    assert!(part_files(t.root_path()).is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn upload_mode_is_on_every_copied_file() {
    use std::os::unix::fs::PermissionsExt;

    let mode = serv::write::UploadMode::parse("600").unwrap();
    let t = spawn(move |c| {
        c.write = true;
        c.upload_mode = Some(mode);
    })
    .await;
    t.write("src/a.txt", b"a");
    t.write("src/sub/b.txt", b"b");
    t.mkdir("d");
    for path in ["/src", "/src/a.txt"] {
        let (status, v) = copy(&t, json!({"path": path, "dest": "/d"})).await;
        assert_eq!(status, StatusCode::OK, "{v}");
    }
    for rel in ["d/src/a.txt", "d/src/sub/b.txt", "d/a.txt"] {
        let meta = std::fs::metadata(t.path(rel)).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600, "{rel}");
    }
}

#[tokio::test]
async fn the_route_is_post_only() {
    let t = writable().await;
    let r = t.get("/__serv/api/fs/copy").await;
    assert_eq!(r.status(), StatusCode::METHOD_NOT_ALLOWED);
}
