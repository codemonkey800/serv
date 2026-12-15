//! Locks across the write verbs of `/dav/`: what a lock blocks, which token releases it, and
//! the save sequences of Finder and Windows. `LOCK` and `UNLOCK` themselves are in
//! `dav_lock.rs`; each verb's own behaviour is in its own file.
//!
//! Servers here define alice and bob. A request that touches a locked path without the lock's
//! token in its `If` header is a 423; a token that names no lock at that path makes the `If`
//! condition false, which is a 412 (D24); another user's token is a 423 (D23).

mod common;

use common::{TestServer, spawn};
use reqwest::{Method, RequestBuilder, Response, StatusCode};
use serde_json::Value;
use serv::access::FileRule;

const ALICE: (&str, &str) = ("alice", "pw-a");
const BOB: (&str, &str) = ("bob", "pw-b");

const LOCKINFO: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<D:lockinfo xmlns:D="DAV:">
  <D:lockscope><D:exclusive/></D:lockscope>
  <D:locktype><D:write/></D:locktype>
</D:lockinfo>"#;

const PROPS: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<D:propertyupdate xmlns:D="DAV:" xmlns:Z="urn:schemas-microsoft-com:">
  <D:set><D:prop><Z:Win32LastModifiedTime>Mon, 01 Jan 2024 00:00:00 GMT</Z:Win32LastModifiedTime></D:prop></D:set>
</D:propertyupdate>"#;

fn method(name: &str) -> Method {
    Method::from_bytes(name.as_bytes()).unwrap()
}

fn rule(path: &str, allow: &[(&str, &str)]) -> FileRule {
    FileRule::new(path, allow)
}

async fn server(dirs: &[&str], rules: Vec<FileRule>) -> TestServer {
    spawn(|c| {
        for d in dirs {
            std::fs::create_dir_all(c.root.join(d)).unwrap();
        }
        c.webdav = true;
        c.auth = vec!["alice:pw-a".into(), "bob:pw-b".into()];
        c.file_access = rules;
    })
    .await
}

/// alice and bob may both do everything.
async fn both_all() -> TestServer {
    server(&[], vec![rule("/", &[("alice", "all"), ("bob", "all")])]).await
}

/// `verb` at `path` as `who`.
fn call(t: &TestServer, verb: &str, path: &str, who: (&str, &str)) -> RequestBuilder {
    t.client
        .request(method(verb), t.at(path))
        .basic_auth(who.0, Some(who.1))
}

fn with_if(req: RequestBuilder, if_header: Option<&str>) -> RequestBuilder {
    match if_header {
        Some(v) => req.header("if", v),
        None => req,
    }
}

/// A `LOCK` with `Depth: depth` (`None`: the default, infinity); gives the token.
async fn lock(t: &TestServer, path: &str, who: (&str, &str), depth: Option<&str>) -> String {
    let mut req = call(t, "LOCK", path, who).body(LOCKINFO);
    if let Some(d) = depth {
        req = req.header("depth", d);
    }
    let r = req.send().await.unwrap();
    assert!(r.status().is_success(), "LOCK {path}: {}", r.status());
    token_of(&r)
}

fn token_of(r: &Response) -> String {
    r.headers()["lock-token"]
        .to_str()
        .unwrap()
        .trim_matches(|c| c == '<' || c == '>')
        .to_string()
}

async fn error_of(r: Response) -> String {
    let v: Value = r.json().await.expect("error JSON");
    v["error"].as_str().expect("error code").to_string()
}

/// `(<token>)`.
fn untagged(token: &str) -> String {
    format!("(<{token}>)")
}

/// `<url of path> (<token>)`.
fn tagged(t: &TestServer, path: &str, token: &str) -> String {
    format!("<{}> (<{token}>)", t.at(path))
}

const UNKNOWN: &str = "opaquelocktoken:00000000-0000-4000-8000-000000000000";

fn read(t: &TestServer, rel: &str) -> Option<String> {
    std::fs::read_to_string(t.path(rel)).ok()
}

fn exists(t: &TestServer, rel: &str) -> bool {
    std::fs::symlink_metadata(t.path(rel)).is_ok()
}

/// The write verbs that name `a.txt` (locked) in one role or another, with a free `c.txt` as
/// the other end of a `MOVE` or `COPY`. `LOCK` is the one that can't succeed under a lock.
const ON_A: [&str; 7] = [
    "put",
    "delete",
    "move-source",
    "move-destination",
    "copy-destination",
    "proppatch",
    "lock",
];

fn on_a(t: &TestServer, case: &str, who: (&str, &str)) -> RequestBuilder {
    match case {
        "put" => call(t, "PUT", "/dav/a.txt", who).body("new"),
        "delete" => call(t, "DELETE", "/dav/a.txt", who),
        "move-source" => call(t, "MOVE", "/dav/a.txt", who).header("destination", "/dav/moved.txt"),
        "move-destination" => {
            call(t, "MOVE", "/dav/c.txt", who).header("destination", "/dav/a.txt")
        }
        "copy-destination" => {
            call(t, "COPY", "/dav/c.txt", who).header("destination", "/dav/a.txt")
        }
        "proppatch" => call(t, "PROPPATCH", "/dav/a.txt", who).body(PROPS),
        "lock" => call(t, "LOCK", "/dav/a.txt", who).body(LOCKINFO),
        other => panic!("no case {other}"),
    }
}

/// What a case answers once the lock is satisfied.
fn done(case: &str) -> StatusCode {
    match case {
        "put" | "move-destination" | "copy-destination" | "delete" => StatusCode::NO_CONTENT,
        "move-source" => StatusCode::CREATED,
        "proppatch" => StatusCode::MULTI_STATUS,
        other => panic!("{other} never succeeds under a lock"),
    }
}

/// A server with alice's lock on `/a.txt` (and a free `/c.txt`), and the lock's token.
async fn locked_file() -> (TestServer, String) {
    let t = both_all().await;
    t.write("a.txt", b"old");
    t.write("c.txt", b"other");
    let token = lock(&t, "/dav/a.txt", ALICE, Some("0")).await;
    (t, token)
}

#[tokio::test]
async fn every_write_verb_is_423_on_a_locked_file_without_its_token() {
    for case in ON_A {
        let (t, _token) = locked_file().await;
        // Not even the owner gets in without the token; no one else does either.
        for who in [ALICE, BOB] {
            let r = on_a(&t, case, who).send().await.unwrap();
            assert_eq!(r.status(), StatusCode::LOCKED, "{case} as {}", who.0);
            assert_eq!(error_of(r).await, "locked", "{case}");
        }
        // Nothing changed.
        assert_eq!(read(&t, "a.txt").as_deref(), Some("old"), "{case}");
        assert_eq!(read(&t, "c.txt").as_deref(), Some("other"), "{case}");
        assert!(!exists(&t, "moved.txt"), "{case}");
    }
}

#[tokio::test]
async fn an_unknown_token_is_412_and_another_users_token_is_423() {
    for case in ON_A {
        let (t, token) = locked_file().await;
        // A token that names no lock there: the `If` condition is false (D24).
        let r = with_if(on_a(&t, case, ALICE), Some(&untagged(UNKNOWN)))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::PRECONDITION_FAILED, "{case}");
        // The right token from the wrong user: the condition holds, the lock isn't his (D23).
        for form in [untagged(&token), tagged(&t, "/dav/a.txt", &token)] {
            let r = with_if(on_a(&t, case, BOB), Some(&form))
                .send()
                .await
                .unwrap();
            // An untagged list is about the request URL. For a `MOVE` or `COPY` onto the
            // locked file that is the source, which the lock doesn't cover: no list holds.
            if case.ends_with("destination") && !form.starts_with('<') {
                assert_eq!(r.status(), StatusCode::PRECONDITION_FAILED, "{case}");
                continue;
            }
            assert_eq!(r.status(), StatusCode::LOCKED, "{case} with {form}");
            assert_eq!(error_of(r).await, "locked", "{case}");
        }
        assert_eq!(read(&t, "a.txt").as_deref(), Some("old"), "{case}");
        assert_eq!(read(&t, "c.txt").as_deref(), Some("other"), "{case}");
        assert!(!exists(&t, "moved.txt"), "{case}");
    }
}

#[tokio::test]
async fn the_owners_token_lets_every_verb_through_untagged_or_tagged() {
    for case in ON_A.into_iter().filter(|c| *c != "lock") {
        for tagged_form in [false, true] {
            let (t, token) = locked_file().await;
            // An untagged list is about the request URL; a tagged one names the locked file,
            // which for a `MOVE` or `COPY` onto it is not the request URL.
            let form = if tagged_form {
                tagged(&t, "/dav/a.txt", &token)
            } else if case.ends_with("destination") {
                // The request URL is `c.txt`; the token covers `a.txt` only.
                continue;
            } else {
                untagged(&token)
            };
            let r = with_if(on_a(&t, case, ALICE), Some(&form))
                .send()
                .await
                .unwrap();
            assert_eq!(r.status(), done(case), "{case} with {form}");
        }
    }
}

#[tokio::test]
async fn locking_again_is_423_even_with_the_token_and_a_refresh_needs_the_owner() {
    let (t, token) = locked_file().await;
    // The same owner, token in hand: a second exclusive lock on a locked file is still 423.
    let r = with_if(on_a(&t, "lock", ALICE), Some(&untagged(&token)))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::LOCKED);
    // A refresh (no body) by the owner works; by another user the token is not his lock (412).
    let refresh = |who| {
        call(&t, "LOCK", "/dav/a.txt", who)
            .header("if", untagged(&token))
            .header("timeout", "Second-300")
    };
    let r = refresh(ALICE).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let r = refresh(BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::PRECONDITION_FAILED);
}

#[tokio::test]
async fn a_lock_on_the_parent_folder_blocks_a_new_member_only_at_depth_zero() {
    let t = both_all().await;
    t.mkdir("d");
    t.write("d/a.txt", b"old");
    t.write("c.txt", b"other");
    let token = lock(&t, "/dav/d", ALICE, Some("0")).await;
    // A Depth 0 folder lock guards the folder's membership: nothing is added or removed.
    let blocked = [
        call(&t, "PUT", "/dav/d/new.txt", BOB).body("x"),
        call(&t, "MKCOL", "/dav/d/sub", BOB),
        call(&t, "DELETE", "/dav/d/a.txt", BOB),
        call(&t, "MOVE", "/dav/d/a.txt", BOB).header("destination", "/dav/d/b.txt"),
        call(&t, "MOVE", "/dav/d/a.txt", BOB).header("destination", "/dav/out.txt"),
        call(&t, "MOVE", "/dav/c.txt", BOB).header("destination", "/dav/d/in.txt"),
        call(&t, "COPY", "/dav/c.txt", BOB).header("destination", "/dav/d/in.txt"),
        call(&t, "LOCK", "/dav/d/new.txt", BOB).body(LOCKINFO),
    ];
    for req in blocked {
        let r = req.send().await.unwrap();
        assert_eq!(r.status(), StatusCode::LOCKED);
    }
    assert!(!exists(&t, "d/new.txt") && !exists(&t, "d/sub") && !exists(&t, "d/in.txt"));
    assert_eq!(read(&t, "d/a.txt").as_deref(), Some("old"));
    // ...but the content of a file inside is not the folder's business.
    let r = call(&t, "PUT", "/dav/d/a.txt", BOB)
        .body("edited")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let r = call(&t, "PROPPATCH", "/dav/d/a.txt", BOB)
        .body(PROPS)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::MULTI_STATUS);
    let r = call(&t, "LOCK", "/dav/d/a.txt", BOB)
        .body(LOCKINFO)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(read(&t, "d/a.txt").as_deref(), Some("edited"));
    // Someone else's use of the token changes nothing.
    let r = with_if(
        call(&t, "MKCOL", "/dav/d/sub", BOB),
        Some(&tagged(&t, "/dav/d", &token)),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), StatusCode::LOCKED);
    // The folder's owner, with the token for the folder, may add a member (tagged: the token
    // names the folder, not the new file).
    let r = with_if(
        call(&t, "PUT", "/dav/d/new.txt", ALICE).body("x"),
        Some(&tagged(&t, "/dav/d", &token)),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    let r = with_if(
        call(&t, "MKCOL", "/dav/d/sub", ALICE),
        Some(&tagged(&t, "/dav/d", &token)),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
}

#[tokio::test]
async fn a_deep_folder_lock_blocks_writes_anywhere_below() {
    let t = both_all().await;
    t.mkdir("d/sub");
    t.write("d/sub/a.txt", b"old");
    t.write("d/e.txt", b"old");
    t.write("c.txt", b"other");
    let token = lock(&t, "/dav/d", ALICE, None).await;
    let blocked = [
        call(&t, "PUT", "/dav/d/e.txt", BOB).body("x"),
        call(&t, "PUT", "/dav/d/sub/a.txt", BOB).body("x"),
        call(&t, "PUT", "/dav/d/sub/new.txt", BOB).body("x"),
        call(&t, "MKCOL", "/dav/d/sub/deeper", BOB),
        call(&t, "DELETE", "/dav/d/sub/a.txt", BOB),
        call(&t, "DELETE", "/dav/d/sub", BOB),
        call(&t, "MOVE", "/dav/d/sub/a.txt", BOB).header("destination", "/dav/out.txt"),
        call(&t, "MOVE", "/dav/c.txt", BOB).header("destination", "/dav/d/sub/in.txt"),
        call(&t, "COPY", "/dav/c.txt", BOB).header("destination", "/dav/d/sub/in.txt"),
        call(&t, "PROPPATCH", "/dav/d/sub/a.txt", BOB).body(PROPS),
        call(&t, "LOCK", "/dav/d/sub/a.txt", BOB).body(LOCKINFO),
        call(&t, "LOCK", "/dav/d/sub/new.txt", BOB).body(LOCKINFO),
    ];
    for req in blocked {
        let r = req.send().await.unwrap();
        assert_eq!(r.status(), StatusCode::LOCKED);
    }
    assert_eq!(read(&t, "d/sub/a.txt").as_deref(), Some("old"));
    assert!(!exists(&t, "d/sub/new.txt") && !exists(&t, "out.txt"));
    // Reading is never blocked.
    let r = call(&t, "GET", "/dav/d/sub/a.txt", BOB)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    // The owner with the folder's token (untagged: it covers the file in the request URL).
    let form = untagged(&token);
    let r = with_if(
        call(&t, "PUT", "/dav/d/sub/new.txt", ALICE).body("x"),
        Some(&form),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    let r = with_if(
        call(&t, "PUT", "/dav/d/e.txt", ALICE).body("x"),
        Some(&form),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let r = with_if(call(&t, "MKCOL", "/dav/d/sub/deeper", ALICE), Some(&form))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    // Bob with the same token: still no.
    let r = with_if(call(&t, "PUT", "/dav/d/e.txt", BOB).body("y"), Some(&form))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::LOCKED);
}

#[tokio::test]
async fn deleting_or_moving_a_folder_with_a_locked_file_inside_is_423() {
    let t = both_all().await;
    t.mkdir("d");
    t.write("d/a.txt", b"old");
    let token = lock(&t, "/dav/d/a.txt", ALICE, Some("0")).await;
    for who in [ALICE, BOB] {
        let r = call(&t, "DELETE", "/dav/d", who).send().await.unwrap();
        assert_eq!(r.status(), StatusCode::LOCKED, "DELETE as {}", who.0);
        let r = call(&t, "MOVE", "/dav/d", who)
            .header("destination", "/dav/e")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::LOCKED, "MOVE as {}", who.0);
    }
    // Replacing a folder that holds a locked file is the same removal.
    t.write("src/x.txt", b"x");
    let r = call(&t, "MOVE", "/dav/src", ALICE)
        .header("destination", "/dav/d")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::LOCKED);
    let r = call(&t, "COPY", "/dav/src", ALICE)
        .header("destination", "/dav/d")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::LOCKED);
    assert!(exists(&t, "d/a.txt") && exists(&t, "src/x.txt") && !exists(&t, "e"));
    // An untagged token is about `/dav/d`, which the lock doesn't cover: the condition is
    // false. Only a tagged one names the file.
    let r = with_if(call(&t, "DELETE", "/dav/d", ALICE), Some(&untagged(&token)))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::PRECONDITION_FAILED);
    // Another user's token for it: 423.
    let r = with_if(
        call(&t, "DELETE", "/dav/d", BOB),
        Some(&tagged(&t, "/dav/d/a.txt", &token)),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), StatusCode::LOCKED);
    // The owner's tagged token moves the folder, and the lock does not follow it.
    let r = with_if(
        call(&t, "MOVE", "/dav/d", ALICE).header("destination", "/dav/e"),
        Some(&tagged(&t, "/dav/d/a.txt", &token)),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    let r = call(&t, "PUT", "/dav/e/a.txt", BOB)
        .body("bob's")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    // ...and a fresh lock on the old path is free to take.
    t.mkdir("d");
    let r = call(&t, "LOCK", "/dav/d/a.txt", BOB)
        .body(LOCKINFO)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
}

#[tokio::test]
async fn a_delete_drops_the_locks_at_and_below_the_path() {
    let t = both_all().await;
    t.mkdir("d/sub");
    t.write("d/sub/a.txt", b"old");
    t.write("f.txt", b"old");
    let folder = lock(&t, "/dav/d", ALICE, None).await;
    let file = lock(&t, "/dav/f.txt", ALICE, Some("0")).await;
    // Alice supplies each lock token when requesting deletion.
    let r = with_if(
        call(&t, "DELETE", "/dav/d", ALICE),
        Some(&untagged(&folder)),
    )
    .send()
    .await
    .unwrap();
    if cfg!(unix) {
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
        assert!(!exists(&t, "d"));
    } else {
        assert_eq!(r.status(), StatusCode::CONFLICT);
        assert!(exists(&t, "d/sub/a.txt"));
    }
    let r = with_if(
        call(&t, "DELETE", "/dav/f.txt", ALICE),
        Some(&untagged(&file)),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    // Bob can recreate the deleted paths. A refused deletion keeps the folder's lock.
    t.mkdir("d/sub");
    let r = call(&t, "PUT", "/dav/d/sub/a.txt", BOB)
        .body("new")
        .send()
        .await
        .unwrap();
    if cfg!(unix) {
        assert_eq!(r.status(), StatusCode::CREATED);
    } else {
        assert_eq!(r.status(), StatusCode::LOCKED);
    }
    let r = call(&t, "PUT", "/dav/f.txt", BOB)
        .body("new")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    let r = with_if(
        call(&t, "PUT", "/dav/f.txt", ALICE).body("x"),
        Some(&untagged(&file)),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), StatusCode::PRECONDITION_FAILED);
    let r = call(&t, "UNLOCK", "/dav/f.txt", ALICE)
        .header("lock-token", format!("<{file}>"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn a_move_drops_the_locks_of_the_source_and_of_the_destination_it_replaces() {
    let t = both_all().await;
    t.write("a.txt", b"a");
    t.write("b.txt", b"b");
    t.mkdir("d");
    t.write("d/in.txt", b"in");
    let a = lock(&t, "/dav/a.txt", ALICE, Some("0")).await;
    let b = lock(&t, "/dav/b.txt", ALICE, Some("0")).await;
    let d = lock(&t, "/dav/d", ALICE, None).await;
    // a.txt over b.txt: the request needs both tokens, since both paths are touched.
    let both = format!(
        "{} {}",
        tagged(&t, "/dav/a.txt", &a),
        tagged(&t, "/dav/b.txt", &b)
    );
    let r = with_if(
        call(&t, "MOVE", "/dav/a.txt", ALICE).header("destination", "/dav/b.txt"),
        Some(&both),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    // The source's token alone is not enough for a destination that is locked.
    t.write("a.txt", b"a2");
    let a2 = lock(&t, "/dav/a.txt", ALICE, Some("0")).await;
    let r = with_if(
        call(&t, "MOVE", "/dav/a.txt", ALICE).header("destination", "/dav/d/in.txt"),
        Some(&untagged(&a2)),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), StatusCode::LOCKED);
    // Both locks are gone from a.txt/b.txt: bob writes freely.
    t.write("a.txt", b"fresh");
    let r = call(&t, "PUT", "/dav/b.txt", BOB)
        .body("bob")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let r = call(&t, "DELETE", "/dav/b.txt", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    // A folder lock and everything below it goes with the folder.
    let r = with_if(
        call(&t, "MOVE", "/dav/d", ALICE).header("destination", "/dav/e"),
        Some(&untagged(&d)),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    let r = call(&t, "PUT", "/dav/e/in.txt", BOB)
        .body("bob")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    t.mkdir("d");
    let r = call(&t, "PUT", "/dav/d/new.txt", BOB)
        .body("bob")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
}

#[tokio::test]
async fn a_copy_leaves_every_lock_in_place() {
    let (t, token) = locked_file().await;
    let r = with_if(
        on_a(&t, "copy-destination", ALICE),
        Some(&tagged(&t, "/dav/a.txt", &token)),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(read(&t, "a.txt").as_deref(), Some("other"));
    // The lock is still on the file it covered.
    let r = on_a(&t, "put", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::LOCKED);
    // A locked source is only read: it copies without any token.
    let r = call(&t, "COPY", "/dav/a.txt", BOB)
        .header("destination", "/dav/copy.txt")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
}

#[tokio::test]
async fn the_if_header_with_not_no_lock_and_its_other_forms() {
    let t = both_all().await;
    t.write("free.txt", b"old");
    t.write("a.txt", b"old");
    let token = lock(&t, "/dav/a.txt", ALICE, Some("0")).await;
    let put = |path: &str, who, if_header: &str| {
        call(&t, "PUT", path, who)
            .body("new")
            .header("if", if_header.to_string())
    };
    // `Not <DAV:no-lock>` is true of every resource: on a free file the request goes through,
    // and it does not stand in for a token on a locked one.
    let r = put("/dav/free.txt", BOB, "(Not <DAV:no-lock>)")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let r = put("/dav/a.txt", BOB, "(Not <DAV:no-lock>)")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::LOCKED);
    let r = put("/dav/a.txt", ALICE, "(Not <DAV:no-lock>)")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::LOCKED);
    // With the token in the same list, or in another list of it, the owner passes.
    let r = put(
        "/dav/a.txt",
        ALICE,
        &format!("(<{token}> Not <DAV:no-lock>)"),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let r = put("/dav/a.txt", ALICE, &format!("(<{UNKNOWN}>) (<{token}>)"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    // `<DAV:no-lock>` never names a lock, so a list that needs it can't hold: 412. And a lock
    // that is asked not to exist, `Not <token>`, doesn't free the file either.
    let r = put("/dav/free.txt", BOB, "(<DAV:no-lock>)")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::PRECONDITION_FAILED);
    let r = put("/dav/a.txt", ALICE, &format!("(Not <{token}>)"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::PRECONDITION_FAILED);
    let r = put("/dav/a.txt", ALICE, &format!("(Not <{UNKNOWN}>)"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::LOCKED);
    // Etag conditions: the current one holds, another does not.
    let etag = call(&t, "GET", "/dav/free.txt", BOB)
        .send()
        .await
        .unwrap()
        .headers()["etag"]
        .to_str()
        .unwrap()
        .to_string();
    let r = put("/dav/free.txt", BOB, &format!("([{etag}])"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let r = put("/dav/free.txt", BOB, "([\"nope\"])")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::PRECONDITION_FAILED);
    // A tag on another host names no resource of ours: the list is false.
    let r = put(
        "/dav/free.txt",
        BOB,
        &format!("<http://elsewhere.test/dav/free.txt> (<{token}>)"),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), StatusCode::PRECONDITION_FAILED);
    // Malformed is 400, on every verb that takes the gate, with or without a lock.
    for bad in ["(", "<DAV:no-lock>", "(Not)", "(<a> junk)", "()"] {
        for case in ["put", "delete", "proppatch"] {
            let r = with_if(on_a(&t, case, ALICE), Some(bad))
                .send()
                .await
                .unwrap();
            assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{case} with {bad:?}");
        }
    }
    // Two `If` headers are one too many.
    let r = call(&t, "PUT", "/dav/free.txt", BOB)
        .body("x")
        .header("if", "(Not <DAV:no-lock>)")
        .header("if", "(Not <DAV:no-lock>)")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_lock_blocks_neither_get_nor_propfind_nor_the_fs_api() {
    let t = both_all().await;
    t.mkdir("d");
    t.write("d/a.txt", b"old");
    lock(&t, "/dav/d", ALICE, None).await;
    for who in [ALICE, BOB] {
        let r = call(&t, "GET", "/dav/d/a.txt", who).send().await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(r.text().await.unwrap(), "old");
        let r = call(&t, "HEAD", "/dav/d/a.txt", who).send().await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        for depth in ["0", "1"] {
            let r = call(&t, "PROPFIND", "/dav/d", who)
                .header("depth", depth)
                .send()
                .await
                .unwrap();
            assert_eq!(r.status(), StatusCode::MULTI_STATUS, "Depth {depth}");
        }
    }
    // D28: the `fs/*` API and the raw doors don't look at DAV locks.
    let r = call(
        &t,
        "PUT",
        "/__serv/api/fs/upload?path=/d&name=a.txt&overwrite=1",
        BOB,
    )
    .header("x-serv-write", "1")
    .body("by api")
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(read(&t, "d/a.txt").as_deref(), Some("by api"));
    let r = call(&t, "POST", "/__serv/api/fs/mkdir", BOB)
        .header("x-serv-write", "1")
        .json(&serde_json::json!({"path": "/d", "name": "made"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert!(t.path("d/made").is_dir());
}

#[tokio::test]
async fn unlocking_frees_the_path_and_an_expired_lock_does_too() {
    let (t, token) = locked_file().await;
    let r = on_a(&t, "put", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::LOCKED);
    let r = call(&t, "UNLOCK", "/dav/a.txt", ALICE)
        .header("lock-token", format!("<{token}>"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let r = on_a(&t, "put", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    // A one-second lock lapses on its own.
    let r = call(&t, "LOCK", "/dav/c.txt", ALICE)
        .header("timeout", "Second-1")
        .body(LOCKINFO)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let r = call(&t, "DELETE", "/dav/c.txt", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::LOCKED);
    tokio::time::sleep(std::time::Duration::from_millis(1300)).await;
    let r = call(&t, "DELETE", "/dav/c.txt", BOB).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
}

/// `/` is read-only to bob, who may upload (and read) in `/drop` only: no `delete`, no `edit`.
async fn drop_box(bob_reads: bool) -> TestServer {
    let mut drop = vec![("alice", "all"), ("bob", "upload")];
    if bob_reads {
        drop.push(("bob", "read"));
    }
    server(
        &["drop"],
        vec![
            rule("/", &[("alice", "all"), ("bob", "read")]),
            rule("/drop", &drop),
        ],
    )
    .await
}

#[tokio::test]
async fn the_finder_save_lock_missing_then_put_with_the_token_then_unlock() {
    for bob_reads in [true, false] {
        let t = drop_box(bob_reads).await;
        // LOCK on a name that isn't there makes the empty file and takes the lock.
        let r = call(&t, "LOCK", "/dav/drop/Report.txt", BOB)
            .header("timeout", "Second-600")
            .body(LOCKINFO)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::CREATED, "reads: {bob_reads}");
        let token = token_of(&r);
        assert_eq!(
            std::fs::metadata(t.path("drop/Report.txt")).unwrap().len(),
            0
        );
        // Without the lock he may not replace anything, empty or not.
        let r = call(&t, "PUT", "/dav/drop/Report.txt", BOB)
            .body("saved")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::LOCKED);
        // Under it, `upload` alone finishes the save: the file is empty and his own lock is
        // named (D6). Finder's `If` is untagged.
        let r = with_if(
            call(&t, "PUT", "/dav/drop/Report.txt", BOB).body("saved"),
            Some(&untagged(&token)),
        )
        .send()
        .await
        .unwrap();
        assert_eq!(r.status(), StatusCode::NO_CONTENT, "reads: {bob_reads}");
        assert_eq!(read(&t, "drop/Report.txt").as_deref(), Some("saved"));
        let r = call(&t, "UNLOCK", "/dav/drop/Report.txt", BOB)
            .header("lock-token", format!("<{token}>"))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
        // Once unlocked and not empty, the file is out of his reach: he never replaces it.
        let r = call(&t, "PUT", "/dav/drop/Report.txt", BOB)
            .body("again")
            .send()
            .await
            .unwrap();
        assert!(!r.status().is_success(), "{}", r.status());
        assert_eq!(read(&t, "drop/Report.txt").as_deref(), Some("saved"));
        // Another user's lock on it keeps him out all the same.
        let alice = lock(&t, "/dav/drop/Report.txt", ALICE, Some("0")).await;
        let r = with_if(
            call(&t, "PUT", "/dav/drop/Report.txt", BOB).body("x"),
            Some(&untagged(&alice)),
        )
        .send()
        .await
        .unwrap();
        assert_eq!(r.status(), StatusCode::LOCKED);
    }
}

#[tokio::test]
async fn the_windows_save_put_empty_lock_put_proppatch_unlock() {
    let t = drop_box(true).await;
    // 1. An empty file, no lock.
    let r = call(&t, "PUT", "/dav/drop/Doc.txt", BOB)
        .body("")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    // 2. The lock on the existing empty file: an upload-only caller may take it.
    let r = call(&t, "LOCK", "/dav/drop/Doc.txt", BOB)
        .header("timeout", "Second-180")
        .body(LOCKINFO)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let token = token_of(&r);
    // 3. The content, in a tagged list (Windows names the resource), replaces the empty file.
    let list = tagged(&t, "/dav/drop/Doc.txt", &token);
    let r = with_if(
        call(&t, "PUT", "/dav/drop/Doc.txt", BOB).body("content"),
        Some(&list),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(read(&t, "drop/Doc.txt").as_deref(), Some("content"));
    // 4. The timestamps. Under the lock they need the token; with it the fake 207 comes back.
    let r = call(&t, "PROPPATCH", "/dav/drop/Doc.txt", BOB)
        .body(PROPS)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::LOCKED);
    let r = with_if(
        call(&t, "PROPPATCH", "/dav/drop/Doc.txt", BOB).body(PROPS),
        Some(&list),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), StatusCode::MULTI_STATUS);
    // 5. Let go.
    let r = call(&t, "UNLOCK", "/dav/drop/Doc.txt", BOB)
        .header("lock-token", format!("<{token}>"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(read(&t, "drop/Doc.txt").as_deref(), Some("content"));
    // He can't have done any of it where he holds nothing.
    let r = call(&t, "LOCK", "/dav/Doc.txt", BOB)
        .body(LOCKINFO)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert!(!exists(&t, "Doc.txt"));
}

#[tokio::test]
async fn a_caller_who_writes_only_inside_a_folder_may_lock_and_patch_the_folder_itself() {
    // D29: the rule at the path counts as well as the rule at its parent, as `OPTIONS` says.
    let t = drop_box(true).await;
    let r = call(&t, "PROPPATCH", "/dav/drop", BOB)
        .body(PROPS)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::MULTI_STATUS);
    let r = call(&t, "LOCK", "/dav/drop", BOB)
        .header("depth", "0")
        .body(LOCKINFO)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    // ...but not a folder next to it, or the root.
    t.mkdir("other");
    for path in ["/dav/other", "/dav/"] {
        let r = call(&t, "PROPPATCH", path, BOB)
            .body(PROPS)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "PROPPATCH {path}");
        let r = call(&t, "LOCK", path, BOB)
            .body(LOCKINFO)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "LOCK {path}");
    }
}

#[tokio::test]
async fn maintaining_a_deep_lock_requires_write_at_the_request_path() {
    let t = server(
        &["writable/read-only"],
        vec![
            rule("/", &[("alice", "all")]),
            rule("/writable/read-only", &[("alice", "read")]),
        ],
    )
    .await;
    t.write("writable/read-only/file.txt", b"x");
    let token = lock(&t, "/dav/writable", ALICE, None).await;
    let path = "/dav/writable/read-only/file.txt";
    let refresh = call(&t, "LOCK", path, ALICE)
        .header("if", untagged(&token))
        .send()
        .await
        .unwrap();
    let unlock = call(&t, "UNLOCK", path, ALICE)
        .header("lock-token", format!("<{token}>"))
        .send()
        .await
        .unwrap();
    assert_eq!(
        (refresh.status(), unlock.status()),
        (StatusCode::FORBIDDEN, StatusCode::FORBIDDEN)
    );
}
