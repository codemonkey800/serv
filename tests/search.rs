//! Search index, fuzzy matching, and folder sizes.

mod common;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use common::{TestServer, spawn};
use serde_json::{Value, json};
use serv::config::Config;
use serv::safe_path::Root;
use serv::search::{Search, SearchQuery};

/// GETs a search URL, retrying while the server reports `indexing`.
async fn search(s: &TestServer, query: &str) -> Value {
    for _ in 0..100 {
        let resp = s.get(&format!("/__serv/api/search?{query}")).await;
        assert_eq!(resp.status(), 200, "search {query}");
        let body: Value = resp.json().await.expect("json");
        if body["indexing"] != true {
            return body;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("index never finished building");
}

fn paths(body: &Value) -> Vec<String> {
    body["results"]
        .as_array()
        .expect("results")
        .iter()
        .map(|r| r["path"].as_str().expect("path").to_owned())
        .collect()
}

#[tokio::test]
async fn exact_file_name_outranks_deep_partial_match() {
    let s = spawn(|_| {}).await;
    s.write("deep/q3/r/e/p/o/r/t/x.txt", b"");
    s.write("archive/report.md", b"");
    let body = search(&s, "q=report").await;
    let p = paths(&body);
    assert_eq!(p[0], "/archive/report.md", "{p:?}");
    assert!(
        p.contains(&"/deep/q3/r/e/p/o/r/t/x.txt".to_owned()),
        "{p:?}"
    );
    let first = &body["results"][0];
    assert_eq!(first["name"], "report.md");
    assert_eq!(first["kind"], "markdown");
    assert_eq!(first["isDir"], false);
    assert!(first["score"].as_u64().expect("score") > 0);
    assert_eq!(body["truncated"], false);
    assert_eq!(body["indexing"], false);
}

#[tokio::test]
async fn indices_point_at_matched_chars_in_path() {
    let s = spawn(|_| {}).await;
    s.write("docs/notes/hello.txt", b"");
    let body = search(&s, "q=hlo").await;
    let hit = body["results"]
        .as_array()
        .expect("results")
        .iter()
        .find(|r| r["path"] == "/docs/notes/hello.txt")
        .expect("hello.txt hit");
    let path: Vec<char> = "/docs/notes/hello.txt".chars().collect();
    let idx: Vec<usize> = hit["indices"]
        .as_array()
        .expect("indices")
        .iter()
        .map(|v| v.as_u64().expect("u64") as usize)
        .collect();
    let picked: String = idx.iter().map(|&i| path[i]).collect();
    assert_eq!(picked, "hlo");
    // The match lands in the file name, not in the folders.
    assert!(idx.iter().all(|&i| i >= "/docs/notes/".len()), "{idx:?}");
    let mut sorted = idx.clone();
    sorted.sort();
    assert_eq!(idx, sorted);
}

#[tokio::test]
async fn indices_fall_back_to_the_path_when_the_name_misses() {
    let s = spawn(|_| {}).await;
    s.write("alpha/beta/z.txt", b"");
    let body = search(&s, "q=abz").await;
    let hit = &body["results"][0];
    assert_eq!(hit["path"], "/alpha/beta/z.txt");
    let path: Vec<char> = "/alpha/beta/z.txt".chars().collect();
    let picked: String = hit["indices"]
        .as_array()
        .expect("indices")
        .iter()
        .map(|v| path[v.as_u64().expect("u64") as usize])
        .collect();
    assert_eq!(picked.to_lowercase(), "abz");
}

#[tokio::test]
async fn folders_have_a_trailing_slash_and_directory_kind() {
    let s = spawn(|_| {}).await;
    s.mkdir("photos/summer");
    let body = search(&s, "q=summer").await;
    let hit = &body["results"][0];
    assert_eq!(hit["path"], "/photos/summer/");
    assert_eq!(hit["name"], "summer");
    assert_eq!(hit["isDir"], true);
    assert_eq!(hit["kind"], "directory");
}

#[tokio::test]
async fn hits_carry_size_and_mtime() {
    let s = spawn(|_| {}).await;
    s.write("docs/report.txt", b"seven b");
    let file = std::fs::File::options()
        .write(true)
        .open(s.path("docs/report.txt"))
        .expect("open");
    file.set_modified(UNIX_EPOCH + Duration::from_millis(1_700_000_000_123))
        .expect("set modified");

    let listing: Value = s
        .get("/__serv/api/list?path=/docs/")
        .await
        .json()
        .await
        .expect("json");
    let entry = &listing["entries"][0];
    let body = search(&s, "q=report").await;
    let hit = &body["results"][0];
    assert_eq!(hit["path"], "/docs/report.txt");
    assert_eq!(hit["size"], 7);
    assert_eq!(hit["mtime"], 1_700_000_000_123_u64);
    assert_eq!(hit["size"], entry["size"]);
    assert_eq!(hit["mtime"], entry["mtime"]);

    let body = search(&s, "q=docs").await;
    let folder = body["results"]
        .as_array()
        .expect("results")
        .iter()
        .find(|r| r["path"] == "/docs/")
        .expect("folder hit");
    assert_eq!(folder["size"], 0);
    assert!(folder["mtime"].as_u64().expect("mtime") > 0);
}

#[cfg(unix)]
#[tokio::test]
async fn symlink_hit_reports_the_size_of_its_target() {
    let s = spawn(|_| {}).await;
    s.write("real/target.bin", &[0; 1234]);
    std::os::unix::fs::symlink(s.path("real/target.bin"), s.path("shortcut")).expect("symlink");
    let body = search(&s, "q=shortcut").await;
    assert_eq!(body["results"][0]["path"], "/shortcut");
    assert_eq!(body["results"][0]["size"], 1234);
}

#[tokio::test]
async fn limit_caps_results_and_clamps() {
    let s = spawn(|_| {}).await;
    for i in 0..30 {
        s.write(&format!("f/file{i}.txt"), b"");
    }
    assert_eq!(paths(&search(&s, "q=file").await).len(), 30);
    assert_eq!(paths(&search(&s, "q=file&limit=5").await).len(), 5);
    assert_eq!(paths(&search(&s, "q=file&limit=99999").await).len(), 30);
    let resp = s.get("/__serv/api/search?q=file&limit=abc").await;
    assert_eq!(resp.status(), 400);
}

#[tokio::test]
async fn default_limit_is_100() {
    let s = spawn(|_| {}).await;
    for i in 0..150 {
        s.write(&format!("many/item{i}.txt"), b"");
    }
    assert_eq!(paths(&search(&s, "q=item").await).len(), 100);
}

#[tokio::test]
async fn path_scopes_results_to_a_folder() {
    let s = spawn(|_| {}).await;
    s.write("a/match.txt", b"");
    s.write("a/sub/match2.txt", b"");
    s.write("b/match.txt", b"");
    let p = paths(&search(&s, "q=match&path=%2Fa%2F").await);
    assert!(p.contains(&"/a/match.txt".to_owned()), "{p:?}");
    assert!(p.contains(&"/a/sub/match2.txt".to_owned()), "{p:?}");
    assert!(p.iter().all(|x| x.starts_with("/a/")), "{p:?}");
    // A sibling folder that shares the prefix stays out.
    s.write("ab/match.txt", b"");
    let p = paths(&search(&s, "q=match&path=/a").await);
    assert!(p.iter().all(|x| x.starts_with("/a/")), "{p:?}");
}

#[tokio::test]
async fn path_scope_errors() {
    let s = spawn(|_| {}).await;
    s.write("a/file.txt", b"");
    let r = s.get("/__serv/api/search?q=x&path=/a/file.txt").await;
    assert_eq!(r.status(), 400);
    let r = s.get("/__serv/api/search?q=x&path=/missing/").await;
    assert_eq!(r.status(), 404);
    let body: Value = r.json().await.expect("json");
    assert_eq!(body["error"], "not_found");
    let r = s.get("/__serv/api/search?q=x&path=/a/%2e%2e/%2e%2e/").await;
    assert_eq!(r.status(), 400);
}

#[tokio::test]
async fn hidden_entries_only_with_hidden_1() {
    let s = spawn(|_| {}).await;
    s.write(".secret/config.txt", b"");
    s.write(".envrc", b"");
    s.write("visible/config.txt", b"");
    let off = paths(&search(&s, "q=config").await);
    assert_eq!(off, vec!["/visible/config.txt".to_owned()]);
    let on = paths(&search(&s, "q=config&hidden=1").await);
    assert!(on.contains(&"/.secret/config.txt".to_owned()), "{on:?}");
    let on = paths(&search(&s, "q=envrc&hidden=1").await);
    assert_eq!(on, vec!["/.envrc".to_owned()]);
    assert!(paths(&search(&s, "q=envrc").await).is_empty());
}

#[tokio::test]
async fn no_dotfiles_excludes_hidden_even_with_hidden_1() {
    let s = spawn(|c| c.dotfiles = false).await;
    s.write(".secret/config.txt", b"");
    s.write("visible/config.txt", b"");
    let p = paths(&search(&s, "q=config&hidden=1").await);
    assert_eq!(p, vec!["/visible/config.txt".to_owned()]);
}

#[cfg(unix)]
#[tokio::test]
async fn escaping_symlink_is_excluded_and_inside_symlink_is_kept() {
    let s = spawn(|_| {}).await;
    let outside = tempfile::tempdir().expect("outside");
    std::fs::write(outside.path().join("leak.txt"), b"x").expect("write");
    std::os::unix::fs::symlink(outside.path(), s.path("escape")).expect("symlink");
    std::os::unix::fs::symlink(outside.path().join("leak.txt"), s.path("leaklink.txt"))
        .expect("symlink");
    s.write("real/inner.txt", b"");
    std::os::unix::fs::symlink(s.path("real"), s.path("innerlink")).expect("symlink");
    std::os::unix::fs::symlink(s.path("nope"), s.path("broken.txt")).expect("symlink");

    assert!(paths(&search(&s, "q=leak").await).is_empty());
    assert!(paths(&search(&s, "q=escape").await).is_empty());
    assert!(paths(&search(&s, "q=broken").await).is_empty());
    let p = paths(&search(&s, "q=innerlink").await);
    assert_eq!(
        p,
        vec!["/innerlink/".to_owned()],
        "inside link is kept, not descended"
    );
}

#[tokio::test]
async fn empty_query_is_400() {
    let s = spawn(|_| {}).await;
    for q in ["", "?q=", "?q=%20%20", "?q=+"] {
        let r = s.get(&format!("/__serv/api/search{q}")).await;
        assert_eq!(r.status(), 400, "{q}");
        let body: Value = r.json().await.expect("json");
        assert_eq!(body["error"], "bad_request");
    }
}

#[tokio::test]
async fn query_over_byte_limit_is_400() {
    let s = spawn(|_| {}).await;
    let response = s
        .get(&format!("/__serv/api/search?q={}", "%C3%A9".repeat(150)))
        .await;
    assert_eq!(response.status(), 400);
    let body: Value = response.json().await.expect("json");
    assert_eq!(body["error"], "bad_request");
}

#[tokio::test]
async fn query_over_atom_limit_is_400() {
    let s = spawn(|_| {}).await;
    let query = ["file"; 20].join("+");
    let response = s.get(&format!("/__serv/api/search?q={query}")).await;
    assert_eq!(response.status(), 400);
    let body: Value = response.json().await.expect("json");
    assert_eq!(body["error"], "bad_request");
}

#[tokio::test]
async fn stale_index_rebuilds_and_picks_up_new_files() {
    let s = spawn(|c| c.search_stale_after = Duration::from_millis(500)).await;
    s.write("old.txt", b"");
    assert_eq!(
        paths(&search(&s, "q=old").await),
        vec!["/old.txt".to_owned()]
    );
    s.write("fresh.txt", b"");
    // Still fresh: answers from the old index.
    assert!(paths(&search(&s, "q=fresh").await).is_empty());
    tokio::time::sleep(Duration::from_millis(600)).await;
    let mut found = false;
    for _ in 0..100 {
        if paths(&search(&s, "q=fresh").await) == vec!["/fresh.txt".to_owned()] {
            found = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(found, "rebuild never picked up the new file");
}

#[tokio::test]
async fn query_without_index_reports_indexing_and_concurrent_queries_share_a_build() {
    let root = tempfile::tempdir().expect("root");
    std::fs::write(root.path().join("a.txt"), b"").expect("write");
    let config = Config::for_root(root.path());
    let search = Search::new(&config, Default::default()).with_first_wait(Duration::ZERO);
    let root = Root::new(root.path()).expect("root");
    let q = SearchQuery {
        q: "a".into(),
        ..Default::default()
    };
    let (a, b) = tokio::join!(search.query(&root, &q), search.query(&root, &q));
    for r in [a, b] {
        let r = r.expect("query");
        assert!(r.indexing);
        assert!(r.results.is_empty());
    }
    let mut done = None;
    for _ in 0..100 {
        let r = search.query(&root, &q).await.expect("query");
        if !r.indexing {
            done = Some(r);
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let done = done.expect("index built");
    assert_eq!(done.results.len(), 1);
    assert_eq!(done.results[0].path, "/a.txt");
}

#[tokio::test]
async fn first_query_waits_for_a_shared_build() {
    let root = tempfile::tempdir().expect("root");
    for i in 0..50 {
        std::fs::write(root.path().join(format!("f{i}.txt")), b"").expect("write");
    }
    let config = Config::for_root(root.path());
    let search = Search::new(&config, Default::default()).with_first_wait(Duration::from_secs(10));
    let root = Root::new(root.path()).expect("root");
    let q = SearchQuery {
        q: "f".into(),
        limit: Some(1000),
        ..Default::default()
    };
    let (a, b, c) = tokio::join!(
        search.query(&root, &q),
        search.query(&root, &q),
        search.query(&root, &q)
    );
    for r in [a, b, c] {
        let r = r.expect("query");
        assert!(!r.indexing);
        assert_eq!(r.results.len(), 50);
    }
}

#[tokio::test]
async fn index_cap_reports_truncated() {
    let root = tempfile::tempdir().expect("root");
    for i in 0..10 {
        std::fs::write(root.path().join(format!("f{i}.txt")), b"").expect("write");
    }
    let config = Config::for_root(root.path());
    let search = Search::new(&config, Default::default())
        .with_max_entries(3)
        .with_first_wait(Duration::from_secs(10));
    let root = Root::new(root.path()).expect("root");
    let q = SearchQuery {
        q: "f".into(),
        ..Default::default()
    };
    let r = search.query(&root, &q).await.expect("query");
    assert!(r.truncated);
    assert_eq!(r.results.len(), 3);
}

/// Percent-encodes a whole query string, for a `q` with `<`, `>`, `:` or spaces in it.
fn encode(q: &str) -> String {
    q.bytes().map(|b| format!("%{b:02X}")).collect()
}

/// The answer to the query `q`, which needs no escaping by the caller.
async fn answer(s: &TestServer, q: &str) -> Value {
    search(s, &format!("q={}", encode(q))).await
}

/// The paths found for `q`, sorted.
async fn found(s: &TestServer, q: &str) -> Vec<String> {
    let mut p = paths(&answer(s, q).await);
    p.sort();
    p
}

fn set_mtime(s: &TestServer, rel: &str, time: SystemTime) {
    std::fs::File::options()
        .write(true)
        .open(s.path(rel))
        .expect("open")
        .set_modified(time)
        .expect("set modified");
}

#[tokio::test]
async fn filter_only_query_is_accepted() {
    let s = spawn(|_| {}).await;
    s.write("full.txt", b"x");
    s.write("empty.txt", b"");
    s.mkdir("folder");
    let body = answer(&s, "size:>0").await;
    assert_eq!(paths(&body), ["/full.txt"]);
    assert_eq!(body["filters"], json!(["size:>0"]));
    assert_eq!(body["truncated"], false);
    // Blank text beside a filter is no name query, though nucleo makes an atom of a tab.
    for q in ["size:>0 \t", "\t size:>0", " size:>0 ", "size:>0 !"] {
        let body = answer(&s, q).await;
        assert_eq!(paths(&body), ["/full.txt"], "{q:?}");
        assert_eq!(body["results"][0]["score"], 0, "{q:?}");
    }
    assert_eq!(answer(&s, "full").await["filters"], json!([]));
    for q in ["", "?q=", "?q=%20", "?q=%09", "?q=%09+%09", "?q=!"] {
        let r = s.get(&format!("/__serv/api/search{q}")).await;
        assert_eq!(r.status(), 400, "{q}");
        let body: Value = r.json().await.expect("json");
        assert_eq!(body["message"], "q is required", "{q}");
    }
}

#[tokio::test]
async fn size_operators_and_units() {
    let s = spawn(|_| {}).await;
    for size in [0, 1023, 1024, 1025, 1536] {
        s.write(&format!("b{size}"), &vec![0; size]);
    }
    let cases: [(&str, &[usize]); 9] = [
        ("size:>1kb", &[1025, 1536]),
        ("size:>=1kb", &[1024, 1025, 1536]),
        ("size:<1kb", &[0, 1023]),
        ("size:<=1kb", &[0, 1023, 1024]),
        ("size:1kb", &[1024]),
        ("size:=1024", &[1024]),
        ("size:0", &[0]),
        ("size:>=1.5k", &[1536]),
        ("SIZE:>1KB", &[1025, 1536]),
    ];
    for (q, sizes) in cases {
        let mut want: Vec<String> = sizes.iter().map(|n| format!("/b{n}")).collect();
        want.sort();
        assert_eq!(found(&s, q).await, want, "{q}");
    }
}

#[tokio::test]
async fn date_filters() {
    const HOUR: Duration = Duration::from_secs(3600);
    const DAY: Duration = Duration::from_secs(86_400);
    let s = spawn(|_| {}).await;
    let now = SystemTime::now();
    for (name, time) in [
        ("hour", now - HOUR),
        ("days3", now - 3 * DAY),
        ("days40", now - 40 * DAY),
        ("days400", now - 400 * DAY),
        ("future", now + HOUR),
    ] {
        s.write(name, b"");
        set_mtime(&s, name, time);
    }
    let cases: [(&str, &[&str]); 6] = [
        ("newer:1d", &["/future", "/hour"]),
        ("older:1d", &["/days3", "/days40", "/days400"]),
        ("newer:7d older:1d", &["/days3"]),
        ("older:1y", &["/days400"]),
        ("NEWER:1D", &["/future", "/hour"]),
        ("newer:1d older:7d", &[]),
    ];
    for (q, mut want) in cases.map(|(q, want)| (q, want.to_vec())) {
        want.sort();
        assert_eq!(found(&s, q).await, want, "{q}");
    }
}

#[tokio::test]
async fn filters_combine_with_a_name_query() {
    let s = spawn(|_| {}).await;
    s.write("report.txt", &[0; 2000]);
    s.write("old/report-draft.txt", &[0; 3000]);
    s.write("report-small.txt", &[0; 10]);
    s.write("big.bin", &[0; 4000]);
    let mut want = paths(&answer(&s, "report").await);
    want.retain(|p| p != "/report-small.txt");
    assert_eq!(want.len(), 2);
    for q in ["report size:>1kb", "size:>1kb report"] {
        let body = answer(&s, q).await;
        assert_eq!(paths(&body), want, "{q}");
        assert_eq!(body["filters"], json!(["size:>1kb"]), "{q}");
        for hit in body["results"].as_array().expect("results") {
            assert!(hit["score"].as_u64().expect("score") > 0, "{q}");
        }
    }
}

#[tokio::test]
async fn filter_text_is_never_highlighted() {
    let s = spawn(|_| {}).await;
    s.write("size-report.txt", b"x");
    let body = answer(&s, "report size:>0").await;
    let path: Vec<char> = "/size-report.txt".chars().collect();
    let picked: String = body["results"][0]["indices"]
        .as_array()
        .expect("indices")
        .iter()
        .map(|v| path[v.as_u64().expect("u64") as usize])
        .collect();
    assert_eq!(picked, "report");
}

#[tokio::test]
async fn invalid_filter_is_a_name_query() {
    let s = spawn(|_| {}).await;
    s.write("size-of-big.txt", b"");
    let body = answer(&s, "size:big").await;
    assert_eq!(body["filters"], json!([]));
    // A space ends the filter, so `mb` is a name atom beside it.
    let body = answer(&s, "size:>1 mb").await;
    assert_eq!(body["filters"], json!(["size:>1"]));
    assert!(paths(&body).is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn names_that_look_like_filters_stay_searchable() {
    let s = spawn(|_| {}).await;
    s.write("newer:7", b"");
    s.write("newer:7d", b"");
    let body = answer(&s, "newer:7").await;
    assert_eq!(body["filters"], json!([]));
    assert_eq!(found(&s, "newer:7").await, ["/newer:7", "/newer:7d"]);
    let body = answer(&s, "'newer:7d").await;
    assert_eq!(body["filters"], json!([]));
    assert_eq!(paths(&body), ["/newer:7d"]);
    assert_eq!(answer(&s, "newer:7d").await["filters"], json!(["newer:7d"]));
}

#[tokio::test]
async fn folders_under_filters() {
    let s = spawn(|_| {}).await;
    s.mkdir("folder");
    s.write("empty.txt", b"");
    assert!(found(&s, "newer:1d").await.contains(&"/folder/".to_owned()));
    assert_eq!(found(&s, "size:>=0").await, ["/empty.txt"]);
    assert_eq!(found(&s, "size:0").await, ["/empty.txt"]);
}

#[tokio::test]
async fn filter_only_ranking() {
    const HOUR: Duration = Duration::from_secs(3600);
    let s = spawn(|_| {}).await;
    let now = SystemTime::now();
    // Size order and time order differ.
    for (name, size, hours) in [("small", 10, 3), ("medium", 300, 4), ("large", 2000, 2)] {
        s.write(name, &vec![0; size]);
        set_mtime(&s, name, now - hours * HOUR);
    }
    let cases = [
        ("size:>0", ["/large", "/medium", "/small"]),
        ("size:<1mb", ["/small", "/medium", "/large"]),
        ("newer:1y", ["/large", "/small", "/medium"]),
        ("older:1h", ["/medium", "/small", "/large"]),
        ("newer:1y size:>0", ["/large", "/small", "/medium"]),
        ("size:>0 newer:1y", ["/large", "/medium", "/small"]),
    ];
    for (q, want) in cases {
        let body = answer(&s, q).await;
        assert_eq!(paths(&body), want, "{q}");
        for hit in body["results"].as_array().expect("results") {
            assert_eq!(hit["score"], 0, "{q}");
            assert_eq!(hit["indices"], json!([]), "{q}");
        }
        let cut = search(&s, &format!("q={}&limit=2", encode(q))).await;
        assert_eq!(paths(&cut), want[..2], "{q}");
    }
}

#[tokio::test]
async fn filters_respect_scope_and_hidden() {
    let s = spawn(|_| {}).await;
    s.write("sub/in.txt", b"x");
    s.write("sub/.dot.txt", b"x");
    s.write("out.txt", b"x");
    let q = encode("size:>0");
    let scoped = search(&s, &format!("q={q}&path=/sub/")).await;
    assert_eq!(paths(&scoped), ["/sub/in.txt"]);
    let hidden = search(&s, &format!("q={q}&path=/sub/&hidden=1")).await;
    assert_eq!(paths(&hidden), ["/sub/in.txt", "/sub/.dot.txt"]);

    let s = spawn(|c| {
        c.dotfiles = false;
        hide_logs_and_modules(c);
    })
    .await;
    s.write(".dot.txt", b"x");
    s.write("a.log", b"x");
    s.write("node_modules/index.js", b"x");
    s.write("kept.txt", b"x");
    let body = search(&s, &format!("q={q}&hidden=1")).await;
    assert_eq!(paths(&body), ["/kept.txt"]);
}

#[tokio::test]
async fn limits_count_name_atoms_only() {
    let s = spawn(|_| {}).await;
    let atoms = |n| ["a"; 20][..n].join(" ");
    for (q, status) in [
        (["size:>0"; 40].join(" "), 400),
        (format!("{} size:>0 newer:1d", atoms(16)), 200),
        (format!("{} size:>0", atoms(17)), 400),
    ] {
        let r = s.get(&format!("/__serv/api/search?q={}", encode(&q))).await;
        assert_eq!(r.status(), status, "{q}");
    }
}

#[tokio::test]
async fn overflowing_numbers_saturate() {
    let s = spawn(|_| {}).await;
    s.write("file.txt", b"x");
    let cases: [(&str, &[&str]); 4] = [
        ("size:>99999999999999999999tb", &[]),
        ("size:<99999999999999999999tb", &["/file.txt"]),
        ("newer:99999999999y", &["/file.txt"]),
        ("older:99999999999y", &[]),
    ];
    for (q, want) in cases {
        assert_eq!(found(&s, q).await, want, "{q}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn symlink_is_filtered_by_its_target() {
    let s = spawn(|_| {}).await;
    s.write("real/target.bin", &[0; 2000]);
    std::os::unix::fs::symlink(s.path("real/target.bin"), s.path("shortcut")).expect("symlink");
    assert_eq!(
        found(&s, "size:>1kb").await,
        ["/real/target.bin", "/shortcut"]
    );
}

#[tokio::test]
async fn rebuild_refreshes_size_after_in_place_change() {
    let s = spawn(|c| c.search_stale_after = Duration::from_millis(500)).await;
    s.write("file.txt", &[0; 10]);
    assert_eq!(found(&s, "size:>5").await, ["/file.txt"]);
    s.write("file.txt", &[0; 1]);
    tokio::time::sleep(Duration::from_millis(600)).await;
    let mut moved = false;
    for _ in 0..100 {
        if found(&s, "size:>5").await.is_empty() {
            moved = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(moved, "rebuild never picked up the new size");
    assert_eq!(found(&s, "size:<5").await, ["/file.txt"]);
}

#[tokio::test]
async fn filter_only_query_reports_indexing_and_truncated() {
    let root = tempfile::tempdir().expect("root");
    for i in 0..10 {
        std::fs::write(root.path().join(format!("f{i}.txt")), b"").expect("write");
    }
    let config = Config::for_root(root.path());
    let root = Root::new(root.path()).expect("root");
    let query = |q: &str| SearchQuery {
        q: q.into(),
        ..Default::default()
    };

    let search = Search::new(&config, Default::default())
        .with_max_entries(3)
        .with_first_wait(Duration::from_secs(10));
    let r = search
        .query(&root, &query("size:>1tb"))
        .await
        .expect("query");
    assert!(r.truncated);
    assert!(r.results.is_empty());

    let search = Search::new(&config, Default::default()).with_first_wait(Duration::ZERO);
    let r = search.query(&root, &query("SIZE:>0")).await.expect("query");
    assert!(r.indexing);
    assert!(r.results.is_empty());
    assert_eq!(r.filters, ["size:>0"]);
}

#[tokio::test]
async fn size_sums_a_nested_tree() {
    let s = spawn(|_| {}).await;
    s.write("tree/a.bin", &[0; 100]);
    s.write("tree/sub/b.bin", &[0; 250]);
    s.write("tree/sub/deeper/c.bin", &[0; 7]);
    s.write("other/d.bin", &[0; 1000]);
    let r = s.get("/__serv/api/size?path=/tree/").await;
    assert_eq!(r.status(), 200);
    let body: Value = r.json().await.expect("json");
    assert_eq!(body["bytes"], 357);
    assert_eq!(body["files"], 3);
    assert_eq!(body["partial"], false);

    let body: Value = s
        .get("/__serv/api/size?path=%2F")
        .await
        .json()
        .await
        .expect("json");
    assert_eq!(body["bytes"], 1357);
    assert_eq!(body["files"], 4);
}

#[tokio::test]
async fn size_is_cached() {
    let s = spawn(|_| {}).await;
    s.write("tree/a.bin", &[0; 10]);
    let first: Value = s
        .get("/__serv/api/size?path=/tree")
        .await
        .json()
        .await
        .expect("json");
    s.write("tree/b.bin", &[0; 10]);
    let second: Value = s
        .get("/__serv/api/size?path=/tree")
        .await
        .json()
        .await
        .expect("json");
    assert_eq!(first, second);
    assert_eq!(second["bytes"], 10);
}

#[cfg(unix)]
#[tokio::test]
async fn size_does_not_follow_symlinks() {
    let s = spawn(|_| {}).await;
    let outside = tempfile::tempdir().expect("outside");
    std::fs::write(outside.path().join("big.bin"), [0; 5000]).expect("write");
    s.write("tree/a.bin", &[0; 10]);
    std::os::unix::fs::symlink(outside.path(), s.path("tree/out")).expect("symlink");
    let body: Value = s
        .get("/__serv/api/size?path=/tree/")
        .await
        .json()
        .await
        .expect("json");
    assert_eq!(body["bytes"], 10);
    assert_eq!(body["files"], 1);
}

#[tokio::test]
async fn size_reports_partial_past_the_deadline() {
    let s = spawn(|c| c.size_deadline = Duration::ZERO).await;
    s.write("tree/a.bin", &[0; 10]);
    let body: Value = s
        .get("/__serv/api/size?path=/tree/")
        .await
        .json()
        .await
        .expect("json");
    assert_eq!(body["partial"], true);
}

#[tokio::test]
async fn size_errors() {
    let s = spawn(|_| {}).await;
    s.write("tree/a.bin", &[0; 10]);
    for (q, status) in [
        ("path=/../", 400),
        ("path=/tree/%2e%2e/%2e%2e/etc", 400),
        ("path=/tree/a.bin", 400),
        ("path=/missing/", 404),
    ] {
        let r = s.get(&format!("/__serv/api/size?{q}")).await;
        assert_eq!(r.status(), status, "{q}");
        let body: Value = r.json().await.expect("json");
        assert!(body["error"].is_string(), "{q}");
    }
}

/// Asserts a `show_dir = false` 404: JSON `not_found`, nothing from the tree in the body.
async fn assert_hidden(s: &TestServer, url: &str) {
    let r = s.get(url).await;
    assert_eq!(r.status(), 404, "{url}");
    let text = r.text().await.expect("body");
    let body: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(body["error"], "not_found", "{url}");
    assert!(!text.contains("secret"), "{url}: {text}");
}

#[tokio::test]
async fn show_dir_false_hides_search() {
    let s = spawn(|c| c.show_dir = false).await;
    s.write("private/secret.txt", b"shh");
    for q in [
        "q=secret",
        "q=secret&path=/private/",
        "",
        "q=x&path=/nope/",
        "q=x&limit=bad",
    ] {
        assert_hidden(&s, &format!("/__serv/api/search?{q}")).await;
    }
}

#[tokio::test]
async fn show_dir_false_hides_folder_size() {
    let s = spawn(|c| c.show_dir = false).await;
    s.write("private/secret.txt", b"shh");
    for q in ["?path=/private/", "", "?path=/nope/", "?path=/../"] {
        assert_hidden(&s, &format!("/__serv/api/size{q}")).await;
    }
}

#[tokio::test]
async fn search_and_size_answer_200_by_default() {
    let s = spawn(|_| {}).await;
    s.write("private/secret.txt", b"shh");
    let body = search(&s, "q=secret").await;
    assert_eq!(paths(&body), vec!["/private/secret.txt"]);
    let r = s.get("/__serv/api/size?path=/private/").await;
    assert_eq!(r.status(), 200);
    let body: Value = r.json().await.expect("json");
    assert_eq!(body["files"], 1);
}

fn hide_logs_and_modules(c: &mut Config) {
    c.hide = vec!["*.log".parse().unwrap(), "node_modules".parse().unwrap()];
}

#[tokio::test]
async fn hidden_names_are_not_searchable() {
    let s = spawn(hide_logs_and_modules).await;
    s.write("a.log", b"");
    s.write("node_modules/pkg/index.js", b"");
    s.write("docs/deep/b.LOG", b"");
    s.write("docs/deep/c.txt", b"");
    s.write(".env", b"");
    s.write("visible.txt", b"");
    for q in [
        "q=log",
        "q=pkg",
        "q=index",
        "q=b.log",
        "q=log&hidden=1",
        "q=index&hidden=1",
    ] {
        let body = search(&s, q).await;
        assert!(paths(&body).is_empty(), "{q}: {:?}", paths(&body));
    }
    let body = search(&s, "q=txt&hidden=1").await;
    let mut found = paths(&body);
    found.sort();
    assert_eq!(found, ["/docs/deep/c.txt", "/visible.txt"]);
    let body = search(&s, "q=env&hidden=1").await;
    assert_eq!(paths(&body), ["/.env"]);
}

#[tokio::test]
async fn folder_size_does_not_count_hidden_names() {
    let s = spawn(hide_logs_and_modules).await;
    s.write("tree/a.bin", &[0; 100]);
    s.write("tree/b.log", &[0; 500]);
    s.write("tree/node_modules/x.bin", &[0; 900]);
    s.write("tree/sub/c.LOG", &[0; 70]);
    s.write("tree/sub/d.bin", &[0; 7]);
    let body: Value = s
        .get("/__serv/api/size?path=/tree/")
        .await
        .json()
        .await
        .expect("json");
    assert_eq!(body["bytes"], 107);
    assert_eq!(body["files"], 2);
}
