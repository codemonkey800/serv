//! Write mode: `/__serv/api/fs/*` upload, mkdir, rename, move and delete.

mod common;

use std::time::Duration;

use common::{TestServer, spawn};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use serv::access::Op;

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
        ("move", json!({"path": "/f.txt", "dest": "/a/"})),
        ("delete", json!({"path": "/a/", "recursive": true})),
    ] {
        let r = post(&t, op, body).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{op}");
        assert_eq!(error_code(r).await, "write_disabled");
    }
    assert!(!t.path("a/f.txt").exists());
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
async fn mkdir_refuses_reserved_root_names() {
    let t = writable().await;
    for name in ["__serv", "__SERV"] {
        let r = post(&t, "mkdir", json!({"path": "/", "name": name})).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{name}");
        assert_eq!(error_code(r).await, "forbidden");
        assert!(!t.path(name).exists());
    }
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
    let r = post(&t, "move", json!({"path": "/x"})).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(error_code(r).await, "bad_request");
    let r = post(&t, "move", json!({"dest": "/"})).await;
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
    t.write(".dot.txt", b"d");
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
    // A dotfile source and a dot-folder destination are both not found.
    let r = post(&t, "move", json!({"path": "/.dot.txt", "dest": "/"})).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = post(&t, "move", json!({"path": "/f.txt", "dest": "/.hidden/"})).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert!(t.path("f.txt").exists());
    assert!(t.path(".dot.txt").exists());
    assert!(t.path(".hidden").is_dir());
    assert!(!t.path(".hidden/f.txt").exists());
    assert!(!t.path(".git").exists());
    assert!(!t.path("a").exists());
}

#[tokio::test]
async fn hide_refuses_matching_new_names() {
    let t = spawn(|c| {
        c.write = true;
        c.hide = vec!["*.log".parse().unwrap(), "node_modules".parse().unwrap()];
    })
    .await;
    t.write("f.txt", b"x");
    let r = upload(&t, "path=/&name=a.log", b"x").await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["error"], "forbidden");
    assert_eq!(v["message"], "the name matches a --hide pattern");
    let r = upload(&t, "path=/&name=a/node_modules/x.txt", b"x").await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "forbidden");
    let r = post(&t, "mkdir", json!({"path": "/", "name": "node_modules"})).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "forbidden");
    let r = post(&t, "rename", json!({"path": "/f.txt", "newName": "f.LOG"})).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "forbidden");
    assert!(!t.path("a.log").exists());
    assert!(!t.path("a").exists());
    assert!(!t.path("node_modules").exists());
    assert!(t.path("f.txt").is_file());
    assert!(!t.path("f.LOG").exists());
}

#[tokio::test]
async fn hide_makes_existing_hidden_entries_not_found() {
    let t = spawn(|c| {
        c.write = true;
        c.hide = vec!["*.log".parse().unwrap(), "node_modules".parse().unwrap()];
    })
    .await;
    t.write("old.log", b"x");
    t.write("node_modules/keep.txt", b"x");
    let r = post(
        &t,
        "rename",
        json!({"path": "/old.log", "newName": "new.txt"}),
    )
    .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = post(&t, "delete", json!({"path": "/old.log"})).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = post(
        &t,
        "delete",
        json!({"path": "/node_modules/", "recursive": true}),
    )
    .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = upload(&t, "path=/node_modules/&name=x.txt", b"x").await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert!(t.path("old.log").is_file());
    assert!(t.path("node_modules/keep.txt").is_file());
    assert!(!t.path("node_modules/x.txt").exists());
    assert!(!t.path("new.txt").exists());
}

// ---- rename ----

#[tokio::test]
async fn hide_refuses_moves_from_or_into_hidden_names() {
    let t = spawn(|c| {
        c.write = true;
        c.hide = vec!["*.log".parse().unwrap(), "node_modules".parse().unwrap()];
    })
    .await;
    t.write("a.txt", b"a");
    t.write("old.log", b"x");
    t.write("node_modules/keep.txt", b"x");
    t.write("d/keep.txt", b"x");
    // A hidden source is not found, as for rename and delete.
    let r = post(&t, "move", json!({"path": "/old.log", "dest": "/d/"})).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    // So is a hidden destination folder, as for an upload under it.
    let r = post(
        &t,
        "move",
        json!({"path": "/a.txt", "dest": "/node_modules/"}),
    )
    .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert!(t.path("old.log").is_file());
    assert!(t.path("a.txt").is_file());
    assert!(!t.path("d/old.log").exists());
    assert!(!t.path("node_modules/a.txt").exists());
    // A visible entry still moves into a visible folder.
    let r = post(&t, "move", json!({"path": "/a.txt", "dest": "/d/"})).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(t.path("d/a.txt").is_file());
}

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
async fn rename_refuses_reserved_dav_at_root_only_with_webdav() {
    for (webdav, status) in [(true, StatusCode::FORBIDDEN), (false, StatusCode::OK)] {
        let t = spawn(|c| {
            c.write = true;
            c.webdav = webdav;
        })
        .await;
        t.write("source", b"x");
        let r = post(&t, "rename", json!({"path": "/source", "newName": "dav"})).await;
        assert_eq!(r.status(), status, "webdav={webdav}");
        if webdav {
            assert_eq!(error_code(r).await, "forbidden");
            assert_eq!(std::fs::read(t.path("source")).unwrap(), b"x");
            assert!(!t.path("dav").exists());
        } else {
            assert!(!t.path("source").exists());
            assert_eq!(std::fs::read(t.path("dav")).unwrap(), b"x");
        }
    }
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
    assert_eq!(v["linkTarget"], "/target.txt");
    assert!(t.path("target.txt").is_file());
    assert!(!t.path("link").exists());
    let m = std::fs::symlink_metadata(t.path("link2")).unwrap();
    assert!(m.file_type().is_symlink());
}

#[cfg(unix)]
#[tokio::test]
async fn rename_symlink_has_no_target_with_listings_off() {
    let t = spawn(|c| {
        c.write = true;
        c.show_dir = false;
    })
    .await;
    t.write("target.txt", b"t");
    std::os::unix::fs::symlink(t.path("target.txt"), t.path("link")).unwrap();
    let r = post(&t, "rename", json!({"path": "/link", "newName": "link2"})).await;
    assert_eq!(r.status(), StatusCode::OK);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["isSymlink"], true);
    assert!(v.get("linkTarget").is_none(), "{v}");
}

// ---- move ----

#[tokio::test]
async fn move_happy_path() {
    let t = writable().await;
    t.write("a/doc one.txt", b"hello");
    t.write("a/dir/inner/deep.txt", b"deep");
    t.mkdir("dest");
    let r = post(
        &t,
        "move",
        json!({"path": "/a/doc%20one.txt", "dest": "/dest/"}),
    )
    .await;
    assert_eq!(r.status(), StatusCode::OK);
    let v: Value = r.json().await.unwrap();
    assert_entry_shape(&v);
    assert_eq!(v["name"], "doc one.txt");
    assert_eq!(v["path"], "/dest/doc one.txt");
    assert_eq!(v["size"], 5);
    assert_eq!(v["isDir"], false);
    assert!(!t.path("a/doc one.txt").exists());
    assert_eq!(std::fs::read(t.path("dest/doc one.txt")).unwrap(), b"hello");

    // A folder comes along with its children; `dest` needs no trailing slash.
    let r = post(&t, "move", json!({"path": "/a/dir/", "dest": "/dest"})).await;
    assert_eq!(r.status(), StatusCode::OK);
    let v: Value = r.json().await.unwrap();
    assert_entry_shape(&v);
    assert_eq!(v["path"], "/dest/dir/");
    assert_eq!(v["isDir"], true);
    assert!(!t.path("a/dir").exists());
    assert_eq!(
        std::fs::read(t.path("dest/dir/inner/deep.txt")).unwrap(),
        b"deep"
    );

    // Into the root.
    let r = post(&t, "move", json!({"path": "/dest/dir/", "dest": "/"})).await;
    assert_eq!(r.status(), StatusCode::OK);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["path"], "/dir/");
    assert!(t.path("dir/inner/deep.txt").exists());
}

#[tokio::test]
async fn move_refuses_reserved_name_at_root() {
    let t = writable().await;
    t.write("sub/__serv", b"x");
    let r = post(&t, "move", json!({"path": "/sub/__serv", "dest": "/"})).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "forbidden");
    assert_eq!(std::fs::read(t.path("sub/__serv")).unwrap(), b"x");
    assert!(!t.path("__serv").exists());
}

#[tokio::test]
async fn move_conflict_same_folder_root_and_missing() {
    let t = writable().await;
    t.write("a.txt", b"a");
    t.write("dest/a.txt", b"other");
    t.write("dest/sub/x.txt", b"x");
    t.write("sub/y.txt", b"y");
    t.write("plain.txt", b"p");
    // A clash on a file, then on a folder.
    let r = post(&t, "move", json!({"path": "/a.txt", "dest": "/dest/"})).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(r).await, "conflict");
    let r = post(&t, "move", json!({"path": "/sub/", "dest": "/dest/"})).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(r).await, "conflict");
    // Its own folder.
    let r = post(&t, "move", json!({"path": "/a.txt", "dest": "/"})).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(r).await, "conflict");
    let r = post(&t, "move", json!({"path": "/dest/a.txt", "dest": "/dest"})).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"a");
    assert_eq!(std::fs::read(t.path("dest/a.txt")).unwrap(), b"other");
    assert!(t.path("sub/y.txt").exists());
    assert!(t.path("dest/sub/x.txt").exists());

    for root in ["/", "", "//"] {
        let r = post(&t, "move", json!({"path": root, "dest": "/dest/"})).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{root:?}");
    }
    let r = post(&t, "move", json!({"path": "/nope", "dest": "/dest/"})).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = post(&t, "move", json!({"path": "/a.txt", "dest": "/nope/"})).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert!(t.path("a.txt").exists());

    // A file is not a folder.
    let r = post(&t, "move", json!({"path": "/a.txt", "dest": "/plain.txt"})).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(error_code(r).await, "bad_request");
    assert_eq!(std::fs::read(t.path("plain.txt")).unwrap(), b"p");
    // So is a file named like a folder, with a trailing slash.
    let r = post(&t, "move", json!({"path": "/a.txt", "dest": "/plain.txt/"})).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(error_code(r).await, "bad_request");
    assert_eq!(std::fs::read(t.path("plain.txt")).unwrap(), b"p");

    for (path, dest) in [("/../a.txt", "/dest/"), ("/a.txt", "/../")] {
        let r = post(&t, "move", json!({"path": path, "dest": dest})).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{path} -> {dest}");
    }
    assert!(t.path("a.txt").exists());
}

#[tokio::test]
async fn move_into_itself_or_its_subtree_is_refused() {
    let t = writable().await;
    t.write("a/b/c/f.txt", b"f");
    t.mkdir("ab");
    let before = tree(&t);
    for dest in ["/a/", "/a", "/a/b/", "/a/b/c/"] {
        let r = post(&t, "move", json!({"path": "/a/", "dest": dest})).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{dest}");
        assert_eq!(error_code(r).await, "bad_request", "{dest}");
    }
    assert_eq!(tree(&t), before);

    // `/a` is not an ancestor of `/ab`: whole components only.
    let r = post(&t, "move", json!({"path": "/a/", "dest": "/ab/"})).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(t.path("ab/a/b/c/f.txt").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn move_symlink_moves_the_link() {
    let t = writable().await;
    t.write("target.txt", b"t");
    t.mkdir("dest");
    std::os::unix::fs::symlink(t.path("target.txt"), t.path("link")).unwrap();
    let r = post(&t, "move", json!({"path": "/link", "dest": "/dest/"})).await;
    assert_eq!(r.status(), StatusCode::OK);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["path"], "/dest/link");
    assert_eq!(v["isSymlink"], true);
    assert_eq!(v["linkTarget"], "/target.txt");
    assert_eq!(std::fs::read(t.path("target.txt")).unwrap(), b"t");
    assert!(std::fs::symlink_metadata(t.path("link")).is_err());
    let m = std::fs::symlink_metadata(t.path("dest/link")).unwrap();
    assert!(m.file_type().is_symlink());
}

#[cfg(unix)]
#[tokio::test]
async fn move_dest_through_the_moved_link_is_refused() {
    let t = writable().await;
    t.mkdir("real");
    std::os::unix::fs::symlink("real", t.path("link2")).unwrap();
    for dest in ["/link2/", "/link2"] {
        let r = post(&t, "move", json!({"path": "/link2", "dest": dest})).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{dest}");
        assert_eq!(error_code(r).await, "bad_request");
    }
    assert!(std::fs::symlink_metadata(t.path("link2")).is_ok());
}

#[cfg(unix)]
#[tokio::test]
async fn move_symlink_has_no_target_with_listings_off() {
    let t = spawn(|c| {
        c.write = true;
        c.show_dir = false;
    })
    .await;
    t.write("target.txt", b"t");
    t.mkdir("dest");
    std::os::unix::fs::symlink(t.path("target.txt"), t.path("link")).unwrap();
    let r = post(&t, "move", json!({"path": "/link", "dest": "/dest/"})).await;
    assert_eq!(r.status(), StatusCode::OK);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["isSymlink"], true);
    assert!(v.get("linkTarget").is_none(), "{v}");
}

#[tokio::test]
async fn move_needs_rename() {
    for allowed in ["upload", "mkdir", "delete"] {
        let t = only(allowed).await;
        t.write("f.txt", b"keep");
        t.mkdir("d");
        let before = tree(&t);
        let r = post(&t, "move", json!({"path": "/f.txt", "dest": "/d/"})).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{allowed} on");
        let v: Value = r.json().await.unwrap();
        assert_eq!(v["error"], "forbidden", "{allowed} on");
        let msg = v["message"].as_str().unwrap();
        assert!(msg.contains("--allow-rename"), "{msg}");
        assert!(msg.contains("--write"), "{msg}");
        assert_eq!(tree(&t), before, "{allowed} on changed the disk");
    }
    let t = only("rename").await;
    t.write("f.txt", b"keep");
    t.mkdir("d");
    let r = post(&t, "move", json!({"path": "/f.txt", "dest": "/d/"})).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(t.path("d/f.txt").exists());
    assert!(!t.path("f.txt").exists());
}

#[tokio::test]
async fn move_needs_the_header_and_a_same_origin() {
    let t = writable().await;
    t.write("f.txt", b"keep");
    t.mkdir("d");
    let before = tree(&t);
    let body = json!({"path": "/f.txt", "dest": "/d/"});
    let r = t
        .client
        .post(t.at("/__serv/api/fs/move"))
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "write_disabled");
    let r = req(&t, Method::POST, "/__serv/api/fs/move")
        .header("Origin", "http://evil.example")
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "write_disabled");
    assert_eq!(tree(&t), before);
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
    if cfg!(unix) {
        assert_eq!(r.status(), StatusCode::OK);
        assert!(!t.path("full").exists());
    } else {
        assert_eq!(r.status(), StatusCode::CONFLICT);
        assert_eq!(error_code(r).await, "conflict");
        assert_eq!(std::fs::read(t.path("full/deep/x.txt")).unwrap(), b"x");
    }

    let r = post(&t, "delete", json!({"path": "/gone.txt"})).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn recursive_delete_refuses_hidden_and_upload_entries() {
    let t = spawn(|c| {
        c.write = true;
        c.dotfiles = false;
        c.hide = vec!["*.log".parse().unwrap()];
    })
    .await;
    for name in [".secret", "hidden.log"] {
        let protected = format!("tree/sub/{name}");
        t.write(&protected, b"protected");
        t.write("tree/visible.txt", b"visible");
        let r = post(&t, "delete", json!({"path": "/tree/", "recursive": true})).await;
        assert_eq!(r.status(), StatusCode::CONFLICT, "{name}");
        assert_eq!(error_code(r).await, "conflict");
        assert_eq!(std::fs::read(t.path(&protected)).unwrap(), b"protected");
        assert_eq!(
            std::fs::read(t.path("tree/visible.txt")).unwrap(),
            b"visible"
        );
        std::fs::remove_file(t.path(&protected)).unwrap();
    }
    let r = post(&t, "delete", json!({"path": "/tree/", "recursive": true})).await;
    if cfg!(unix) {
        assert_eq!(r.status(), StatusCode::OK);
        assert!(!t.path("tree").exists());
    } else {
        assert_eq!(r.status(), StatusCode::CONFLICT);
        assert_eq!(
            std::fs::read(t.path("tree/visible.txt")).unwrap(),
            b"visible"
        );
    }

    let t = writable().await;
    let part = "tree/sub/.serv-upload-example.part";
    t.write(part, b"in progress");
    t.write("tree/visible.txt", b"visible");
    let r = post(&t, "delete", json!({"path": "/tree/", "recursive": true})).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(std::fs::read(t.path(part)).unwrap(), b"in progress");
    assert_eq!(
        std::fs::read(t.path("tree/visible.txt")).unwrap(),
        b"visible"
    );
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

/// A `Content-Range` upload would save a fragment as the whole file, on this door as on the raw
/// `PUT`.
#[tokio::test]
async fn upload_with_content_range_is_refused() {
    let t = writable().await;
    t.write("a.txt", b"old");
    for query in ["path=/&name=a.txt&overwrite=1", "path=/&name=new.txt"] {
        let r = req(&t, Method::PUT, &format!("/__serv/api/fs/upload?{query}"))
            .header("Content-Range", "bytes 0-4/10")
            .body("frag")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{query}");
        assert_eq!(error_code(r).await, "bad_request");
    }
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"old");
    assert!(!t.path("new.txt").exists());
    assert!(part_files(t.root_path()).is_empty());
}

#[tokio::test]
async fn upload_refuses_mixed_case_reserved_first_segments() {
    let t = spawn(|c| {
        c.write = true;
        c.webdav = true;
    })
    .await;
    for name in ["__SERV", "DaV"] {
        let r = upload(&t, &format!("path=/&name={name}/file.txt"), b"x").await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{name}");
        assert_eq!(error_code(r).await, "forbidden");
        assert!(!t.path(name).exists());
    }
}

/// `dav` is only reserved while the mount exists.
#[tokio::test]
async fn upload_under_dav_is_refused_only_with_webdav() {
    let t = spawn(|c| {
        c.write = true;
        c.webdav = true;
    })
    .await;
    let r = upload(&t, "path=/&name=dav/x.txt", b"x").await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert!(!t.path("dav").exists());

    let t = writable().await;
    let r = upload(&t, "path=/&name=dav/x.txt", b"x").await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(t.path("dav/x.txt").exists());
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
    t.write("mine.txt", b"m");
    let r = post(&t, "move", json!({"path": "/mine.txt", "dest": "/out/"})).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN, "move into link");
    let r = post(&t, "move", json!({"path": "/out/victim.txt", "dest": "/"})).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN, "move out of link");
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
    assert!(t.path("mine.txt").exists());
    assert!(!t.path("victim.txt").exists());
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

// ---- onConflict ----

/// Uploads `body` and returns the status and the parsed JSON.
async fn upload_json(t: &TestServer, query: &str, body: &'static [u8]) -> (StatusCode, Value) {
    let r = upload(t, query, body).await;
    let status = r.status();
    (status, r.json().await.expect("JSON body"))
}

#[tokio::test]
async fn rename_keeps_both_and_numbers_up() {
    let t = writable().await;
    t.write("f.txt", b"old");

    let (s, v) = upload_json(&t, "path=/&name=f.txt&onConflict=rename", b"first").await;
    assert_eq!(s, StatusCode::OK);
    assert_entry_shape(&v);
    assert_eq!(v["name"], "f (1).txt");
    assert_eq!(v["path"], "/f (1).txt");
    assert_eq!(v["size"], 5);
    assert_eq!(std::fs::read(t.path("f.txt")).unwrap(), b"old");
    assert_eq!(std::fs::read(t.path("f (1).txt")).unwrap(), b"first");

    let (s, v) = upload_json(&t, "path=/&name=f.txt&onConflict=rename", b"second").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["name"], "f (2).txt");
    assert_eq!(v["path"], "/f (2).txt");
    assert_eq!(std::fs::read(t.path("f.txt")).unwrap(), b"old");
    assert_eq!(std::fs::read(t.path("f (1).txt")).unwrap(), b"first");
    assert_eq!(std::fs::read(t.path("f (2).txt")).unwrap(), b"second");

    // A free name is saved unchanged.
    let (s, v) = upload_json(&t, "path=/&name=free.txt&onConflict=rename", b"free").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["name"], "free.txt");
    assert_eq!(v["path"], "/free.txt");
    assert_eq!(std::fs::read(t.path("free.txt")).unwrap(), b"free");
    assert!(part_files(t.root_path()).is_empty());
}

#[tokio::test]
async fn rename_numbering_table() {
    let t = writable().await;
    t.write("a.tar.gz", b"x");
    t.write(".env", b"x");
    t.write("Makefile", b"x");
    t.write("sub/x.txt", b"x");
    t.write("trip/IMG.HEIC", b"x");
    // Win32 drops a trailing dot from a file name, so `odd.` can't be a fixture there. The
    // `numbered_names` unit test covers it.
    #[cfg(not(windows))]
    t.write("odd.", b"x");
    #[allow(unused_mut)]
    let mut cases = vec![
        ("a.tar.gz", "/a.tar (1).gz"),
        (".env", "/.env (1)"),
        ("Makefile", "/Makefile (1)"),
        ("sub/x.txt", "/sub/x (1).txt"),
        ("trip/IMG.HEIC", "/trip/IMG (1).HEIC"),
    ];
    #[cfg(not(windows))]
    cases.push(("odd.", "/odd (1)."));
    for (name, path) in cases {
        let enc = name.replace('/', "%2F");
        let (s, v) = upload_json(&t, &format!("path=/&name={enc}&onConflict=rename"), b"n").await;
        assert_eq!(s, StatusCode::OK, "{name}");
        assert_eq!(v["path"], path, "{name}");
        assert_eq!(
            std::fs::read(t.path(path.trim_start_matches('/'))).unwrap(),
            b"n",
            "{name}"
        );
    }
    // The occupants are untouched.
    assert_eq!(std::fs::read(t.path("sub/x.txt")).unwrap(), b"x");
    assert_eq!(std::fs::read(t.path(".env")).unwrap(), b"x");

    // Gaps are filled: the first free number wins.
    t.write("g.txt", b"x");
    t.write("g (2).txt", b"x");
    let (s, v) = upload_json(&t, "path=/&name=g.txt&onConflict=rename", b"n").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["name"], "g (1).txt");
    let (_, v) = upload_json(&t, "path=/&name=g.txt&onConflict=rename", b"n").await;
    assert_eq!(v["name"], "g (3).txt");

    // `path` is a folder, `name` carries the file only.
    let (s, v) = upload_json(&t, "path=/sub/&name=x.txt&onConflict=rename", b"n").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["path"], "/sub/x (2).txt");
    assert!(part_files(t.root_path()).is_empty());
}

#[tokio::test]
async fn rename_steps_around_a_folder_but_fail_and_overwrite_do_not() {
    let t = writable().await;
    t.write("d/inner.txt", b"x");
    let (s, v) = upload_json(&t, "path=/&name=d&onConflict=rename", b"file").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["name"], "d (1)");
    assert_eq!(v["isDir"], false);
    assert!(t.path("d").is_dir());
    assert!(t.path("d/inner.txt").is_file());
    assert_eq!(std::fs::read(t.path("d (1)")).unwrap(), b"file");

    for q in [
        "path=/&name=d&onConflict=fail",
        "path=/&name=d&onConflict=overwrite",
    ] {
        let r = upload(&t, q, b"x").await;
        assert_eq!(r.status(), StatusCode::CONFLICT, "{q}");
        assert_eq!(error_code(r).await, "conflict", "{q}");
        assert!(t.path("d").is_dir(), "{q}");
    }
    assert!(part_files(t.root_path()).is_empty());
}

#[tokio::test]
async fn rename_needs_only_upload() {
    let t = only("upload").await;
    t.write("f.txt", b"old");
    let before = tree(&t);
    let (s, v) = upload_json(&t, "path=/&name=f.txt&onConflict=rename", b"new").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["name"], "f (1).txt");
    let after = tree(&t);
    // Exactly one new entry; everything else is as it was.
    assert_eq!(after.len(), before.len() + 1);
    for entry in &before {
        assert!(after.contains(entry), "{entry:?} changed");
    }
    assert_eq!(std::fs::read(t.path("f (1).txt")).unwrap(), b"new");

    // New folders in `name` still need mkdir.
    let before = tree(&t);
    let r = upload(&t, "path=/&name=new/x.txt&onConflict=rename", b"x").await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "forbidden");
    assert_eq!(tree(&t), before);
    assert!(!t.path("new").exists());

    // An existing folder in `name` needs no mkdir, and numbering stays inside it.
    t.write("a/x.txt", b"old");
    let (s, v) = upload_json(&t, "path=/&name=a/x.txt&onConflict=rename", b"n").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["path"], "/a/x (1).txt");
    assert!(part_files(t.root_path()).is_empty());
}

#[tokio::test]
async fn on_conflict_overwrite_replaces_like_the_old_flag() {
    let t = writable().await;
    t.write("f.txt", b"old");
    let (s, v) = upload_json(&t, "path=/&name=f.txt&onConflict=overwrite", b"newer").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["name"], "f.txt");
    assert_eq!(v["size"], 5);
    assert_eq!(std::fs::read(t.path("f.txt")).unwrap(), b"newer");
    assert!(!t.path("f (1).txt").exists());

    // Without `delete` it behaves as `fail`.
    let t = only("upload").await;
    t.write("f.txt", b"old");
    let r = upload(&t, "path=/&name=f.txt&onConflict=overwrite", b"new").await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(r).await, "conflict");
    assert_eq!(std::fs::read(t.path("f.txt")).unwrap(), b"old");

    // With `delete` it replaces.
    let t = spawn(|c| {
        c.allow_upload = true;
        c.allow_delete = true;
    })
    .await;
    t.write("f.txt", b"old");
    let r = upload(&t, "path=/&name=f.txt&onConflict=overwrite", b"new").await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(std::fs::read(t.path("f.txt")).unwrap(), b"new");
    assert!(part_files(t.root_path()).is_empty());
}

#[tokio::test]
async fn on_conflict_fail_is_the_default_behaviour() {
    let t = writable().await;
    t.write("f.txt", b"old");
    let r = upload(&t, "path=/&name=f.txt&onConflict=fail", b"new").await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(std::fs::read(t.path("f.txt")).unwrap(), b"old");
    let r = upload(&t, "path=/&name=g.txt&onConflict=fail", b"new").await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(std::fs::read(t.path("g.txt")).unwrap(), b"new");
    assert!(part_files(t.root_path()).is_empty());
}

#[tokio::test]
async fn on_conflict_wins_over_overwrite() {
    let t = writable().await;
    t.write("f.txt", b"old");
    for q in [
        "path=/&name=f.txt&overwrite=1&onConflict=rename",
        "path=/&name=f.txt&onConflict=rename&overwrite=1",
    ] {
        let (s, v) = upload_json(&t, q, b"copy").await;
        assert_eq!(s, StatusCode::OK, "{q}");
        assert!(v["name"].as_str().unwrap().starts_with("f ("), "{q}: {v}");
        assert_eq!(std::fs::read(t.path("f.txt")).unwrap(), b"old", "{q}");
    }
    assert!(t.path("f (1).txt").is_file());
    assert!(t.path("f (2).txt").is_file());

    let r = upload(&t, "path=/&name=f.txt&overwrite=1&onConflict=fail", b"x").await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(r).await, "conflict");
    assert_eq!(std::fs::read(t.path("f.txt")).unwrap(), b"old");

    // The other way round: `onConflict=overwrite` is not undone by `overwrite=0`.
    let r = upload(
        &t,
        "path=/&name=f.txt&overwrite=0&onConflict=overwrite",
        b"x",
    )
    .await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(std::fs::read(t.path("f.txt")).unwrap(), b"x");
    assert!(part_files(t.root_path()).is_empty());
}

#[tokio::test]
async fn bad_on_conflict_values_are_refused_before_the_body() {
    let t = writable().await;
    t.write("f.txt", b"old");
    let before = tree(&t);
    for value in [
        "bogus",
        "",
        "Rename",
        "RENAME",
        "rename%20",
        "1",
        "fail,rename",
    ] {
        let r = upload(&t, &format!("path=/&name=f.txt&onConflict={value}"), b"x").await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{value:?}");
        let v: Value = r.json().await.unwrap();
        assert_eq!(v["error"], "bad_request", "{value:?}");
        assert_eq!(
            v["message"], "onConflict must be fail, overwrite or rename",
            "{value:?}"
        );
        assert_eq!(tree(&t), before, "{value:?} changed the disk");
    }
    // A bare key with no value is empty too.
    let r = upload(&t, "path=/&name=f.txt&onConflict", b"x").await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    // Even for a name that is free, and even for a new folder.
    let r = upload(&t, "path=/&name=new/free.txt&onConflict=nope", b"x").await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(tree(&t), before);

    // A repeated parameter: the last one wins.
    let (s, v) = upload_json(
        &t,
        "path=/&name=f.txt&onConflict=bogus&onConflict=rename",
        b"x",
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["name"], "f (1).txt");
    let r = upload(
        &t,
        "path=/&name=f.txt&onConflict=rename&onConflict=bogus",
        b"x",
    )
    .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert!(!t.path("f (2).txt").exists());
    assert!(part_files(t.root_path()).is_empty());
}

#[tokio::test]
async fn rename_with_a_too_long_numbered_name_is_a_bad_request() {
    let t = writable().await;
    let name = format!("{}.txt", "x".repeat(251));
    assert_eq!(name.len(), 255);
    t.write(&name, b"old");
    let before = tree(&t);
    let r = upload(&t, &format!("path=/&name={name}&onConflict=rename"), b"x").await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["error"], "bad_request");
    assert_eq!(v["message"], "the numbered name is too long");
    assert_eq!(tree(&t), before);
    assert_eq!(std::fs::read(t.path(&name)).unwrap(), b"old");

    // A free 255-byte name is fine: nothing needs numbering.
    let free = format!("{}.txt", "y".repeat(251));
    let (s, v) = upload_json(&t, &format!("path=/&name={free}&onConflict=rename"), b"x").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["name"], free.as_str());
    assert!(part_files(t.root_path()).is_empty());
}

#[tokio::test]
async fn rename_still_refuses_dotfiles_without_dotfiles() {
    let t = spawn(|c| {
        c.write = true;
        c.dotfiles = false;
    })
    .await;
    t.write(".env", b"old");
    let before = tree(&t);
    for q in [
        "path=/&name=.env&onConflict=rename",
        "path=/&name=a/.env&onConflict=rename",
        "path=/&name=.fresh&onConflict=rename",
    ] {
        let r = upload(&t, q, b"x").await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{q}");
    }
    assert_eq!(tree(&t), before);
    assert!(!t.path(".env (1)").exists());
}

#[tokio::test]
async fn concurrent_renames_of_one_name_each_get_their_own_file() {
    type Body = Result<Vec<u8>, std::io::Error>;
    let t = writable().await;
    let (tx1, rx1) = tokio::sync::mpsc::channel::<Body>(4);
    let (tx2, rx2) = tokio::sync::mpsc::channel::<Body>(4);
    let send = |rx: tokio::sync::mpsc::Receiver<Body>| {
        let body = reqwest::Body::wrap_stream(tokio_stream(rx));
        req(
            &t,
            Method::PUT,
            "/__serv/api/fs/upload?path=/&name=same.txt&onConflict=rename",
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
    assert_eq!(r1.status(), StatusCode::OK);
    assert_eq!(r2.status(), StatusCode::OK);
    let v1: Value = r1.json().await.unwrap();
    let v2: Value = r2.json().await.unwrap();
    let mut names = [
        v1["name"].as_str().unwrap().to_string(),
        v2["name"].as_str().unwrap().to_string(),
    ];
    names.sort();
    assert_eq!(names, ["same (1).txt", "same.txt"]);

    let a = std::fs::read(t.path("same.txt")).unwrap();
    let b = std::fs::read(t.path("same (1).txt")).unwrap();
    assert_ne!(a, b);
    let mut bodies = [a, b];
    bodies.sort();
    assert_eq!(bodies, [b"one-first".to_vec(), b"two-second".to_vec()]);
    // Each response names the file that holds its own body.
    let body_for = |v: &Value| std::fs::read(t.path(v["name"].as_str().unwrap())).unwrap();
    assert!(body_for(&v1) == b"one-first");
    assert!(body_for(&v2) == b"two-second");
    wait_until(|| part_files(t.root_path()).is_empty()).await;
}

#[cfg(unix)]
#[tokio::test]
async fn rename_steps_around_an_in_root_symlink() {
    let t = writable().await;
    t.write("real.txt", b"real");
    std::os::unix::fs::symlink(t.path("real.txt"), t.path("link")).unwrap();
    let (s, v) = upload_json(&t, "path=/&name=link&onConflict=rename", b"new").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["name"], "link (1)");
    assert_eq!(v["isSymlink"], false);
    // The renamed upload is a plain file: it gets no linkTarget, and the link keeps its own.
    assert!(v.get("linkTarget").is_none(), "{v}");
    let list: Value = req(&t, Method::GET, "/__serv/api/list?path=/")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let link = list["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["name"] == "link")
        .unwrap_or_else(|| panic!("link missing: {list}"));
    assert_eq!(link["linkTarget"], "/real.txt");
    assert!(
        std::fs::symlink_metadata(t.path("link"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(std::fs::read(t.path("real.txt")).unwrap(), b"real");
    assert_eq!(std::fs::read(t.path("link (1)")).unwrap(), b"new");
    assert!(part_files(t.root_path()).is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn rename_through_external_symlink_is_refused_even_with_follow() {
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("victim.txt"), b"v").unwrap();
    let t = spawn(|c| {
        c.write = true;
        c.follow_external_symlinks = true;
    })
    .await;
    std::os::unix::fs::symlink(outside.path(), t.path("out")).unwrap();
    std::os::unix::fs::symlink(outside.path().join("victim.txt"), t.path("vlink")).unwrap();
    std::os::unix::fs::symlink(outside.path().join("missing.txt"), t.path("dangling")).unwrap();

    for q in [
        "path=/out/&name=x.txt&onConflict=rename",
        "path=/&name=out/x.txt&onConflict=rename",
        "path=/out/&name=victim.txt&onConflict=rename",
        "path=/&name=vlink&onConflict=rename",
        "path=/&name=dangling&onConflict=rename",
    ] {
        let r = upload(&t, q, b"x").await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{q}");
    }
    assert_eq!(
        std::fs::read(outside.path().join("victim.txt")).unwrap(),
        b"v"
    );
    let names: Vec<_> = std::fs::read_dir(outside.path())
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert_eq!(names.len(), 1, "{names:?}");
    assert!(!t.path("vlink (1)").exists());
    assert!(!t.path("dangling (1)").exists());
    assert!(part_files(t.root_path()).is_empty());
}

// ---- upload mode ----

#[cfg(unix)]
fn mode_of(p: &std::path::Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).unwrap().permissions().mode() & 0o7777
}

#[cfg(unix)]
async fn with_upload_mode(mode: &str) -> TestServer {
    let mode = serv::write::UploadMode::parse(mode).unwrap();
    spawn(move |c| {
        c.write = true;
        c.upload_mode = Some(mode);
    })
    .await
}

#[cfg(unix)]
#[tokio::test]
async fn upload_mode_sets_the_mode_of_every_uploaded_file() {
    use std::os::unix::fs::PermissionsExt;
    for (text, want) in [("666", 0o666), ("600", 0o600)] {
        let t = with_upload_mode(text).await;

        // A new file.
        let r = upload(&t, "path=/&name=new.txt&onConflict=fail", b"new").await;
        assert_eq!(r.status(), StatusCode::OK, "{text}");
        assert_eq!(mode_of(&t.path("new.txt")), want, "{text}: new file");

        // A file that replaces another gets the new mode, not the old file's.
        t.write("old.txt", b"old");
        let other = if want == 0o600 { 0o644 } else { 0o640 };
        std::fs::set_permissions(t.path("old.txt"), std::fs::Permissions::from_mode(other))
            .unwrap();
        let r = upload(&t, "path=/&name=old.txt&onConflict=overwrite", b"newer").await;
        assert_eq!(r.status(), StatusCode::OK, "{text}");
        assert_eq!(std::fs::read(t.path("old.txt")).unwrap(), b"newer");
        assert_eq!(mode_of(&t.path("old.txt")), want, "{text}: overwritten");

        // Keep both: the numbered copy has the mode, the original keeps its own.
        t.write("keep.txt", b"orig");
        std::fs::set_permissions(t.path("keep.txt"), std::fs::Permissions::from_mode(other))
            .unwrap();
        let (s, v) = upload_json(&t, "path=/&name=keep.txt&onConflict=rename", b"copy").await;
        assert_eq!(s, StatusCode::OK, "{text}");
        assert_eq!(v["name"], "keep (1).txt");
        assert_eq!(mode_of(&t.path("keep (1).txt")), want, "{text}: numbered");
        assert_eq!(mode_of(&t.path("keep.txt")), other, "{text}: original");
        assert_eq!(std::fs::read(t.path("keep.txt")).unwrap(), b"orig");
        assert_eq!(std::fs::read(t.path("keep (1).txt")).unwrap(), b"copy");

        assert!(part_files(t.root_path()).is_empty(), "{text}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn upload_mode_leaves_folders_to_the_umask() {
    let t = with_upload_mode("600").await;
    let control = t.path("control");
    std::fs::create_dir(&control).unwrap();

    let r = upload(&t, "path=/&name=a/b/f.txt", b"x").await;
    assert_eq!(r.status(), StatusCode::OK);
    let r = post(&t, "mkdir", json!({ "path": "/", "name": "made" })).await;
    assert_eq!(r.status(), StatusCode::OK);

    assert_eq!(mode_of(&t.path("a/b/f.txt")), 0o600);
    for dir in ["a", "a/b", "made"] {
        assert_eq!(mode_of(&t.path(dir)), mode_of(&control), "{dir}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn without_upload_mode_the_umask_decides() {
    let t = writable().await;
    let r = upload(&t, "path=/&name=up.txt", b"x").await;
    assert_eq!(r.status(), StatusCode::OK);
    t.write("control.txt", b"x");
    assert_eq!(mode_of(&t.path("up.txt")), mode_of(&t.path("control.txt")));
}

// ---- folder limits ----

/// A server whose write switches are limited to folders. `dirs` are created under the root
/// first, `everywhere` are the bare switches and `rules` the `--allow-OP=DIR` forms.
async fn limited(dirs: &[&str], everywhere: &[Op], rules: &[(Op, &str)]) -> TestServer {
    spawn(|c| {
        for d in dirs {
            std::fs::create_dir_all(c.root.join(d)).unwrap();
        }
        for op in everywhere {
            match op {
                Op::Upload => c.allow_upload = true,
                Op::Mkdir => c.allow_mkdir = true,
                Op::Rename => c.allow_rename = true,
                Op::Delete => c.allow_delete = true,
                Op::Edit => c.allow_edit = true,
                Op::Read => {}
            }
        }
        c.allow_dirs = rules.iter().map(|(op, d)| (*op, d.to_string())).collect();
    })
    .await
}

/// A 403 `forbidden` that says `op` is not allowed in `folder`.
async fn assert_denied(r: reqwest::Response, op: &str, folder: &str, what: &str) {
    assert_eq!(r.status(), StatusCode::FORBIDDEN, "{what}");
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["error"], "forbidden", "{what}");
    assert_eq!(
        v["message"],
        format!("{op} is not allowed in {folder}"),
        "{what}"
    );
}

const PINNED: &str =
    "this folder has its own access rule, or holds one, so it can't be renamed or deleted";

#[tokio::test]
async fn upload_is_limited_to_its_folder() {
    let t = limited(
        &["inbox", "other", "inboxes"],
        &[],
        &[(Op::Upload, "inbox")],
    )
    .await;
    let r = upload(&t, "path=/inbox&name=u.txt", b"hi").await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(std::fs::read(t.path("inbox/u.txt")).unwrap(), b"hi");

    let before = tree(&t);
    for folder in ["/", "/other/", "/inboxes/"] {
        let r = upload(&t, &format!("path={folder}&name=u.txt"), b"hi").await;
        assert_denied(r, "upload", folder, folder).await;
        assert_eq!(tree(&t), before, "{folder}");
        assert!(part_files(t.root_path()).is_empty(), "{folder}");
    }
}

#[tokio::test]
async fn upload_name_crossing_into_the_folder_is_checked_there() {
    let t = limited(&["inbox", "other"], &[], &[(Op::Upload, "inbox")]).await;
    let r = upload(&t, "path=/&name=inbox/x.txt", b"x").await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(t.path("inbox/x.txt").is_file());

    let before = tree(&t);
    for q in [
        "path=/inbox&name=../x.txt",
        "path=/inbox&name=sub/../../x.txt",
        "path=/inbox&name=/abs.txt",
    ] {
        let r = upload(&t, q, b"x").await;
        assert!(r.status().is_client_error(), "{q}: {}", r.status());
        assert_eq!(tree(&t), before, "{q}");
    }
    // Leaving the folder by a path that is allowed in the request is refused too.
    let r = upload(&t, "path=/other&name=x.txt", b"x").await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(tree(&t), before);
}

#[tokio::test]
async fn nested_upload_names_need_mkdir_in_the_folder() {
    let t = limited(&["inbox", "other"], &[], &[(Op::Upload, "inbox")]).await;
    let before = tree(&t);
    let r = upload(&t, "path=/inbox&name=new/f.txt", b"x").await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "forbidden");
    assert_eq!(tree(&t), before);

    let t = limited(
        &["inbox", "other"],
        &[],
        &[(Op::Upload, "inbox"), (Op::Mkdir, "inbox")],
    )
    .await;
    let r = upload(&t, "path=/inbox&name=new/f.txt", b"x").await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(t.path("inbox/new/f.txt").is_file());

    // mkdir allowed only in another folder
    let t = limited(
        &["inbox", "other"],
        &[],
        &[(Op::Upload, "inbox"), (Op::Mkdir, "other")],
    )
    .await;
    let before = tree(&t);
    let r = upload(&t, "path=/inbox&name=new/f.txt", b"x").await;
    assert_denied(r, "mkdir", "/inbox/", "mkdir elsewhere").await;
    assert_eq!(tree(&t), before);
    assert!(part_files(t.root_path()).is_empty());
}

#[tokio::test]
async fn overwrite_needs_delete_in_the_target_folder() {
    let t = limited(&["trash", "other"], &[Op::Upload], &[(Op::Delete, "trash")]).await;
    t.write("trash/f.txt", b"old");
    t.write("other/f.txt", b"old");
    let r = upload(&t, "path=/trash&name=f.txt&onConflict=overwrite", b"new").await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(std::fs::read(t.path("trash/f.txt")).unwrap(), b"new");

    let r = upload(&t, "path=/other&name=f.txt&onConflict=overwrite", b"new").await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(std::fs::read(t.path("other/f.txt")).unwrap(), b"old");
    assert!(part_files(t.root_path()).is_empty());
}

#[tokio::test]
async fn mkdir_is_limited_to_its_folder() {
    let t = limited(&["inbox/sub", "other"], &[], &[(Op::Mkdir, "inbox")]).await;
    for (path, name) in [("/inbox", "a"), ("/inbox/sub/", "b")] {
        let r = post(&t, "mkdir", json!({"path": path, "name": name})).await;
        assert_eq!(r.status(), StatusCode::OK, "{path}");
    }
    assert!(t.path("inbox/a").is_dir());
    assert!(t.path("inbox/sub/b").is_dir());
    let before = tree(&t);
    for folder in ["/", "/other/"] {
        let r = post(&t, "mkdir", json!({"path": folder, "name": "n"})).await;
        assert_denied(r, "mkdir", folder, folder).await;
    }
    assert_eq!(tree(&t), before);
}

#[tokio::test]
async fn rename_is_limited_to_its_folder() {
    let t = limited(&["inbox/sub", "other"], &[], &[(Op::Rename, "inbox")]).await;
    for f in ["f.txt", "inbox/f.txt", "inbox/sub/f.txt", "other/f.txt"] {
        t.write(f, b"x");
    }
    for (path, new) in [("/inbox/f.txt", "g.txt"), ("/inbox/sub/f.txt", "g.txt")] {
        let r = post(&t, "rename", json!({"path": path, "newName": new})).await;
        assert_eq!(r.status(), StatusCode::OK, "{path}");
    }
    assert!(t.path("inbox/g.txt").is_file() && t.path("inbox/sub/g.txt").is_file());
    let before = tree(&t);
    for (path, folder) in [("/f.txt", "/"), ("/other/f.txt", "/other/")] {
        let r = post(&t, "rename", json!({"path": path, "newName": "g.txt"})).await;
        assert_denied(r, "rename", folder, path).await;
    }
    assert_eq!(tree(&t), before);
}

#[tokio::test]
async fn delete_is_limited_to_its_folder() {
    let t = limited(&["inbox/sub", "other"], &[], &[(Op::Delete, "inbox")]).await;
    for f in ["f.txt", "inbox/f.txt", "inbox/sub/f.txt", "other/f.txt"] {
        t.write(f, b"x");
    }
    for path in ["/inbox/f.txt", "/inbox/sub/f.txt", "/inbox/sub/"] {
        let r = post(&t, "delete", json!({"path": path})).await;
        assert_eq!(r.status(), StatusCode::OK, "{path}");
    }
    assert!(!t.path("inbox/f.txt").exists() && !t.path("inbox/sub").exists());
    let before = tree(&t);
    for (path, folder) in [("/f.txt", "/"), ("/other/f.txt", "/other/")] {
        let r = post(&t, "delete", json!({"path": path})).await;
        assert_denied(r, "delete", folder, path).await;
    }
    let r = post(&t, "delete", json!({"path": "/other/", "recursive": true})).await;
    assert_denied(r, "delete", "/", "folder in the root").await;
    assert_eq!(tree(&t), before);
}

#[tokio::test]
async fn a_nested_rule_adds_to_its_parent_only_below_it() {
    let t = limited(&["a/b"], &[], &[(Op::Upload, "a"), (Op::Delete, "a/b")]).await;
    t.write("a/f.txt", b"x");
    t.write("a/b/f.txt", b"x");
    for q in ["path=/a&name=u.txt", "path=/a/b&name=u.txt"] {
        let r = upload(&t, q, b"x").await;
        assert_eq!(r.status(), StatusCode::OK, "{q}");
    }
    let r = post(&t, "delete", json!({"path": "/a/f.txt"})).await;
    assert_denied(r, "delete", "/a/", "delete in a").await;
    assert!(t.path("a/f.txt").is_file());
    let r = post(&t, "delete", json!({"path": "/a/b/f.txt"})).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(!t.path("a/b/f.txt").exists());
}

#[tokio::test]
async fn a_folder_with_a_rule_at_or_below_it_is_pinned() {
    let t = spawn(|c| {
        std::fs::create_dir_all(c.root.join("a/b")).unwrap();
        std::fs::create_dir_all(c.root.join("a/other")).unwrap();
        c.write = true;
        c.allow_dirs = vec![(Op::Upload, "a/b".into())];
    })
    .await;
    t.write("a/b/f.txt", b"x");
    t.write("a/other/f.txt", b"x");
    let before = tree(&t);
    for path in ["/a", "/a/", "/a/b", "/a/b/"] {
        let r = post(&t, "rename", json!({"path": path, "newName": "z"})).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "rename {path}");
        let v: Value = r.json().await.unwrap();
        assert_eq!(v["error"], "forbidden");
        assert_eq!(v["message"], PINNED);
        for recursive in [false, true] {
            let r = post(&t, "delete", json!({"path": path, "recursive": recursive})).await;
            assert_eq!(r.status(), StatusCode::FORBIDDEN, "delete {path}");
            let v: Value = r.json().await.unwrap();
            assert_eq!(v["error"], "forbidden");
            assert_eq!(v["message"], PINNED);
        }
    }
    assert_eq!(tree(&t), before);

    // What is inside is not pinned.
    let r = post(
        &t,
        "rename",
        json!({"path": "/a/b/f.txt", "newName": "g.txt"}),
    )
    .await;
    assert_eq!(r.status(), StatusCode::OK);
    let r = post(&t, "delete", json!({"path": "/a/b/g.txt"})).await;
    assert_eq!(r.status(), StatusCode::OK);
    let r = post(&t, "rename", json!({"path": "/a/other/", "newName": "o2"})).await;
    assert_eq!(r.status(), StatusCode::OK);
    let r = post(&t, "delete", json!({"path": "/a/o2/", "recursive": true})).await;
    if cfg!(unix) {
        assert_eq!(r.status(), StatusCode::OK);
        assert!(!t.path("a/o2").exists());
    } else {
        assert_eq!(r.status(), StatusCode::CONFLICT);
        assert_eq!(std::fs::read(t.path("a/o2/f.txt")).unwrap(), b"x");
    }
    assert!(t.path("a/b").is_dir());
}

/// Whether the filesystem under the test root ignores case (macOS and Windows by default).
fn case_insensitive(dir: &std::path::Path) -> bool {
    let probe = dir.join("CaseProbe");
    std::fs::write(&probe, b"x").unwrap();
    let same = dir.join("caseprobe").exists();
    std::fs::remove_file(&probe).unwrap();
    same
}

#[tokio::test]
async fn a_wrong_case_name_cannot_get_around_a_pinned_folder() {
    let t = spawn(|c| {
        std::fs::create_dir_all(c.root.join("inbox")).unwrap();
        std::fs::create_dir_all(c.root.join("a/b")).unwrap();
        c.write = true;
        c.allow_dirs = vec![(Op::Upload, "inbox".into()), (Op::Upload, "a/b".into())];
    })
    .await;
    if !case_insensitive(&t.path("")) {
        eprintln!("skipped: this filesystem is case-sensitive");
        return;
    }
    let before = tree(&t);
    for path in ["/INBOX", "/Inbox/", "/A", "/A/B", "/a/B"] {
        let r = post(&t, "rename", json!({"path": path, "newName": "z"})).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "rename {path}");
        for recursive in [false, true] {
            let r = post(&t, "delete", json!({"path": path, "recursive": recursive})).await;
            assert_eq!(r.status(), StatusCode::FORBIDDEN, "delete {path}");
        }
    }
    assert_eq!(tree(&t), before);
    assert!(t.path("inbox").is_dir() && t.path("a/b").is_dir());
}

#[cfg(unix)]
#[tokio::test]
async fn links_are_checked_at_both_ends() {
    let t = limited(
        &["inbox", "other"],
        &[],
        &[
            (Op::Upload, "inbox"),
            (Op::Mkdir, "inbox"),
            (Op::Rename, "inbox"),
            (Op::Delete, "inbox"),
        ],
    )
    .await;
    t.write("other/v.txt", b"v");
    t.write("inbox/f.txt", b"f");
    std::os::unix::fs::symlink("../other", t.path("inbox/to_other")).unwrap();
    std::os::unix::fs::symlink("../inbox", t.path("other/to_inbox")).unwrap();
    let before = tree(&t);

    // A link inside the folder to a folder outside it.
    let r = upload(&t, "path=/inbox/to_other/&name=x.txt", b"x").await;
    assert_denied(r, "upload", "/inbox/to_other/", "upload through link").await;
    let r = upload(&t, "path=/inbox&name=to_other/x.txt", b"x").await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN, "name through link");
    let r = post(
        &t,
        "mkdir",
        json!({"path": "/inbox/to_other/", "name": "d"}),
    )
    .await;
    assert_denied(r, "mkdir", "/inbox/to_other/", "mkdir through link").await;
    let r = post(
        &t,
        "rename",
        json!({"path": "/inbox/to_other/v.txt", "newName": "w.txt"}),
    )
    .await;
    assert_denied(r, "rename", "/inbox/to_other/", "rename through link").await;
    let r = post(&t, "delete", json!({"path": "/inbox/to_other/v.txt"})).await;
    assert_denied(r, "delete", "/inbox/to_other/", "delete through link").await;

    // A link outside the folder pointing into it.
    let r = upload(&t, "path=/other/to_inbox/&name=x.txt", b"x").await;
    assert_denied(r, "upload", "/other/to_inbox/", "upload via outside link").await;
    let r = post(&t, "delete", json!({"path": "/other/to_inbox/f.txt"})).await;
    assert_denied(r, "delete", "/other/to_inbox/", "delete via outside link").await;

    assert_eq!(tree(&t), before);
    assert_eq!(std::fs::read(t.path("other/v.txt")).unwrap(), b"v");

    // The link itself is an entry of the folder: it can be renamed and deleted.
    let r = post(
        &t,
        "rename",
        json!({"path": "/inbox/to_other", "newName": "l2"}),
    )
    .await;
    assert_eq!(r.status(), StatusCode::OK);
    let r = post(&t, "delete", json!({"path": "/inbox/l2"})).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(!t.path("inbox/l2").exists());
    assert_eq!(std::fs::read(t.path("other/v.txt")).unwrap(), b"v");
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_to_a_rule_folder_can_be_renamed_and_deleted() {
    let t = spawn(|c| {
        std::fs::create_dir_all(c.root.join("a/b")).unwrap();
        c.write = true;
        c.allow_dirs = vec![(Op::Upload, "a/b".into())];
    })
    .await;
    std::os::unix::fs::symlink("a/b", t.path("lnk")).unwrap();
    let r = post(&t, "rename", json!({"path": "/lnk", "newName": "lnk2"})).await;
    assert_eq!(r.status(), StatusCode::OK);
    let r = post(&t, "delete", json!({"path": "/lnk2"})).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(!t.path("lnk2").exists());
    assert!(t.path("a/b").is_dir());
}

#[tokio::test]
async fn limits_hold_for_a_signed_in_user() {
    let t = spawn(|c| {
        std::fs::create_dir_all(c.root.join("inbox")).unwrap();
        std::fs::create_dir_all(c.root.join("other")).unwrap();
        c.auth = vec!["alice:pw".into()];
        c.allow_dirs = vec![(Op::Upload, "inbox".into())];
    })
    .await;
    let send = |q: &str| {
        t.client
            .put(t.at(&format!("/__serv/api/fs/upload?{q}")))
            .header("X-Serv-Write", "1")
            .basic_auth("alice", Some("pw"))
            .body("hi")
            .send()
    };
    let r = send("path=/inbox&name=u.txt").await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert!(t.path("inbox/u.txt").is_file());
    let r = send("path=/other&name=u.txt").await.unwrap();
    assert_denied(r, "upload", "/other/", "other").await;
    assert!(!t.path("other/u.txt").exists());
}

#[tokio::test]
async fn the_query_path_is_not_prefixed() {
    let t = spawn(|c| {
        std::fs::create_dir_all(c.root.join("inbox")).unwrap();
        std::fs::create_dir_all(c.root.join("other")).unwrap();
        c.path_prefix = serv::prefix::PathPrefix::parse("/files").unwrap();
        c.allow_dirs = vec![(Op::Upload, "inbox".into())];
    })
    .await;
    let send = |q: &str| {
        t.client
            .put(t.at(&format!("/files/__serv/api/fs/upload?{q}")))
            .header("X-Serv-Write", "1")
            .body("hi")
            .send()
    };
    let r = send("path=/inbox&name=u.txt").await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert!(t.path("inbox/u.txt").is_file());
    let r = send("path=/other&name=u.txt").await.unwrap();
    assert_denied(r, "upload", "/other/", "other").await;
}

#[tokio::test]
async fn an_allowed_folder_still_needs_the_write_header() {
    let t = limited(&["inbox"], &[], &[(Op::Upload, "inbox")]).await;
    let r = t
        .client
        .put(t.at("/__serv/api/fs/upload?path=/inbox&name=u.txt"))
        .body("hi")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "write_disabled");
    assert!(!t.path("inbox/u.txt").exists());
}

#[tokio::test]
async fn rename_alone_moves_only_within_one_rule() {
    let t = limited(&["inbox/sub", "other"], &[], &[(Op::Rename, "inbox")]).await;
    t.write("inbox/f.txt", b"x");
    t.write("other/g.txt", b"y");
    // Within the folder: allowed.
    let r = post(
        &t,
        "move",
        json!({"path": "/inbox/f.txt", "dest": "/inbox/sub/"}),
    )
    .await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(t.path("inbox/sub/f.txt").is_file());

    let before = tree(&t);
    // Out of the rule needs delete at the source.
    for dest in ["/other/", "/"] {
        let r = post(
            &t,
            "move",
            json!({"path": "/inbox/sub/f.txt", "dest": dest}),
        )
        .await;
        assert_denied(r, "delete", "/inbox/sub/", dest).await;
    }
    // Entering the rule also needs delete at the source.
    let r = post(
        &t,
        "move",
        json!({"path": "/other/g.txt", "dest": "/inbox/"}),
    )
    .await;
    assert_denied(r, "delete", "/other/", "into inbox").await;
    assert_eq!(tree(&t), before);
}

#[cfg(unix)]
#[tokio::test]
async fn move_checks_both_folders_at_their_real_location() {
    let t = limited(&["inbox/sub", "other"], &[], &[(Op::Rename, "inbox")]).await;
    std::os::unix::fs::symlink("../other", t.path("inbox/out")).unwrap();
    t.write("inbox/sub/f.txt", b"x");
    t.write("other/g.txt", b"y");
    let before = tree(&t);
    // `dest` is inside the folder as asked, but really in `/other`.
    let r = post(
        &t,
        "move",
        json!({"path": "/inbox/sub/f.txt", "dest": "/inbox/out/"}),
    )
    .await;
    assert_denied(r, "delete", "/inbox/sub/", "dest through a link").await;
    // The source is inside the folder as asked, but really in `/other`.
    let r = post(
        &t,
        "move",
        json!({"path": "/inbox/out/g.txt", "dest": "/inbox/sub/"}),
    )
    .await;
    assert_denied(r, "delete", "/inbox/out/", "source through a link").await;
    assert_eq!(tree(&t), before);
}

#[tokio::test]
async fn a_folder_with_a_rule_at_or_below_it_cannot_be_moved() {
    let t = spawn(|c| {
        std::fs::create_dir_all(c.root.join("a/b")).unwrap();
        std::fs::create_dir_all(c.root.join("x")).unwrap();
        c.write = true;
        c.allow_dirs = vec![(Op::Upload, "a/b".into())];
    })
    .await;
    let before = tree(&t);
    for path in ["/a/", "/a/b/"] {
        let r = post(&t, "move", json!({"path": path, "dest": "/x/"})).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{path}");
        let v: Value = r.json().await.unwrap();
        assert_eq!(v["message"], PINNED, "{path}");
    }
    assert_eq!(tree(&t), before);
}

// ---- preconditions (the API route shares them with the raw PUT) ----

/// The `ETag` a `GET` of `path` sends.
async fn get_etag(t: &TestServer, path: &str) -> String {
    let r = t.get(path).await;
    assert_eq!(r.status(), StatusCode::OK);
    r.headers()["etag"].to_str().unwrap().to_string()
}

async fn upload_if(
    t: &TestServer,
    query: &str,
    header: (&str, &str),
    body: &'static [u8],
) -> reqwest::Response {
    req(t, Method::PUT, &format!("/__serv/api/fs/upload?{query}"))
        .header(header.0, header.1)
        .body(body)
        .send()
        .await
        .expect("PUT")
}

#[tokio::test]
async fn upload_sends_the_etag_a_get_sends() {
    let t = writable().await;
    let r = upload(&t, "path=/&name=a.txt", b"hello").await;
    assert_eq!(r.status(), StatusCode::OK);
    let tag = r.headers()["etag"].to_str().unwrap().to_string();
    assert_eq!(tag, get_etag(&t, "/a.txt").await);
}

#[tokio::test]
async fn upload_if_none_match_star() {
    let t = writable().await;
    let q = "path=/&name=a.txt&onConflict=overwrite";
    let r = upload_if(&t, q, ("If-None-Match", "*"), b"first").await;
    assert_eq!(r.status(), StatusCode::OK);
    let r = upload_if(&t, q, ("If-None-Match", "*"), b"second").await;
    assert_eq!(r.status(), StatusCode::PRECONDITION_FAILED);
    assert_eq!(error_code(r).await, "conflict");
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"first");
    assert!(part_files(t.root_path()).is_empty());
}

#[tokio::test]
async fn upload_if_match() {
    let t = writable().await;
    t.write("a.txt", b"v1");
    let q = "path=/&name=a.txt&onConflict=overwrite";
    let tag = get_etag(&t, "/a.txt").await;

    let r = upload_if(&t, q, ("If-Match", &tag), b"version two").await;
    assert_eq!(r.status(), StatusCode::OK);
    let next = r.headers()["etag"].to_str().unwrap().to_string();
    assert_ne!(next, tag);
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"version two");

    // The first tag is stale now.
    let r = upload_if(&t, q, ("If-Match", &tag), b"lost update").await;
    assert_eq!(r.status(), StatusCode::PRECONDITION_FAILED);
    assert_eq!(error_code(r).await, "conflict");
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"version two");

    // The tag the upload returned works for the next one.
    let r = upload_if(&t, q, ("If-Match", &next), b"version three").await;
    assert_eq!(r.status(), StatusCode::OK);
}

#[tokio::test]
async fn upload_if_match_rechecks_after_streaming() {
    let t = writable().await;
    t.write("a.txt", b"original");
    let tag = get_etag(&t, "/a.txt").await;
    let (send, recv) = tokio::sync::mpsc::channel(1);
    let reply = tokio::spawn(
        req(
            &t,
            Method::PUT,
            "/__serv/api/fs/upload?path=/&name=a.txt&onConflict=overwrite",
        )
        .header("If-Match", tag)
        .body(reqwest::Body::wrap_stream(tokio_stream(recv)))
        .send(),
    );
    send.send(Ok::<_, std::io::Error>(b"first".to_vec()))
        .await
        .unwrap();
    wait_until(|| part_files(t.root_path()).len() == 1).await;
    t.write("a.txt", b"changed during upload");
    send.send(Ok(b"last".to_vec())).await.unwrap();
    drop(send);

    assert_eq!(
        reply.await.unwrap().unwrap().status(),
        StatusCode::PRECONDITION_FAILED
    );
    assert_eq!(
        std::fs::read(t.path("a.txt")).unwrap(),
        b"changed during upload"
    );
    assert!(part_files(t.root_path()).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_if_match_uploads_of_one_version_one_wins() {
    let t = spawn(|c| {
        c.write = true;
        c.gzip = true;
        c.brotli = true;
    })
    .await;
    for _ in 0..20 {
        t.write("a.txt", b"old");
        let tag = get_etag(&t, "/a.txt").await;
        let mut senders = Vec::new();
        let mut replies = Vec::new();
        for index in 0..4 {
            let (send, recv) = tokio::sync::mpsc::channel(1);
            replies.push(tokio::spawn(
                req(
                    &t,
                    Method::PUT,
                    "/__serv/api/fs/upload?path=/&name=a.txt&onConflict=overwrite",
                )
                .header("If-Match", &tag)
                .body(reqwest::Body::wrap_stream(tokio_stream(recv)))
                .send(),
            ));
            send.send(Ok::<_, std::io::Error>(
                format!("upload {index}").into_bytes(),
            ))
            .await
            .unwrap();
            senders.push(send);
        }
        wait_until(|| part_files(t.root_path()).len() == replies.len()).await;
        drop(senders);
        let mut winner = None;
        for (index, reply) in replies.into_iter().enumerate() {
            match reply.await.unwrap().unwrap().status() {
                StatusCode::OK => assert!(
                    winner.replace(index).is_none(),
                    "two uploads succeeded with the same tag"
                ),
                status => assert_eq!(status, StatusCode::PRECONDITION_FAILED),
            }
        }
        assert_eq!(
            std::fs::read_to_string(t.path("a.txt")).unwrap(),
            format!("upload {}", winner.expect("one upload succeeded")),
        );
        assert!(part_files(t.root_path()).is_empty());
    }
}

#[tokio::test]
async fn upload_if_match_on_a_missing_file_is_412() {
    let t = writable().await;
    let q = "path=/&name=new.txt&onConflict=overwrite";
    for v in ["*", "\"anything\""] {
        let r = upload_if(&t, q, ("If-Match", v), b"x").await;
        assert_eq!(r.status(), StatusCode::PRECONDITION_FAILED, "{v}");
    }
    assert!(!t.path("new.txt").exists());
    assert!(part_files(t.root_path()).is_empty());
}

#[tokio::test]
async fn upload_if_unmodified_since_in_the_past_is_412() {
    let t = writable().await;
    t.write("a.txt", b"old");
    let q = "path=/&name=a.txt&onConflict=overwrite";
    let r = upload_if(
        &t,
        q,
        ("If-Unmodified-Since", "Sun, 06 Nov 1994 08:49:37 GMT"),
        b"new",
    )
    .await;
    assert_eq!(r.status(), StatusCode::PRECONDITION_FAILED);
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"old");
}

/// The default `onConflict` is `fail`, so an existing name is a 409 before any precondition.
#[tokio::test]
async fn upload_conflict_is_409_before_a_precondition() {
    let t = writable().await;
    t.write("a.txt", b"old");
    let r = upload_if(&t, "path=/&name=a.txt", ("If-None-Match", "*"), b"new").await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn a_stalled_upload_times_out_and_leaves_nothing() {
    let t = spawn(|c| {
        c.write = true;
        c.conn_limits.body_idle_timeout = Duration::from_millis(300);
    })
    .await;
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Vec<u8>, std::io::Error>>(1);
    tx.send(Ok(b"started".to_vec())).await.unwrap();
    let response = req(
        &t,
        Method::PUT,
        "/__serv/api/fs/upload?path=/&name=idle.bin",
    )
    .body(reqwest::Body::wrap_stream(tokio_stream(rx)))
    .timeout(Duration::from_secs(3))
    .send()
    .await
    .expect("server must answer while the upload body is stalled");
    assert_eq!(response.status(), StatusCode::REQUEST_TIMEOUT);
    drop(tx);
    assert!(part_files(t.root_path()).is_empty());
    assert!(!t.path("idle.bin").exists());
}
