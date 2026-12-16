//! Search and folder sizes: each caller gets only what they can read, and the scope is never
//! looked up on disk when it can't be read.

#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::time::Duration;

use reqwest::StatusCode;
use serde_json::Value;

use super::{ALICE, BOB, common::TestServer, get_as, standard};

/// Searches as `who`, retrying while the server reports `indexing`.
async fn search(srv: &TestServer, query: &str, who: Option<(&str, &str)>) -> Value {
    for _ in 0..100 {
        let res = get_as(srv, &format!("/__serv/api/search?{query}"), who).await;
        assert_eq!(res.status(), StatusCode::OK, "search {query}");
        let body: Value = res.json().await.expect("json");
        if body["indexing"] != true {
            return body;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("index never finished building");
}

fn paths(body: &Value) -> Vec<String> {
    let mut out: Vec<String> = body["results"]
        .as_array()
        .expect("results")
        .iter()
        .map(|r| r["path"].as_str().expect("path").to_owned())
        .collect();
    out.sort();
    out
}

async fn found(srv: &TestServer, query: &str, who: Option<(&str, &str)>) -> Vec<String> {
    paths(&search(srv, query, who).await)
}

async fn size(srv: &TestServer, path: &str, who: Option<(&str, &str)>) -> reqwest::Response {
    get_as(srv, &format!("/__serv/api/size?path={path}"), who).await
}

#[tokio::test]
async fn each_caller_finds_only_what_they_can_read() {
    let srv = standard(|_| {}).await;
    assert_eq!(
        found(&srv, "q=txt", None).await,
        ["/a.txt", "/pub/p.txt"],
        "anonymous"
    );
    assert_eq!(
        found(&srv, "q=txt", Some(BOB)).await,
        ["/a.txt", "/people/bob/b.txt", "/pub/p.txt"],
        "bob"
    );
    assert_eq!(
        found(&srv, "q=txt", Some(ALICE)).await,
        [
            "/a.txt",
            "/drop/d.txt",
            "/people/bob/b.txt",
            "/private/s.txt",
            "/pub/p.txt",
        ],
        "alice"
    );
}

#[tokio::test]
async fn a_closed_folder_is_not_a_hit() {
    let srv = standard(|_| {}).await;
    assert_eq!(found(&srv, "q=private", None).await, Vec::<String>::new());
    assert_eq!(
        found(&srv, "q=private", Some(BOB)).await,
        Vec::<String>::new()
    );
    assert_eq!(
        found(&srv, "q=private", Some(ALICE)).await,
        ["/private/", "/private/s.txt"]
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_hit_is_judged_at_its_target() {
    let srv = standard(|_| {}).await;
    symlink(srv.path("private/s.txt"), srv.path("pub/flink")).unwrap();
    symlink(srv.path("private"), srv.path("pub/dlink")).unwrap();
    symlink(srv.path("pub/p.txt"), srv.path("pub/open-link")).unwrap();

    let anon = found(&srv, "q=link", None).await;
    assert_eq!(anon, ["/pub/open-link"], "anonymous");
    let alice = found(&srv, "q=link", Some(ALICE)).await;
    assert_eq!(
        alice,
        ["/pub/dlink/", "/pub/flink", "/pub/open-link"],
        "alice"
    );
}

#[tokio::test]
async fn a_scope_the_caller_cannot_read_gives_an_empty_answer_not_a_404() {
    let srv = standard(|_| {}).await;
    let existing = search(&srv, "q=txt&path=/private/", None).await;
    let missing = search(&srv, "q=txt&path=/private/nope/", None).await;
    assert_eq!(existing["results"], serde_json::json!([]));
    assert_eq!(existing, missing, "nothing is learned from the answer");
    // A scope that is a file, inside a closed folder, is no different.
    let file = search(&srv, "q=txt&path=/private/s.txt", None).await;
    assert_eq!(file, existing);
    // Alice reads there, and a missing scope is a 404 for her as before.
    assert_eq!(
        found(&srv, "q=txt&path=/private/", Some(ALICE)).await,
        ["/private/s.txt"]
    );
    let res = get_as(
        &srv,
        "/__serv/api/search?q=txt&path=/private/nope/",
        Some(ALICE),
    )
    .await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_scope_that_is_closed_still_shows_readable_folders_below_it() {
    let srv = standard(|_| {}).await;
    assert_eq!(
        found(&srv, "q=txt&path=/people/", Some(BOB)).await,
        ["/people/bob/b.txt"]
    );
    assert_eq!(
        found(&srv, "q=txt&path=/people/", None).await,
        Vec::<String>::new()
    );
}

#[tokio::test]
async fn the_limit_counts_only_readable_hits() {
    let srv = standard(|_| {}).await;
    for i in 0..10 {
        srv.write(&format!("private/zz{i}.log"), b"x");
    }
    srv.write("pub/zz-open-log.log", b"x");
    let body = search(&srv, "q=zz&limit=3", None).await;
    assert_eq!(paths(&body), ["/pub/zz-open-log.log"]);
    let body = search(&srv, "q=zz&limit=3", Some(ALICE)).await;
    assert_eq!(body["results"].as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn the_size_of_the_root_differs_per_caller_and_is_not_shared_by_the_cache() {
    let srv = standard(|_| {}).await;
    srv.write("private/big.bin", &[0u8; 1000]);
    let count = |v: Value| (v["bytes"].as_u64().unwrap(), v["files"].as_u64().unwrap());

    let res = size(&srv, "/", None).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(count(res.json().await.unwrap()), (2, 2), "anonymous");

    // Within the cache window, alice must not get anonymous's number.
    let res = size(&srv, "/", Some(ALICE)).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(count(res.json().await.unwrap()), (1005, 6), "alice");

    let res = size(&srv, "/", Some(BOB)).await;
    assert_eq!(count(res.json().await.unwrap()), (3, 3), "bob");

    // And back again: anonymous still gets its own.
    let res = size(&srv, "/", None).await;
    assert_eq!(count(res.json().await.unwrap()), (2, 2), "anonymous again");
}

#[tokio::test]
async fn the_size_of_a_closed_folder_is_refused() {
    let srv = standard(|_| {}).await;
    let res = size(&srv, "/private/", None).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    let res = size(&srv, "/private/", Some(BOB)).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let res = size(&srv, "/private/", Some(ALICE)).await;
    assert_eq!(res.status(), StatusCode::OK);
    let res = size(&srv, "/private/nope/", None).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[cfg(unix)]
#[tokio::test]
async fn a_missing_scope_below_a_link_into_a_closed_folder_is_not_a_404() {
    let srv = standard(|_| {}).await;
    symlink("../private", srv.path("pub/dlink")).unwrap();
    srv.write("private/sub/deep.txt", b"x");
    for who in [None, Some(BOB)] {
        let existing = search(&srv, "q=txt&path=/pub/dlink/sub/", who).await;
        let missing = search(&srv, "q=txt&path=/pub/dlink/nope/", who).await;
        assert_eq!(existing["results"], serde_json::json!([]), "{who:?}");
        assert_eq!(
            existing, missing,
            "{who:?}: nothing is learned from the answer"
        );
    }
    // Alice reads there, and a missing scope is still a 404 for her. (The index never
    // descends into links, so a scope through one has no hits of its own.)
    let alice = search(&srv, "q=txt&path=/pub/dlink/sub/", Some(ALICE)).await;
    assert_eq!(alice["results"], serde_json::json!([]));
    let res = get_as(
        &srv,
        "/__serv/api/search?q=txt&path=/pub/dlink/nope/",
        Some(ALICE),
    )
    .await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    // A missing scope in a readable folder is a 404 for everyone.
    let res = get_as(&srv, "/__serv/api/search?q=txt&path=/pub/nope/", None).await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
}

#[cfg(unix)]
#[tokio::test]
async fn a_file_scope_below_a_link_into_a_closed_folder_matches_a_missing_scope() {
    let srv = standard(|_| {}).await;
    symlink("../private", srv.path("pub/dlink")).unwrap();
    for who in [None, Some(BOB)] {
        let missing = search(&srv, "q=txt&path=/pub/dlink/nope.txt", who).await;
        let file = search(&srv, "q=txt&path=/pub/dlink/s.txt", who).await;
        assert_eq!(missing["results"], serde_json::json!([]));
        assert_eq!(file, missing);
    }
    let response = get_as(
        &srv,
        "/__serv/api/search?q=txt&path=/pub/dlink/s.txt",
        Some(ALICE),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[cfg(unix)]
#[tokio::test]
async fn the_size_of_a_folder_outside_the_root_counts_its_subfolders() {
    let outside = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(outside.path().join("dir/sub")).unwrap();
    std::fs::write(outside.path().join("dir/y.txt"), b"yy").unwrap();
    std::fs::write(outside.path().join("dir/sub/z.txt"), b"zzz").unwrap();
    let target = outside.path().to_path_buf();
    let srv = standard(move |c| c.follow_external_symlinks = true).await;
    symlink(target.join("dir"), srv.path("pub/extdir")).unwrap();
    // Anonymous holds `read` at `/pub` but not everywhere, so the walk filters its folders.
    let res = size(&srv, "/pub/extdir/", None).await;
    assert_eq!(res.status(), StatusCode::OK);
    let body: Value = res.json().await.unwrap();
    assert_eq!(
        (body["bytes"].as_u64(), body["files"].as_u64()),
        (Some(5), Some(2))
    );
}
