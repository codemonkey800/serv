//! Search and folder sizes over several roots.

mod multi_root_common;

use std::path::Path;
use std::time::Duration;

use multi_root_common::{RootsServer, config, spawn_roots, tree};
use reqwest::StatusCode;
use serde_json::{Value, json};
use serv::access::{Caller, FileRule};
use serv::search::{Search, SearchQuery};
use serv::state::AppState;

fn write(base: &Path, rel: &str, bytes: &str) {
    let path = base.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// The body of a search, once the index is built.
async fn search(server: &RootsServer, query: &str) -> Value {
    for _ in 0..100 {
        let response = server.get(&format!("/__serv/api/search?{query}")).await;
        assert_eq!(response.status(), StatusCode::OK, "search {query}");
        let body: Value = response.json().await.expect("JSON");
        if body["indexing"] != true {
            return body;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("index never finished building");
}

/// The result paths of a search, sorted.
async fn paths(server: &RootsServer, query: &str) -> Vec<String> {
    let body = search(server, query).await;
    let results = body["results"].as_array().expect("results");
    let mut paths: Vec<String> = results
        .iter()
        .map(|r| r["path"].as_str().expect("path").to_owned())
        .collect();
    paths.sort();
    paths
}

async fn size(server: &RootsServer, user: &str, path: &str) -> (StatusCode, Value) {
    let url = format!("{}/__serv/api/size?path={path}", server.url);
    let mut request = server.client.get(url);
    if !user.is_empty() {
        request = request.basic_auth(user, Some("pw"));
    }
    let response = request.send().await.expect("size");
    let status = response.status();
    (status, response.json().await.expect("JSON"))
}

#[tokio::test]
async fn search_from_the_top_covers_every_root() {
    let server = spawn_roots(&["A", "B"], |base, _| {
        write(base, "A/note.txt", "a");
        write(base, "B/deep/note.txt", "b");
        write(base, "beside-note.txt", "not served");
    })
    .await;
    let both = ["/A/note.txt", "/B/deep/note.txt"];
    for query in ["q=note", "q=note&path=/", "q=note&path="] {
        assert_eq!(paths(&server, query).await, both, "{query}");
    }
}

#[tokio::test]
async fn results_carry_the_root_name_and_highlight_the_right_letters() {
    let server = spawn_roots(&["Vid\u{e9}os", "B"], |base, _| {
        write(base, "Vid\u{e9}os/clips/hello.txt", "");
    })
    .await;
    let body = search(&server, "q=hlo").await;
    let hit = &body["results"][0];
    assert_eq!(hit["path"], "/Vid\u{e9}os/clips/hello.txt");
    assert_eq!(hit["name"], "hello.txt");
    let path: Vec<char> = hit["path"].as_str().unwrap().chars().collect();
    let picked: String = hit["indices"]
        .as_array()
        .expect("indices")
        .iter()
        .map(|i| path[i.as_u64().unwrap() as usize])
        .collect();
    assert_eq!(picked, "hlo");
    // A match on the root's name is highlighted there.
    let body = search(&server, "q=B").await;
    assert_eq!(body["results"][0]["path"], "/B/");
    assert_eq!(body["results"][0]["indices"], json!([1]));
}

#[tokio::test]
async fn a_root_itself_is_a_result() {
    let server = spawn_roots(&[".stash", "B"], |base, _| {
        write(base, ".stash/inside.txt", "");
    })
    .await;
    let body = search(&server, "q=stash").await;
    let root = &body["results"][0];
    assert_eq!(root["path"], "/.stash/");
    assert_eq!(root["name"], ".stash");
    assert_eq!(root["isDir"], true);
    assert_eq!(root["size"], 0);
    assert!(root["mtime"].as_u64().unwrap() > 0);
    // A root named with a dot was named on purpose: nothing in it counts as hidden for that.
    assert_eq!(
        paths(&server, "q=inside&hidden=0").await,
        ["/.stash/inside.txt"]
    );
}

#[tokio::test]
async fn search_scoped_to_one_root_stays_there() {
    let server = spawn_roots(&["A", "B"], |base, _| {
        write(base, "A/note.txt", "");
        write(base, "A/sub/note.txt", "");
        write(base, "B/note.txt", "");
    })
    .await;
    assert_eq!(
        paths(&server, "q=note&path=/A/").await,
        ["/A/note.txt", "/A/sub/note.txt"]
    );
    assert_eq!(
        paths(&server, "q=note&path=/A/sub").await,
        ["/A/sub/note.txt"]
    );
    for (query, status) in [
        ("q=note&path=/C", StatusCode::NOT_FOUND),
        ("q=note&path=/A/note.txt", StatusCode::BAD_REQUEST),
        ("q=note&path=/A/../B", StatusCode::BAD_REQUEST),
    ] {
        let response = server.get(&format!("/__serv/api/search?{query}")).await;
        assert_eq!(response.status(), status, "{query}");
    }
}

#[tokio::test]
async fn the_index_cap_is_shared() {
    let (_tmp, base) = tree(&["A", "B"]);
    for i in 0..3 {
        write(&base, &format!("A/a{i}.txt"), "");
        write(&base, &format!("B/b{i}.txt"), "");
    }
    let config = config(&base, &["A", "B"]);
    let state = AppState::new(config.clone(), None).unwrap();
    // Two roots, then A's three files and one of B's.
    let search = Search::new(&config, state.names.clone())
        .with_max_entries(6)
        .with_first_wait(Duration::from_secs(30));
    // A negated word alone matches every entry, folders too.
    let query = SearchQuery {
        q: "!zzz".into(),
        ..SearchQuery::default()
    };
    let found = search
        .query_in(&state.roots, &state.access, &Caller::Anonymous, &query)
        .await
        .unwrap();
    assert!(found.truncated);
    let mut paths: Vec<&str> = found.results.iter().map(|h| h.path.as_str()).collect();
    paths.sort_unstable();
    assert_eq!(
        paths,
        [
            "/A/",
            "/A/a0.txt",
            "/A/a1.txt",
            "/A/a2.txt",
            "/B/",
            "/B/b0.txt"
        ]
    );
}

#[tokio::test]
async fn size_of_the_top_is_the_sum_of_the_readable_roots() {
    let server = spawn_roots(&["A", "B", "C"], |base, c| {
        write(base, "A/x", "12345");
        write(base, "A/closed/x", "1234567");
        write(base, "B/x", "123");
        write(base, "C/x", "1");
        write(base, "beside", "not served, and long");
        c.auth = vec!["alice:pw".into(), "bob:pw".into()];
        c.file_access = vec![
            FileRule::new("/", &[("anyone", "read")]),
            FileRule::new("A/closed", &[("alice", "all")]),
            FileRule::new("C", &[("alice", "all")]),
        ];
    })
    .await;
    let sum = |bytes: u64, files: u64| json!({"bytes": bytes, "files": files, "partial": false});
    assert_eq!(
        size(&server, "alice", "/").await,
        (StatusCode::OK, sum(16, 4))
    );
    // Cached per caller.
    assert_eq!(size(&server, "bob", "/").await, (StatusCode::OK, sum(8, 2)));
    assert_eq!(size(&server, "", "/").await, (StatusCode::OK, sum(8, 2)));
    assert_eq!(size(&server, "bob", "/A/").await.1, sum(5, 1));
    assert_eq!(size(&server, "alice", "/A/").await.1, sum(12, 2));
    assert_eq!(size(&server, "bob", "/C/").await.0, StatusCode::FORBIDDEN);
    assert_eq!(size(&server, "", "/D/").await.0, StatusCode::NOT_FOUND);
}
