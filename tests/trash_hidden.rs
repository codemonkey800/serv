//! The trash folder (`.serv-trash`) is reserved, with or without `--trash`: never listed,
//! searched, counted, archived, served or written to.

mod common;

use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::path::Path;
use std::time::Duration;

use common::{TestServer, spawn};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

const ITEM: &str = "20260101T000000Z-0123456789abcdef";

/// A server with `--write` over a share that already holds a trash at the root and in `/sub/`
/// when it starts. On Unix `peek` is a symlink to the root's trash.
async fn server(f: impl FnOnce(&mut serv::config::Config)) -> TestServer {
    spawn(|c| {
        for (rel, bytes) in [
            (
                format!(".serv-trash/{ITEM}/docs/secret.txt"),
                &b"trashed secret"[..],
            ),
            ("sub/.serv-trash/inner.txt".into(), b"trashed inner"),
            ("visible.txt".into(), b"seen"),
            ("sub/ok.txt".into(), b"ok"),
        ] {
            let path = c.root.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
        std::fs::create_dir(c.root.join("empty")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(".serv-trash", c.root.join("peek")).unwrap();
        c.write = true;
        f(c);
    })
    .await
}

/// [`server`] with `--webdav` and a login.
async fn dav_server() -> TestServer {
    server(|c| {
        c.webdav = true;
        c.auth = vec!["alice:pw1".into()];
    })
    .await
}

fn method(name: &str) -> Method {
    Method::from_bytes(name.as_bytes()).unwrap()
}

/// Every entry under `dir` with its bytes (`None` for a folder or a link).
fn snapshot(dir: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, Option<Vec<u8>>>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let kind = entry.file_type().unwrap();
            let rel = path.strip_prefix(base).unwrap().display().to_string();
            out.insert(rel, kind.is_file().then(|| std::fs::read(&path).unwrap()));
            if kind.is_dir() {
                walk(base, &path, out);
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

#[track_caller]
fn assert_turned_down(status: StatusCode, what: &str) {
    assert!(
        status == StatusCode::FORBIDDEN || status == StatusCode::NOT_FOUND,
        "{what}: {status}"
    );
}

async fn json_of(t: &TestServer, path: &str) -> Value {
    t.get(path).await.json().await.expect("JSON")
}

#[tokio::test]
async fn listing_never_shows_the_trash() {
    let t = server(|_| {}).await;
    let names = |v: &Value| -> Vec<String> {
        v["entries"]
            .as_array()
            .expect("entries")
            .iter()
            .map(|e| e["name"].as_str().expect("name").to_owned())
            .collect()
    };
    for hidden in ["", "&hidden=0", "&hidden=1"] {
        let v = json_of(&t, &format!("/__serv/api/list?path=/{hidden}")).await;
        assert_eq!(names(&v), ["empty", "sub", "visible.txt"], "{hidden}");
        let v = json_of(&t, &format!("/__serv/api/list?path=/sub/{hidden}")).await;
        assert_eq!(names(&v), ["ok.txt"], "{hidden}");
    }
}

#[tokio::test]
async fn urls_into_the_trash_are_404() {
    let t = server(|_| {}).await;
    let file = format!("/.serv-trash/{ITEM}/docs/secret.txt");
    for path in [
        "/.serv-trash".to_owned(),
        "/.serv-trash/".to_owned(),
        "/.SERV-TRASH/".to_owned(),
        file.clone(),
        format!("{file}?download"),
        format!("{file}?hash=sha256"),
        "/sub/.serv-trash/".to_owned(),
        "/sub/.serv-trash/inner.txt".to_owned(),
        format!("/__serv/api/list?path=/.serv-trash/{ITEM}/"),
    ] {
        assert_eq!(t.get(&path).await.status(), StatusCode::NOT_FOUND, "{path}");
    }
    let r = t.client.head(t.at(&file)).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

/// The paths a search answers with, once the first index is built.
async fn search(t: &TestServer, query: &str) -> Vec<String> {
    for _ in 0..100 {
        let v = json_of(t, &format!("/__serv/api/search?{query}")).await;
        if v["indexing"] != true {
            return v["results"]
                .as_array()
                .expect("results")
                .iter()
                .map(|hit| hit["path"].as_str().expect("path").to_owned())
                .collect();
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("index never finished building");
}

#[tokio::test]
async fn search_never_finds_trashed_entries() {
    let t = server(|_| {}).await;
    assert_eq!(search(&t, "q=visible").await, ["/visible.txt"]);
    for query in ["q=secret", "q=inner", "q=serv-trash", "q=secret+size:%3E0"] {
        for hidden in ["", "&hidden=1"] {
            let found = search(&t, &format!("{query}{hidden}")).await;
            assert!(found.is_empty(), "{query}{hidden}: {found:?}");
        }
    }
}

#[tokio::test]
async fn filter_only_search_never_finds_trashed_entries() {
    let t = server(|_| {}).await;
    for hidden in ["", "&hidden=1"] {
        let mut found = search(&t, &format!("q=size:%3E0{hidden}")).await;
        found.sort();
        assert_eq!(found, ["/sub/ok.txt", "/visible.txt"], "{hidden}");
        // A date filter matches folders too.
        let mut found = search(&t, &format!("q=newer:1d{hidden}")).await;
        found.sort();
        assert_eq!(
            found,
            ["/empty/", "/sub/", "/sub/ok.txt", "/visible.txt"],
            "{hidden}"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn search_never_finds_entries_trashed_after_the_index_was_built() {
    let t = server(|c| {
        c.trash = true;
        c.search_stale_after = Duration::from_millis(100);
    })
    .await;
    assert_eq!(search(&t, "q=visible&hidden=1").await, ["/visible.txt"]);
    let r = t
        .client
        .post(t.at("/__serv/api/fs/delete"))
        .header("X-Serv-Write", "1")
        .json(&json!({"path": "/visible.txt", "trash": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let trashed = snapshot(&t.path(".serv-trash"));
    assert!(
        trashed.keys().any(|p| p.ends_with("/visible.txt")),
        "{trashed:?}"
    );

    // Until the rebuild the old index may still name the old path, but never the trash.
    for query in ["q=visible", "q=size:%3E0", "q=newer:1d"] {
        let query = format!("{query}&hidden=1");
        let mut rebuilt = false;
        for _ in 0..100 {
            let found = search(&t, &query).await;
            assert!(
                found.iter().all(|p| !p.contains("serv-trash")),
                "{query}: {found:?}"
            );
            if found.iter().all(|p| !p.contains("visible")) {
                rebuilt = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(rebuilt, "{query}: the index was never rebuilt");
    }
}

/// Writes a second of audio with a JPEG as its embedded cover art.
fn audio_with_cover(out: &Path) {
    let dir = tempfile::tempdir().unwrap();
    let cover = dir.path().join("cover.jpg");
    image::RgbImage::new(300, 300).save(&cover).unwrap();
    let status = std::process::Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-f", "lavfi", "-t", "1"])
        .args(["-i", "sine=frequency=440", "-i"])
        .arg(&cover)
        .args(["-map", "0:a", "-map", "1:v", "-c:v", "copy"])
        .args(["-disposition:v", "attached_pic"])
        .arg(out)
        .status()
        .expect("run ffmpeg");
    assert!(status.success());
}

#[tokio::test]
async fn thumbnails_are_never_served_from_the_trash() {
    let t = server(|_| {}).await;
    let mut names = vec!["pic.png"];
    image::RgbImage::new(300, 300)
        .save(t.path("pic.png"))
        .unwrap();
    if which::which("ffmpeg").is_ok() {
        audio_with_cover(&t.path("song.flac"));
        names.push("song.flac");
    } else {
        eprintln!("skipping the audio cover: ffmpeg is not on PATH");
    }
    for name in names {
        let thumb = |path: &str| format!("/__serv/thumb?path={path}&size=128");
        let r = t.get(&thumb(&format!("/{name}"))).await;
        assert_eq!(r.status(), StatusCode::OK, "{name}");
        // A rename keeps the size and mtime, so only the path tells the two apart.
        let rel = format!(".serv-trash/{ITEM}/{name}");
        std::fs::rename(t.path(name), t.path(&rel)).unwrap();
        for path in [format!("/{rel}"), format!("/peek/{ITEM}/{name}")] {
            let r = t.get(&thumb(&path)).await;
            assert_eq!(r.status(), StatusCode::NOT_FOUND, "{path}");
        }
    }
}

#[tokio::test]
async fn size_does_not_count_the_trash() {
    let t = server(|_| {}).await;
    let v = json_of(&t, "/__serv/api/size?path=/").await;
    // visible.txt (4) + sub/ok.txt (2).
    assert_eq!(v["bytes"], 6, "{v}");
    assert_eq!(v["files"], 2, "{v}");
}

#[tokio::test]
async fn folder_downloads_leave_the_trash_out() {
    let t = server(|_| {}).await;
    for format in ["zip", "tar"] {
        let res = t
            .get(&format!("/__serv/download?path=/&format={format}"))
            .await;
        assert_eq!(res.status(), StatusCode::OK, "{format}");
        let bytes = res.bytes().await.unwrap().to_vec();
        let names: Vec<String> = if format == "zip" {
            let zip = zip::ZipArchive::new(Cursor::new(bytes)).expect("readable zip");
            zip.file_names().map(|n| n.unwrap().into_owned()).collect()
        } else {
            let mut tar = tar::Archive::new(Cursor::new(bytes));
            tar.entries()
                .expect("readable tar")
                .map(|e| {
                    let mut e = e.expect("tar entry");
                    let name = e.path().expect("path").display().to_string();
                    e.read_to_end(&mut Vec::new()).expect("entry bytes");
                    name
                })
                .collect()
        };
        assert!(
            names.iter().any(|n| n.ends_with("visible.txt")),
            "{format}: {names:?}"
        );
        for gone in ["serv-trash", "secret", "inner", "peek"] {
            assert!(
                names.iter().all(|n| !n.contains(gone)),
                "{format}: {names:?}"
            );
        }
    }
}

#[tokio::test]
async fn webdav_hides_the_trash() {
    let t = dav_server().await;
    for dir in ["/dav/", "/dav/sub/"] {
        let res = t
            .client
            .request(method("PROPFIND"), t.at(dir))
            .basic_auth("alice", Some("pw1"))
            .header("Depth", "1")
            .send()
            .await
            .unwrap();
        assert_eq!(res.status().as_u16(), 207, "{dir}");
        let body = res.text().await.unwrap();
        assert!(
            !body.contains("serv-trash") && !body.contains("peek"),
            "{body}"
        );
    }
    for path in [
        "/dav/.serv-trash/".to_owned(),
        format!("/dav/.serv-trash/{ITEM}/docs/secret.txt"),
        "/dav/sub/.serv-trash/inner.txt".to_owned(),
    ] {
        let res = t
            .client
            .get(t.at(&path))
            .basic_auth("alice", Some("pw1"))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "{path}");
    }
}

#[tokio::test]
async fn webdav_cannot_create_in_or_as_the_trash() {
    let t = dav_server().await;
    let before = snapshot(t.root_path());
    let send = async |verb: &str, path: &str, destination: Option<&str>| {
        let mut req = t
            .client
            .request(method(verb), t.at(path))
            .basic_auth("alice", Some("pw1"));
        if let Some(to) = destination {
            req = req.header("Destination", t.at(to));
        }
        if verb == "PUT" {
            req = req.body("x");
        }
        let status = req.send().await.expect("request").status();
        assert_turned_down(status, &format!("{verb} {path} {destination:?}"));
    };
    let item = format!("/dav/.serv-trash/{ITEM}");
    send("PUT", "/dav/.serv-trash/x", None).await;
    send("PUT", &format!("{item}/docs/secret.txt"), None).await;
    send("PUT", "/dav/empty/.serv-trash", None).await;
    send("MKCOL", "/dav/.serv-trash", None).await;
    send("MKCOL", "/dav/sub/.serv-trash", None).await;
    send("MKCOL", "/dav/empty/.SERV-TRASH", None).await;
    send("MKCOL", "/dav/.serv-trash/new", None).await;
    for verb in ["MOVE", "COPY"] {
        for to in [
            "/dav/.serv-trash",
            "/dav/empty/.serv-trash",
            "/dav/.serv-trash/x",
        ] {
            send(verb, "/dav/visible.txt", Some(to)).await;
        }
    }
    assert_eq!(snapshot(t.root_path()), before);
}

#[tokio::test]
async fn the_api_cannot_write_to_the_trash() {
    let t = server(|_| {}).await;
    let before = snapshot(t.root_path());
    let send = async |method: Method, path: &str, body: Option<Value>| {
        let mut req = t
            .client
            .request(method, t.at(path))
            .header("X-Serv-Write", "1");
        req = match &body {
            Some(json) => req.json(json),
            None => req
                .header("Content-Type", "text/plain;charset=utf-8")
                .body("x"),
        };
        let status = req.send().await.expect("request").status();
        assert_turned_down(status, &format!("{path} {body:?}"));
    };
    for query in [
        "path=/&name=.serv-trash".to_owned(),
        "path=/&name=.serv-trash/x".to_owned(),
        "path=/empty&name=.SERV-TRASH".to_owned(),
        "path=/.serv-trash&name=x".to_owned(),
    ] {
        send(Method::PUT, &format!("/__serv/api/fs/upload?{query}"), None).await;
    }
    for query in [
        "path=/.serv-trash&name=x.txt".to_owned(),
        format!("path=/.serv-trash/{ITEM}/docs&name=secret.txt&onConflict=overwrite"),
    ] {
        send(Method::PUT, &format!("/__serv/api/fs/edit?{query}"), None).await;
    }
    for (op, body) in [
        ("mkdir", json!({"path": "/", "name": ".serv-trash"})),
        ("mkdir", json!({"path": "/empty", "name": ".serv-trash"})),
        (
            "rename",
            json!({"path": "/visible.txt", "newName": ".serv-trash"}),
        ),
        (
            "move",
            json!({"path": "/visible.txt", "dest": "/.serv-trash/"}),
        ),
        ("move", json!({"path": "/.serv-trash", "dest": "/empty/"})),
        ("delete", json!({"path": "/.serv-trash", "recursive": true})),
        (
            "delete",
            json!({"path": format!("/.serv-trash/{ITEM}/docs/secret.txt")}),
        ),
    ] {
        send(Method::POST, &format!("/__serv/api/fs/{op}"), Some(body)).await;
    }
    assert_eq!(snapshot(t.root_path()), before);
}

#[tokio::test]
async fn recursive_delete_of_a_folder_holding_a_trash_is_409() {
    let t = server(|_| {}).await;
    let before = snapshot(t.root_path());
    let r = t
        .client
        .post(t.at("/__serv/api/fs/delete"))
        .header("X-Serv-Write", "1")
        .json(&json!({"path": "/sub/", "recursive": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(snapshot(t.root_path()), before);
}

#[cfg(unix)]
#[tokio::test]
async fn a_symlink_into_the_trash_is_hidden() {
    let t = server(|_| {}).await;
    let v = json_of(&t, "/__serv/api/list?path=/&hidden=1").await;
    assert!(!v.to_string().contains("peek"), "{v}");
    for path in [
        "/peek".to_owned(),
        "/peek/".to_owned(),
        format!("/peek/{ITEM}/docs/secret.txt"),
    ] {
        assert_eq!(t.get(&path).await.status(), StatusCode::NOT_FOUND, "{path}");
    }
}
