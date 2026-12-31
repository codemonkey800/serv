//! Search and folder sizes: each caller gets only what they can read, and the scope is never
//! looked up on disk when it can't be read.

#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::time::{Duration, SystemTime};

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

/// Sets the modified time of `rel` to `ago` before now.
fn modified(srv: &TestServer, rel: &str, ago: Duration) {
    std::fs::File::options()
        .write(true)
        .open(srv.path(rel))
        .expect("open")
        .set_modified(SystemTime::now() - ago)
        .expect("set the modified time");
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
    symlink("no-such-target", srv.path("private/dangling")).unwrap();
    // Past a file and at a broken link there is nothing, which only a reader there learns.
    let nothing = ["/pub/dlink/s.txt/x", "/pub/dlink/dangling"];
    for who in [None, Some(BOB)] {
        let missing = search(&srv, "q=txt&path=/pub/dlink/nope.txt", who).await;
        assert_eq!(missing["results"], serde_json::json!([]));
        for scope in ["/pub/dlink/s.txt"].iter().chain(&nothing) {
            let there = search(&srv, &format!("q=txt&path={scope}"), who).await;
            assert_eq!(there, missing, "{scope} {who:?}");
        }
    }
    for scope in nothing {
        let url = format!("/__serv/api/search?q=txt&path={scope}");
        let response = get_as(&srv, &url, Some(ALICE)).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{scope}");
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

#[tokio::test]
async fn filter_only_search_shows_each_caller_only_what_they_can_read() {
    let srv = standard(|_| {}).await;
    let query = "q=size:%3E0";
    assert_eq!(
        found(&srv, query, None).await,
        ["/a.txt", "/pub/p.txt"],
        "anonymous"
    );
    assert_eq!(
        found(&srv, query, Some(BOB)).await,
        ["/a.txt", "/people/bob/b.txt", "/pub/p.txt"],
        "bob"
    );
    assert_eq!(
        found(&srv, query, Some(ALICE)).await,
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
async fn a_date_filter_shows_the_same_entries_as_a_name_search() {
    let srv = standard(|_| {}).await;
    // Every path holds a `/`, so the name query `/` matches all the caller can read.
    let cases: [(_, &[&str]); 3] = [
        (None, &["/a.txt", "/people/", "/pub/", "/pub/p.txt"]),
        (
            Some(BOB),
            &[
                "/a.txt",
                "/people/",
                "/people/bob/",
                "/people/bob/b.txt",
                "/pub/",
                "/pub/p.txt",
            ],
        ),
        (
            Some(ALICE),
            &[
                "/a.txt",
                "/drop/",
                "/drop/d.txt",
                "/people/",
                "/people/bob/",
                "/people/bob/b.txt",
                "/private/",
                "/private/s.txt",
                "/pub/",
                "/pub/p.txt",
            ],
        ),
    ];
    for (who, readable) in cases {
        let named = found(&srv, "q=/&limit=1000", who).await;
        assert_eq!(named, readable, "{who:?}: name");
        let dated = found(&srv, "q=newer:1d&limit=1000", who).await;
        assert_eq!(dated, readable, "{who:?}: date");
    }
}

#[tokio::test]
async fn limit_counts_only_readable_filtered_hits() {
    let srv = standard(|_| {}).await;
    // The largest readable file has a longer path than the other, so a tie can't pick it.
    srv.write("pub/p.txt", &[0u8; 100]);
    // More closed files than the limit, each larger and newer than any readable one.
    for i in 0..5 {
        srv.write(&format!("private/big{i}.bin"), &[0u8; 2000]);
        srv.write(&format!("drop/big{i}.bin"), &[0u8; 2000]);
    }
    modified(&srv, "a.txt", Duration::from_secs(7200));
    modified(&srv, "pub/p.txt", Duration::from_secs(3600));

    for query in ["q=size:%3E0&limit=1", "q=newer:1d+size:%3E0&limit=1"] {
        let body = search(&srv, query, None).await;
        assert_eq!(paths(&body), ["/pub/p.txt"], "{query}");
        assert_eq!(body["truncated"], false, "{query}");
    }
    assert_eq!(
        found(&srv, "q=size:%3E0", None).await,
        ["/a.txt", "/pub/p.txt"]
    );
    // Only closed files are that big.
    let query = "q=size:%3E1kb";
    assert_eq!(found(&srv, query, None).await, Vec::<String>::new());
    assert_eq!(found(&srv, query, Some(ALICE)).await.len(), 10);
}

#[tokio::test]
async fn a_closed_scope_is_empty_for_filter_only_queries() {
    let srv = standard(|_| {}).await;
    let existing = search(&srv, "q=size:%3E0&path=/private/", None).await;
    let missing = search(&srv, "q=size:%3E0&path=/private/nope/", None).await;
    assert_eq!(existing["results"], serde_json::json!([]));
    assert_eq!(existing["truncated"], false);
    assert_eq!(existing, missing, "nothing is learned from the answer");
    assert_eq!(
        found(&srv, "q=size:%3E0&path=/private/", Some(ALICE)).await,
        ["/private/s.txt"]
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_into_a_closed_folder_is_filtered_out() {
    let srv = standard(|_| {}).await;
    srv.write("private/s.txt", &[0u8; 2000]);
    symlink(srv.path("private/s.txt"), srv.path("pub/link")).unwrap();
    symlink(srv.path("private"), srv.path("pub/dlink")).unwrap();

    assert_eq!(
        found(&srv, "q=size:%3E0", None).await,
        ["/a.txt", "/pub/p.txt"]
    );
    assert_eq!(
        found(&srv, "q=newer:1d", None).await,
        ["/a.txt", "/people/", "/pub/", "/pub/p.txt"]
    );
    // The link has its target's size, so the size of a closed file would show here.
    assert_eq!(
        found(&srv, "q=size:%3E1kb", None).await,
        Vec::<String>::new()
    );
    assert_eq!(
        found(&srv, "q=size:%3E1kb", Some(ALICE)).await,
        ["/private/s.txt", "/pub/link"]
    );
    let alice = found(&srv, "q=newer:1d", Some(ALICE)).await;
    assert!(alice.contains(&"/pub/link".to_owned()), "{alice:?}");
    assert!(alice.contains(&"/pub/dlink/".to_owned()), "{alice:?}");
}

/// Linux only: macOS and Windows refuse such a name.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_link_to_a_closed_target_that_is_not_utf8_is_filtered_out() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let srv = standard(|_| {}).await;
    let name = OsStr::from_bytes(b"raw\xff");
    let file = srv.path("private").join(name);
    std::fs::write(&file, [0u8; 2000]).unwrap();
    let dir = srv.path("drop").join(name);
    std::fs::create_dir(&dir).unwrap();
    symlink(&file, srv.path("pub/flink")).unwrap();
    symlink(&dir, srv.path("pub/dlink")).unwrap();
    // The same kind of target in a readable folder.
    let open = srv.path("pub").join(name);
    std::fs::write(&open, [0u8; 2000]).unwrap();
    symlink(&open, srv.path("pub/open-link")).unwrap();

    assert_eq!(found(&srv, "q=link", None).await, ["/pub/open-link"]);
    assert_eq!(found(&srv, "q=size:%3E1kb", None).await, ["/pub/open-link"]);
    assert_eq!(
        found(&srv, "q=newer:1d+link", None).await,
        ["/pub/open-link"]
    );
    assert_eq!(
        found(&srv, "q=link", Some(ALICE)).await,
        ["/pub/dlink/", "/pub/flink", "/pub/open-link"]
    );
}

#[tokio::test]
async fn the_answer_shape_is_the_same_for_every_caller() {
    let srv = standard(|_| {}).await;
    let anon = search(&srv, "q=SIZE:%3E0", None).await;
    for who in [None, Some(BOB), Some(ALICE)] {
        let body = search(&srv, "q=SIZE:%3E0", who).await;
        let mut keys: Vec<&str> = body
            .as_object()
            .expect("an object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort();
        // No count of any kind.
        assert_eq!(
            keys,
            ["filters", "indexing", "results", "truncated"],
            "{who:?}"
        );
        for key in ["truncated", "indexing", "filters"] {
            assert_eq!(body[key], anon[key], "{who:?}: {key}");
        }
    }
}

#[tokio::test]
async fn hit_metadata_is_only_for_readable_hits() {
    let srv = standard(|_| {}).await;
    srv.write("private/.env", b"secret");
    srv.write("pub/.env", b"open");
    for query in [
        "q=newer:1d",
        "q=newer:1d&hidden=1",
        "q=size:%3E0&hidden=1",
        "q=txt&hidden=1",
    ] {
        let body = search(&srv, query, None).await;
        let results = body["results"].as_array().expect("results");
        assert!(!results.is_empty(), "{query}");
        for hit in results {
            let path = hit["path"].as_str().expect("path");
            assert!(
                !["/private/", "/people/bob/", "/drop/"]
                    .iter()
                    .any(|closed| path.starts_with(closed)),
                "{query}: {path}"
            );
            assert!(hit["size"].is_u64(), "{query}: {path}");
            assert!(hit["mtime"].as_u64() > Some(0), "{query}: {path}");
        }
    }
}
