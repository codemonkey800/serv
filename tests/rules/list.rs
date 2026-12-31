//! Listings leave out what the caller can't read: `list`, the JSON folder response, `?raw`
//! and `?simple`.

use serde_json::Value;

use super::{ALICE, BOB, get_as, request_as, rule, spawn_with, standard};
use crate::common::TestServer;

type Who = Option<(&'static str, &'static str)>;

async fn list(srv: &TestServer, path: &str, who: Who) -> Value {
    let r = get_as(srv, &format!("/__serv/api/list?path={path}"), who).await;
    assert_eq!(r.status(), 200, "list {path} as {who:?}");
    r.json().await.unwrap()
}

fn names(listing: &Value) -> Vec<String> {
    listing["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn the_root_listing_leaves_out_folders_the_caller_cannot_read() {
    let srv = standard(|_| {}).await;
    let anon = names(&list(&srv, "/", None).await);
    assert_eq!(anon, ["people", "pub", "a.txt"]);
    let bob = names(&list(&srv, "/", Some(BOB)).await);
    assert_eq!(bob, ["people", "pub", "a.txt"]);
    let alice = names(&list(&srv, "/", Some(ALICE)).await);
    assert_eq!(alice, ["drop", "people", "private", "pub", "a.txt"]);
}

#[tokio::test]
async fn a_folder_with_its_own_rule_shows_only_to_those_it_names() {
    let srv = standard(|_| {}).await;
    assert!(names(&list(&srv, "/people/", None).await).is_empty());
    assert_eq!(names(&list(&srv, "/people/", Some(BOB)).await), ["bob"]);
    assert_eq!(names(&list(&srv, "/people/", Some(ALICE)).await), ["bob"]);
}

#[tokio::test]
async fn files_are_never_filtered_by_rule() {
    let srv = standard(|_| {}).await;
    for who in [None, Some(BOB), Some(ALICE)] {
        assert!(names(&list(&srv, "/", who).await).contains(&"a.txt".to_string()));
        assert_eq!(names(&list(&srv, "/pub/", who).await), ["p.txt"]);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_is_judged_at_its_target() {
    use std::os::unix::fs::symlink;
    let srv = standard(|_| {}).await;
    symlink(srv.path("private"), srv.path("pub/link")).unwrap();
    symlink(srv.path("private/s.txt"), srv.path("pub/file-link")).unwrap();
    symlink(srv.path("pub/p.txt"), srv.path("pub/ok-link")).unwrap();

    let anon = list(&srv, "/pub/", None).await;
    assert_eq!(names(&anon), ["ok-link", "p.txt"]);
    let bob = list(&srv, "/pub/", Some(BOB)).await;
    assert_eq!(names(&bob), ["ok-link", "p.txt"]);

    let alice = list(&srv, "/pub/", Some(ALICE)).await;
    assert_eq!(names(&alice), ["link", "file-link", "ok-link", "p.txt"]);
    let entries = alice["entries"].as_array().unwrap();
    let target = |name: &str| {
        entries
            .iter()
            .find(|e| e["name"] == name)
            .and_then(|e| e["linkTarget"].as_str())
            .map(str::to_string)
    };
    assert_eq!(target("link").as_deref(), Some("/private/"));
    assert_eq!(target("file-link").as_deref(), Some("/private/s.txt"));
}

#[cfg(unix)]
#[tokio::test]
async fn a_folder_outside_the_root_leaves_out_links_into_a_closed_folder() {
    use std::os::unix::fs::symlink;
    let srv = standard(|c| c.follow_external_symlinks = true).await;
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("own.txt"), b"o").unwrap();
    symlink(outside.path(), srv.path("pub/out")).unwrap();
    symlink(srv.path("private"), outside.path().join("back")).unwrap();
    symlink(srv.path("private/s.txt"), outside.path().join("backfile")).unwrap();
    symlink(srv.path("pub"), outside.path().join("backpub")).unwrap();

    let json = |text: &str| -> Value { serde_json::from_str(text).unwrap() };
    for who in [None, Some(BOB)] {
        let listing = list(&srv, "/pub/out/", who).await;
        assert_eq!(names(&listing), ["backpub", "own.txt"], "{who:?}");
        assert!(!listing.to_string().contains("private"), "{listing}");

        let page = get_with(&srv, "/pub/out/", Some("application/json"), who).await;
        assert_eq!(names(&json(&page)), ["backpub", "own.txt"], "{who:?}");
        assert!(!page.contains("private"), "{page}");

        let raw = get_with(&srv, "/pub/out/?raw", None, who).await;
        assert!(raw.contains("backpub/") && raw.contains("own.txt"), "{raw}");
        for hidden in ["back/", "backfile", "private"] {
            assert!(!raw.contains(hidden), "{hidden} {who:?}: {raw}");
        }

        let simple = get_with(&srv, "/pub/out/?simple", None, who).await;
        assert_eq!(simple, "backpub/\nown.txt\n", "{who:?}");
    }

    let listing = list(&srv, "/pub/out/", Some(ALICE)).await;
    assert_eq!(names(&listing), ["back", "backpub", "backfile", "own.txt"]);
    assert_eq!(listing["entries"][0]["linkTarget"], "/private/");
    assert_eq!(listing["entries"][2]["linkTarget"], "/private/s.txt");
    let page = get_with(&srv, "/pub/out/", Some("application/json"), Some(ALICE)).await;
    assert_eq!(names(&json(&page)), names(&listing));
    let raw = get_with(&srv, "/pub/out/?raw", None, Some(ALICE)).await;
    assert!(raw.contains("back/") && raw.contains("backfile"), "{raw}");
    let simple = get_with(&srv, "/pub/out/?simple", None, Some(ALICE)).await;
    assert_eq!(simple, "back/\nbackpub/\nbackfile\nown.txt\n");
}

#[tokio::test]
async fn a_hidden_folder_holding_a_visible_one_has_no_parent() {
    let srv = spawn_with(
        &["a/b"],
        vec![
            rule("/", &[("alice", "all")]),
            rule("/a/b", &[("anyone", "read")]),
        ],
        |_| {},
    )
    .await;
    srv.write("a/b/x.txt", b"x");
    let l = list(&srv, "/a/b/", None).await;
    assert_eq!(names(&l), ["x.txt"]);
    assert!(l["parent"].is_null(), "{l}");
    // The caller who can read the parent still gets it.
    let l = list(&srv, "/a/b/", Some(ALICE)).await;
    assert_eq!(l["parent"], "/a/");
    // At the root there is no parent either way.
    assert!(list(&srv, "/", Some(ALICE)).await["parent"].is_null());
}

#[tokio::test]
async fn a_folder_the_caller_cannot_read_is_refused() {
    let srv = standard(|_| {}).await;
    let anon = get_as(&srv, "/__serv/api/list?path=/private/", None).await;
    assert_eq!(anon.status(), 401);
    let bob = get_as(&srv, "/__serv/api/list?path=/private/", Some(BOB)).await;
    assert_eq!(bob.status(), 403);
    let alice = get_as(&srv, "/__serv/api/list?path=/private/", Some(ALICE)).await;
    assert_eq!(alice.status(), 200);
}

async fn get_with(srv: &TestServer, path: &str, accept: Option<&str>, who: Who) -> String {
    let mut req = request_as(srv, reqwest::Method::GET, path, who);
    if let Some(accept) = accept {
        req = req.header("accept", accept);
    }
    let r = req.send().await.unwrap();
    assert_eq!(r.status(), 200, "{path} as {who:?}");
    r.text().await.unwrap()
}

#[tokio::test]
async fn the_folder_page_forms_apply_the_same_filter() {
    let srv = standard(|_| {}).await;

    let json = |text: &str| -> Value { serde_json::from_str(text).unwrap() };
    let anon = json(&get_with(&srv, "/", Some("application/json"), None).await);
    assert_eq!(names(&anon), ["people", "pub", "a.txt"]);
    let alice = json(&get_with(&srv, "/", Some("application/json"), Some(ALICE)).await);
    assert_eq!(names(&alice), ["drop", "people", "private", "pub", "a.txt"]);

    let raw = get_with(&srv, "/?raw", None, None).await;
    assert!(raw.contains("pub/"), "{raw}");
    assert!(!raw.contains("private"), "{raw}");
    assert!(!raw.contains("drop"), "{raw}");
    let raw = get_with(&srv, "/?raw", None, Some(ALICE)).await;
    assert!(raw.contains("private/") && raw.contains("drop/"), "{raw}");

    let simple = get_with(&srv, "/?simple", None, None).await;
    assert!(simple.contains("pub"), "{simple}");
    assert!(!simple.contains("private"), "{simple}");
    assert!(!simple.contains("drop"), "{simple}");
    let simple = get_with(&srv, "/?simple", None, Some(ALICE)).await;
    assert!(
        simple.contains("private") && simple.contains("drop"),
        "{simple}"
    );

    let anon_people = get_with(&srv, "/people/?simple", None, None).await;
    assert!(!anon_people.contains("bob"), "{anon_people}");
}

#[tokio::test]
async fn raw_has_no_up_row_when_the_parent_is_hidden() {
    let srv = spawn_with(
        &["a/b"],
        vec![
            rule("/", &[("alice", "all")]),
            rule("/a/b", &[("anyone", "read")]),
        ],
        |_| {},
    )
    .await;
    srv.write("a/b/x.txt", b"x");
    let anon = get_with(&srv, "/a/b/?raw", None, None).await;
    assert!(anon.contains("x.txt"), "{anon}");
    assert!(!anon.contains("../"), "{anon}");
    let alice = get_with(&srv, "/a/b/?raw", None, Some(ALICE)).await;
    assert!(alice.contains("../"), "{alice}");
}

/// A listing with the times cleared, since two trees never share modified times.
fn without_times(mut listing: Value) -> Value {
    for e in listing["entries"].as_array_mut().unwrap() {
        e["mtime"] = 0.into();
    }
    listing
}

#[tokio::test]
async fn with_one_rule_the_listing_is_what_it_was() {
    let build = |srv: &TestServer| {
        srv.write("a.txt", b"a");
        srv.write("sub/b.txt", b"b");
        srv.write("sub/deep/c.txt", b"c");
        #[cfg(unix)]
        std::os::unix::fs::symlink(srv.path("sub"), srv.path("link")).unwrap();
    };
    let with_rule = spawn_with(&[], vec![rule("/", &[("alice", "read")])], |_| {}).await;
    let without = spawn_with(&[], vec![], |_| {}).await;
    build(&with_rule);
    build(&without);
    // `/link/` only exists where the test could make the link.
    let paths: &[&str] = if cfg!(unix) {
        &["/", "/sub/", "/sub/deep/", "/link/"]
    } else {
        &["/", "/sub/", "/sub/deep/"]
    };
    for path in paths {
        let a = without_times(list(&with_rule, path, Some(ALICE)).await);
        let b = without_times(list(&without, path, Some(ALICE)).await);
        assert_eq!(a, b, "{path}");
    }
}
