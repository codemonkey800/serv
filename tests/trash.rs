//! `--trash`: a delete moves the entry into `.serv-trash/<item>/`, at its root-relative path.
#![cfg(unix)]

mod common;

use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::time::Duration;

use common::{TestServer, spawn};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use serv::access::FileRule;
use serv::config::Config;
use serv::state::AppState;

/// A `--write --trash` server that has answered once, so the startup work is done: `spawn`
/// returns before it is.
async fn trashing(f: impl FnOnce(&mut Config)) -> TestServer {
    let t = spawn(|c| {
        c.write = true;
        c.trash = true;
        f(c);
    })
    .await;
    // Any answer will do, a 401 included.
    t.get("/__serv/api/info").await;
    t
}

fn req(t: &TestServer, method: Method, path: &str) -> reqwest::RequestBuilder {
    t.client
        .request(method, t.at(path))
        .header("X-Serv-Write", "1")
}

async fn delete(t: &TestServer, path: &str, recursive: bool) -> reqwest::Response {
    req(t, Method::POST, "/__serv/api/fs/delete")
        .json(&json!({ "path": path, "recursive": recursive }))
        .send()
        .await
        .expect("POST delete")
}

async fn deleted(t: &TestServer, path: &str, recursive: bool) {
    let r = delete(t, path, recursive).await;
    assert_eq!(r.status(), StatusCode::OK, "{path}");
    assert_eq!(r.json::<Value>().await.unwrap(), json!({ "ok": true }));
}

async fn refused(r: reqwest::Response, status: StatusCode) -> String {
    assert_eq!(r.status(), status);
    let v: Value = r.json().await.expect("error JSON");
    v["message"].as_str().expect("message").to_owned()
}

/// `<YYYYMMDD>T<HHMMSS>Z-<16 lowercase hex>`.
fn is_item_name(name: &str) -> bool {
    name.len() == 33
        && name.bytes().enumerate().all(|(i, b)| match i {
            8 => b == b'T',
            15 => b == b'Z',
            16 => b == b'-',
            17.. => matches!(b, b'0'..=b'9' | b'a'..=b'f'),
            _ => b.is_ascii_digit(),
        })
}

/// The item folders of the trash, each checked for its name.
fn items(t: &TestServer) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(t.path(".serv-trash"))
        .expect("the trash folder")
        .map(|e| e.unwrap().path())
        .collect();
    for item in &out {
        let name = item.file_name().unwrap().to_str().unwrap();
        assert!(is_item_name(name), "{name}");
    }
    out.sort();
    out
}

#[track_caller]
fn only_item(t: &TestServer) -> PathBuf {
    let mut all = items(t);
    assert_eq!(all.len(), 1, "{all:?}");
    all.remove(0)
}

fn read(path: impl AsRef<Path>) -> String {
    std::fs::read_to_string(path).expect("read")
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

async fn listed(t: &TestServer, path: &str) -> Vec<String> {
    let v: Value = t
        .get(&format!("/__serv/api/list?path={path}&hidden=1"))
        .await
        .json()
        .await
        .expect("list JSON");
    v["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .map(|e| e["name"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn a_deleted_file_is_kept_at_its_path_in_a_private_trash() {
    let t = trashing(|_| {}).await;
    t.write("docs/a.txt", b"the bytes");
    assert_eq!(mode(&t.path(".serv-trash")), 0o700);

    deleted(&t, "/docs/a.txt", false).await;

    assert!(listed(&t, "/docs/").await.is_empty());
    assert!(!t.path("docs/a.txt").exists());
    let item = only_item(&t);
    assert_eq!(mode(&item), 0o700);
    assert_eq!(read(item.join("docs/a.txt")), "the bytes");
}

#[tokio::test]
async fn the_same_path_deleted_twice_keeps_both_copies() {
    let t = trashing(|_| {}).await;
    for bytes in ["first", "second"] {
        t.write("docs/a.txt", bytes.as_bytes());
        deleted(&t, "/docs/a.txt", false).await;
    }
    let mut kept: Vec<String> = items(&t)
        .iter()
        .map(|item| read(item.join("docs/a.txt")))
        .collect();
    kept.sort();
    assert_eq!(kept, ["first", "second"]);
}

#[tokio::test]
async fn a_folder_moves_whole_and_only_when_recursive_unless_empty() {
    let t = trashing(|_| {}).await;
    t.write("tree/sub/deep.txt", b"deep");
    t.write("tree/top.txt", b"top");
    t.mkdir("outer/empty");

    let message = refused(delete(&t, "/tree/", false).await, StatusCode::CONFLICT).await;
    assert_eq!(message, "the folder isn't empty; pass recursive");
    assert_eq!(read(t.path("tree/sub/deep.txt")), "deep");
    assert!(items(&t).is_empty());

    deleted(&t, "/tree/", true).await;
    assert!(!t.path("tree").exists());
    let tree = only_item(&t);
    assert_eq!(read(tree.join("tree/sub/deep.txt")), "deep");
    assert_eq!(read(tree.join("tree/top.txt")), "top");

    deleted(&t, "/outer/empty/", false).await;
    assert!(!t.path("outer/empty").exists());
    assert!(t.path("outer").is_dir());
    let all = items(&t);
    assert_eq!(all.len(), 2, "{all:?}");
    assert!(all.iter().any(|item| item.join("outer/empty").is_dir()));
}

#[tokio::test]
async fn a_folder_holding_hidden_entries_is_not_moved() {
    let t = trashing(|c| {
        c.dotfiles = false;
        c.hide = vec!["*.log".parse().unwrap()];
    })
    .await;
    for name in [".secret", "hidden.log", ".serv-upload-example.part"] {
        let protected = format!("tree/sub/{name}");
        t.write(&protected, b"protected");
        t.write("tree/visible.txt", b"visible");
        refused(delete(&t, "/tree/", true).await, StatusCode::CONFLICT).await;
        assert_eq!(read(t.path(&protected)), "protected", "{name}");
        assert_eq!(read(t.path("tree/visible.txt")), "visible");
        assert!(items(&t).is_empty(), "{name}");
        std::fs::remove_file(t.path(&protected)).unwrap();
    }
}

#[tokio::test]
async fn a_symlink_is_moved_as_the_link() {
    let t = trashing(|_| {}).await;
    t.write("target/kept.txt", b"kept");
    symlink("target/kept.txt", t.path("file-link")).unwrap();
    symlink("target", t.path("folder-link")).unwrap();

    deleted(&t, "/file-link", false).await;
    deleted(&t, "/folder-link", true).await;

    assert_eq!(
        t.get("/target/kept.txt").await.text().await.unwrap(),
        "kept"
    );
    let all = items(&t);
    assert_eq!(all.len(), 2, "{all:?}");
    for name in ["file-link", "folder-link"] {
        assert!(!t.path(name).is_symlink(), "{name}");
        assert!(
            all.iter().any(|item| item.join(name).is_symlink()),
            "{name}"
        );
    }
}

#[tokio::test]
async fn webdav_delete_goes_to_the_trash() {
    let t = trashing(|c| {
        c.webdav = true;
        c.auth = vec!["alice:pw1".into()];
    })
    .await;
    t.write("docs/a.txt", b"dav");

    let r = t
        .client
        .delete(t.at("/dav/docs/a.txt"))
        .basic_auth("alice", Some("pw1"))
        .send()
        .await
        .unwrap();

    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert!(!t.path("docs/a.txt").exists());
    assert_eq!(read(only_item(&t).join("docs/a.txt")), "dav");
}

#[tokio::test]
async fn overwrites_are_not_trashed() {
    let t = trashing(|c| {
        c.webdav = true;
        c.auth = vec!["alice:pw1".into()];
    })
    .await;
    t.write("f.txt", b"old");
    t.write("from.txt", b"moved");

    let r = req(
        &t,
        Method::PUT,
        "/__serv/api/fs/upload?path=/&name=f.txt&overwrite=1",
    )
    .basic_auth("alice", Some("pw1"))
    .body("new")
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(read(t.path("f.txt")), "new");

    let r = t
        .client
        .request(Method::from_bytes(b"MOVE").unwrap(), t.at("/dav/from.txt"))
        .basic_auth("alice", Some("pw1"))
        .header("Destination", t.at("/dav/f.txt"))
        .header("Overwrite", "T")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(read(t.path("f.txt")), "moved");

    // A COPY removes a folder or a link at its destination before writing there.
    t.write("folder/inside.txt", b"replaced");
    t.write("target.txt", b"target");
    symlink("target.txt", t.path("link")).unwrap();
    for destination in ["folder", "link"] {
        let r = t
            .client
            .request(Method::from_bytes(b"COPY").unwrap(), t.at("/dav/f.txt"))
            .basic_auth("alice", Some("pw1"))
            .header("Destination", t.at(&format!("/dav/{destination}")))
            .header("Overwrite", "T")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NO_CONTENT, "{destination}");
        assert!(!t.path(destination).is_symlink(), "{destination}");
        assert_eq!(read(t.path(destination)), "moved", "{destination}");
    }
    assert_eq!(read(t.path("target.txt")), "target");

    assert!(items(&t).is_empty());
}

#[tokio::test]
async fn a_scoped_user_trashes_only_what_they_may_delete() {
    let t = spawn(|c| {
        for dir in ["inbox/pinned", "other"] {
            std::fs::create_dir_all(c.root.join(dir)).unwrap();
        }
        c.trash = true;
        c.auth = vec!["alice:pw1".into()];
        let delete = [("anyone", "read"), ("alice", "delete")];
        c.file_access = vec![
            FileRule::new("/", &[("anyone", "read")]),
            FileRule::new("/inbox", &delete),
            FileRule::new("/inbox/pinned", &delete),
        ];
    })
    .await;
    t.write("inbox/x.txt", b"mine");
    t.write("other/y.txt", b"not mine");

    let as_alice = async |path: &str| {
        req(&t, Method::POST, "/__serv/api/fs/delete")
            .basic_auth("alice", Some("pw1"))
            .json(&json!({ "path": path, "recursive": true }))
            .send()
            .await
            .unwrap()
            .status()
    };
    assert_eq!(as_alice("/inbox/x.txt").await, StatusCode::OK);
    assert_eq!(as_alice("/other/y.txt").await, StatusCode::FORBIDDEN);
    assert_eq!(as_alice("/inbox/pinned/").await, StatusCode::FORBIDDEN);

    assert_eq!(read(t.path("other/y.txt")), "not mine");
    assert!(t.path("inbox/pinned").is_dir());
    let item = only_item(&t);
    assert_eq!(read(item.join("inbox/x.txt")), "mine");

    let item = item.file_name().unwrap().to_str().unwrap();
    for path in [
        "/.serv-trash/".to_owned(),
        format!("/.serv-trash/{item}/inbox/x.txt"),
        "/__serv/api/list?path=/.serv-trash/".to_owned(),
    ] {
        let r = t
            .client
            .get(t.at(&path))
            .basic_auth("alice", Some("pw1"))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NOT_FOUND, "{path}");
    }
    assert!(!listed(&t, "/").await.contains(&".serv-trash".to_owned()));
}

#[tokio::test]
async fn a_trashed_file_is_neither_served_nor_found() {
    let t = trashing(|_| {}).await;
    t.write("docs/a.txt", b"gone");
    deleted(&t, "/docs/a.txt", false).await;

    let item = only_item(&t);
    let item = item.file_name().unwrap().to_str().unwrap();
    let r = t.get(&format!("/.serv-trash/{item}/docs/a.txt")).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);

    for attempt in 0.. {
        let v: Value = t
            .get("/__serv/api/search?q=a.txt&hidden=1")
            .await
            .json()
            .await
            .unwrap();
        if v["indexing"] != true {
            assert_eq!(v["results"], json!([]));
            break;
        }
        assert!(attempt < 100, "index never finished building");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A delete that was promised the trash, as the web UI sends it.
async fn delete_to_trash(t: &TestServer, path: &str, trash: bool) -> reqwest::Response {
    req(t, Method::POST, "/__serv/api/fs/delete")
        .json(&json!({ "path": path, "recursive": true, "trash": trash }))
        .send()
        .await
        .expect("POST delete")
}

#[tokio::test]
async fn a_delete_that_expects_the_trash_is_refused_without_the_flag() {
    let t = spawn(|c| c.write = true).await;
    t.write("docs/a.txt", b"kept");

    for path in ["/docs/a.txt", "/docs/"] {
        let r = delete_to_trash(&t, path, true).await;
        let message = refused(r, StatusCode::CONFLICT).await;
        assert!(message.contains("isn't running with --trash"), "{message}");
        assert_eq!(read(t.path("docs/a.txt")), "kept", "{path}");
    }

    let r = delete_to_trash(&t, "/docs/a.txt", false).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(!t.path("docs/a.txt").exists());
}

#[tokio::test]
async fn a_delete_that_expects_the_trash_goes_there() {
    let t = trashing(|_| {}).await;
    t.write("docs/a.txt", b"kept");

    let r = delete_to_trash(&t, "/docs/a.txt", true).await;

    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(read(only_item(&t).join("docs/a.txt")), "kept");
}

#[tokio::test]
async fn without_the_flag_a_delete_is_permanent() {
    let t = spawn(|c| c.write = true).await;
    t.write("docs/a.txt", b"gone");
    deleted(&t, "/docs/a.txt", false).await;
    assert!(!t.path("docs/a.txt").exists());
    assert!(!t.path(".serv-trash").exists());
}

#[tokio::test]
async fn startup_refuses_a_trash_that_is_not_a_folder() {
    for link in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let trash = dir.path().join(".serv-trash");
        if link {
            symlink(outside.path(), &trash).unwrap();
        } else {
            std::fs::write(&trash, b"mine").unwrap();
        }
        let mut c = Config::for_root(dir.path());
        c.trash = true;
        let error = AppState::new(c, None).err().expect("refused");
        let message = format!("{error:#}");
        let real = dir.path().canonicalize().unwrap().join(".serv-trash");
        assert!(message.contains(&real.display().to_string()), "{message}");
        assert!(message.contains("trash folder"), "{message}");
        assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);

        // Without the flag the same root starts, and the entry stays hidden.
        let state = AppState::new(Config::for_root(dir.path()), None).unwrap();
        assert!(state.names.excludes(".serv-trash"));
    }

    let t = spawn(|c| std::fs::write(c.root.join(".serv-trash"), b"mine").unwrap()).await;
    assert_eq!(t.get("/.serv-trash").await.status(), StatusCode::NOT_FOUND);
    assert!(!listed(&t, "/").await.contains(&".serv-trash".to_owned()));
}

#[tokio::test]
async fn a_trash_replaced_while_running_refuses_deletes() {
    let t = trashing(|_| {}).await;
    let outside = tempfile::tempdir().unwrap();
    t.write("a.txt", b"keep");
    std::fs::remove_dir(t.path(".serv-trash")).unwrap();
    symlink(outside.path(), t.path(".serv-trash")).unwrap();

    let message = refused(delete(&t, "/a.txt", false).await, StatusCode::CONFLICT).await;

    assert!(message.contains("is not a folder"), "{message}");
    assert_eq!(read(t.path("a.txt")), "keep");
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn a_delete_deeper_than_the_limit_is_refused() {
    let t = trashing(|_| {}).await;
    let deepest = "d/".repeat(128);
    let too_deep = "d/".repeat(129);
    t.write(&format!("{deepest}ok.txt"), b"ok");
    t.write(&format!("{too_deep}deep.txt"), b"deep");

    let path = format!("/{too_deep}deep.txt");
    let message = refused(delete(&t, &path, false).await, StatusCode::CONFLICT).await;
    assert_eq!(message, "this is nested too deeply to move to the trash");
    assert_eq!(read(t.path(&path)), "deep");
    assert!(items(&t).is_empty());

    deleted(&t, &format!("/{deepest}ok.txt"), false).await;
    assert_eq!(read(only_item(&t).join(format!("{deepest}ok.txt"))), "ok");
}
