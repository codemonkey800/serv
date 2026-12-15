//! `LOCK` and `UNLOCK` under `/dav/`: exclusive write locks, in memory. Servers here define
//! alice and bob; rules say what each may do where.

mod common;

use std::time::Duration;

use common::{TestServer, spawn};
use reqwest::{Method, StatusCode};
use serde_json::Value;
use serv::access::FileRule;
use serv::config::Config;
use serv::prefix::PathPrefix;

const ALICE: (&str, &str) = ("alice", "pw-a");
const BOB: (&str, &str) = ("bob", "pw-b");

const LOCKINFO: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<D:lockinfo xmlns:D="DAV:">
  <D:lockscope><D:exclusive/></D:lockscope>
  <D:locktype><D:write/></D:locktype>
  <D:owner><D:href>mailto:alice@example.test</D:href></D:owner>
</D:lockinfo>"#;

fn rule(path: &str, allow: &[(&str, &str)]) -> FileRule {
    FileRule::new(path, allow)
}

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

/// alice may do everything, bob only read.
async fn alice_all(f: impl FnOnce(&mut Config)) -> TestServer {
    server(
        &[],
        vec![rule("/", &[("alice", "all"), ("bob", "read")])],
        f,
    )
    .await
}

/// alice and bob may both do everything.
async fn both_all() -> TestServer {
    server(
        &[],
        vec![rule("/", &[("alice", "all"), ("bob", "all")])],
        |_| {},
    )
    .await
}

fn method(name: &str) -> Method {
    Method::from_bytes(name.as_bytes()).unwrap()
}

fn lock(t: &TestServer, path: &str, who: (&str, &str)) -> reqwest::RequestBuilder {
    t.client
        .request(method("LOCK"), t.at(path))
        .basic_auth(who.0, Some(who.1))
        .header("content-type", "application/xml")
        .body(LOCKINFO)
}

fn unlock(t: &TestServer, path: &str, who: (&str, &str), token: &str) -> reqwest::RequestBuilder {
    t.client
        .request(method("UNLOCK"), t.at(path))
        .basic_auth(who.0, Some(who.1))
        .header("lock-token", format!("<{token}>"))
}

fn header_of(r: &reqwest::Response, name: &str) -> String {
    r.headers()
        .get(name)
        .unwrap_or_else(|| panic!("no {name} header"))
        .to_str()
        .unwrap()
        .to_string()
}

/// The token of a `LOCK` answer, from the `Lock-Token: <...>` header.
fn token_of(r: &reqwest::Response) -> String {
    let v = header_of(r, "lock-token");
    v.trim_start_matches('<').trim_end_matches('>').to_string()
}

async fn error_of(r: reqwest::Response) -> String {
    let v: Value = r.json().await.expect("error JSON");
    v["error"].as_str().expect("error code").to_string()
}

/// The text of the first `D:<local>` element in `body`, parsed as XML.
fn text_of(body: &str, local: &str) -> Option<String> {
    let doc = roxmltree::Document::parse(body).expect("a well-formed lock answer");
    doc.descendants()
        .find(|n| n.has_tag_name((("DAV:"), local)))
        .map(|n| n.text().unwrap_or("").trim().to_string())
}

/// What `<D:<local>><D:href>..</D:href></D:<local>>` holds.
fn href_in(body: &str, local: &str) -> Option<String> {
    let doc = roxmltree::Document::parse(body).expect("a well-formed lock answer");
    let outer = doc
        .descendants()
        .find(|n| n.has_tag_name(("DAV:", local)))?;
    outer
        .descendants()
        .find(|n| n.has_tag_name(("DAV:", "href")))
        .map(|n| n.text().unwrap_or("").trim().to_string())
}

#[tokio::test]
async fn locking_an_existing_file_answers_with_the_lock_and_its_token() {
    let t = alice_all(|_| {}).await;
    t.write("a.txt", b"hello");
    let r = lock(&t, "/dav/a.txt", ALICE)
        .header("timeout", "Second-120")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(
        header_of(&r, "content-type"),
        "application/xml; charset=utf-8"
    );
    let token = token_of(&r);
    assert!(token.starts_with("opaquelocktoken:"), "{token}");
    let body = r.text().await.unwrap();
    assert_eq!(text_of(&body, "depth").as_deref(), Some("0"));
    assert_eq!(text_of(&body, "timeout").as_deref(), Some("Second-120"));
    assert_eq!(href_in(&body, "locktoken").as_deref(), Some(token.as_str()));
    assert_eq!(href_in(&body, "lockroot").as_deref(), Some("/dav/a.txt"));
    assert_eq!(
        href_in(&body, "owner").as_deref(),
        Some("mailto:alice@example.test")
    );
    // The file is untouched.
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"hello");
}

#[tokio::test]
async fn infinity_depth_on_a_file_is_reported_as_zero() {
    let t = alice_all(|_| {}).await;
    t.write("existing.txt", b"x");
    for (path, status) in [
        ("/dav/existing.txt", StatusCode::OK),
        ("/dav/new.txt", StatusCode::CREATED),
    ] {
        let r = lock(&t, path, ALICE)
            .header("depth", "infinity")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), status, "{path}");
        let body = r.text().await.unwrap();
        assert_eq!(text_of(&body, "depth").as_deref(), Some("0"), "{path}");
    }
}

#[tokio::test]
async fn a_lock_without_an_owner_or_depth_gets_the_defaults() {
    let t = alice_all(|_| {}).await;
    t.write("a.txt", b"x");
    let r = t
        .client
        .request(method("LOCK"), t.at("/dav/a.txt"))
        .basic_auth(ALICE.0, Some(ALICE.1))
        .header("depth", "0")
        .body(
            r#"<lockinfo xmlns="DAV:"><lockscope><exclusive/></lockscope><locktype><write/></locktype></lockinfo>"#,
        )
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let body = r.text().await.unwrap();
    assert_eq!(text_of(&body, "depth").as_deref(), Some("0"));
    assert_eq!(text_of(&body, "timeout").as_deref(), Some("Second-600"));
    assert_eq!(text_of(&body, "owner"), None);
}

#[tokio::test]
async fn locking_a_missing_path_creates_an_empty_file() {
    let t = alice_all(|_| {}).await;
    let r = lock(&t, "/dav/new.txt", ALICE).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    assert!(header_of(&r, "lock-token").starts_with("<opaquelocktoken:"));
    let body = r.text().await.unwrap();
    assert_eq!(href_in(&body, "lockroot").as_deref(), Some("/dav/new.txt"));
    assert_eq!(std::fs::read(t.path("new.txt")).unwrap(), b"");
    // The folder holds nothing else, no part file.
    let names: Vec<_> = std::fs::read_dir(t.root_path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["new.txt"]);
}

#[tokio::test]
async fn a_missing_parent_is_409_and_nothing_stays_locked() {
    let t = alice_all(|_| {}).await;
    let r = lock(&t, "/dav/no/such/a.txt", ALICE).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert!(!t.path("no").exists());
    // The failed create released its lock: a later one on the same path is not 423.
    t.mkdir("no/such");
    let r = lock(&t, "/dav/no/such/a.txt", ALICE).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
}

#[tokio::test]
async fn a_hidden_file_is_never_locked_or_replaced() {
    // A hidden name is a refused create, never a lock on (or replace of) the hidden file.
    let t = alice_all(|c| c.dotfiles = false).await;
    t.write(".env", b"secret");
    let r = lock(&t, "/dav/.env", ALICE).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(std::fs::read(t.path(".env")).unwrap(), b"secret");
}

#[tokio::test]
async fn reserved_probe_and_part_names_are_403_and_create_nothing() {
    let t = alice_all(|_| {}).await;
    t.mkdir("d");
    for path in [
        "/dav/dav/x.txt",
        "/dav/__serv/x.txt",
        "/dav/.DS_Store",
        "/dav/d/._x.txt",
        "/dav/d/.serv-upload-abc.part",
    ] {
        let r = lock(&t, path, ALICE).send().await.unwrap();
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{path}");
    }
    assert!(!t.path("dav").exists());
    assert!(!t.path("__serv").exists());
    assert!(!t.path(".DS_Store").exists());
    assert_eq!(std::fs::read_dir(t.path("d")).unwrap().count(), 0);
}

#[tokio::test]
async fn a_trailing_slash_on_a_missing_path_is_400() {
    let t = alice_all(|_| {}).await;
    let r = lock(&t, "/dav/newdir/", ALICE).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert!(!t.path("newdir").exists());
}

#[tokio::test]
async fn a_locked_path_cannot_be_locked_again() {
    let t = both_all().await;
    t.write("a.txt", b"x");
    let r = lock(&t, "/dav/a.txt", ALICE).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    for who in [ALICE, BOB] {
        let r = lock(&t, "/dav/a.txt", who).send().await.unwrap();
        assert_eq!(r.status(), StatusCode::LOCKED, "{who:?}");
        assert_eq!(error_of(r).await, "locked");
    }
}

#[tokio::test]
async fn a_deep_folder_lock_covers_what_is_below_and_a_shallow_one_does_not() {
    let t = both_all().await;
    t.write("deep/a.txt", b"x");
    t.write("shallow/a.txt", b"x");
    let r = lock(&t, "/dav/deep/", ALICE).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let r = lock(&t, "/dav/deep/a.txt", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::LOCKED);
    // A missing file under it is blocked too: it would change the locked tree.
    let r = lock(&t, "/dav/deep/new.txt", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::LOCKED);
    assert!(!t.path("deep/new.txt").exists());

    let r = lock(&t, "/dav/shallow/", ALICE)
        .header("depth", "0")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    // A file in a depth-0 locked folder can be locked (it isn't covered), but a new member of
    // the folder can't be made.
    let r = lock(&t, "/dav/shallow/a.txt", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let r = lock(&t, "/dav/shallow/new.txt", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::LOCKED);
    assert!(!t.path("shallow/new.txt").exists());
}

#[tokio::test]
async fn a_deep_lock_over_a_locked_file_below_is_423() {
    let t = both_all().await;
    t.write("d/a.txt", b"x");
    let r = lock(&t, "/dav/d/a.txt", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let r = lock(&t, "/dav/d/", ALICE).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::LOCKED);
}

#[tokio::test]
async fn a_refresh_keeps_the_token_and_restarts_the_clock() {
    let t = alice_all(|_| {}).await;
    t.write("a.txt", b"x");
    let r = lock(&t, "/dav/a.txt", ALICE)
        .header("timeout", "Second-100")
        .send()
        .await
        .unwrap();
    let token = token_of(&r);
    let r = t
        .client
        .request(method("LOCK"), t.at("/dav/a.txt"))
        .basic_auth(ALICE.0, Some(ALICE.1))
        .header("if", format!("(<{token}>)"))
        .header("timeout", "Second-900")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert!(r.headers().get("lock-token").is_none());
    let body = r.text().await.unwrap();
    assert_eq!(href_in(&body, "locktoken").as_deref(), Some(token.as_str()));
    assert_eq!(text_of(&body, "timeout").as_deref(), Some("Second-900"));
}

#[tokio::test]
async fn a_refresh_needs_a_live_lock_of_the_callers_own() {
    let t = both_all().await;
    t.write("a.txt", b"x");
    let token = token_of(&lock(&t, "/dav/a.txt", ALICE).send().await.unwrap());
    let refresh = |who: (&str, &str), if_value: Option<String>| {
        let mut b = t
            .client
            .request(method("LOCK"), t.at("/dav/a.txt"))
            .basic_auth(who.0, Some(who.1));
        if let Some(v) = if_value {
            b = b.header("if", v);
        }
        b
    };
    // No `If` at all: nothing says what to refresh.
    let r = refresh(ALICE, None).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    // Another user's token is not theirs to refresh.
    let r = refresh(BOB, Some(format!("(<{token}>)")))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::PRECONDITION_FAILED);
    // A token no lock has.
    let r = refresh(ALICE, Some("(<opaquelocktoken:nope>)".into()))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::PRECONDITION_FAILED);
    // A malformed header.
    let r = refresh(ALICE, Some("garbage".into())).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn timeouts_are_honoured_capped_and_defaulted() {
    let t = alice_all(|_| {}).await;
    for (i, (header, want)) in [
        (Some("Second-45"), "Second-45"),
        (Some("Second-99999"), "Second-3600"),
        (Some("Infinite"), "Second-3600"),
        (Some("Infinite, Second-4100000000"), "Second-3600"),
        (Some("Second-30, Infinite"), "Second-30"),
        (Some("garbage"), "Second-600"),
        (None, "Second-600"),
    ]
    .into_iter()
    .enumerate()
    {
        let path = format!("/dav/t{i}.txt");
        let mut b = lock(&t, &path, ALICE);
        if let Some(h) = header {
            b = b.header("timeout", h);
        }
        let r = b.send().await.unwrap();
        assert_eq!(r.status(), StatusCode::CREATED, "{header:?}");
        let body = r.text().await.unwrap();
        assert_eq!(
            text_of(&body, "timeout").as_deref(),
            Some(want),
            "{header:?}"
        );
    }
}

#[tokio::test]
async fn an_expired_lock_frees_the_path() {
    let t = both_all().await;
    t.write("a.txt", b"x");
    let r = lock(&t, "/dav/a.txt", ALICE)
        .header("timeout", "Second-1")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let r = lock(&t, "/dav/a.txt", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::LOCKED);
    tokio::time::sleep(Duration::from_millis(1300)).await;
    let r = lock(&t, "/dav/a.txt", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_lock_is_checked_before_parsing_lockinfo() {
    let t = both_all().await;
    t.write("a.txt", b"x");
    let r = lock(&t, "/dav/a.txt", ALICE).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);

    let r = lock(&t, "/dav/a.txt", BOB)
        .body("not xml")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::LOCKED);
    assert_eq!(error_of(r).await, "locked");
}

#[tokio::test]
async fn an_interrupted_lock_body_is_400() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let t = alice_all(|_| {}).await;
    t.write("a.txt", b"x");
    let addr = t.url.trim_start_matches("http://");
    let mut socket = tokio::net::TcpStream::connect(addr).await.unwrap();
    let request = format!(
        "LOCK /dav/a.txt HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\
         Authorization: Basic YWxpY2U6cHctYQ==\r\nContent-Length: 1024\r\n\r\n{LOCKINFO}"
    );
    socket.write_all(request.as_bytes()).await.unwrap();
    socket.shutdown().await.unwrap();

    let mut response = String::new();
    tokio::time::timeout(Duration::from_secs(5), socket.read_to_string(&mut response))
        .await
        .expect("LOCK response")
        .unwrap();
    assert!(response.starts_with("HTTP/1.1 400 "), "{response:?}");
}

#[tokio::test]
async fn bad_requests_are_400_413() {
    let t = alice_all(|_| {}).await;
    t.write("a.txt", b"x");
    let send = |body: String| {
        t.client
            .request(method("LOCK"), t.at("/dav/a.txt"))
            .basic_auth(ALICE.0, Some(ALICE.1))
            .body(body)
    };
    // A shared lock.
    let r = send(
        r#"<D:lockinfo xmlns:D="DAV:"><D:lockscope><D:shared/></D:lockscope><D:locktype><D:write/></D:locktype></D:lockinfo>"#
            .into(),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    // Not XML, and the wrong root.
    for body in ["not xml at all", "<a/>", "<D:lockinfo xmlns:D=\"DAV:\">"] {
        let r = send(body.into()).send().await.unwrap();
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{body}");
    }
    // An owner past 1024 bytes.
    let owner = "o".repeat(1025);
    let r = send(format!(
        r#"<D:lockinfo xmlns:D="DAV:"><D:lockscope><D:exclusive/></D:lockscope><D:locktype><D:write/></D:locktype><D:owner>{owner}</D:owner></D:lockinfo>"#
    ))
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    // A body over 64 KiB.
    let big = format!("<!-- {} -->{LOCKINFO}", "x".repeat(70 * 1024));
    let r = send(big).send().await;
    common::assert_refused(r, StatusCode::PAYLOAD_TOO_LARGE, "a LOCK body over 64 KiB");
    // Depth: 1 is not a lock depth, and neither is a bad one.
    for depth in ["1", "2"] {
        let r = lock(&t, "/dav/a.txt", ALICE)
            .header("depth", depth)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "depth {depth}");
    }
    // None of those took a lock.
    let r = lock(&t, "/dav/a.txt", ALICE).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
}

#[tokio::test]
async fn unlock_releases_the_lock_and_frees_the_path() {
    let t = both_all().await;
    t.write("a.txt", b"x");
    let token = token_of(&lock(&t, "/dav/a.txt", ALICE).send().await.unwrap());
    let r = unlock(&t, "/dav/a.txt", ALICE, &token)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let r = lock(&t, "/dav/a.txt", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    // Gone: the same token again names nothing.
    let r = unlock(&t, "/dav/a.txt", ALICE, &token)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn unlock_can_name_a_path_below_a_deep_lock() {
    let t = alice_all(|_| {}).await;
    t.write("d/a.txt", b"x");
    let token = token_of(&lock(&t, "/dav/d/", ALICE).send().await.unwrap());
    let r = unlock(&t, "/dav/d/a.txt", ALICE, &token)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let r = lock(&t, "/dav/d/", ALICE).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
}

#[tokio::test]
async fn unlock_refuses_a_wrong_token_another_user_and_a_bad_header() {
    let t = both_all().await;
    t.write("a.txt", b"x");
    t.write("b.txt", b"x");
    let token = token_of(&lock(&t, "/dav/a.txt", ALICE).send().await.unwrap());
    // A token that names no lock, and a real one on the wrong path.
    let r = unlock(&t, "/dav/a.txt", ALICE, "opaquelocktoken:nope")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    let r = unlock(&t, "/dav/b.txt", ALICE, &token)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    // Another user's token is no key.
    let r = unlock(&t, "/dav/a.txt", BOB, &token).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    // Missing, unbracketed and empty headers.
    let r = t
        .client
        .request(method("UNLOCK"), t.at("/dav/a.txt"))
        .basic_auth(ALICE.0, Some(ALICE.1))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    for bad in [token.as_str(), "<>"] {
        let r = t
            .client
            .request(method("UNLOCK"), t.at("/dav/a.txt"))
            .basic_auth(ALICE.0, Some(ALICE.1))
            .header("lock-token", bad)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{bad}");
    }
    // The lock survived all of it.
    let r = lock(&t, "/dav/a.txt", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::LOCKED);
}

#[tokio::test]
async fn a_caller_with_no_write_op_in_the_folder_is_403() {
    let t = server(
        &["drop", "other"],
        vec![
            rule("/", &[("alice", "all"), ("bob", "read")]),
            rule("/drop", &[("bob", "upload")]),
        ],
        |_| {},
    )
    .await;
    t.write("other/a.txt", b"x");
    // Where bob may upload he can lock, existing file or new.
    t.write("drop/e.txt", b"x");
    let r = lock(&t, "/dav/drop/e.txt", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let r = lock(&t, "/dav/drop/new.txt", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    // Elsewhere he holds only read: no lock on an existing file, no file made.
    let r = lock(&t, "/dav/other/a.txt", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let existing_refusal = r.text().await.unwrap();
    let r = lock(&t, "/dav/other/new.txt", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(r.text().await.unwrap(), existing_refusal);
    assert!(!t.path("other/new.txt").exists());
    // And alice's lock there is none of his to remove.
    let token = token_of(&lock(&t, "/dav/other/a.txt", ALICE).send().await.unwrap());
    let r = unlock(&t, "/dav/other/a.txt", BOB, &token)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn creating_by_lock_needs_upload_or_edit() {
    let t = server(
        &["m", "e", "u"],
        vec![
            rule("/", &[("alice", "all")]),
            rule("/m", &[("bob", "mkdir")]),
            rule("/e", &[("bob", "edit")]),
            rule("/u", &[("bob", "upload")]),
        ],
        |_| {},
    )
    .await;
    // `mkdir` is a write op, so the door is open, but it is not what makes a file.
    let r = lock(&t, "/dav/m/a.txt", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert!(!t.path("m/a.txt").exists());
    for dir in ["e", "u"] {
        let r = lock(&t, &format!("/dav/{dir}/a.txt"), BOB)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::CREATED, "{dir}");
        assert_eq!(std::fs::read(t.path(&format!("{dir}/a.txt"))).unwrap(), b"");
    }
}

#[tokio::test]
async fn refused_lock_creation_leaves_the_path_available_for_put() {
    let t = server(
        &["folder"],
        vec![
            rule("/", &[("alice", "all")]),
            rule("/folder", &[("alice", "all"), ("bob", "mkdir")]),
        ],
        |_| {},
    )
    .await;
    let folder = "/dav/folder/";
    let path = "/dav/folder/a.txt";
    let r = lock(&t, folder, ALICE).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let token = token_of(&r);

    let r = lock(&t, path, BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert!(!t.path("folder/a.txt").exists());
    let r = unlock(&t, folder, ALICE, &token).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);

    let r = t
        .client
        .put(t.at(path))
        .basic_auth(ALICE.0, Some(ALICE.1))
        .body("hello")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    assert_eq!(std::fs::read(t.path("folder/a.txt")).unwrap(), b"hello");
}

#[tokio::test]
async fn a_lock_on_something_the_caller_cannot_read_is_refused() {
    let t = server(
        &["secret"],
        vec![
            rule("/", &[("alice", "all"), ("bob", "all")]),
            rule("/secret", &[("alice", "all")]),
        ],
        |_| {},
    )
    .await;
    t.write("secret/a.txt", b"x");
    let r = lock(&t, "/dav/secret/a.txt", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(std::fs::read(t.path("secret/a.txt")).unwrap(), b"x");
}

#[tokio::test]
async fn the_door_is_closed_to_callers_who_may_not_write() {
    let t = alice_all(|_| {}).await;
    t.write("a.txt", b"x");
    let token = token_of(&lock(&t, "/dav/a.txt", ALICE).send().await.unwrap());
    // bob reads only; anonymous is refused at the gate once users exist.
    let r = lock(&t, "/dav/a.txt", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::METHOD_NOT_ALLOWED);
    let r = lock(&t, "/dav/new.txt", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert!(!t.path("new.txt").exists());
    let r = unlock(&t, "/dav/a.txt", BOB, &token).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::METHOD_NOT_ALLOWED);
    let r = t
        .client
        .request(method("LOCK"), t.at("/dav/a.txt"))
        .body(LOCKINFO)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_door_is_closed_when_nobody_may_write() {
    let t = server(&[], vec![rule("/", &[("alice", "read")])], |_| {}).await;
    t.write("a.txt", b"x");
    let r = lock(&t, "/dav/a.txt", ALICE).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::METHOD_NOT_ALLOWED);
    let r = unlock(&t, "/dav/a.txt", ALICE, "opaquelocktoken:x")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn a_cross_origin_lock_is_refused() {
    let t = alice_all(|_| {}).await;
    t.write("a.txt", b"x");
    let r = lock(&t, "/dav/a.txt", ALICE)
        .header("origin", "http://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = lock(&t, "/dav/a.txt", ALICE)
        .header("sec-fetch-site", "cross-site")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn the_lockroot_and_location_carry_the_path_prefix_and_encoding() {
    let t = alice_all(|c| c.path_prefix = PathPrefix::parse("/files").unwrap()).await;
    t.mkdir("my dir");
    let r = lock(&t, "/files/dav/my%20dir/n%C3%A9w.txt", ALICE)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    let body = r.text().await.unwrap();
    assert_eq!(
        href_in(&body, "lockroot").as_deref(),
        Some("/files/dav/my%20dir/n%C3%A9w.txt")
    );
    assert!(t.path("my dir/néw.txt").exists());
}

#[tokio::test]
async fn a_folder_lock_needs_a_write_op_in_the_folder_itself() {
    let t = server(
        &["drop/ro", "drop/sub"],
        vec![
            rule("/", &[("alice", "all"), ("bob", "read")]),
            rule("/drop", &[("bob", "upload")]),
            rule("/drop/ro", &[("bob", "read")]),
        ],
        |_| {},
    )
    .await;
    t.write("drop/ro/a.txt", b"x");
    // `ro` is read-only for bob; `drop` above it lets him upload. A lock reaching everything
    // below `ro` would block writes he has no say in, so the default (infinity) lock is refused...
    let r = lock(&t, "/dav/drop/ro/", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    // ...the same as an explicit one, and a lock on the file inside, where he holds nothing.
    let r = lock(&t, "/dav/drop/ro/", BOB)
        .header("depth", "infinity")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = lock(&t, "/dav/drop/ro/a.txt", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    // A shallow lock still controls the folder's membership.
    for path in ["/dav/drop/ro/", "/dav/drop/ro"] {
        let r = lock(&t, path, BOB)
            .header("depth", "0")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{path}");
    }
    // Where he holds a write op in the folder itself, a deep lock is fine.
    let r = lock(&t, "/dav/drop/sub/", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
}

#[tokio::test]
async fn the_lockroot_of_a_folder_lock_ends_in_a_slash() {
    let t = alice_all(|_| {}).await;
    t.mkdir("dir");
    t.write("f.txt", b"x");
    for (path, root) in [("/dav/dir/", "/dav/dir/"), ("/dav/f.txt", "/dav/f.txt")] {
        let r = lock(&t, path, ALICE).send().await.unwrap();
        assert_eq!(r.status(), StatusCode::OK, "{path}");
        let body = r.text().await.unwrap();
        assert_eq!(href_in(&body, "lockroot").as_deref(), Some(root), "{path}");
    }
    // `lockdiscovery` names the same root.
    let r = t
        .client
        .request(method("PROPFIND"), t.at("/dav/dir/"))
        .basic_auth(ALICE.0, Some(ALICE.1))
        .header("depth", "0")
        .send()
        .await
        .unwrap();
    let body = r.text().await.unwrap();
    assert_eq!(href_in(&body, "lockroot").as_deref(), Some("/dav/dir/"));
}

#[tokio::test]
async fn each_caller_has_a_separate_lock_budget() {
    let t = both_all().await;
    for i in 0..256 {
        let name = format!("file-{i}");
        t.write(&name, b"x");
        let r = lock(&t, &format!("/dav/{name}"), ALICE)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK, "{name}");
    }
    t.write("extra", b"x");
    let r = lock(&t, "/dav/extra", ALICE).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::INSUFFICIENT_STORAGE);
    assert_eq!(error_of(r).await, "too_many_locks");
    let r = lock(&t, "/dav/extra", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_zero_timeout_grants_a_live_lock() {
    let t = both_all().await;
    t.write("a.txt", b"x");
    let r = lock(&t, "/dav/a.txt", ALICE)
        .header("timeout", "Second-0")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let body = r.text().await.unwrap();
    assert_eq!(text_of(&body, "timeout").as_deref(), Some("Second-600"));
    let r = lock(&t, "/dav/a.txt", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::LOCKED);
}

#[cfg(unix)]
async fn lock_whose_owner_lost_write_access() -> (TestServer, String) {
    use std::os::unix::fs::symlink;

    let t = server(
        &["writable", "read-only"],
        vec![
            rule("/", &[("alice", "all")]),
            rule("/read-only", &[("alice", "read")]),
        ],
        |_| {},
    )
    .await;
    t.write("writable/a.txt", b"x");
    t.write("read-only/a.txt", b"x");
    symlink("writable", t.path("alias")).unwrap();
    let r = lock(&t, "/dav/alias/a.txt", ALICE).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let token = token_of(&r);
    std::fs::remove_file(t.path("alias")).unwrap();
    symlink("read-only", t.path("alias")).unwrap();
    (t, token)
}

#[cfg(unix)]
#[tokio::test]
async fn refresh_requires_the_owner_to_still_have_write_access() {
    let (t, token) = lock_whose_owner_lost_write_access().await;
    let r = t
        .client
        .request(method("LOCK"), t.at("/dav/alias/a.txt"))
        .basic_auth(ALICE.0, Some(ALICE.1))
        .header("if", format!("(<{token}>)"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
}

#[cfg(unix)]
#[tokio::test]
async fn unlock_requires_the_owner_to_still_have_write_access() {
    let (t, token) = lock_whose_owner_lost_write_access().await;
    let r = unlock(&t, "/dav/alias/a.txt", ALICE, &token)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
}
