//! Folder downloads over several roots.

mod multi_root_common;

use std::collections::BTreeMap;
use std::path::Path;

use multi_root_common::{RootsServer, spawn_roots, unpack};
use reqwest::header::CONTENT_DISPOSITION;
use reqwest::{Response, StatusCode};

const FORMATS: [&str; 3] = ["zip", "tar", "tar.gz"];

fn write(base: &Path, rel: &str, bytes: &str) {
    let path = base.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

async fn download(server: &RootsServer, query: &str) -> Response {
    server.get(&format!("/__serv/download?{query}")).await
}

/// The attachment's file name and what it holds.
async fn archive(server: &RootsServer, format: &str, query: &str) -> (String, Vec<String>) {
    let response = download(server, &format!("{query}&format={format}")).await;
    assert_eq!(response.status(), StatusCode::OK, "{format} {query}");
    let disposition = response.headers()[CONTENT_DISPOSITION].to_str().unwrap();
    let name = disposition
        .split('"')
        .nth(1)
        .expect("a file name")
        .to_owned();
    let entries = unpack(format, &response.bytes().await.expect("body"));
    (name, entries.into_keys().collect())
}

async fn three() -> RootsServer {
    spawn_roots(&["A", "B", "C"], |base, _| {
        write(base, "A/a.txt", "alpha");
        write(base, "A/sub/deep.txt", "deep");
        write(base, "B/b.txt", "beta");
        write(base, "beside.txt", "not served");
    })
    .await
}

#[tokio::test]
async fn downloading_the_top_holds_a_folder_per_root() {
    let server = three().await;
    for format in FORMATS {
        let response = download(&server, &format!("path=/&format={format}")).await;
        assert_eq!(response.status(), StatusCode::OK, "{format}");
        let entries = unpack(format, &response.bytes().await.unwrap());
        let want: BTreeMap<String, Vec<u8>> = [
            ("A/", ""),
            ("A/a.txt", "alpha"),
            ("A/sub/", ""),
            ("A/sub/deep.txt", "deep"),
            ("B/", ""),
            ("B/b.txt", "beta"),
            ("C/", ""),
        ]
        .into_iter()
        .map(|(name, bytes)| (name.to_owned(), bytes.as_bytes().to_vec()))
        .collect();
        assert_eq!(entries, want, "{format}");
    }
}

#[tokio::test]
async fn name_picks_roots_at_the_top() {
    let server = three().await;
    for format in FORMATS {
        let (_, entries) = archive(&server, format, "path=/&name=B&name=C&name=nope").await;
        assert_eq!(entries, ["B/", "B/b.txt", "C/"], "{format}");
    }
    // A name is matched exactly, and picks a root only, never something inside one.
    for name in ["b", "a.txt"] {
        let (_, entries) = archive(&server, "zip", &format!("path=/&name={name}")).await;
        assert!(entries.is_empty(), "{name}: {entries:?}");
    }
    let url = format!("{}/__serv/download", server.url);
    let request = server
        .client
        .post(url)
        .header("content-type", "application/x-www-form-urlencoded");
    let response = request.body("path=%2F&name=B").send().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let entries = unpack("zip", &response.bytes().await.unwrap());
    assert_eq!(entries.into_keys().collect::<Vec<_>>(), ["B/", "B/b.txt"]);
}

#[tokio::test]
async fn downloading_one_root_is_unchanged_in_shape() {
    let server = three().await;
    let (name, entries) = archive(&server, "zip", "path=/A/").await;
    assert_eq!(name, "A.zip");
    assert_eq!(entries, ["a.txt", "sub/", "sub/deep.txt"]);
    let (name, entries) = archive(&server, "tar", "path=/A/").await;
    assert_eq!(name, "A.tar");
    assert_eq!(entries, ["A/", "A/a.txt", "A/sub/", "A/sub/deep.txt"]);
    let (name, entries) = archive(&server, "tar.gz", "path=/A/sub/&name=deep.txt").await;
    assert_eq!(name, "sub.tar.gz");
    assert_eq!(entries, ["sub/", "sub/deep.txt"]);
    let response = download(&server, "path=/A/a.txt").await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let response = download(&server, "path=/D/").await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_top_archive_is_named_serv() {
    let server = three().await;
    for format in FORMATS {
        let (name, _) = archive(&server, format, "path=/").await;
        assert_eq!(name, format!("serv.{format}"));
    }
}

#[tokio::test]
async fn a_root_over_the_entry_bound_is_refused_before_the_stream() {
    let server = spawn_roots(&["A", "B"], |base, c| {
        c.conn_limits.max_dir_children = 2;
        for i in 0..3 {
            write(base, &format!("B/{i}"), "");
        }
    })
    .await;
    let status = async |query: &str| download(&server, query).await.status();
    assert_eq!(status("path=/").await, StatusCode::INSUFFICIENT_STORAGE);
    assert_eq!(
        status("path=/&name=B").await,
        StatusCode::INSUFFICIENT_STORAGE
    );
    // Only the roots in the archive are counted.
    assert_eq!(status("path=/&name=A").await, StatusCode::OK);
}

#[tokio::test]
async fn no_listings_refuses_the_top_download() {
    let server = spawn_roots(&["A", "B"], |_, c| c.show_dir = false).await;
    let response = download(&server, "path=/").await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}
