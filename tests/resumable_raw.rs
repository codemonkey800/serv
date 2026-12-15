//! Resumable uploads on the raw door: `PATCH /<path>` and `HEAD /<path>?upload`. Like a raw `PUT`
//! it needs a login, so every server here has one user.

mod common;

use common::{TestServer, spawn};
use reqwest::{Method, StatusCode};
use serde_json::Value;

const USER: &str = "me";
const PASS: &str = "pw-me";

/// One user and `--write`, then whatever `f` changes.
async fn server(f: impl FnOnce(&mut serv::config::Config)) -> TestServer {
    spawn(|c| {
        c.auth = vec![format!("{USER}:{PASS}")];
        c.write = true;
        f(c);
    })
    .await
}

/// `len` bytes that are easy to tell apart when they land in the wrong place.
fn data(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 7 % 251) as u8).collect()
}

fn patch(
    t: &TestServer,
    path: &str,
    offset: usize,
    length: usize,
    body: Vec<u8>,
) -> reqwest::RequestBuilder {
    t.client
        .request(Method::PATCH, t.at(path))
        .basic_auth(USER, Some(PASS))
        .header("Upload-Offset", offset.to_string())
        .header("Upload-Length", length.to_string())
        .body(body)
}

async fn head(t: &TestServer, path: &str) -> reqwest::Response {
    t.client
        .head(t.at(path))
        .basic_auth(USER, Some(PASS))
        .send()
        .await
        .expect("HEAD")
}

fn offset_of(r: &reqwest::Response) -> u64 {
    r.headers()
        .get("upload-offset")
        .unwrap_or_else(|| panic!("no Upload-Offset in {:?}", r.headers()))
        .to_str()
        .unwrap()
        .parse()
        .unwrap()
}

fn header(r: &reqwest::Response, name: &str) -> String {
    r.headers()
        .get(name)
        .unwrap_or_else(|| panic!("no {name} header"))
        .to_str()
        .unwrap()
        .to_string()
}

/// Every file under `dir` whose name looks like an upload part file.
fn part_files(dir: &std::path::Path) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in rd.flatten() {
        let p = e.path();
        if e.file_name().to_string_lossy().contains(".serv-upload-") {
            out.push(p.display().to_string());
        }
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            out.extend(part_files(&p));
        }
    }
    out
}

#[tokio::test]
async fn a_whole_file_in_one_patch_is_201_with_location() {
    let t = server(|_| {}).await;
    let body = data(3000);
    let r = patch(&t, "/big.bin", 0, 3000, body.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    assert_eq!(header(&r, "location"), "/big.bin");
    assert_eq!(offset_of(&r), 3000);
    assert!(r.headers().get("etag").is_some());
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["name"], "big.bin");
    assert_eq!(v["size"], 3000);
    assert_eq!(std::fs::read(t.path("big.bin")).unwrap(), body);
    assert!(part_files(t.root_path()).is_empty());
}

#[tokio::test]
async fn a_replaced_file_is_204_with_an_etag() {
    let t = server(|_| {}).await;
    t.write("a.txt", b"old");
    let r = patch(&t, "/a.txt", 0, 3, b"new".to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(offset_of(&r), 3);
    assert!(r.headers().get("etag").is_some());
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"new");
}

#[tokio::test]
async fn resume_end_to_end_with_head_and_a_wrong_offset() {
    let t = server(|_| {}).await;
    let body = data(2000);

    // Nothing yet.
    let r = head(&t, "/sub/f.bin?upload").await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(offset_of(&r), 0);

    // The first part: stored, not complete.
    let r = patch(&t, "/sub/f.bin", 0, 2000, body[..700].to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(offset_of(&r), 700);
    assert!(r.headers().get("etag").is_none());
    assert!(!t.path("sub/f.bin").exists());

    let r = head(&t, "/sub/f.bin?upload").await;
    assert_eq!(offset_of(&r), 700);

    // A stale offset learns the truth and stores nothing.
    let r = patch(&t, "/sub/f.bin", 100, 2000, body[100..].to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(offset_of(&r), 700);
    assert_eq!(offset_of(&head(&t, "/sub/f.bin?upload").await), 700);

    // The rest finishes it.
    let r = patch(&t, "/sub/f.bin", 700, 2000, body[700..].to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    assert_eq!(offset_of(&r), 2000);
    assert_eq!(header(&r, "location"), "/sub/f.bin");
    assert_eq!(std::fs::read(t.path("sub/f.bin")).unwrap(), body);
    assert!(part_files(t.root_path()).is_empty());
}

#[tokio::test]
async fn on_conflict_defaults_to_overwrite_and_takes_fail_and_rename() {
    let t = server(|_| {}).await;
    t.write("a.txt", b"mine");
    let r = patch(&t, "/a.txt?onConflict=fail", 0, 1, b"x".to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert!(r.headers().get("upload-offset").is_none());
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"mine");

    let r = patch(&t, "/a.txt?onConflict=rename", 0, 1, b"x".to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"mine");
    assert_eq!(std::fs::read(t.path("a (1).txt")).unwrap(), b"x");

    let r = patch(&t, "/a.txt?onConflict=bogus", 0, 1, b"x".to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn head_upload_is_the_bare_key_only() {
    let t = server(|_| {}).await;
    t.write("a.txt", b"hello");
    let r = patch(&t, "/a.txt", 0, 10, b"12345".to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(offset_of(&r), 5);

    assert_eq!(offset_of(&head(&t, "/a.txt?upload").await), 5);
    // `?upload=1` is an ordinary query string: the file's own HEAD.
    let r = head(&t, "/a.txt?upload=1").await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(header(&r, "content-length"), "5");
    assert!(r.headers().get("upload-offset").is_none());
    // So is a plain HEAD.
    let r = head(&t, "/a.txt").await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(r.headers().get("upload-offset").is_none());
}

#[tokio::test]
async fn a_server_without_a_login_leaves_head_as_the_files() {
    let t = spawn(|c| c.write = true).await;
    t.write("a.txt", b"hello");
    let r = t.client.head(t.at("/a.txt?upload")).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert!(r.headers().get("upload-offset").is_none());
    let r = t
        .client
        .request(Method::PATCH, t.at("/a.txt"))
        .header("Upload-Offset", "0")
        .header("Upload-Length", "1")
        .body("x")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(header(&r, "allow"), "GET, HEAD");
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"hello");
}

#[tokio::test]
async fn an_anonymous_patch_or_head_is_401() {
    let t = server(|c| c.anonymous = true).await;
    for token in [None, Some("0123456789"), Some("aBcDeF0123456789AbCdEf01")] {
        let request = |method, path| {
            let r = t.client.request(method, t.at(path));
            match token {
                Some(token) => r.header("Upload-Token", token),
                None => r,
            }
        };
        let r = request(Method::PATCH, "/a.txt")
            .header("Upload-Offset", "0")
            .header("Upload-Length", "1")
            .body("x")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED, "PATCH with {token:?}");
        let r = request(Method::HEAD, "/a.txt?upload").send().await.unwrap();
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED, "HEAD with {token:?}");
    }
    assert!(!t.path("a.txt").exists());
    assert!(part_files(t.root_path()).is_empty());
}

#[tokio::test]
async fn bad_headers_and_reserved_names_are_refused() {
    let t = server(|_| {}).await;
    let r = t
        .client
        .request(Method::PATCH, t.at("/a.txt"))
        .basic_auth(USER, Some(PASS))
        .body("x")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let r = patch(&t, "/.serv-upload-00.part", 0, 1, b"x".to_vec())
        .send()
        .await
        .unwrap();
    assert!(r.status().is_client_error(), "{}", r.status());
    assert!(part_files(t.root_path()).is_empty());
}

#[tokio::test]
async fn a_token_keeps_two_uploads_of_one_name_apart() {
    let t = server(|_| {}).await;
    let one = |tok: &'static str, body: &'static [u8]| {
        patch(&t, "/a.txt", 0, 6, body.to_vec()).header("Upload-Token", tok)
    };
    assert_eq!(offset_of(&one("t1", b"abc").send().await.unwrap()), 3);
    assert_eq!(offset_of(&one("t2", b"xy").send().await.unwrap()), 2);
    let h = |tok: &'static str| {
        t.client
            .head(t.at("/a.txt?upload"))
            .basic_auth(USER, Some(PASS))
            .header("Upload-Token", tok)
            .send()
    };
    assert_eq!(offset_of(&h("t1").await.unwrap()), 3);
    assert_eq!(offset_of(&h("t2").await.unwrap()), 2);
}

#[tokio::test]
async fn a_path_prefix_is_in_the_location() {
    let t = server(|c| c.path_prefix = serv::prefix::PathPrefix::parse("/files").unwrap()).await;
    let r = patch(&t, "/files/d/a b.txt", 0, 2, b"hi".to_vec())
        .header("Upload-Token", "tok")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    assert_eq!(header(&r, "location"), "/files/d/a%20b.txt");
    assert_eq!(std::fs::read(t.path("d/a b.txt")).unwrap(), b"hi");
    // A finished upload with a token is remembered for a while (a lost final answer).
    let r = t
        .client
        .head(t.at("/files/d/a%20b.txt?upload"))
        .basic_auth(USER, Some(PASS))
        .header("Upload-Token", "tok")
        .send()
        .await
        .unwrap();
    assert_eq!(offset_of(&r), 2);
}

#[tokio::test]
async fn patch_under_dav_stays_405() {
    let t = server(|c| c.webdav = true).await;
    let r = t
        .client
        .request(Method::PATCH, t.at("/dav/a.txt"))
        .basic_auth(USER, Some(PASS))
        .header("Upload-Offset", "0")
        .header("Upload-Length", "1")
        .body("x")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert!(!t.path("a.txt").exists());
    assert!(part_files(t.root_path()).is_empty());
}

#[tokio::test]
async fn cors_never_approves_a_patch_preflight() {
    let t = server(|c| c.cors = Some(vec![])).await;
    let r = t
        .client
        .request(Method::OPTIONS, t.at("/a.txt"))
        .header("Origin", "http://evil.example")
        .header("Access-Control-Request-Method", "PATCH")
        .send()
        .await
        .unwrap();
    assert!(r.headers().get("access-control-allow-origin").is_none());
    assert!(r.headers().get("access-control-allow-methods").is_none());
}

#[tokio::test]
async fn cors_leaves_the_raw_upload_head_alone_but_not_the_files_own() {
    let t = server(|c| c.cors = Some(vec![])).await;
    t.write("a.txt", b"hello");
    let with_origin = |path: &str| {
        t.client
            .head(t.at(path))
            .basic_auth(USER, Some(PASS))
            .header("Origin", t.url.as_str())
            .send()
    };
    let r = with_origin("/a.txt?upload").await.unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert!(
        r.headers().get("access-control-allow-origin").is_none(),
        "{:?}",
        r.headers()
    );
    // The file's own HEAD is a read, and CORS applies to it.
    let r = with_origin("/a.txt").await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert!(r.headers().get("access-control-allow-origin").is_some());
}
