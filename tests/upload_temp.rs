//! Upload temp files (`.serv-upload-*.part`) are reserved: never listed, searched, counted,
//! archived or served, and no write can create that name.

mod common;

use std::io::Cursor;
use std::time::Duration;

use common::{TestServer, spawn};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

const PART: &str = ".serv-upload-abc.part";

/// A server with `--write`, a visible file, and a part file in `/` and in `/sub/`.
async fn server(f: impl FnOnce(&mut serv::config::Config)) -> TestServer {
    let t = spawn(|c| {
        c.write = true;
        f(c);
    })
    .await;
    t.write("visible.txt", b"seen");
    t.write(PART, b"secret partial");
    t.write(&format!("sub/{PART}"), b"secret partial");
    t.write("sub/ok.txt", b"ok");
    t
}

fn names(body: &Value) -> Vec<String> {
    body["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .map(|e| e["name"].as_str().expect("name").to_owned())
        .collect()
}

fn req(t: &TestServer, method: Method, path: &str) -> reqwest::RequestBuilder {
    t.client
        .request(method, t.at(path))
        .header("X-Serv-Write", "1")
}

#[tokio::test]
async fn listing_never_shows_a_part_file_even_with_hidden() {
    let t = server(|_| {}).await;
    for q in ["", "?hidden=0", "?hidden=1"] {
        let v: Value = t
            .get(&format!("/__serv/api/list{q}"))
            .await
            .json()
            .await
            .unwrap();
        assert_eq!(names(&v), ["sub", "visible.txt"], "list{q}");
        let v: Value = t
            .get(&format!(
                "/__serv/api/list{}path=/sub/",
                if q.is_empty() { "?" } else { "?path=/sub/&" }
            ))
            .await
            .json()
            .await
            .unwrap();
        assert_eq!(names(&v), ["ok.txt"]);
    }
}

#[tokio::test]
async fn the_url_of_a_part_file_is_404() {
    let t = server(|_| {}).await;
    for path in [
        format!("/{PART}"),
        format!("/sub/{PART}"),
        format!("/{PART}?raw"),
    ] {
        assert_eq!(t.get(&path).await.status(), StatusCode::NOT_FOUND, "{path}");
    }
}

#[tokio::test]
async fn search_never_finds_a_part_file() {
    let t = server(|_| {}).await;
    for _ in 0..100 {
        let v: Value = t
            .get("/__serv/api/search?q=serv-upload")
            .await
            .json()
            .await
            .unwrap();
        if v["indexing"] != true {
            assert!(v["results"].as_array().unwrap().is_empty(), "{v}");
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("index never finished building");
}

#[tokio::test]
async fn size_does_not_count_a_part_file() {
    let t = server(|_| {}).await;
    let v: Value = t.get("/__serv/api/size?path=/").await.json().await.unwrap();
    // visible.txt (4) + sub/ok.txt (2); the two 14-byte part files are not counted.
    assert_eq!(v["bytes"], 6, "{v}");
    assert_eq!(v["files"], 2, "{v}");
}

#[tokio::test]
async fn a_zip_download_leaves_the_part_file_out() {
    let t = server(|_| {}).await;
    let bytes = t
        .get("/__serv/download?path=/&format=zip")
        .await
        .bytes()
        .await
        .unwrap();
    let zip = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).expect("readable zip");
    let names: Vec<String> = zip.file_names().map(|n| n.unwrap().into_owned()).collect();
    assert!(
        names.iter().any(|n| n.ends_with("visible.txt")),
        "{names:?}"
    );
    assert!(
        names.iter().all(|n| !n.contains("serv-upload")),
        "{names:?}"
    );
}

#[tokio::test]
async fn webdav_propfind_leaves_the_part_file_out() {
    let t = server(|c| c.webdav = true).await;
    let res = t
        .client
        .request(Method::from_bytes(b"PROPFIND").unwrap(), t.at("/dav/"))
        .header("Depth", "infinity")
        .send()
        .await
        .unwrap();
    // Depth: infinity may be refused; ask for one level of each folder instead.
    let mut bodies = Vec::new();
    if res.status().as_u16() == 207 {
        bodies.push(res.text().await.unwrap());
    }
    for dir in ["/dav/", "/dav/sub/"] {
        let res = t
            .client
            .request(Method::from_bytes(b"PROPFIND").unwrap(), t.at(dir))
            .header("Depth", "1")
            .send()
            .await
            .unwrap();
        assert_eq!(res.status().as_u16(), 207, "{dir}");
        bodies.push(res.text().await.unwrap());
    }
    assert!(bodies.iter().any(|b| b.contains("visible.txt")));
    assert!(
        bodies.iter().all(|b| !b.contains("serv-upload")),
        "{bodies:?}"
    );
    let res = t
        .client
        .request(
            Method::from_bytes(b"PROPFIND").unwrap(),
            t.at(&format!("/dav/{PART}")),
        )
        .header("Depth", "0")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn upload_mkdir_and_rename_to_a_part_name_are_403() {
    let t = server(|_| {}).await;

    let r = req(
        &t,
        Method::PUT,
        &format!("/__serv/api/fs/upload?path=/&name={PART}.part"),
    )
    .body("x")
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = req(
        &t,
        Method::PUT,
        &format!("/__serv/api/fs/upload?path=/&name={PART}"),
    )
    .body("x")
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    // In a nested segment, too.
    let r = req(
        &t,
        Method::PUT,
        "/__serv/api/fs/upload?path=/&name=.serv-upload-d.part/x.txt",
    )
    .body("x")
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);

    let r = req(&t, Method::POST, "/__serv/api/fs/mkdir")
        .json(&json!({"path": "/", "name": ".serv-upload-dir.part"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert!(!t.path(".serv-upload-dir.part").exists());

    let r = req(&t, Method::POST, "/__serv/api/fs/rename")
        .json(&json!({"path": "/visible.txt", "newName": ".serv-upload-new.part"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert!(t.path("visible.txt").exists());
    assert!(!t.path(".serv-upload-new.part").exists());
}

#[test]
fn a_single_file_root_with_a_part_name_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(PART);
    std::fs::write(&file, b"x").unwrap();
    let err = serv::config::Config::for_root(&file)
        .validate()
        .unwrap_err();
    let msg = format!("{err:#}");
    assert!(msg.contains("reserves"), "{msg}");
}
