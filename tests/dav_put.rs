//! `PUT` under `/dav/`: saves a file as an upload, or as an edit for a caller who may only
//! edit. Servers here define alice and bob; rules say what each may do where.

mod common;

use std::time::Duration;

use common::{TestServer, spawn};
use reqwest::{Method, StatusCode, header};
use serde_json::Value;
use serv::access::FileRule;
use serv::config::Config;
use serv::prefix::PathPrefix;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const ALICE: (&str, &str) = ("alice", "pw-a");
const BOB: (&str, &str) = ("bob", "pw-b");

fn rule(path: &str, allow: &[(&str, &str)]) -> FileRule {
    FileRule::new(path, allow)
}

/// alice and bob, `rules` as the `[[access]]` table, then whatever `f` changes. A rule's folder
/// must exist, so `dirs` are made first.
async fn server(dirs: &[&str], rules: Vec<FileRule>, f: impl FnOnce(&mut Config)) -> TestServer {
    spawn(|c| {
        for d in dirs {
            std::fs::create_dir_all(c.root.join(d.trim_start_matches('/'))).unwrap();
        }
        c.webdav = true;
        c.auth = vec!["alice:pw-a".into(), "bob:pw-b".into()];
        c.file_access = rules;
        f(c);
    })
    .await
}

/// alice may do everything, nobody else anything.
async fn alice_all(f: impl FnOnce(&mut Config)) -> TestServer {
    server(&[], vec![rule("/", &[("alice", "all")])], f).await
}

fn put(t: &TestServer, path: &str, who: (&str, &str)) -> reqwest::RequestBuilder {
    t.client
        .put(t.at(path))
        .basic_auth(who.0, Some(who.1))
        .body("hello")
}

fn header_of(r: &reqwest::Response, name: &str) -> String {
    r.headers()
        .get(name)
        .unwrap_or_else(|| panic!("no {name} header"))
        .to_str()
        .unwrap()
        .to_string()
}

async fn error_of(r: reqwest::Response) -> String {
    let v: Value = r.json().await.expect("error JSON");
    v["error"].as_str().expect("error code").to_string()
}

fn part_files(dir: &std::path::Path) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in rd.flatten() {
        if e.file_name().to_string_lossy().contains(".serv-upload-") {
            out.push(e.path().display().to_string());
        }
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            out.extend(part_files(&e.path()));
        }
    }
    out
}

async fn no_parts(t: &TestServer) {
    for _ in 0..100 {
        if part_files(t.root_path()).is_empty() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    panic!("part files left: {:?}", part_files(t.root_path()));
}

fn names_in(t: &TestServer) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(t.root_path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[tokio::test]
async fn create_is_201_and_replace_is_204_with_an_etag_that_matches_get() {
    let t = alice_all(|_| {}).await;
    let r = put(&t, "/dav/a.txt", ALICE).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    assert_eq!(header_of(&r, "location"), "/dav/a.txt");
    let created_etag = header_of(&r, "etag");
    assert_eq!(r.text().await.unwrap(), "");
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"hello");

    let g = t
        .client
        .get(t.at("/dav/a.txt"))
        .basic_auth(ALICE.0, Some(ALICE.1))
        .send()
        .await
        .unwrap();
    assert_eq!(header_of(&g, "etag"), created_etag);
    assert_eq!(g.text().await.unwrap(), "hello");

    let r = put(&t, "/dav/a.txt", ALICE)
        .body("second, longer body")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let replaced_etag = header_of(&r, "etag");
    let g = t
        .client
        .get(t.at("/dav/a.txt"))
        .basic_auth(ALICE.0, Some(ALICE.1))
        .send()
        .await
        .unwrap();
    assert_eq!(header_of(&g, "etag"), replaced_etag);
    assert_eq!(g.text().await.unwrap(), "second, longer body");
    no_parts(&t).await;
}

#[tokio::test]
async fn the_body_round_trips_byte_for_byte_and_names_are_decoded() {
    let t = alice_all(|_| {}).await;
    t.mkdir("d");
    let bytes: Vec<u8> = (0..=255u8).cycle().take(300_000).collect();
    let r = put(&t, "/dav/d/caf%C3%A9%20menu%23.bin", ALICE)
        .body(bytes.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    assert_eq!(header_of(&r, "location"), "/dav/d/caf%C3%A9%20menu%23.bin");
    assert_eq!(std::fs::read(t.path("d/café menu#.bin")).unwrap(), bytes);
}

#[tokio::test]
async fn a_content_range_is_400_and_a_folder_url_or_the_mount_is_400() {
    let t = alice_all(|_| {}).await;
    t.mkdir("d");
    let r = put(&t, "/dav/a.txt", ALICE)
        .header(header::CONTENT_RANGE, "bytes 0-4/10")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    for path in [
        "/dav/",
        "/dav",
        "/dav/d/",
        "/dav/a.txt/",
        "/dav/%00",
        "/dav/%ff",
    ] {
        let r = put(&t, path, ALICE).send().await.unwrap();
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{path}");
    }
    assert_eq!(names_in(&t), ["d"]);
}

#[tokio::test]
async fn a_missing_parent_is_409_and_nothing_is_created() {
    let t = alice_all(|_| {}).await;
    for path in ["/dav/no/such/a.txt", "/dav/no/a.txt"] {
        let r = put(&t, path, ALICE).send().await.unwrap();
        assert_eq!(r.status(), StatusCode::CONFLICT, "{path}");
        assert_eq!(error_of(r).await, "conflict");
    }
    // A file in the way of the parent is not a folder.
    t.write("f.txt", b"x");
    let r = put(&t, "/dav/f.txt/a.txt", ALICE).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(names_in(&t), ["f.txt"]);
}

#[tokio::test]
async fn a_folder_at_the_name_is_409() {
    let t = alice_all(|_| {}).await;
    t.mkdir("dir");
    let r = put(&t, "/dav/dir", ALICE).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert!(t.path("dir").is_dir());
}

#[tokio::test]
async fn preconditions_are_412() {
    let t = alice_all(|_| {}).await;
    t.write("a.txt", b"old");
    let get = t
        .client
        .get(t.at("/dav/a.txt"))
        .basic_auth(ALICE.0, Some(ALICE.1))
        .send()
        .await
        .unwrap();
    let etag = header_of(&get, "etag");

    let r = put(&t, "/dav/a.txt", ALICE)
        .header("If-None-Match", "*")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::PRECONDITION_FAILED);
    let r = put(&t, "/dav/a.txt", ALICE)
        .header("If-Match", "\"nope\"")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::PRECONDITION_FAILED);
    let r = put(&t, "/dav/new.txt", ALICE)
        .header("If-Match", "\"nope\"")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::PRECONDITION_FAILED);
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"old");
    assert!(!t.path("new.txt").exists());

    let r = put(&t, "/dav/a.txt", ALICE)
        .header("If-Match", etag)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let r = put(&t, "/dav/free.txt", ALICE)
        .header("If-None-Match", "*")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    no_parts(&t).await;
}

#[tokio::test]
async fn on_conflict_fail_and_rename() {
    let t = alice_all(|_| {}).await;
    t.write("a.txt", b"old");
    let r = put(&t, "/dav/a.txt?onConflict=fail", ALICE)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"old");

    let r = put(&t, "/dav/a.txt?onConflict=rename", ALICE)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    let loc = header_of(&r, "location");
    assert_ne!(loc, "/dav/a.txt");
    assert!(loc.starts_with("/dav/a"), "{loc}");
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"old");
    let renamed = percent_encoding::percent_decode_str(loc.trim_start_matches("/dav/"))
        .decode_utf8()
        .unwrap()
        .into_owned();
    assert_eq!(std::fs::read(t.path(&renamed)).unwrap(), b"hello");

    let r = put(&t, "/dav/a.txt?onConflict=bogus", ALICE)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn max_upload_is_413_by_length_by_expected_length_and_mid_stream() {
    let t = alice_all(|c| c.max_upload = Some("1K".into())).await;
    let r = put(&t, "/dav/big.bin", ALICE)
        .body(vec![7u8; 4096])
        .send()
        .await;
    if let Ok(r) = r {
        assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(error_of(r).await, "too_large");
    }

    // A chunked body that announces its size the way Finder does.
    let chunks: Vec<Result<Vec<u8>, std::io::Error>> = vec![Ok(vec![7u8; 16])];
    let r = put(&t, "/dav/big2.bin", ALICE)
        .header("X-Expected-Entity-Length", "4096")
        .body(reqwest::Body::wrap_stream(futures_util::stream::iter(
            chunks,
        )))
        .send()
        .await;
    common::assert_refused(r, StatusCode::PAYLOAD_TOO_LARGE, "expected length");

    // Mid-stream: no length at all.
    let chunks: Vec<Result<Vec<u8>, std::io::Error>> = (0..8).map(|_| Ok(vec![7u8; 512])).collect();
    let r = put(&t, "/dav/big3.bin", ALICE)
        .body(reqwest::Body::wrap_stream(futures_util::stream::iter(
            chunks,
        )))
        .send()
        .await;
    if let Ok(r) = r {
        assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);
    }
    no_parts(&t).await;
    assert!(names_in(&t).is_empty());

    let r = put(&t, "/dav/ok.bin", ALICE)
        .body(vec![7u8; 1024])
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
}

#[tokio::test]
async fn a_dropped_connection_leaves_no_file_and_no_part() {
    let t = alice_all(|_| {}).await;
    let addr = t.url.trim_start_matches("http://").to_string();
    let mut sock = tokio::net::TcpStream::connect(&addr).await.unwrap();
    let head = format!(
        "PUT /dav/cut.bin HTTP/1.1\r\nHost: {addr}\r\n\
         Authorization: Basic YWxpY2U6cHctYQ==\r\nContent-Length: 100000\r\n\r\n"
    );
    sock.write_all(head.as_bytes()).await.unwrap();
    sock.write_all(&[1u8; 2000]).await.unwrap();
    sock.flush().await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    drop(sock);
    no_parts(&t).await;
    assert!(!t.path("cut.bin").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn the_upload_mode_is_applied() {
    use std::os::unix::fs::PermissionsExt;
    let mode = serv::write::UploadMode::parse("640").unwrap();
    let t = alice_all(move |c| c.upload_mode = Some(mode)).await;
    let r = put(&t, "/dav/m.txt", ALICE).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    let mode = std::fs::metadata(t.path("m.txt"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o640);
}

#[tokio::test]
async fn reserved_hidden_and_probe_names_are_403() {
    let t = alice_all(|c| {
        c.dotfiles = false;
        c.hide = vec!["*.secret".parse().unwrap()];
    })
    .await;
    t.mkdir("d");
    for path in [
        "/dav/dav/x",
        "/dav/__serv/x",
        "/dav/d/.serv-upload-abc.part",
        "/dav/.env",
        "/dav/a.secret",
        "/dav/.DS_Store",
        "/dav/d/._x.txt",
    ] {
        let r = put(&t, path, ALICE).send().await.unwrap();
        let st = r.status();
        assert_eq!(st, StatusCode::FORBIDDEN, "{path}: {:?}", r.text().await);
    }
    // `GET /dav/dav/x` still reads: only writes are refused.
    t.write("dav/x", b"readable");
    let g = t
        .client
        .get(t.at("/dav/dav/x"))
        .basic_auth(ALICE.0, Some(ALICE.1))
        .send()
        .await
        .unwrap();
    assert_eq!(g.status(), StatusCode::OK);
    assert_eq!(names_in(&t), ["d", "dav"]);
    assert!(part_files(t.root_path()).is_empty());
}

#[tokio::test]
async fn upload_alone_creates_but_cannot_replace() {
    let t = server(
        &["drop"],
        vec![
            rule("/", &[("alice", "all"), ("bob", "read")]),
            rule("/drop", &[("bob", "upload")]),
        ],
        |_| {},
    )
    .await;
    t.mkdir("drop");
    t.write("drop/old.txt", b"old");
    let r = put(&t, "/dav/drop/new.txt", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    let r = put(&t, "/dav/drop/old.txt", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(std::fs::read(t.path("drop/old.txt")).unwrap(), b"old");
    // No write op at the root.
    let r = put(&t, "/dav/x.txt", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert!(!t.path("x.txt").exists());
}

#[tokio::test]
async fn upload_with_delete_replaces() {
    let t = server(
        &["drop"],
        vec![
            rule("/", &[("alice", "all")]),
            rule("/drop", &[("bob", "upload"), ("bob", "delete")]),
        ],
        |_| {},
    )
    .await;
    t.write("drop/old.txt", b"old");
    let r = put(&t, "/dav/drop/old.txt", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(std::fs::read(t.path("drop/old.txt")).unwrap(), b"hello");
}

#[tokio::test]
async fn edit_alone_saves_text_and_refuses_binary_or_big_files() {
    let t = server(
        &["notes"],
        vec![
            rule("/", &[("alice", "all")]),
            rule("/notes", &[("bob", "edit")]),
        ],
        |_| {},
    )
    .await;
    t.write("notes/a.txt", b"old text");
    let r = put(&t, "/dav/notes/a.txt", BOB)
        .body("new text")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(std::fs::read(t.path("notes/a.txt")).unwrap(), b"new text");

    // `fs/edit` saves a missing file too, so a `PUT` that runs as an edit does the same.
    let r = put(&t, "/dav/notes/fresh.txt", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    assert_eq!(std::fs::read(t.path("notes/fresh.txt")).unwrap(), b"hello");
    // But not in a folder where bob has no write op.
    let r = put(&t, "/dav/fresh.txt", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert!(!t.path("fresh.txt").exists());

    // The body must be UTF-8 text of at most 1 MiB.
    let r = put(&t, "/dav/notes/a.txt", BOB)
        .body(vec![0xff, 0xfe, 0x00, 0x80])
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let r = put(&t, "/dav/notes/a.txt", BOB)
        .body(vec![b'x'; 1024 * 1024 + 1])
        .send()
        .await;
    common::assert_refused(r, StatusCode::PAYLOAD_TOO_LARGE, "a body over 1 MiB");
    assert_eq!(std::fs::read(t.path("notes/a.txt")).unwrap(), b"new text");

    // An existing binary file is not editable text.
    t.write("notes/b.bin", &[0xff, 0x00, 0xfe, 0x80]);
    let r = put(&t, "/dav/notes/b.bin", BOB)
        .body("text now")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(
        std::fs::read(t.path("notes/b.bin")).unwrap(),
        [0xff, 0x00, 0xfe, 0x80]
    );
    no_parts(&t).await;
}

#[tokio::test]
async fn a_caller_with_no_write_op_in_the_folder_is_403() {
    let t = server(
        &["pub", "drop"],
        vec![
            rule("/", &[("alice", "all"), ("bob", "read")]),
            rule("/drop", &[("bob", "upload")]),
        ],
        |_| {},
    )
    .await;
    let r = put(&t, "/dav/pub/x.txt", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert!(!t.path("pub/x.txt").exists());
}

#[tokio::test]
async fn put_without_folder_write_rights_is_forbidden_with_or_without_a_target() {
    let t = server(
        &["drop", "private"],
        vec![
            rule("/", &[("alice", "all")]),
            rule("/drop", &[("bob", "upload")]),
        ],
        |_| {},
    )
    .await;
    t.write("private/locked.txt", b"original");
    let lock = t
        .client
        .request(
            Method::from_bytes(b"LOCK").unwrap(),
            t.at("/dav/private/locked.txt"),
        )
        .basic_auth(ALICE.0, Some(ALICE.1))
        .body(r#"<lockinfo xmlns="DAV:"><lockscope><exclusive/></lockscope><locktype><write/></locktype></lockinfo>"#)
        .send()
        .await
        .unwrap();
    assert_eq!(lock.status(), StatusCode::OK);

    for path in ["/dav/private/missing.txt", "/dav/private/locked.txt"] {
        let r = put(&t, path, BOB).send().await.unwrap();
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{path}");
    }
    assert_eq!(
        std::fs::read(t.path("private/locked.txt")).unwrap(),
        b"original"
    );
    assert!(!t.path("private/missing.txt").exists());
}

#[tokio::test]
async fn the_door_is_closed_for_readers_and_anonymous() {
    // Nobody may write: every PUT is the 405 of a read-only mount.
    let t = server(&[], vec![rule("/", &[("anyone", "read")])], |_| {}).await;
    let r = put(&t, "/dav/a.txt", ALICE).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(r.headers()[header::ALLOW], "OPTIONS, GET, HEAD, PROPFIND");
    // With users defined the gate answers an anonymous caller under /dav with a 401.
    let r = t
        .client
        .put(t.at("/dav/a.txt"))
        .body("x")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    // Someone may write: bob (a reader) and anonymous still get the 405.
    let t = server(
        &[],
        vec![rule("/", &[("alice", "all"), ("anyone", "read")])],
        |_| {},
    )
    .await;
    let r = put(&t, "/dav/a.txt", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(r.headers()[header::ALLOW], "OPTIONS, GET, HEAD, PROPFIND");
    let r = t
        .client
        .put(t.at("/dav/a.txt"))
        .body("x")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    assert!(names_in(&t).is_empty());
}

#[tokio::test]
async fn a_cross_origin_put_is_refused() {
    let t = alice_all(|_| {}).await;
    let r = put(&t, "/dav/a.txt", ALICE)
        .header("Origin", "http://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = put(&t, "/dav/a.txt", ALICE)
        .header("Sec-Fetch-Site", "cross-site")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert!(names_in(&t).is_empty());
}

/// Every refusal comes before the body is read: an `Expect: 100-continue` client gets the
/// answer without a `100 Continue`.
#[tokio::test]
async fn refusals_come_before_the_body_is_read() {
    let t = alice_all(|_| {}).await;
    t.write("a.txt", b"keep");
    let addr = t.url.trim_start_matches("http://").to_string();
    for (target, extra) in [
        ("/dav/.DS_Store", ""),
        ("/dav/missing/x.txt", ""),
        ("/dav/a.txt", "If-None-Match: *\r\n"),
        ("/dav/a.txt", "Content-Range: bytes 0-4/10\r\n"),
    ] {
        let mut sock = tokio::net::TcpStream::connect(&addr).await.unwrap();
        let head = format!(
            "PUT {target} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\
             Authorization: Basic YWxpY2U6cHctYQ==\r\n{extra}\
             Expect: 100-continue\r\nContent-Length: 5\r\n\r\n"
        );
        sock.write_all(head.as_bytes()).await.unwrap();
        let mut got = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), sock.read_to_end(&mut got))
            .await
            .expect("the server answers without waiting for the body")
            .unwrap();
        let got = String::from_utf8_lossy(&got);
        assert!(!got.contains("100 Continue"), "{target}: {got}");
        assert!(!got.starts_with("HTTP/1.1 20"), "{target}: {got}");
    }
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"keep");
    no_parts(&t).await;
}

#[tokio::test]
async fn put_works_under_a_path_prefix() {
    let t = alice_all(|c| c.path_prefix = PathPrefix::parse("/files").unwrap()).await;
    t.mkdir("d");
    let r = put(&t, "/files/dav/d/a.txt", ALICE).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    assert_eq!(header_of(&r, "location"), "/files/dav/d/a.txt");
    assert_eq!(std::fs::read(t.path("d/a.txt")).unwrap(), b"hello");
    let r = put(&t, "/files/dav/d/a.txt", ALICE).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn a_put_onto_a_symlink_is_not_followed_out_of_the_root() {
    #[cfg_attr(not(unix), allow(unused_variables))]
    let t = alice_all(|_| {}).await;
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("target.txt"), b"outside").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(outside.path().join("target.txt"), t.path("link.txt")).unwrap();
        let r = put(&t, "/dav/link.txt", ALICE).send().await.unwrap();
        assert!(
            !r.status().is_success()
                || std::fs::read(outside.path().join("target.txt")).unwrap() == b"outside",
            "{}",
            r.status()
        );
        assert_eq!(
            std::fs::read(outside.path().join("target.txt")).unwrap(),
            b"outside"
        );
    }
}

#[tokio::test]
async fn other_methods_on_a_path_are_unchanged() {
    // PUT being live doesn't change PATCH or POST: still the 405.
    let t = alice_all(|_| {}).await;
    for m in ["PATCH", "POST"] {
        let r = t
            .client
            .request(
                Method::from_bytes(m.as_bytes()).unwrap(),
                t.at("/dav/a.txt"),
            )
            .basic_auth(ALICE.0, Some(ALICE.1))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::METHOD_NOT_ALLOWED, "{m}");
    }
}
