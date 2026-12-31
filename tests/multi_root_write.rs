//! Writes with several roots: each lands in the root its path names, and each root has its own
//! trash and partial uploads.

mod multi_root_common;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
#[cfg(unix)]
use std::time::SystemTime;

use multi_root_common::{RootsServer, config, serve, spawn_roots, tree};
use reqwest::{Method, RequestBuilder, StatusCode};
use serde_json::{Value, json};
use serv::config::Config;

const UPLOAD: &str = "/__serv/api/fs/upload";

/// One user with a password, who may do everything.
fn writable(config: &mut Config) {
    config.auth = vec!["alice:pw".into()];
    config.write = true;
}

fn request(server: &RootsServer, method: Method, target: &str) -> RequestBuilder {
    server
        .client
        .request(method, format!("{}{target}", server.url))
        .basic_auth("alice", Some("pw"))
        .header("X-Serv-Write", "1")
}

/// Sends, expects success, and gives the JSON answer (`null` when there is none).
async fn ok(request: RequestBuilder) -> Value {
    let response = request.send().await.expect("request");
    let status = response.status();
    let body = response.text().await.expect("body");
    assert!(status.is_success(), "{status}: {body}");
    serde_json::from_str(&body).unwrap_or(Value::Null)
}

async fn api(server: &RootsServer, route: &str, body: Value) -> Value {
    let target = format!("/__serv/api/fs/{route}");
    ok(request(server, Method::POST, &target).json(&body)).await
}

async fn upload(server: &RootsServer, path: &str, name: &str, body: &'static str) -> Value {
    let target = format!("{UPLOAD}?path={path}&name={name}");
    ok(request(server, Method::PUT, &target).body(body)).await
}

fn read(server: &RootsServer, rel: &str) -> String {
    fs::read_to_string(server.path(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

async fn gone(path: &Path) -> bool {
    for _ in 0..80 {
        if fs::symlink_metadata(path).is_err() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

#[tokio::test]
async fn upload_edit_mkdir_rename_delete_work_inside_a_root() {
    let server = spawn_roots(&["A", "B"], |_, c| writable(c)).await;
    for root in ["A", "B"] {
        let made = api(
            &server,
            "mkdir",
            json!({"path": format!("/{root}"), "name": "d"}),
        )
        .await;
        assert_eq!(made["path"], format!("/{root}/d/"), "{made}");

        let dir = format!("/{root}/d");
        let placed = upload(&server, &dir, "f.txt", "one").await;
        assert_eq!(placed["path"], format!("/{root}/d/f.txt"), "{placed}");
        upload(&server, &dir, "more/g.txt", "nested").await;
        assert_eq!(read(&server, &format!("{root}/d/more/g.txt")), "nested");

        let edit = format!("/__serv/api/fs/edit?path={dir}&name=f.txt&onConflict=overwrite");
        ok(request(&server, Method::PUT, &edit).body("two")).await;
        assert_eq!(read(&server, &format!("{root}/d/f.txt")), "two");

        let renamed = api(
            &server,
            "rename",
            json!({"path": format!("{dir}/f.txt"), "newName": "h.txt"}),
        )
        .await;
        assert_eq!(renamed["path"], format!("/{root}/d/h.txt"), "{renamed}");
        assert_eq!(read(&server, &format!("{root}/d/h.txt")), "two");

        api(&server, "delete", json!({"path": format!("{dir}/h.txt")})).await;
        assert!(!server.path(&format!("{root}/d/h.txt")).exists());
        // Off Unix a folder can't be deleted with what is in it.
        if cfg!(unix) {
            api(&server, "delete", json!({"path": dir, "recursive": true})).await;
            assert!(!server.path(&format!("{root}/d")).exists());
            assert_eq!(
                fs::read_dir(server.path(root)).unwrap().count(),
                0,
                "{root}"
            );
        }
    }
}

#[tokio::test]
async fn a_raw_put_names_the_root_in_its_path() {
    let server = spawn_roots(&["A", "B"], |_, c| writable(c)).await;
    let put = |target: &'static str, body: &'static str| {
        request(&server, Method::PUT, target).body(body).send()
    };
    let created = put("/B/new.txt", "one").await.expect("PUT");
    assert_eq!(created.status(), StatusCode::CREATED);
    assert_eq!(created.headers()["location"], "/B/new.txt");
    let replaced = put("/B/new.txt", "two").await.expect("PUT");
    assert_eq!(replaced.status(), StatusCode::NO_CONTENT);
    assert_eq!(read(&server, "B/new.txt"), "two");
    let nested = put("/A/sub/x.txt", "x").await.expect("PUT");
    assert_eq!(nested.status(), StatusCode::CREATED);
    assert_eq!(read(&server, "A/sub/x.txt"), "x");
    assert!(!server.path("A/new.txt").exists());
}

#[tokio::test]
async fn an_upload_at_the_top_whose_name_starts_with_a_root_lands_in_that_root() {
    let server = spawn_roots(&["A", "My Videos"], |_, c| writable(c)).await;
    let placed = upload(&server, "/", "My%20Videos/in/a.mp4", "v").await;
    assert_eq!(placed["path"], "/My Videos/in/a.mp4", "{placed}");
    assert_eq!(read(&server, "My Videos/in/a.mp4"), "v");
    upload(&server, "/", "A/a.txt", "a").await;
    assert_eq!(read(&server, "A/a.txt"), "a");
}

/// A `PATCH` of `body` at `offset` of a ten byte file.
fn patch(server: &RootsServer, target: &str, offset: usize, body: &'static str) -> RequestBuilder {
    request(server, Method::PATCH, target)
        .header("Upload-Offset", offset.to_string())
        .header("Upload-Length", "10")
        .body(body)
}

async fn offset(server: &RootsServer, target: &str) -> String {
    let response = request(server, Method::HEAD, target)
        .send()
        .await
        .expect("HEAD");
    assert!(response.status().is_success(), "{}", response.status());
    response.headers()["upload-offset"]
        .to_str()
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn a_resumable_upload_works_inside_a_root_and_survives_a_restart() {
    let (_tmp, base) = tree(&["A", "B/sub"]);
    let cache = tempfile::tempdir().unwrap();
    let start = async || {
        let mut c = config(&base, &["A", "B"]);
        c.cache_dir = cache.path().to_path_buf();
        writable(&mut c);
        serve(c).await
    };
    let client = reqwest::Client::new();
    let send = |url: &str, method: Method, target: &str| {
        client
            .request(method, format!("{url}{target}"))
            .basic_auth("alice", Some("pw"))
            .header("X-Serv-Write", "1")
            .header("Upload-Length", "10")
    };
    let target = format!("{UPLOAD}?path=/B/sub&name=big.bin");

    let first = start().await;
    let started = send(&first, Method::PATCH, &target)
        .header("Upload-Offset", "0")
        .body("01234")
        .send()
        .await
        .expect("PATCH");
    assert_eq!(started.status(), StatusCode::NO_CONTENT);
    assert_eq!(started.headers()["upload-offset"], "5");
    assert!(!base.join("B/sub/big.bin").exists());

    let second = start().await;
    // The same file asked for from the top is the same partial.
    let from_top = format!("{UPLOAD}?path=/&name=B/sub/big.bin");
    let held = send(&second, Method::HEAD, &from_top)
        .send()
        .await
        .expect("HEAD");
    assert_eq!(held.headers()["upload-offset"], "5");
    let finished = send(&second, Method::PATCH, &target)
        .header("Upload-Offset", "5")
        .body("56789")
        .send()
        .await
        .expect("PATCH");
    assert!(finished.status().is_success(), "{}", finished.status());
    assert_eq!(
        fs::read_to_string(base.join("B/sub/big.bin")).unwrap(),
        "0123456789"
    );
    assert_eq!(fs::read_dir(base.join("B/sub")).unwrap().count(), 1);
}

#[tokio::test]
async fn the_raw_resumable_door_and_a_discard_work_in_every_root() {
    let server = spawn_roots(&["A", "B"], |_, c| writable(c)).await;
    for target in ["/B/raw.bin", "/A/raw.bin"] {
        let state = format!("{target}?upload");
        ok(patch(&server, target, 0, "01234")).await;
        assert_eq!(offset(&server, &state).await, "5");
        ok(patch(&server, target, 5, "56789")).await;
        assert_eq!(read(&server, target), "0123456789");
    }
    let target = format!("{UPLOAD}?path=/B&name=dropped.bin");
    ok(patch(&server, &target, 0, "01234")).await;
    ok(request(&server, Method::DELETE, &target)).await;
    assert_eq!(offset(&server, &target).await, "0");
    assert_eq!(fs::read_dir(server.path("B")).unwrap().count(), 1);
}

/// The item folders in the trash of `root`.
#[cfg(unix)]
fn items(server: &RootsServer, root: &str) -> Vec<PathBuf> {
    fs::read_dir(server.path(root).join(".serv-trash"))
        .expect("a trash in every root")
        .map(|e| e.unwrap().path())
        .collect()
}

#[cfg(unix)]
async fn trashing() -> RootsServer {
    let server = spawn_roots(&["A", "B"], |base, c| {
        writable(c);
        c.trash = true;
        for root in ["A", "B"] {
            fs::create_dir_all(base.join(root).join("sub/deeper")).unwrap();
            fs::write(base.join(root).join("sub/deeper/f.txt"), root).unwrap();
        }
    })
    .await;
    // Startup is done once a request is answered.
    server.get("/__serv/api/info").await;
    server
}

#[cfg(unix)]
#[tokio::test]
async fn delete_with_trash_uses_the_entrys_own_root() {
    let server = trashing().await;
    api(&server, "delete", json!({"path": "/B/sub/deeper/f.txt"})).await;
    assert!(!server.path("B/sub/deeper/f.txt").exists());
    assert_eq!(items(&server, "B").len(), 1);
    assert!(items(&server, "A").is_empty());

    api(
        &server,
        "delete",
        json!({"path": "/A/sub", "recursive": true}),
    )
    .await;
    assert_eq!(items(&server, "A").len(), 1);
    assert_eq!(items(&server, "B").len(), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn the_trash_item_keeps_the_path_inside_its_root() {
    let server = trashing().await;
    api(&server, "delete", json!({"path": "/B/sub/deeper/f.txt"})).await;
    let item = items(&server, "B").remove(0);
    assert_eq!(
        fs::read_to_string(item.join("sub/deeper/f.txt")).unwrap(),
        "B"
    );
    assert!(!item.join("B").exists());

    // An entry at the top of its root sits at the top of its item.
    api(
        &server,
        "delete",
        json!({"path": "/A/sub", "recursive": true}),
    )
    .await;
    let item = items(&server, "A").remove(0);
    assert!(item.join("sub/deeper/f.txt").is_file());
}

/// The name of a trash item deleted two hours ago.
#[cfg(unix)]
fn old_item() -> String {
    let made = time::OffsetDateTime::from(SystemTime::now() - Duration::from_secs(7200));
    format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}Z-0123456789abcdef",
        made.year(),
        u8::from(made.month()),
        made.day(),
        made.hour(),
        made.minute(),
        made.second()
    )
}

#[cfg(unix)]
#[tokio::test]
async fn the_purger_empties_every_roots_trash() {
    let item = old_item();
    let server = spawn_roots(&["A", "B"], |base, c| {
        c.trash = true;
        c.trash_expiry = Some("1h".into());
        for root in ["A", "B"] {
            let docs = base.join(root).join(".serv-trash").join(&item).join("docs");
            fs::create_dir_all(&docs).unwrap();
            fs::write(docs.join("a.txt"), b"old").unwrap();
        }
    })
    .await;
    for root in ["A", "B"] {
        let path = server.path(root).join(".serv-trash").join(&item);
        assert!(gone(&path).await, "{root}");
    }
}

#[tokio::test]
async fn leftover_partials_in_every_root_are_swept() {
    const PART: &str = ".serv-upload-0123456789abcdef0123456789abcdef.part";
    let server = spawn_roots(&["A", "B"], |base, c| {
        c.allow_upload = true;
        c.upload_expiry = Some("1h".into());
        fs::create_dir(base.join("B/sub")).unwrap();
        for rel in ["A", "B/sub"] {
            let path = base.join(rel).join(PART);
            fs::write(&path, b"old").unwrap();
            let file = fs::File::options().write(true).open(&path).unwrap();
            let old = std::time::SystemTime::now() - Duration::from_secs(7200);
            file.set_modified(old).unwrap();
        }
        fs::write(base.join("B").join(PART), b"fresh").unwrap();
    })
    .await;
    for rel in ["A", "B/sub"] {
        assert!(gone(&server.path(rel).join(PART)).await, "{rel}");
    }
    let fresh: PathBuf = server.path("B").join(PART);
    assert!(fresh.exists());
}
