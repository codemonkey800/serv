//! Resumable uploads on the API door: `PATCH`, `HEAD` and `DELETE` on `/__serv/api/fs/upload`.
//! The partial is a hidden `.serv-upload-*.part` file next to the target that grows until the
//! file is complete.

mod common;

use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD};
use common::{TestServer, spawn};
use reqwest::header::{AUTHORIZATION, HeaderMap};
use reqwest::{Method, StatusCode};
use serde_json::Value;

const CREDENTIALS: &str = "me:pw-me";

fn auth_value() -> String {
    format!("Basic {}", STANDARD.encode(CREDENTIALS))
}

/// A signed-in test client so the ordinary resumable tests can still exercise tokenless uploads.
async fn server(f: impl FnOnce(&mut serv::config::Config)) -> TestServer {
    let mut t = spawn(|c| {
        f(c);
        c.auth.push(CREDENTIALS.into());
    })
    .await;
    let mut headers = HeaderMap::new();
    let mut auth = auth_value()
        .parse::<reqwest::header::HeaderValue>()
        .unwrap();
    auth.set_sensitive(true);
    headers.insert(AUTHORIZATION, auth);
    t.client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .default_headers(headers)
        .build()
        .unwrap();
    t
}

async fn writable() -> TestServer {
    server(|c| c.write = true).await
}

/// `len` bytes that are easy to tell apart when they land in the wrong place.
fn data(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 7 % 251) as u8).collect()
}

fn route(query: &str) -> String {
    format!("/__serv/api/fs/upload?{query}")
}

/// A request with the `X-Serv-Write: 1` header.
fn req(t: &TestServer, method: Method, query: &str) -> reqwest::RequestBuilder {
    t.client
        .request(method, t.at(&route(query)))
        .header("X-Serv-Write", "1")
}

/// `PATCH` of `body` at `offset` of a file of `length` bytes.
fn patch(
    t: &TestServer,
    query: &str,
    offset: usize,
    length: usize,
    body: Vec<u8>,
) -> reqwest::RequestBuilder {
    req(t, Method::PATCH, query)
        .header("Upload-Offset", offset.to_string())
        .header("Upload-Length", length.to_string())
        .body(body)
}

async fn head(t: &TestServer, query: &str) -> reqwest::Response {
    req(t, Method::HEAD, query).send().await.expect("HEAD")
}

async fn delete(t: &TestServer, query: &str) -> reqwest::Response {
    req(t, Method::DELETE, query).send().await.expect("DELETE")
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

async fn error_code(r: reqwest::Response) -> String {
    let v: Value = r.json().await.expect("error JSON");
    assert!(v["message"].is_string(), "error shape: {v}");
    v["error"].as_str().expect("error code").to_string()
}

/// The upload part files anywhere under `dir`.
fn part_files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in rd.flatten() {
        let p = e.path();
        if e.file_name().to_string_lossy().contains(".serv-upload-") {
            out.push(p.clone());
        }
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            out.extend(part_files(&p));
        }
    }
    out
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
async fn anonymous_resumable_uploads_require_a_strong_token() {
    let t = spawn(|c| c.allow_upload = true).await;
    let q = "path=/&name=drop.bin";
    let request = |method, token| {
        let r = req(&t, method, q);
        match token {
            Some(token) => r.header("Upload-Token", token),
            None => r,
        }
    };
    let chunk = |token, offset, body| {
        request(Method::PATCH, token)
            .header("Upload-Offset", offset)
            .header("Upload-Length", "6")
            .body(body)
    };
    for token in [None, Some("0123456789")] {
        let r = chunk(token, "0", "abc").send().await.unwrap();
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "PATCH with {token:?}");
        let error: Value = r.json().await.unwrap();
        assert_eq!(error["error"], "bad_request");
        assert_eq!(
            error["message"],
            "anonymous resumable uploads need an Upload-Token of at least 16 characters"
        );
        for method in [Method::HEAD, Method::DELETE] {
            let r = request(method.clone(), token).send().await.unwrap();
            assert_eq!(
                r.status(),
                StatusCode::BAD_REQUEST,
                "{method} with {token:?}"
            );
        }
    }
    assert!(part_files(t.root_path()).is_empty());

    let token = Some("aBcDeF0123456789AbCdEf01");
    let r = chunk(token, "0", "abc").send().await.unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let r = request(Method::HEAD, token).send().await.unwrap();
    assert_eq!(offset_of(&r), 3);
    let other = Some("AbCdEf9876543210aBcDeF01");
    let r = request(Method::HEAD, other).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(offset_of(&r), 0);
    let r = chunk(token, "3", "def").send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(std::fs::read(t.path("drop.bin")).unwrap(), b"abcdef");
}

#[tokio::test]
async fn an_anonymous_upload_resumes_and_is_sandboxed_when_rendered() {
    let t = spawn(|c| c.write = true).await;
    let query = "path=/&name=page.html";
    let token = "test-browser-token-for-one-file";
    let page = b"<p>hello</p>";
    let request = |offset, bytes: &[u8]| {
        patch(&t, query, offset, page.len(), bytes.to_vec()).header("Upload-Token", token)
    };
    let first = request(0, &page[..3]).send().await.unwrap();
    assert_eq!(first.status(), StatusCode::NO_CONTENT);
    // A later request can resume the anonymous upload with the saved token.
    let saved = req(&t, Method::HEAD, query)
        .header("Upload-Token", token)
        .send()
        .await
        .unwrap();
    assert_eq!(offset_of(&saved), 3);
    let completed = request(offset_of(&saved) as usize, &page[3..])
        .send()
        .await
        .unwrap();
    assert_eq!(completed.status(), StatusCode::OK);
    let render = t.get("/page.html?raw").await;
    assert_eq!(render.status(), StatusCode::OK);
    assert_eq!(render.headers()["content-security-policy"], "sandbox");
    assert_eq!(render.bytes().await.unwrap().as_ref(), page);
}

#[tokio::test]
async fn one_patch_of_the_whole_file_creates_it() {
    let t = writable().await;
    let body = data(5000);
    let r = patch(&t, "path=/&name=big.bin", 0, 5000, body.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(offset_of(&r), 5000);
    assert!(r.headers().get("etag").is_some());
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["name"], "big.bin");
    assert_eq!(v["size"], 5000);
    assert_eq!(std::fs::read(t.path("big.bin")).unwrap(), body);
    assert!(part_files(t.root_path()).is_empty());
}

#[tokio::test]
async fn two_chunks_complete_the_file_and_hide_it_until_then() {
    let t = writable().await;
    let body = data(3000);
    let q = "path=/&name=two.bin";

    let r = patch(&t, q, 0, 3000, body[..1000].to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(offset_of(&r), 1000);
    // Neither the file nor its partial shows anywhere yet.
    assert!(!t.path("two.bin").exists());
    assert_eq!(part_files(t.root_path()).len(), 1);
    let list: Value = t
        .get("/__serv/api/list?path=/&hidden=1")
        .await
        .json()
        .await
        .unwrap();
    assert!(
        list["entries"].as_array().unwrap().is_empty(),
        "listed: {list}"
    );
    let part = part_files(t.root_path()).remove(0);
    let name = part.file_name().unwrap().to_string_lossy().into_owned();
    assert_eq!(t.get(&format!("/{name}")).await.status(), 404);

    let r = patch(&t, q, 1000, 3000, body[1000..].to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(offset_of(&r), 3000);
    assert_eq!(std::fs::read(t.path("two.bin")).unwrap(), body);
    assert!(part_files(t.root_path()).is_empty());
}

#[tokio::test]
async fn a_wrong_offset_is_409_with_the_real_one_and_stores_nothing() {
    let t = writable().await;
    let body = data(2000);
    let q = "path=/&name=off.bin";
    patch(&t, q, 0, 2000, body[..500].to_vec())
        .send()
        .await
        .unwrap();

    for wrong in [0, 100, 501, 2000] {
        // At the end of the file only an empty body fits.
        let chunk = if wrong == 2000 { 0 } else { 10 };
        let r = patch(&t, q, wrong, 2000, body[..chunk].to_vec())
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::CONFLICT, "offset {wrong}");
        assert_eq!(offset_of(&r), 500, "offset {wrong}");
        assert_eq!(error_code(r).await, "conflict");
    }
    assert_eq!(offset_of(&head(&t, q).await), 500);
    let part = part_files(t.root_path()).remove(0);
    assert_eq!(std::fs::metadata(part).unwrap().len(), 500);

    let r = patch(&t, q, 500, 2000, body[500..].to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(std::fs::read(t.path("off.bin")).unwrap(), body);
}

#[tokio::test]
async fn a_dropped_connection_keeps_the_bytes_and_a_second_patch_finishes() {
    use tokio::io::AsyncWriteExt;
    let t = writable().await;
    let body = data(100_000);
    let addr = t.url.trim_start_matches("http://").to_string();
    let mut sock = tokio::net::TcpStream::connect(&addr).await.unwrap();
    let auth = auth_value();
    let head_text = format!(
        "PATCH /__serv/api/fs/upload?path=/&name=cut.bin HTTP/1.1\r\nHost: {addr}\r\n\
         Authorization: {auth}\r\nX-Serv-Write: 1\r\nUpload-Offset: 0\r\nUpload-Length: 100000\r\n\
         Content-Length: 100000\r\n\r\n"
    );
    sock.write_all(head_text.as_bytes()).await.unwrap();
    sock.write_all(&body[..40_000]).await.unwrap();
    sock.flush().await.unwrap();
    // Let the server take everything that was sent, then hang up.
    let q = "path=/&name=cut.bin";
    let mut held = 0;
    for _ in 0..100 {
        held = offset_of(&head(&t, q).await);
        if held == 40_000 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(held, 40_000);
    drop(sock);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(offset_of(&head(&t, q).await), 40_000);
    assert!(!t.path("cut.bin").exists());

    let r = patch(&t, q, 40_000, 100_000, body[40_000..].to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(std::fs::read(t.path("cut.bin")).unwrap(), body);
    assert!(part_files(t.root_path()).is_empty());
}

#[tokio::test]
async fn head_is_zero_without_a_partial_and_for_a_missing_folder() {
    let t = writable().await;
    let r = head(&t, "path=/&name=none.bin").await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(offset_of(&r), 0);
    assert_eq!(r.headers()["cache-control"], "no-store");

    let r = head(&t, "path=/nope/&name=none.bin").await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(offset_of(&r), 0);
    assert!(!t.path("nope").exists());
    assert!(part_files(t.root_path()).is_empty());
}

#[tokio::test]
async fn delete_removes_the_partial_and_is_idempotent() {
    let t = writable().await;
    t.write("keep.bin", b"real file");
    let q = "path=/&name=gone.bin";
    patch(&t, q, 0, 100, data(40)).send().await.unwrap();
    assert_eq!(part_files(t.root_path()).len(), 1);

    assert_eq!(delete(&t, q).await.status(), StatusCode::NO_CONTENT);
    assert!(part_files(t.root_path()).is_empty());
    assert_eq!(offset_of(&head(&t, q).await), 0);
    assert_eq!(delete(&t, q).await.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        delete(&t, "path=/nope/&name=x.bin").await.status(),
        StatusCode::NO_CONTENT
    );

    // A real file of the same name is not a partial.
    assert_eq!(
        delete(&t, "path=/&name=keep.bin").await.status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(std::fs::read(t.path("keep.bin")).unwrap(), b"real file");

    // A restarted upload starts at zero.
    let r = patch(&t, q, 0, 100, data(100)).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
}

#[tokio::test]
async fn on_conflict_fail_overwrite_and_rename() {
    let t = writable().await;
    t.write("f.txt", b"old");

    let r = patch(&t, "path=/&name=f.txt", 0, 3, b"new".to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert!(r.headers().get("upload-offset").is_none());
    assert_eq!(std::fs::read(t.path("f.txt")).unwrap(), b"old");
    assert!(part_files(t.root_path()).is_empty());

    let r = patch(
        &t,
        "path=/&name=f.txt&onConflict=overwrite",
        0,
        3,
        b"new".to_vec(),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(std::fs::read(t.path("f.txt")).unwrap(), b"new");

    let r = patch(
        &t,
        "path=/&name=f.txt&onConflict=rename",
        0,
        4,
        b"copy".to_vec(),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["name"], "f (1).txt");
    assert_eq!(std::fs::read(t.path("f (1).txt")).unwrap(), b"copy");
    assert_eq!(std::fs::read(t.path("f.txt")).unwrap(), b"new");
    assert!(part_files(t.root_path()).is_empty());
}

#[tokio::test]
async fn overwrite_needs_delete() {
    let t = server(|c| c.allow_upload = true).await;
    t.write("f.txt", b"old");
    let r = patch(
        &t,
        "path=/&name=f.txt&onConflict=overwrite",
        0,
        3,
        b"new".to_vec(),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(std::fs::read(t.path("f.txt")).unwrap(), b"old");
    assert!(part_files(t.root_path()).is_empty());

    let t = server(|c| {
        c.allow_upload = true;
        c.allow_delete = true;
    })
    .await;
    t.write("f.txt", b"old");
    let r = patch(
        &t,
        "path=/&name=f.txt&onConflict=overwrite",
        0,
        3,
        b"new".to_vec(),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(std::fs::read(t.path("f.txt")).unwrap(), b"new");
}

#[tokio::test]
async fn a_taken_name_is_refused_before_the_body_and_rename_completes_the_upload() {
    let t = writable().await;
    let body = data(1000);
    let q = "path=/&name=late.bin";
    let r = patch(&t, q, 0, 1000, body[..600].to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    // The name was free when the upload began, and taken since.
    t.write("late.bin", b"someone else's");

    let r = patch(&t, q, 600, 1000, body[600..].to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert!(r.headers().get("upload-offset").is_none());
    assert_eq!(
        std::fs::read(t.path("late.bin")).unwrap(),
        b"someone else's"
    );
    assert_eq!(part_files(t.root_path()).len(), 1, "the partial stays");

    // With another onConflict the same bytes complete under a new name.
    let q = "path=/&name=late.bin&onConflict=rename";
    let r = patch(&t, q, 600, 1000, body[600..].to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(std::fs::read(t.path("late (1).bin")).unwrap(), body);
    assert_eq!(
        std::fs::read(t.path("late.bin")).unwrap(),
        b"someone else's"
    );
    assert!(part_files(t.root_path()).is_empty());
}

fn tokio_stream<T: Send + 'static>(
    mut rx: tokio::sync::mpsc::Receiver<T>,
) -> impl futures_util::Stream<Item = T> + Send + 'static {
    futures_util::stream::poll_fn(move |cx| rx.poll_recv(cx))
}

/// The name is taken after the target was checked but before the last byte arrives: completion
/// fails, the whole partial stays, and an empty `PATCH` at the end completes it with another
/// `onConflict`, so the file is not sent again.
#[tokio::test]
async fn a_conflict_at_completion_keeps_the_whole_partial() {
    let t = writable().await;
    let body = data(1000);
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Vec<u8>, std::io::Error>>(4);
    let sent = req(&t, Method::PATCH, "path=/&name=race.bin")
        .header("Upload-Offset", "0")
        .header("Upload-Length", "1000")
        .body(reqwest::Body::wrap_stream(tokio_stream(rx)))
        .send();
    let sent = tokio::spawn(sent);
    tx.send(Ok(body[..700].to_vec())).await.unwrap();
    wait_until(|| {
        part_files(t.root_path())
            .first()
            .is_some_and(|p| std::fs::metadata(p).is_ok_and(|m| m.len() == 700))
    })
    .await;
    t.write("race.bin", b"someone else's");
    tx.send(Ok(body[700..].to_vec())).await.unwrap();
    drop(tx);
    let r = sent.await.unwrap().unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(
        std::fs::read(t.path("race.bin")).unwrap(),
        b"someone else's"
    );
    let held = part_files(t.root_path());
    assert_eq!(held.len(), 1);
    assert_eq!(std::fs::metadata(&held[0]).unwrap().len(), 1000);

    let q = "path=/&name=race.bin&onConflict=rename";
    let r = patch(&t, q, 1000, 1000, Vec::new()).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(offset_of(&r), 1000);
    assert_eq!(std::fs::read(t.path("race (1).bin")).unwrap(), body);
    assert!(part_files(t.root_path()).is_empty());
}

#[tokio::test]
async fn preconditions_apply_to_a_patch() {
    let t = writable().await;
    t.write("p.txt", b"old");
    let etag = t
        .get("/p.txt")
        .await
        .headers()
        .get("etag")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();

    let q = "path=/&name=p.txt&onConflict=overwrite";
    let r = patch(&t, q, 0, 3, b"new".to_vec())
        .header("If-None-Match", "*")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::PRECONDITION_FAILED);
    assert_eq!(error_code(r).await, "conflict");

    let r = patch(&t, q, 0, 3, b"new".to_vec())
        .header("If-Match", "\"nope\"")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::PRECONDITION_FAILED);
    assert_eq!(std::fs::read(t.path("p.txt")).unwrap(), b"old");
    assert!(part_files(t.root_path()).is_empty());

    let r = patch(&t, q, 0, 3, b"new".to_vec())
        .header("If-Match", etag)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(std::fs::read(t.path("p.txt")).unwrap(), b"new");

    // `If-None-Match: *` on a free name places the file.
    let r = patch(&t, "path=/&name=free.txt", 0, 2, b"hi".to_vec())
        .header("If-None-Match", "*")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
}

#[tokio::test]
async fn max_upload_is_413_before_the_body() {
    let t = server(|c| {
        c.write = true;
        c.max_upload = Some("1K".into());
    })
    .await;
    let r = patch(&t, "path=/&name=big.bin", 0, 2000, data(10))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(error_code(r).await, "too_large");
    assert!(part_files(t.root_path()).is_empty());

    // The cap is on the whole file, not on one chunk.
    let body = data(1000);
    let q = "path=/&name=ok.bin";
    patch(&t, q, 0, 1000, body[..500].to_vec())
        .send()
        .await
        .unwrap();
    let r = patch(&t, q, 500, 1000, body[500..].to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_body_past_upload_length_is_400_and_never_written() {
    let t = writable().await;
    let q = "path=/&name=long.bin";
    // Declared: refused before the body.
    let r = patch(&t, q, 0, 100, data(200)).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert!(part_files(t.root_path()).is_empty());

    // Undeclared (chunked): refused when the extra bytes arrive.
    let chunks = vec![Ok::<_, std::io::Error>(data(60)), Ok(data(60))];
    let r = req(&t, Method::PATCH, q)
        .header("Upload-Offset", "0")
        .header("Upload-Length", "100")
        .body(reqwest::Body::wrap_stream(futures_util::stream::iter(
            chunks,
        )))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let held = offset_of(&head(&t, q).await);
    assert!(held <= 100, "held {held}");
    assert!(!t.path("long.bin").exists());
    for p in part_files(t.root_path()) {
        assert!(std::fs::metadata(p).unwrap().len() <= 100);
    }
}

#[tokio::test]
async fn bad_headers_are_400() {
    let t = writable().await;
    let q = "path=/&name=h.bin";
    let bare = || req(&t, Method::PATCH, q).body("abc");
    for (what, r) in [
        ("no headers", bare().send().await.unwrap()),
        (
            "no length",
            bare().header("Upload-Offset", "0").send().await.unwrap(),
        ),
        (
            "no offset",
            bare().header("Upload-Length", "3").send().await.unwrap(),
        ),
        (
            "not a number",
            bare()
                .header("Upload-Offset", "zero")
                .header("Upload-Length", "3")
                .send()
                .await
                .unwrap(),
        ),
        (
            "signed",
            bare()
                .header("Upload-Offset", "+0")
                .header("Upload-Length", "3")
                .send()
                .await
                .unwrap(),
        ),
        (
            "offset past length",
            bare()
                .header("Upload-Offset", "4")
                .header("Upload-Length", "3")
                .send()
                .await
                .unwrap(),
        ),
        (
            "content range",
            bare()
                .header("Upload-Offset", "0")
                .header("Upload-Length", "3")
                .header("Content-Range", "bytes 0-2/3")
                .send()
                .await
                .unwrap(),
        ),
        (
            "bad token",
            bare()
                .header("Upload-Offset", "0")
                .header("Upload-Length", "3")
                .header("Upload-Token", "a/b")
                .send()
                .await
                .unwrap(),
        ),
        (
            "long token",
            bare()
                .header("Upload-Offset", "0")
                .header("Upload-Length", "3")
                .header("Upload-Token", "a".repeat(65))
                .send()
                .await
                .unwrap(),
        ),
    ] {
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{what}");
        assert_eq!(error_code(r).await, "bad_request", "{what}");
    }
    assert!(part_files(t.root_path()).is_empty());
    let r = req(&t, Method::HEAD, q)
        .header("Upload-Token", "a/b")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let r = req(&t, Method::DELETE, q)
        .header("Upload-Token", "a/b")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn new_folders_need_mkdir() {
    let t = server(|c| c.allow_upload = true).await;
    let r = patch(&t, "path=/&name=a/b/c.txt", 0, 1, b"x".to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert!(!t.path("a").exists());
    assert!(part_files(t.root_path()).is_empty());

    let t = writable().await;
    let r = patch(&t, "path=/&name=a/b/c.txt", 0, 1, b"x".to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert!(t.path("a/b/c.txt").is_file());
}

#[cfg(unix)]
#[tokio::test]
async fn upload_mode_applies_to_the_finished_file() {
    use std::os::unix::fs::PermissionsExt;
    let mode = serv::write::UploadMode::parse("600").unwrap();
    let t = server(move |c| {
        c.write = true;
        c.upload_mode = Some(mode);
    })
    .await;
    let body = data(300);
    let q = "path=/&name=m.bin";
    patch(&t, q, 0, 300, body[..100].to_vec())
        .send()
        .await
        .unwrap();
    let part = part_files(t.root_path()).remove(0);
    let m = std::fs::metadata(&part).unwrap().permissions().mode() & 0o777;
    assert_eq!(m, 0o600, "the partial is private");
    let r = patch(&t, q, 100, 300, body[100..].to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let m = std::fs::metadata(t.path("m.bin"))
        .unwrap()
        .permissions()
        .mode()
        & 0o7777;
    assert_eq!(m, 0o600);
    assert_eq!(std::fs::read(t.path("m.bin")).unwrap(), body);
}

#[tokio::test]
async fn tokens_keep_two_uploads_of_one_name_apart() {
    let t = writable().await;
    let a = data(400);
    let b: Vec<u8> = data(400).into_iter().map(|x| x ^ 0xff).collect();
    let (qa, qb) = ("path=/&name=same.bin", "path=/&name=same.bin");
    let tok = |r: reqwest::RequestBuilder, v: &str| r.header("Upload-Token", v.to_string());

    tok(patch(&t, qa, 0, 400, a[..100].to_vec()), "one")
        .send()
        .await
        .unwrap();
    tok(patch(&t, qb, 0, 400, b[..250].to_vec()), "two")
        .send()
        .await
        .unwrap();
    assert_eq!(part_files(t.root_path()).len(), 2);

    async fn h(t: &TestServer, q: &str, v: &str) -> u64 {
        let r = req(t, Method::HEAD, q).header("Upload-Token", v.to_string());
        offset_of(&r.send().await.unwrap())
    }
    assert_eq!(h(&t, qa, "one").await, 100);
    assert_eq!(h(&t, qa, "two").await, 250);
    assert_eq!(offset_of(&head(&t, qa).await), 0, "no token is a third one");

    // Dropping one leaves the other.
    let r = tok(req(&t, Method::DELETE, qa), "two")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(h(&t, qa, "two").await, 0);
    assert_eq!(h(&t, qa, "one").await, 100);

    let r = tok(patch(&t, qa, 100, 400, a[100..].to_vec()), "one")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(std::fs::read(t.path("same.bin")).unwrap(), a);
}

#[tokio::test]
async fn two_callers_do_not_share_a_partial() {
    let t = server(|c| {
        c.auth = vec!["ann:pw-ann".into(), "bob:pw-bob".into()];
        c.write = true;
    })
    .await;
    let q = "path=/&name=mine.bin";
    let as_user = |r: reqwest::RequestBuilder, u: &str| r.basic_auth(u, Some(format!("pw-{u}")));
    let body = data(300);

    let r = as_user(patch(&t, q, 0, 300, body[..100].to_vec()), "ann")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);

    let r = as_user(req(&t, Method::HEAD, q), "bob")
        .send()
        .await
        .unwrap();
    assert_eq!(offset_of(&r), 0);
    let r = as_user(patch(&t, q, 100, 300, body[100..].to_vec()), "bob")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(offset_of(&r), 0);

    // Bob's DELETE touches nothing of Ann's.
    let r = as_user(req(&t, Method::DELETE, q), "bob")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let r = as_user(req(&t, Method::HEAD, q), "ann")
        .send()
        .await
        .unwrap();
    assert_eq!(offset_of(&r), 100);
    assert_eq!(part_files(t.root_path()).len(), 1);
}

#[tokio::test]
async fn a_finished_upload_with_a_token_can_be_asked_again() {
    let t = writable().await;
    let body = data(200);
    let q = "path=/&name=again.bin";
    let tok = |r: reqwest::RequestBuilder| r.header("Upload-Token", "tok-1");

    let r = tok(patch(&t, q, 0, 200, body.clone()))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let etag = r.headers()["etag"].clone();

    // The answer was lost: HEAD says the file is whole, and an empty PATCH there answers again.
    let r = tok(req(&t, Method::HEAD, q)).send().await.unwrap();
    assert_eq!(offset_of(&r), 200);
    let r = tok(patch(&t, q, 200, 200, Vec::new()))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(offset_of(&r), 200);
    assert_eq!(r.headers()["etag"], etag);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["name"], "again.bin");
    assert_eq!(std::fs::read(t.path("again.bin")).unwrap(), body);

    // Without a token nothing is remembered: that is a new upload of a taken name.
    let r = patch(&t, q, 200, 200, Vec::new()).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(offset_of(&head(&t, q).await), 0);

    // A different token is another upload.
    let r = req(&t, Method::HEAD, q)
        .header("Upload-Token", "tok-2")
        .send()
        .await
        .unwrap();
    assert_eq!(offset_of(&r), 0);
}

/// Uploads 200 bytes as `q` with a token, so the server remembers the answer. Returns the name the
/// file was placed under.
async fn finish_with_token(t: &TestServer, q: &str) -> String {
    let r = patch(t, q, 0, 200, data(200))
        .header("Upload-Token", "tok-1")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let v: Value = r.json().await.unwrap();
    v["name"].as_str().unwrap().to_string()
}

async fn head_offset(t: &TestServer, q: &str) -> u64 {
    let r = req(t, Method::HEAD, q)
        .header("Upload-Token", "tok-1")
        .send()
        .await
        .unwrap();
    offset_of(&r)
}

/// The empty `PATCH` at the end, which asks for a finished upload's answer again.
async fn ask_again(t: &TestServer, q: &str) -> reqwest::Response {
    patch(t, q, 200, 200, Vec::new())
        .header("Upload-Token", "tok-1")
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn a_finished_answer_is_forgotten_once_the_file_is_gone_or_changed() {
    let t = writable().await;
    let q = "path=/&name=gone.bin";
    let file = t.path("gone.bin");
    let changes: [(&str, &dyn Fn()); 3] = [
        ("removed", &|| std::fs::remove_file(&file).unwrap()),
        ("another size", &|| std::fs::write(&file, b"short").unwrap()),
        ("a folder", &|| {
            std::fs::remove_file(&file).unwrap();
            std::fs::create_dir(&file).unwrap();
        }),
    ];
    for (what, change) in changes {
        // HEAD first.
        finish_with_token(&t, q).await;
        change();
        assert_eq!(head_offset(&t, q).await, 0, "HEAD, {what}");
        clear(&file);

        // The empty PATCH first: a 409, as for any new upload that starts there.
        finish_with_token(&t, q).await;
        change();
        let r = ask_again(&t, q).await;
        assert_eq!(r.status(), StatusCode::CONFLICT, "PATCH, {what}");
        // A free name says where to start; a taken one is a name conflict, with no offset.
        let offset = r.headers().get("upload-offset").cloned();
        assert_eq!(offset.is_some(), !file.exists(), "PATCH, {what}");
        assert!(offset.is_none_or(|o| o == "0"), "PATCH, {what}");
        clear(&file);
    }

    // The answer is dropped for good: a file that comes back doesn't revive it.
    finish_with_token(&t, q).await;
    std::fs::rename(&file, t.path("aside")).unwrap();
    assert_eq!(head_offset(&t, q).await, 0);
    std::fs::rename(t.path("aside"), &file).unwrap();
    assert_eq!(head_offset(&t, q).await, 0);
}

/// Removes whatever is at `path`, if anything.
fn clear(path: &std::path::Path) {
    if path.is_dir() {
        std::fs::remove_dir(path).unwrap();
    } else if path.exists() {
        std::fs::remove_file(path).unwrap();
    }
}

#[tokio::test]
async fn a_finished_answer_follows_the_file_where_it_was_placed() {
    let t = writable().await;
    std::fs::create_dir(t.path("sub")).unwrap();
    std::fs::write(t.path("sub/again.bin"), b"older").unwrap();
    let q = "path=/&name=sub/again.bin&onConflict=rename";
    let placed = finish_with_token(&t, q).await;
    assert_ne!(placed, "again.bin");

    // The file at the numbered name is there, whatever happens to the one at the asked name.
    std::fs::remove_file(t.path("sub/again.bin")).unwrap();
    assert_eq!(head_offset(&t, q).await, 200);
    let r = ask_again(&t, q).await;
    assert_eq!(r.status(), StatusCode::OK);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["name"], placed.as_str());

    // Another file of the same size at the asked name doesn't stand in for it.
    std::fs::write(t.path("sub/again.bin"), data(200)).unwrap();
    std::fs::remove_file(t.path("sub").join(&placed)).unwrap();
    assert_eq!(head_offset(&t, q).await, 0);
}

#[tokio::test]
async fn a_zero_byte_file_is_one_empty_patch() {
    let t = writable().await;
    let r = patch(&t, "path=/&name=empty.txt", 0, 0, Vec::new())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(offset_of(&r), 0);
    assert_eq!(std::fs::metadata(t.path("empty.txt")).unwrap().len(), 0);
    assert!(part_files(t.root_path()).is_empty());
}

#[tokio::test]
async fn the_write_guards_apply_to_every_method() {
    let t = writable().await;
    for method in [Method::PATCH, Method::HEAD, Method::DELETE] {
        let r = t
            .client
            .request(method.clone(), t.at(&route("path=/&name=g.bin")))
            .header("Upload-Offset", "0")
            .header("Upload-Length", "1")
            .body("x")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{method} without header");
        let r = req(&t, method.clone(), "path=/&name=g.bin")
            .header("Origin", "http://evil.example")
            .header("Upload-Offset", "0")
            .header("Upload-Length", "1")
            .body("x")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{method} foreign origin");
    }
    assert!(part_files(t.root_path()).is_empty());

    // Write mode off.
    let t = server(|_| {}).await;
    let r = patch(&t, "path=/&name=g.bin", 0, 1, b"x".to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "write_disabled");
}

#[tokio::test]
async fn path_and_name_are_checked() {
    let t = writable().await;
    for q in [
        "path=/&name=../x.bin",
        "path=/../&name=x.bin",
        "path=/&name=/etc/x.bin",
        "path=/&name=.serv-upload-aaaa.part",
    ] {
        let r = patch(&t, q, 0, 1, b"x".to_vec()).send().await.unwrap();
        assert!(
            matches!(r.status().as_u16(), 400 | 403 | 404),
            "{q}: {}",
            r.status()
        );
        let r = head(&t, q).await;
        assert!(
            matches!(r.status().as_u16(), 400 | 403 | 404),
            "HEAD {q}: {}",
            r.status()
        );
        let r = delete(&t, q).await;
        assert!(
            matches!(r.status().as_u16(), 400 | 403 | 404),
            "DELETE {q}: {}",
            r.status()
        );
    }
    let r = req(&t, Method::PATCH, "path=/")
        .header("Upload-Offset", "0")
        .header("Upload-Length", "0")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST, "name is required");
    assert!(part_files(t.root_path()).is_empty());
}

/// The open files of this process that are partials under `root`.
#[cfg(target_os = "linux")]
fn open_parts(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let Ok(rd) = std::fs::read_dir("/proc/self/fd") else {
        return Vec::new();
    };
    rd.filter_map(|e| std::fs::read_link(e.ok()?.path()).ok())
        .filter(|p| p.starts_with(root) && p.extension().is_some_and(|e| e == "part"))
        .collect()
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_unfinished_upload_holds_no_file_descriptor() {
    let t = writable().await;
    let root = std::fs::canonicalize(t.root_path()).unwrap();
    let body = data(3000);
    for i in 0..3 {
        let q = format!("path=/&name=fd{i}.bin");
        let r = patch(&t, &q, 0, 3000, body[..1000].to_vec())
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }
    assert_eq!(part_files(t.root_path()).len(), 3);
    // The handle is let go once the request ends, which is just after the answer is sent.
    wait_until(|| open_parts(&root).is_empty()).await;

    // And the upload goes on from where it was.
    let r = patch(&t, "path=/&name=fd0.bin", 1000, 3000, body[1000..].to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(std::fs::read(t.path("fd0.bin")).unwrap(), body);
    wait_until(|| open_parts(&root).is_empty()).await;
}

#[tokio::test]
async fn an_offset_409_creates_no_folders() {
    let t = writable().await;
    let q = "path=/&name=new/deep/f.bin";
    let r = patch(&t, q, 10, 100, data(20)).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(offset_of(&r), 0);
    assert_eq!(error_code(r).await, "conflict");
    assert!(!t.path("new").exists(), "a refused offset makes no folder");

    // From 0 it works and makes the folders.
    let body = data(100);
    let r = patch(&t, q, 0, 100, body.clone()).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(std::fs::read(t.path("new/deep/f.bin")).unwrap(), body);
}

#[tokio::test]
async fn a_full_partial_registry_refuses_new_uploads() {
    let t = server(|c| {
        c.write = true;
        c.conn_limits.max_partial_slots = 1;
    })
    .await;
    let first = "path=/&name=first.bin";
    let second = "path=/&name=second.bin";
    assert_eq!(
        patch(&t, first, 0, 3, vec![1])
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    let response = patch(&t, second, 0, 2, vec![2]).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(response.headers().contains_key("retry-after"));
    assert_eq!(error_code(response).await, "busy");
    assert_eq!(part_files(t.root_path()).len(), 1);
    assert_eq!(
        patch(&t, first, 1, 3, vec![2, 3])
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(
        patch(&t, second, 0, 2, vec![2])
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
}

#[tokio::test]
async fn a_stalled_chunk_times_out_and_keeps_received_bytes() {
    let t = server(|c| {
        c.write = true;
        c.conn_limits.body_idle_timeout = Duration::from_millis(300);
    })
    .await;
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Vec<u8>, std::io::Error>>(1);
    tx.send(Ok(b"abc".to_vec())).await.unwrap();
    let query = "path=/&name=idle.bin";
    let response = req(&t, Method::PATCH, query)
        .header("Upload-Offset", "0")
        .header("Upload-Length", "4")
        .body(reqwest::Body::wrap_stream(tokio_stream(rx)))
        .timeout(Duration::from_secs(3))
        .send()
        .await
        .expect("server must answer while the chunk is stalled");
    assert_eq!(response.status(), StatusCode::REQUEST_TIMEOUT);
    drop(tx);
    assert_eq!(offset_of(&head(&t, query).await), 3);
    assert_eq!(
        patch(&t, query, 3, 4, b"d".to_vec())
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(std::fs::read(t.path("idle.bin")).unwrap(), b"abcd");
}

#[tokio::test]
async fn sweep_expires_partials_after_a_folder_rename() {
    let t = server(|c| {
        c.write = true;
        c.upload_expiry = Some("1s".into());
    })
    .await;
    t.mkdir("original");
    let query = "path=/original/&name=idle.bin";
    assert_eq!(
        patch(&t, query, 0, 2, vec![1])
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    let rename = t
        .client
        .post(t.at("/__serv/api/fs/rename"))
        .header("X-Serv-Write", "1")
        .json(&serde_json::json!({"path": "/original/", "newName": "renamed"}))
        .send()
        .await
        .unwrap();
    assert_eq!(rename.status(), 200);
    assert_eq!(part_files(&t.path("renamed")).len(), 1);
    wait_until(|| part_files(&t.path("renamed")).is_empty()).await;
}
