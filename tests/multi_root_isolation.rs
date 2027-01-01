//! A request names one root and never leaves it, and a rule of one root never applies to, or is
//! walked around through, another.

mod multi_root_common;

use std::path::Path;

use multi_root_common::{RootsServer, spawn_roots, unpack};
use reqwest::header::CONTENT_SECURITY_POLICY;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use serv::access::{FileRule, Op};
use serv::config::Config;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// What no refused or missed request may ever answer with.
const SECRET: &str = "s3cr3t-of-B";

fn write(base: &Path, rel: &str, bytes: &str) {
    let path = base.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

#[cfg(unix)]
fn link(base: &Path, to: &str, at: &str) {
    std::os::unix::fs::symlink(base.join(to), base.join(at)).unwrap();
}

/// Users `alice` and `bob`, each with the password `pw`, and the `[[access]]` rules.
fn rules(config: &mut Config, rules: &[(&str, &[(&str, &str)])]) {
    config.auth = vec!["alice:pw".into(), "bob:pw".into()];
    config.file_access = rules
        .iter()
        .map(|(path, allow)| FileRule::new(path, allow))
        .collect();
}

/// Anyone reads, except under `closed`, which only `alice` does.
fn closed_to_bob(config: &mut Config, closed: &str) {
    rules(
        config,
        &[("/", &[("anyone", "read")]), (closed, &[("alice", "all")])],
    );
}

/// The status and body of a `GET` as `user` (nobody when empty).
async fn get_as(server: &RootsServer, user: &str, path: &str) -> (StatusCode, String) {
    let url = format!("{}{path}", server.url);
    let mut request = server.client.request(Method::GET, url);
    if !user.is_empty() {
        request = request.basic_auth(user, Some("pw"));
    }
    let response = request.send().await.expect("GET");
    (response.status(), response.text().await.expect("body"))
}

async fn status(server: &RootsServer, user: &str, path: &str) -> StatusCode {
    let (status, body) = get_as(server, user, path).await;
    if status != StatusCode::OK {
        assert!(!body.contains(SECRET), "{path}: {body}");
    }
    status
}

/// The names in the listing of `path` as `user`.
async fn names(server: &RootsServer, user: &str, path: &str) -> Vec<String> {
    let (status, body) = get_as(server, user, &format!("/__serv/api/list?path={path}")).await;
    assert_eq!(status, StatusCode::OK, "{path}: {body}");
    let listing: Value = serde_json::from_str(&body).expect("JSON");
    let entries = listing["entries"].as_array().expect("entries");
    entries
        .iter()
        .map(|e| e["name"].as_str().unwrap().to_owned())
        .collect()
}

/// The status of a `GET` whose target goes on the wire as written: a URL library would resolve
/// the `..` itself.
async fn raw_status(server: &RootsServer, target: &str) -> u16 {
    let host = server.url.trim_start_matches("http://");
    let mut stream = tokio::net::TcpStream::connect(host).await.expect("connect");
    let request = format!("GET {target} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await.expect("send");
    let mut response = String::new();
    stream.read_to_string(&mut response).await.expect("read");
    assert!(!response.contains(SECRET), "{target}: {response}");
    response.split_whitespace().nth(1).unwrap().parse().unwrap()
}

#[tokio::test]
async fn dot_dot_never_crosses_from_one_root_to_another() {
    let server = spawn_roots(&["A", "B"], |base, _| write(base, "B/x", SECRET)).await;
    for path in [
        "/A/../B/x",
        "/A/%2e%2e/B/x",
        "/A/%2E./B/x",
        "/A/..%2fB/x",
        "/A%2F..%2FB%2Fx",
        "/../B/x",
    ] {
        assert_eq!(raw_status(&server, path).await, 400, "{path}");
        let list = format!("/__serv/api/list?path={path}");
        assert_eq!(raw_status(&server, &list).await, 400, "{list}");
    }
}

#[tokio::test]
async fn an_unknown_root_name_is_not_found() {
    let server = spawn_roots(&["A", "B"], |base, _| write(base, "B/x", SECRET)).await;
    for path in ["/C", "/C/x", "/x", "/__serv/api/list?path=/C/"] {
        assert_eq!(
            status(&server, "", path).await,
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }
}

#[tokio::test]
async fn a_sibling_of_a_root_on_disk_is_not_reachable() {
    let server = spawn_roots(&["A", "B"], |base, _| {
        write(base, "outside/x", SECRET);
        write(base, "beside.txt", SECRET);
    })
    .await;
    for path in ["/outside/x", "/beside.txt", "/A/outside/x", "/A/beside.txt"] {
        assert_eq!(
            status(&server, "", path).await,
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }
}

#[tokio::test]
async fn a_root_name_is_matched_exactly_by_case_and_normalization() {
    // "Vidéos", composed.
    let server = spawn_roots(&["Vid\u{e9}os", "B"], |base, _| {
        write(base, "Vid\u{e9}os/x", "here");
    })
    .await;
    assert_eq!(status(&server, "", "/Vid%C3%A9os/x").await, StatusCode::OK);
    for path in ["/vid%C3%A9os/x", "/VID%C3%89OS/x", "/Vide%CC%81os/x", "/b/"] {
        assert_eq!(
            status(&server, "", path).await,
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }
}

#[tokio::test]
async fn an_encoded_root_name_is_the_same_root() {
    let server = spawn_roots(&["A", "B"], |base, c| {
        write(base, "A/x", "a");
        write(base, "B/x", SECRET);
        closed_to_bob(c, "B");
    })
    .await;
    assert_eq!(status(&server, "bob", "/%41/x").await, StatusCode::OK);
    for path in ["/%42/x", "/%42", "//B//x", "/./B/x"] {
        assert_eq!(
            status(&server, "bob", path).await,
            StatusCode::FORBIDDEN,
            "{path}"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_into_another_root_is_refused_without_follow() {
    let server = spawn_roots(&["A", "B"], |base, c| {
        write(base, "B/dir/x", SECRET);
        link(base, "B/dir", "A/link");
        link(base, "B/dir/x", "A/file-link");
        write(base, "A/own", "a");
        c.index = true;
        link(base, "B/dir/x", "A/index.html");
    })
    .await;
    for path in [
        "/A/link",
        "/A/link/",
        "/A/link/x",
        "/A/file-link",
        "/A/index.html",
    ] {
        assert_eq!(
            status(&server, "", path).await,
            StatusCode::FORBIDDEN,
            "{path}"
        );
    }
    assert_eq!(names(&server, "", "/A/").await, ["own"]);
    // The index link reads as no index at all, so the folder is listed.
    let (code, body) = get_as(&server, "", "/A/?simple").await;
    assert_eq!((code, body.as_str()), (StatusCode::OK, "own\n"));
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_out_of_every_root_is_refused_without_follow() {
    let server = spawn_roots(&["A", "B"], |base, _| {
        write(base, "outside/x", SECRET);
        link(base, "outside", "A/link");
    })
    .await;
    for path in ["/A/link/", "/A/link/x"] {
        assert_eq!(
            status(&server, "", path).await,
            StatusCode::FORBIDDEN,
            "{path}"
        );
    }
    assert!(names(&server, "", "/A/").await.is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn a_precompressed_sibling_never_comes_from_another_root() {
    let server = spawn_roots(&["A", "B"], |base, c| {
        c.gzip = true;
        write(base, "A/page.txt", "plain");
        write(base, "B/x.gz", SECRET);
        link(base, "B/x.gz", "A/page.txt.gz");
    })
    .await;
    let url = format!("{}/A/page.txt", server.url);
    let request = server.client.get(url).header("accept-encoding", "gzip");
    let response = request.send().await.unwrap();
    assert!(response.headers().get("content-encoding").is_none());
    assert_eq!(response.text().await.unwrap(), "plain");
}

#[cfg(unix)]
#[tokio::test]
async fn with_follow_a_link_into_another_root_obeys_that_roots_rules() {
    let server = spawn_roots(&["A", "B"], |base, c| {
        c.follow_external_symlinks = true;
        write(base, "B/private/x", SECRET);
        write(base, "B/open/y", "y");
        link(base, "B/private", "A/link");
        link(base, "B/private/x", "A/file-link");
        link(base, "B/open", "A/open-link");
        closed_to_bob(c, "B/private");
    })
    .await;
    for path in [
        "/A/link",
        "/A/link/",
        "/A/link/x",
        "/A/file-link",
        "/A/link/nope",
        "/__serv/api/list?path=/A/link/",
    ] {
        assert_eq!(
            status(&server, "bob", path).await,
            StatusCode::FORBIDDEN,
            "{path}"
        );
        assert_eq!(
            status(&server, "", path).await,
            StatusCode::UNAUTHORIZED,
            "{path}"
        );
    }
    assert_eq!(names(&server, "bob", "/A/").await, ["open-link"]);
    assert_eq!(
        names(&server, "alice", "/A/").await,
        ["link", "open-link", "file-link"]
    );
    assert_eq!(get_as(&server, "alice", "/A/link/x").await.1, SECRET);
    assert_eq!(get_as(&server, "bob", "/A/open-link/y").await.1, "y");
    // A target in another root is named by its virtual path.
    let (_, body) = get_as(&server, "bob", "/__serv/api/list?path=/A/").await;
    let listing: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(listing["entries"][0]["linkTarget"], "/B/open/");
}

#[cfg(unix)]
#[tokio::test]
async fn with_follow_a_link_into_another_roots_trash_or_cache_stays_hidden() {
    let server = spawn_roots(&["A", "B"], |base, c| {
        c.follow_external_symlinks = true;
        c.cache_dir = base.join("B/cache");
        write(base, "B/cache/thumb", SECRET);
        write(base, "B/.serv-trash/old", SECRET);
        link(base, "B/cache", "A/to-cache");
        link(base, "B/cache/thumb", "A/to-thumb");
        link(base, "B/.serv-trash", "A/to-trash");
        link(base, "B/.serv-trash/old", "A/to-deleted");
    })
    .await;
    for path in [
        "/A/to-cache/",
        "/A/to-cache/thumb",
        "/A/to-thumb",
        "/A/to-trash/",
        "/A/to-trash/old",
        "/A/to-deleted",
        "/B/cache/thumb",
        "/B/.serv-trash/old",
    ] {
        assert_eq!(
            status(&server, "", path).await,
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }
    assert!(names(&server, "", "/A/").await.is_empty());
    assert!(names(&server, "", "/B/").await.is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn a_root_replaced_by_a_symlink_after_startup_is_not_followed() {
    let server = spawn_roots(&["A", "B"], |base, _| {
        write(base, "A/x", "a");
        write(base, "outside/x", SECRET);
    })
    .await;
    assert_eq!(status(&server, "", "/A/x").await, StatusCode::OK);
    for target in ["outside", "B"] {
        std::fs::rename(server.path("A"), server.path("A.old")).unwrap();
        link(&server.base, target, "A");
        write(&server.base, &format!("{target}/x"), SECRET);
        for path in ["/A/", "/A/x"] {
            assert_eq!(
                status(&server, "", path).await,
                StatusCode::FORBIDDEN,
                "{path}"
            );
        }
        assert_eq!(names(&server, "", "/").await, ["B"]);
        std::fs::remove_file(server.path("A")).unwrap();
        std::fs::rename(server.path("A.old"), server.path("A")).unwrap();
    }
}

#[tokio::test]
async fn a_rule_for_one_root_does_not_apply_to_the_same_path_in_another() {
    let server = spawn_roots(&["A", "B"], |base, c| {
        write(base, "A/private/x", "open");
        write(base, "B/private/x", SECRET);
        closed_to_bob(c, "B/private");
    })
    .await;
    assert_eq!(status(&server, "bob", "/A/private/x").await, StatusCode::OK);
    assert_eq!(
        status(&server, "bob", "/B/private/x").await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(names(&server, "bob", "/A/").await, ["private"]);
    assert!(names(&server, "bob", "/B/").await.is_empty());
}

#[tokio::test]
async fn anonymous_dir_opens_only_that_root() {
    let server = spawn_roots(&["A", "B"], |base, c| {
        write(base, "A/pub/x", "a");
        write(base, "B/pub/x", SECRET);
        c.auth = vec!["alice:pw".into()];
        c.anonymous_dir = Some("A/pub".into());
    })
    .await;
    assert_eq!(status(&server, "", "/A/pub/").await, StatusCode::OK);
    assert_eq!(status(&server, "", "/A/pub/x").await, StatusCode::OK);
    for path in [
        "/B/pub/",
        "/B/pub/x",
        "/A/",
        "/",
        "/?simple",
        "/__serv/api/list",
    ] {
        assert_eq!(
            status(&server, "", path).await,
            StatusCode::UNAUTHORIZED,
            "{path}"
        );
    }
}

#[tokio::test]
async fn the_top_listing_shows_only_readable_roots() {
    let server = spawn_roots(&["A", "B"], |_, c| closed_to_bob(c, "B")).await;
    for user in ["", "bob"] {
        assert_eq!(names(&server, user, "/").await, ["A"], "{user:?}");
        assert_eq!(
            get_as(&server, user, "/?simple").await.1,
            "A/\n",
            "{user:?}"
        );
        let (_, page) = get_as(&server, user, "/?raw").await;
        assert!(!page.contains("/B/"), "{page}");
    }
    assert_eq!(names(&server, "alice", "/").await, ["A", "B"]);
}

#[tokio::test]
async fn the_top_level_needs_read_at_slash() {
    let server = spawn_roots(&["A", "B"], |base, c| {
        write(base, "A/x", "a");
        rules(
            c,
            &[("/", &[("alice", "read")]), ("A", &[("anyone", "read")])],
        );
    })
    .await;
    for path in [
        "/",
        "/?simple",
        "/?raw",
        "/?hash",
        "/__serv/api/list?path=/",
    ] {
        assert_eq!(
            status(&server, "", path).await,
            StatusCode::UNAUTHORIZED,
            "{path}"
        );
        assert_eq!(
            status(&server, "bob", path).await,
            StatusCode::FORBIDDEN,
            "{path}"
        );
    }
    assert_eq!(names(&server, "alice", "/").await, ["A", "B"]);
    // A root can be open under a closed top level, which it then doesn't point to.
    let (code, body) = get_as(&server, "", "/__serv/api/list?path=/A/").await;
    assert_eq!(code, StatusCode::OK);
    let listing: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(listing["parent"], Value::Null);
}

#[tokio::test]
async fn a_missing_path_under_a_closed_root_is_refused_not_404() {
    let server = spawn_roots(&["A", "B"], |_, c| closed_to_bob(c, "B")).await;
    for path in ["/B/nope", "/B/nope/deeper"] {
        assert_eq!(
            status(&server, "bob", path).await,
            StatusCode::FORBIDDEN,
            "{path}"
        );
        assert_eq!(
            status(&server, "", path).await,
            StatusCode::UNAUTHORIZED,
            "{path}"
        );
    }
    assert_eq!(
        status(&server, "bob", "/A/nope").await,
        StatusCode::NOT_FOUND
    );
    #[cfg(unix)]
    {
        link(&server.base, "B", "A/link");
        // Without follow the link itself is refused, whatever is under it.
        assert_eq!(
            status(&server, "bob", "/A/link/nope").await,
            StatusCode::FORBIDDEN
        );
    }
}

#[tokio::test]
async fn the_sandbox_header_follows_the_rule_of_the_files_own_root() {
    let server = spawn_roots(&["A", "B"], |base, c| {
        c.follow_external_symlinks = true;
        c.trusted_static_site = true;
        write(base, "A/page.html", "<p>a</p>");
        write(base, "B/page.html", "<p>b</p>");
        #[cfg(unix)]
        link(base, "B/page.html", "A/link.html");
        rules(
            c,
            &[
                ("/", &[("anyone", "read")]),
                (
                    "B",
                    &[("anyone", "read"), ("anyone", "upload"), ("alice", "all")],
                ),
            ],
        );
    })
    .await;
    let sandboxed = async |path: &str| {
        let response = server.get(path).await;
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        response.headers().get(CONTENT_SECURITY_POLICY).is_some()
    };
    assert!(!sandboxed("/A/page.html").await);
    assert!(sandboxed("/B/page.html").await);
    #[cfg(unix)]
    assert!(sandboxed("/A/link.html").await);
}

/// The result paths of a search as `user`, sorted, once the index is built.
async fn found(server: &RootsServer, user: &str, query: &str) -> Vec<String> {
    let url = format!("/__serv/api/search?{query}");
    for _ in 0..100 {
        let (status, body) = get_as(server, user, &url).await;
        assert_eq!(status, StatusCode::OK, "{query}: {body}");
        let body: Value = serde_json::from_str(&body).expect("JSON");
        if body["indexing"] != true {
            let results = body["results"].as_array().expect("results");
            let mut paths: Vec<String> = results
                .iter()
                .map(|r| r["path"].as_str().expect("path").to_owned())
                .collect();
            paths.sort();
            return paths;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("index never finished building");
}

/// The entry names of the download `query` as `user`, the same in every format once a tar's
/// wrapping folder is taken off, and holding nothing of `SECRET` unless the caller is alice.
async fn archived(server: &RootsServer, user: &str, query: &str) -> Vec<String> {
    // A tar of one folder holds the folder itself, a zip only what is in it.
    let top = query == "path=/" || query.starts_with("path=/&");
    let wrapper = query
        .trim_start_matches("path=/")
        .split(['/', '&'])
        .next()
        .map(|name| format!("{name}/"))
        .expect("a folder");
    let mut names: Option<Vec<String>> = None;
    for format in ["zip", "tar", "tar.gz"] {
        let url = format!("{}/__serv/download?{query}&format={format}", server.url);
        let mut request = server.client.get(url);
        if !user.is_empty() {
            request = request.basic_auth(user, Some("pw"));
        }
        let response = request.send().await.expect("download");
        assert_eq!(response.status(), StatusCode::OK, "{format} {query}");
        let entries = unpack(format, &response.bytes().await.expect("body"));
        for (name, data) in &entries {
            assert!(!String::from_utf8_lossy(data).contains(SECRET), "{name}");
        }
        let found: Vec<String> = entries
            .into_keys()
            .filter_map(|name| {
                if top || format == "zip" {
                    return Some(name);
                }
                let inner = name.strip_prefix(&wrapper).expect("inside the folder");
                (!inner.is_empty()).then(|| inner.to_owned())
            })
            .collect();
        match &names {
            Some(names) => assert_eq!(&found, names, "{format} {query}"),
            None => names = Some(found),
        }
    }
    names.unwrap_or_default()
}

#[tokio::test]
async fn search_never_returns_another_roots_closed_folder() {
    let server = spawn_roots(&["A", "B"], |base, c| {
        write(base, "A/private/note.txt", "open");
        write(base, "B/private/note.txt", SECRET);
        write(base, "B/open.note", "b");
        closed_to_bob(c, "B/private");
    })
    .await;
    let open = ["/A/private/note.txt", "/B/open.note"];
    for query in ["q=note", "q=note&path=/", "q=size:>=0 note"] {
        assert_eq!(found(&server, "bob", query).await, open, "{query}");
        assert_eq!(found(&server, "", query).await, open, "{query}");
    }
    for scope in ["/B/private", "/B/private/nope"] {
        let query = format!("q=note&path={scope}");
        assert!(found(&server, "bob", &query).await.is_empty(), "{scope}");
    }
    assert_eq!(found(&server, "alice", "q=note").await.len(), 3);
}

#[cfg(unix)]
#[tokio::test]
async fn search_skips_a_link_into_another_root_without_follow() {
    let server = spawn_roots(&["A", "B"], |base, _| {
        write(base, "B/dir/note.txt", SECRET);
        link(base, "B/dir", "A/note-dir");
        link(base, "B/dir/note.txt", "A/note-file");
        write(base, "A/note.txt", "a");
    })
    .await;
    assert_eq!(
        found(&server, "", "q=note").await,
        ["/A/note.txt", "/B/dir/note.txt"]
    );
    let response = server
        .get("/__serv/api/search?q=note&path=/A/note-dir")
        .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[cfg(unix)]
#[tokio::test]
async fn with_follow_search_judges_a_link_by_the_other_roots_rules() {
    let server = spawn_roots(&["A", "B"], |base, c| {
        c.follow_external_symlinks = true;
        write(base, "B/private/x", SECRET);
        write(base, "B/.serv-trash/x", SECRET);
        link(base, "B/private", "A/note-private");
        link(base, "B/private/x", "A/note-file");
        link(base, "B/.serv-trash", "A/note-trash");
        closed_to_bob(c, "B/private");
    })
    .await;
    assert!(found(&server, "bob", "q=note").await.is_empty());
    assert_eq!(
        found(&server, "alice", "q=note").await,
        ["/A/note-file", "/A/note-private/"]
    );
}

#[tokio::test]
async fn an_archive_of_the_top_leaves_out_unreadable_roots() {
    let server = spawn_roots(&["A", "B"], |base, c| {
        write(base, "A/x", "a");
        write(base, "A/closed/x", SECRET);
        write(base, "B/x", SECRET);
        write(base, "B/pub/x", SECRET);
        rules(
            c,
            &[
                ("/", &[("anyone", "read")]),
                ("A/closed", &[("alice", "all")]),
                ("B", &[("alice", "all")]),
                ("B/pub", &[("anyone", "read")]),
            ],
        );
    })
    .await;
    assert_eq!(archived(&server, "bob", "path=/").await, ["A/", "A/x"]);
    // Asking for a closed root by name gets no more.
    assert!(archived(&server, "bob", "path=/&name=B").await.is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn an_archive_skips_a_link_into_another_root_without_follow() {
    let server = spawn_roots(&["A", "B"], |base, _| {
        write(base, "B/dir/x", SECRET);
        link(base, "B/dir", "A/link");
        link(base, "B/dir/x", "A/file-link");
        write(base, "A/own", "a");
        write(base, "B/dir/x", SECRET);
    })
    .await;
    assert_eq!(archived(&server, "", "path=/A/").await, ["own"]);
    // B itself is in the archive of the top, under its own name only.
    let url = format!("{}/__serv/download?path=/", server.url);
    let response = server.client.get(url).send().await.unwrap();
    let entries = unpack("zip", &response.bytes().await.unwrap());
    let names: Vec<&str> = entries.keys().map(String::as_str).collect();
    assert_eq!(names, ["A/", "A/own", "B/", "B/dir/", "B/dir/x"]);
}

#[cfg(unix)]
#[tokio::test]
async fn with_follow_an_archive_applies_the_other_roots_rules() {
    let server = spawn_roots(&["A", "B"], |base, c| {
        c.follow_external_symlinks = true;
        write(base, "B/private/x", SECRET);
        write(base, "B/.serv-trash/x", SECRET);
        write(base, "B/open/y", "y");
        link(base, "B/private", "A/link");
        link(base, "B/private/x", "A/file-link");
        link(base, "B/.serv-trash", "A/trash-link");
        link(base, "B/.serv-trash/x", "A/deleted-link");
        link(base, "B/open", "A/open-link");
        // A link to the folder holding every root: B's rules still apply on the way down.
        link(base, "", "A/up");
        closed_to_bob(c, "B/private");
    })
    .await;
    let entries = archived(&server, "bob", "path=/A/").await;
    assert_eq!(
        entries,
        [
            "open-link/",
            "open-link/y",
            "up/",
            "up/A/",
            "up/A/open-link/",
            "up/A/open-link/y",
            "up/A/up/",
            "up/B/",
            "up/B/open/",
            "up/B/open/y",
        ]
    );
    // The same walk as a size: B's private file and trash don't count.
    let (status, body) = get_as(&server, "bob", "/__serv/api/size?path=/A/up/").await;
    assert_eq!(status, StatusCode::OK);
    let size: Value = serde_json::from_str(&body).unwrap();
    assert_eq!((&size["files"], &size["bytes"]), (&1.into(), &1.into()));
}

#[cfg(unix)]
#[tokio::test]
async fn a_root_swapped_for_a_link_is_not_walked() {
    let server = spawn_roots(&["A", "B"], |base, _| {
        write(base, "A/x", "a");
        write(base, "B/y", "b");
        write(base, "outside/note", SECRET);
    })
    .await;
    // An answered request means the roots have been opened.
    assert_eq!(status(&server, "", "/A/x").await, StatusCode::OK);
    std::fs::rename(server.path("A"), server.path("A.old")).unwrap();
    link(&server.base, "outside", "A");
    // A negated word alone matches every entry, folders too.
    assert_eq!(found(&server, "", "q=!zzz").await, ["/B/", "/B/y"]);
    assert_eq!(archived(&server, "", "path=/").await, ["B/", "B/y"]);
    let (_, body) = get_as(&server, "", "/__serv/api/size?path=/").await;
    let size: Value = serde_json::from_str(&body).unwrap();
    assert_eq!((&size["files"], &size["bytes"]), (&1.into(), &1.into()));
}

/// The routes that answer about one file, each with `path=` to fill in.
const FILE_ROUTES: [&str; 6] = [
    "/__serv/api/meta?",
    "/__serv/thumb?size=128&",
    "/__serv/api/zip/list?",
    "/__serv/zip/entry?entry=x&",
    "/__serv/api/subtitles?",
    "/__serv/vtt?",
];

#[tokio::test]
async fn file_routes_are_404_on_the_top_level() {
    let server = spawn_roots(&["A", "B"], |base, _| write(base, "B/x", SECRET)).await;
    for route in FILE_ROUTES {
        for path in ["/", "", "%2F"] {
            let url = format!("{route}path={path}");
            assert_eq!(
                status(&server, "", &url).await,
                StatusCode::NOT_FOUND,
                "{url}"
            );
        }
    }
}

#[tokio::test]
async fn file_routes_cannot_reach_across_roots_with_dot_dot() {
    let server = spawn_roots(&["A", "B"], |base, c| {
        write(base, "B/x.srt", SECRET);
        write(base, "B/x.png", SECRET);
        closed_to_bob(c, "B");
    })
    .await;
    for route in FILE_ROUTES {
        for path in ["/A/../B/x.srt", "/A/%2e%2e/B/x.png", "/A/..%2FB/x.srt"] {
            let url = format!("{route}path={path}");
            assert_eq!(raw_status(&server, &url).await, 400, "{url}");
        }
        let url = format!("{route}path=/B/x.srt");
        assert_eq!(
            status(&server, "bob", &url).await,
            StatusCode::FORBIDDEN,
            "{url}"
        );
    }
}

#[tokio::test]
async fn thumbnails_of_same_named_files_in_two_roots_differ() {
    let server = spawn_roots(&["A", "B"], |base, _| {
        for (file, shade) in [("A/p.png", 10), ("B/p.png", 240)] {
            let pixels = image::RgbImage::from_pixel(32, 32, image::Rgb([shade; 3]));
            pixels.save(base.join(file)).unwrap();
            // The same time in both, so only the location tells them apart.
            let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
            let image = std::fs::File::options().write(true).open(base.join(file));
            image.unwrap().set_modified(time).unwrap();
        }
    })
    .await;
    let mut shades = Vec::new();
    for root in ["A", "B"] {
        let response = server
            .get(&format!("/__serv/thumb?path=/{root}/p.png&size=128"))
            .await;
        assert_eq!(response.status(), StatusCode::OK, "{root}");
        let thumb = image::load_from_memory(&response.bytes().await.unwrap()).unwrap();
        shades.push(thumb.to_rgb8().get_pixel(0, 0)[0]);
    }
    assert!(shades[0] < 60 && shades[1] > 190, "{shades:?}");
}

#[tokio::test]
async fn subtitles_beside_a_video_are_found_only_in_its_own_root() {
    let server = spawn_roots(&["A", "B"], |base, _| {
        write(base, "A/movie.mp4", "v");
        write(base, "A/movie.fr.srt", "");
        write(base, "B/movie.mp4", "v");
        write(base, "B/movie.en.srt", SECRET);
        #[cfg(unix)]
        link(base, "B/movie.en.srt", "A/movie.de.srt");
    })
    .await;
    let tracks = async |root: &str| {
        let url = format!("/__serv/api/subtitles?path=/{root}/movie.mp4");
        let (status, body) = get_as(&server, "", &url).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let body: Value = serde_json::from_str(&body).unwrap();
        let tracks = body["tracks"].as_array().unwrap();
        tracks
            .iter()
            .map(|t| t["path"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(tracks("A").await, ["/A/movie.fr.srt"]);
    assert_eq!(tracks("B").await, ["/B/movie.en.srt"]);
}

const TOP_READ_ONLY: &str =
    "the top level only lists the served folders, so nothing can be changed there";

/// Every file and folder under `dir` with its bytes, and every link with its target: equal
/// before and after means that nothing was created, changed or removed.
fn contents(dir: &Path) -> std::collections::BTreeMap<std::path::PathBuf, Vec<u8>> {
    let mut out = std::collections::BTreeMap::new();
    let mut paths = vec![dir.to_path_buf()];
    while let Some(path) = paths.pop() {
        let meta = std::fs::symlink_metadata(&path).expect("stat");
        let what = if meta.is_dir() {
            let entries = std::fs::read_dir(&path).expect("read folder");
            paths.extend(entries.map(|e| e.expect("entry").path()));
            b"folder".to_vec()
        } else if meta.is_symlink() {
            let target = std::fs::read_link(&path).expect("read link");
            format!("link to {}", target.display()).into_bytes()
        } else {
            std::fs::read(&path).expect("read file")
        };
        out.insert(path, what);
    }
    out
}

/// A write as `alice`: the status and the body.
async fn send(
    server: &RootsServer,
    method: Method,
    target: &str,
    body: Option<Value>,
) -> (StatusCode, String) {
    let mut request = server
        .client
        .request(method, format!("{}{target}", server.url))
        .basic_auth("alice", Some("pw"))
        .header("X-Serv-Write", "1")
        .header("Upload-Offset", "0")
        .header("Upload-Length", "3");
    request = match body {
        Some(body) => request.json(&body),
        None => request.body("new"),
    };
    let response = request.send().await.expect("request");
    (response.status(), response.text().await.expect("body"))
}

/// The API writes of one new or changed thing in the folder `dir`, the last naming `dir/f.txt`.
fn api_writes(dir: &str) -> Vec<(Method, String, Option<Value>)> {
    let file = format!("{dir}/f.txt");
    let upload = format!("/__serv/api/fs/upload?path={dir}&name=new.txt");
    let edit = format!("/__serv/api/fs/edit?path={dir}&name=f.txt&onConflict=overwrite");
    let post = |route: &str, body: Value| {
        let target = format!("/__serv/api/fs/{route}");
        (Method::POST, target, Some(body))
    };
    vec![
        (Method::PUT, upload.clone(), None),
        (Method::PATCH, upload, None),
        (Method::PUT, edit, None),
        post("mkdir", json!({"path": dir, "name": "new"})),
        post("rename", json!({"path": file, "newName": "g.txt"})),
        post("delete", json!({"path": file, "recursive": true})),
    ]
}

/// Every door refuses a write to the top level with its own message.
#[tokio::test]
async fn the_top_level_refuses_every_write() {
    // With and without a rule at `/` that grants the operation.
    for rule_at_top in [true, false] {
        let server = spawn_roots(&["A", "B"], |base, c| {
            write(base, "A/f.txt", "a");
            write(base, "B/f.txt", "b");
            c.webdav = true;
            let top = if rule_at_top { "all" } else { "read" };
            rules(c, &[("/", &[("alice", top)]), ("A", &[("alice", "all")])]);
        })
        .await;
        server.get("/__serv/api/info").await;
        let before = contents(&server.base);

        let mut requests = Vec::new();
        // Uploads and edits of a new name at the top, and of a name that starts with no root.
        for name in ["new.txt", "nope/new.txt", "C/new.txt"] {
            let upload = format!("/__serv/api/fs/upload?path=/&name={name}");
            requests.push((Method::PUT, upload.clone(), None));
            requests.push((Method::PATCH, upload.clone(), None));
            requests.push((Method::DELETE, upload, None));
        }
        let post = |route: &str, body: Value| {
            let target = format!("/__serv/api/fs/{route}");
            (Method::POST, target, Some(body))
        };
        requests.extend([
            // A root's own name is no upload into it.
            (
                Method::PUT,
                "/__serv/api/fs/upload?path=/&name=A".into(),
                None,
            ),
            (
                Method::PUT,
                "/__serv/api/fs/edit?path=/&name=new.txt".into(),
                None,
            ),
            post("mkdir", json!({"path": "/", "name": "new"})),
            post("mkdir", json!({"path": "/", "name": "A"})),
            // The raw doors.
            (Method::PUT, "/new.txt".into(), None),
            (Method::PUT, "/A".into(), None),
            (Method::PUT, "/nope/new.txt".into(), None),
            (Method::PATCH, "/new.txt".into(), None),
            (
                Method::DELETE,
                "/__serv/api/fs/upload?path=/&name=A".into(),
                None,
            ),
            // The roots themselves.
            post("rename", json!({"path": "/A", "newName": "C"})),
            post("rename", json!({"path": "/A/", "newName": "C"})),
            post("delete", json!({"path": "/A", "recursive": true})),
            post("delete", json!({"path": "/", "recursive": true})),
            post("move", json!({"path": "/A", "dest": "/B"})),
        ]);
        for (method, target, body) in requests {
            let (status, answer) = send(&server, method.clone(), &target, body).await;
            let what = format!("{method} {target} ({rule_at_top}): {answer}");
            assert_eq!(status, StatusCode::FORBIDDEN, "{what}");
            assert!(answer.contains(TOP_READ_ONLY), "{what}");
        }
        // WebDAV checks the rules itself first, in words of its own.
        for (method, target) in [(Method::PUT, "/dav/new.txt"), (Method::DELETE, "/dav/A")] {
            let (status, answer) = send(&server, method, target, None).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{target}: {answer}");
        }
        // `HEAD` has no body to say why.
        let head = "/__serv/api/fs/upload?path=/&name=new.txt";
        let (status, _) = send(&server, Method::HEAD, head, None).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(contents(&server.base), before);
    }
}

/// No write reaches `B` through the link `A/link`, or `A/alias.txt`, with or without the flag
/// that lets reads follow them.
#[cfg(unix)]
#[tokio::test]
async fn writes_never_follow_a_link_into_another_root() {
    for follow in [false, true] {
        let server = spawn_roots(&["A", "B"], |base, c| {
            write(base, "B/sub/f.txt", "b");
            link(base, "B/sub", "A/link");
            link(base, "B/sub/f.txt", "A/alias.txt");
            c.auth = vec!["alice:pw".into()];
            c.write = true;
            c.follow_external_symlinks = follow;
        })
        .await;
        server.get("/__serv/api/info").await;
        let before = contents(&server.base);

        let mut requests = api_writes("/A/link");
        for (path, name) in [("/A", "link/new.txt"), ("/", "A/link/new.txt")] {
            let upload = format!("/__serv/api/fs/upload?path={path}&name={name}");
            requests.push((Method::PUT, upload.clone(), None));
            requests.push((Method::PATCH, upload, None));
        }
        requests.extend([
            (Method::PUT, "/A/link/new.txt".into(), None),
            (Method::PATCH, "/A/link/new.txt".into(), None),
            (Method::PUT, "/A/link/deep/new.txt".into(), None),
            // The link to a file is no way to that file either.
            (
                Method::PUT,
                "/__serv/api/fs/upload?path=/A&name=alias.txt&onConflict=overwrite".into(),
                None,
            ),
            (
                Method::PUT,
                "/__serv/api/fs/edit?path=/A&name=alias.txt&onConflict=overwrite".into(),
                None,
            ),
            (Method::PUT, "/A/alias.txt".into(), None),
        ]);
        for (method, target, body) in requests {
            let (status, answer) = send(&server, method.clone(), &target, body).await;
            assert_eq!(
                status,
                StatusCode::FORBIDDEN,
                "{method} {target} ({follow}): {answer}"
            );
        }
        assert_eq!(contents(&server.base), before);

        // Deleting the link removes the link alone.
        let delete = json!({"path": "/A/link", "recursive": true});
        let (status, answer) =
            send(&server, Method::POST, "/__serv/api/fs/delete", Some(delete)).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert!(std::fs::symlink_metadata(server.path("A/link")).is_err());
        assert_eq!(
            std::fs::read_to_string(server.path("B/sub/f.txt")).unwrap(),
            "b"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn renaming_a_link_says_nothing_about_a_file_in_a_closed_root() {
    // 2001-09-09, long before the link is made.
    const MTIME: u64 = 1_000_000_000;
    let server = spawn_roots(&["A", "B"], |base, c| {
        write(base, "B/x", SECRET);
        std::fs::File::options()
            .write(true)
            .open(base.join("B/x"))
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(MTIME))
            .unwrap();
        link(base, "B/x", "A/for-alice");
        link(base, "B/x", "A/for-bob");
        c.follow_external_symlinks = true;
        rules(
            c,
            &[
                (
                    "A",
                    &[("anyone", "read"), ("alice", "rename"), ("bob", "rename")],
                ),
                ("B", &[("alice", "all")]),
            ],
        );
    })
    .await;
    server.get("/__serv/api/info").await;

    let mut entries = Vec::new();
    for user in ["alice", "bob"] {
        let rename = json!({"path": format!("/A/for-{user}"), "newName": format!("of-{user}")});
        let (status, answer) = post_as(&server, user, "rename", rename).await;
        assert_eq!(status, StatusCode::OK, "{user}: {answer}");
        entries.push(serde_json::from_str::<Value>(&answer).unwrap());
    }
    let [alice, bob] = &entries[..] else {
        panic!("two answers")
    };
    // `alice` reads `B`, so is told about the file; `bob` gets the link's own size and date.
    assert_eq!(alice["size"], SECRET.len(), "{alice}");
    assert_eq!(alice["mtime"], MTIME * 1000, "{alice}");
    assert_ne!(bob["size"], SECRET.len(), "{bob}");
    assert!(bob["mtime"].as_u64().unwrap() > MTIME * 1000, "{bob}");
    assert_eq!(bob.get("linkTarget"), None, "{bob}");
}

#[tokio::test]
async fn allow_upload_dir_is_scoped_to_its_root() {
    let server = spawn_roots(&["A", "B"], |base, c| {
        std::fs::create_dir_all(base.join("A/inbox")).unwrap();
        std::fs::create_dir_all(base.join("B/inbox")).unwrap();
        c.auth = vec!["alice:pw".into()];
        c.allow_dirs = vec![(Op::Upload, "A/inbox".into())];
    })
    .await;
    let upload = |path: &str| format!("/__serv/api/fs/upload?path={path}&name=new.txt");
    let (status, answer) = send(&server, Method::PUT, &upload("/A/inbox"), None).await;
    assert!(status.is_success(), "{status}: {answer}");
    for path in ["/B/inbox", "/B", "/A"] {
        let (status, _) = send(&server, Method::PUT, &upload(path), None).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
    }
    let from_top = "/__serv/api/fs/upload?path=/&name=B/inbox/new.txt";
    let (status, _) = send(&server, Method::PUT, from_top, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        std::fs::read_dir(server.path("B/inbox")).unwrap().count(),
        0
    );
}

#[tokio::test]
async fn a_write_rule_in_one_root_grants_nothing_in_another() {
    let server = spawn_roots(&["A", "B"], |base, c| {
        write(base, "A/d/f.txt", "a");
        write(base, "B/d/f.txt", "b");
        rules(
            c,
            &[("/", &[("alice", "read")]), ("A", &[("alice", "all")])],
        );
    })
    .await;
    server.get("/__serv/api/info").await;
    let before = contents(&server.path("B"));
    for (method, target, body) in api_writes("/B/d") {
        let (status, answer) = send(&server, method.clone(), &target, body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {target}: {answer}");
    }
    for target in [
        "/B/d/new.txt",
        "/__serv/api/fs/upload?path=/&name=B/new.txt",
    ] {
        let (status, _) = send(&server, Method::PUT, target, None).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{target}");
    }
    assert_eq!(contents(&server.path("B")), before);
    // The same writes go through where the rule is.
    let upload = "/__serv/api/fs/upload?path=/A/d&name=new.txt";
    let (status, answer) = send(&server, Method::PUT, upload, None).await;
    assert!(status.is_success(), "{status}: {answer}");
}

#[tokio::test]
async fn a_folder_with_a_rule_in_its_root_is_still_pinned() {
    let server = spawn_roots(&["A", "B"], |base, c| {
        std::fs::create_dir_all(base.join("A/keep/inner")).unwrap();
        std::fs::create_dir_all(base.join("B/keep/inner")).unwrap();
        rules(
            c,
            &[
                ("/", &[("alice", "all")]),
                ("A/keep/inner", &[("alice", "all")]),
            ],
        );
    })
    .await;
    for folder in ["/A/keep", "/A/keep/inner"] {
        for (route, body) in [
            ("delete", json!({"path": folder, "recursive": true})),
            ("rename", json!({"path": folder, "newName": "moved"})),
        ] {
            let target = format!("/__serv/api/fs/{route}");
            let (status, answer) = send(&server, Method::POST, &target, Some(body)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{route} {folder}: {answer}");
            assert!(answer.contains("access rule"), "{answer}");
        }
    }
    assert!(server.path("A/keep/inner").is_dir());
    // The same path in the other root has no rule.
    let delete = json!({"path": "/B/keep", "recursive": false});
    let (status, _) = send(&server, Method::POST, "/__serv/api/fs/delete", Some(delete)).await;
    assert_eq!(status, StatusCode::CONFLICT, "not empty, but not pinned");
    let rename = json!({"path": "/B/keep", "newName": "moved"});
    let (status, answer) = send(&server, Method::POST, "/__serv/api/fs/rename", Some(rename)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

#[cfg(unix)]
#[tokio::test]
async fn trash_and_part_files_are_hidden_in_every_root() {
    const PART: &str = ".serv-upload-0123456789abcdef0123456789abcdef.part";
    let server = spawn_roots(&["A", "B"], |base, c| {
        for root in ["A", "B"] {
            write(base, &format!("{root}/f.txt"), "f");
            write(base, &format!("{root}/{PART}"), SECRET);
        }
        c.auth = vec!["alice:pw".into()];
        c.write = true;
        c.trash = true;
    })
    .await;
    for root in ["A", "B"] {
        let delete = json!({"path": format!("/{root}/f.txt")});
        let (status, answer) =
            send(&server, Method::POST, "/__serv/api/fs/delete", Some(delete)).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert!(server.path(root).join(".serv-trash").is_dir());
        assert!(
            names(&server, "alice", &format!("/{root}/"))
                .await
                .is_empty()
        );
        for hidden in [".serv-trash/", PART] {
            let path = format!("/{root}/{hidden}");
            assert_eq!(
                status_of_get(&server, &path).await,
                StatusCode::NOT_FOUND,
                "{path}"
            );
        }
        let into = format!("/__serv/api/fs/upload?path=/{root}/.serv-trash&name=new.txt");
        let (status, _) = send(&server, Method::PUT, &into, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{into}");
    }
}

/// The status of a `GET` as `alice`, whose body holds nothing secret.
#[cfg(unix)]
async fn status_of_get(server: &RootsServer, path: &str) -> StatusCode {
    status(server, "alice", path).await
}

#[tokio::test]
async fn a_name_reserved_for_serv_cannot_be_created_in_any_root() {
    let server = spawn_roots(&["A", "B"], |base, c| {
        write(base, "A/f.txt", "a");
        write(base, "B/f.txt", "b");
        c.auth = vec!["alice:pw".into()];
        c.write = true;
    })
    .await;
    server.get("/__serv/api/info").await;
    let before = contents(&server.base);
    for root in ["A", "B"] {
        for name in [".serv-trash", ".serv-upload-x.part"] {
            let mut requests = vec![
                (
                    Method::PUT,
                    format!("/__serv/api/fs/upload?path=/{root}&name={name}"),
                    None,
                ),
                (
                    Method::PUT,
                    format!("/__serv/api/fs/upload?path=/&name={root}/{name}/x"),
                    None,
                ),
            ];
            requests.push((
                Method::POST,
                "/__serv/api/fs/mkdir".into(),
                Some(json!({"path": format!("/{root}"), "name": name})),
            ));
            requests.push((
                Method::POST,
                "/__serv/api/fs/rename".into(),
                Some(json!({"path": format!("/{root}/f.txt"), "newName": name})),
            ));
            for (method, target, body) in requests {
                let (status, answer) = send(&server, method, &target, body).await;
                assert_eq!(status, StatusCode::FORBIDDEN, "{target}: {answer}");
                assert!(answer.contains("reserved"), "{answer}");
            }
        }
    }
    assert_eq!(contents(&server.base), before);
}

/// A `POST fs/<route>` as `user`: the status and the body.
async fn post_as(
    server: &RootsServer,
    user: &str,
    route: &str,
    body: Value,
) -> (StatusCode, String) {
    let response = server
        .client
        .post(format!("{}/__serv/api/fs/{route}", server.url))
        .basic_auth(user, Some("pw"))
        .header("X-Serv-Write", "1")
        .json(&body)
        .send()
        .await
        .expect("POST");
    (response.status(), response.text().await.expect("body"))
}

/// A WebDAV `MOVE` or `COPY` of `from` to `to`, both paths under `/dav`, as `alice`.
async fn dav_to(server: &RootsServer, verb: &str, from: &str, to: &str) -> (StatusCode, String) {
    let method = Method::from_bytes(verb.as_bytes()).unwrap();
    let response = server
        .client
        .request(method, format!("{}/dav{from}", server.url))
        .basic_auth("alice", Some("pw"))
        .header("Destination", format!("/dav{to}"))
        .send()
        .await
        .expect("request");
    (response.status(), response.text().await.expect("body"))
}

/// `alice`'s grant of each word in the comma-separated `words`.
fn each(words: &str) -> Vec<(&str, &str)> {
    words.split(',').map(|word| ("alice", word)).collect()
}

/// Roots `A` and `B`, each with `f.txt` and `d/g.txt`, where `alice` holds `a` in `A` and `b`
/// in `B`.
async fn alice_holds(a: &str, b: &str) -> RootsServer {
    let server = spawn_roots(&["A", "B"], |base, c| {
        for root in ["A", "B"] {
            write(base, &format!("{root}/f.txt"), root);
            write(base, &format!("{root}/d/g.txt"), root);
            std::fs::create_dir(base.join(root).join("in")).unwrap();
        }
        c.webdav = true;
        rules(c, &[("A", &each(a)), ("B", &each(b))]);
    })
    .await;
    server.get("/__serv/api/info").await;
    server
}

#[tokio::test]
async fn a_move_between_roots_needs_the_permission_in_both() {
    // Each row is one permission short of a move from `A` to `B`, of a file or of a folder.
    for (a, b, path) in [
        ("read,rename", "read,rename", "/A/f.txt"),
        ("read,rename", "all", "/A/f.txt"),
        ("read", "all", "/A/f.txt"),
        ("delete", "all", "/A/f.txt"),
        ("read,delete", "read,rename", "/A/f.txt"),
        ("read,delete", "read,mkdir", "/A/f.txt"),
        ("read,delete", "read,upload", "/A/d"),
    ] {
        let server = alice_holds(a, b).await;
        let before = contents(&server.base);
        let body = json!({"path": path, "dest": "/B/in"});
        let (status, answer) = post_as(&server, "alice", "move", body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{a} {b} {path}: {answer}");
        let (status, answer) = dav_to(&server, "MOVE", path, "/B/in/moved").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{a} {b} {path}: {answer}");
        assert_eq!(contents(&server.base), before);
    }
    // `read` and `delete` at the source with `upload`, and `mkdir` for a folder, are enough.
    let server = alice_holds("read,delete", "read,upload,mkdir").await;
    for path in ["/A/f.txt", "/A/d"] {
        let body = json!({"path": path, "dest": "/B/in"});
        let (status, answer) = post_as(&server, "alice", "move", body).await;
        assert_eq!(status, StatusCode::OK, "{path}: {answer}");
    }
    // One rule over both roots asks for `rename` alone.
    let server = spawn_roots(&["A", "B"], |base, c| {
        write(base, "A/f.txt", "a");
        rules(c, &[("/", &each("read,rename"))]);
    })
    .await;
    let body = json!({"path": "/A/f.txt", "dest": "/B"});
    let (status, answer) = post_as(&server, "alice", "move", body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

#[tokio::test]
async fn a_move_into_a_closed_root_is_refused_and_nothing_moves() {
    let server = spawn_roots(&["A", "B"], |base, c| {
        write(base, "A/f.txt", "a");
        write(base, "B/in/keep", SECRET);
        c.webdav = true;
        rules(c, &[("/", &[("alice", "all")]), ("B", &[("bob", "all")])]);
    })
    .await;
    server.get("/__serv/api/info").await;
    let before = contents(&server.base);
    // A folder that is there and one that isn't read the same.
    for dest in ["/B", "/B/in", "/B/nope", "/B/in/keep"] {
        for route in ["move", "copy"] {
            let body = json!({"path": "/A/f.txt", "dest": dest});
            let (status, answer) = post_as(&server, "alice", route, body).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{route} {dest}: {answer}");
            assert!(!answer.contains(SECRET), "{answer}");
        }
    }
    for verb in ["MOVE", "COPY"] {
        let (status, answer) = dav_to(&server, verb, "/A/f.txt", "/B/in/f.txt").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{verb}: {answer}");
    }
    // Nor does anything come out of it.
    for route in ["move", "copy"] {
        let body = json!({"path": "/B/in/keep", "dest": "/A"});
        let (status, answer) = post_as(&server, "alice", route, body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{route}: {answer}");
    }
    assert_eq!(contents(&server.base), before);
}

#[tokio::test]
async fn a_copy_needs_read_at_the_source_root_and_upload_at_the_destination_root() {
    for (a, b, path) in [
        ("upload,mkdir", "all", "/A/f.txt"),
        ("all", "read", "/A/f.txt"),
        ("all", "read,mkdir", "/A/f.txt"),
        ("all", "read,upload", "/A/d"),
    ] {
        let server = alice_holds(a, b).await;
        let before = contents(&server.base);
        let body = json!({"path": path, "dest": "/B/in"});
        let (status, answer) = post_as(&server, "alice", "copy", body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{a} {b} {path}: {answer}");
        let (status, answer) = dav_to(&server, "COPY", path, "/B/in/copied").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{a} {b} {path}: {answer}");
        assert_eq!(contents(&server.base), before);
    }
    // `read` at the source is all a copy takes there.
    let server = alice_holds("read", "read,upload,mkdir").await;
    for path in ["/A/f.txt", "/A/d"] {
        let body = json!({"path": path, "dest": "/B/in"});
        let (status, answer) = post_as(&server, "alice", "copy", body).await;
        assert_eq!(status, StatusCode::OK, "{path}: {answer}");
    }
}

#[tokio::test]
async fn nothing_moves_or_copies_into_the_top_level() {
    // With and without a rule at `/` that grants everything there.
    for rule_at_top in ["all", "read"] {
        let server = spawn_roots(&["A", "B"], |base, c| {
            write(base, "A/f.txt", "a");
            write(base, "A/d/g.txt", "g");
            c.webdav = true;
            rules(
                c,
                &[("/", &[("alice", rule_at_top)]), ("A", &[("alice", "all")])],
            );
        })
        .await;
        server.get("/__serv/api/info").await;
        let before = contents(&server.base);
        for path in ["/A/f.txt", "/A/d", "/A"] {
            for dest in ["/", ""] {
                let requests = [
                    ("move", json!({"path": path, "dest": dest})),
                    ("copy", json!({"path": path, "dest": dest})),
                    (
                        "copy",
                        json!({"path": path, "dest": dest, "newName": "new", "onConflict": "rename"}),
                    ),
                ];
                for (route, body) in requests {
                    let (status, answer) = post_as(&server, "alice", route, body).await;
                    let what = format!("{route} {path} to {dest:?} ({rule_at_top}): {answer}");
                    assert_eq!(status, StatusCode::FORBIDDEN, "{what}");
                    assert!(answer.contains(TOP_READ_ONLY), "{what}");
                }
            }
        }
        // A new name, a root's own name and another root's, any of which would be replaced.
        for path in ["/A/f.txt", "/A/d/", "/A/"] {
            for dest in ["/new", "/B", "/B/"] {
                for verb in ["MOVE", "COPY"] {
                    let (status, answer) = dav_to(&server, verb, path, dest).await;
                    let what = format!("{verb} {path} to {dest} ({rule_at_top}): {answer}");
                    assert_eq!(status, StatusCode::FORBIDDEN, "{what}");
                }
            }
        }
        assert_eq!(contents(&server.base), before);
    }
}

#[tokio::test]
async fn a_root_cannot_be_moved_or_renamed() {
    let server = spawn_roots(&["A", "B"], |base, c| {
        write(base, "A/f.txt", "a");
        std::fs::create_dir(base.join("B/in")).unwrap();
        c.webdav = true;
        rules(c, &[("/", &[("alice", "all")])]);
    })
    .await;
    server.get("/__serv/api/info").await;
    let before = contents(&server.base);
    for path in ["/A", "/A/", "/", "/%41"] {
        for (route, body) in [
            ("move", json!({"path": path, "dest": "/B/in"})),
            ("rename", json!({"path": path, "newName": "C"})),
        ] {
            let (status, answer) = post_as(&server, "alice", route, body).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{route} {path}: {answer}");
            assert!(answer.contains(TOP_READ_ONLY), "{route} {path}: {answer}");
        }
    }
    for (from, to) in [("/A", "/B/in/A"), ("/A/", "/C/"), ("/A", "/B")] {
        let (status, answer) = dav_to(&server, "MOVE", from, to).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{from} {to}: {answer}");
    }
    assert_eq!(contents(&server.base), before);
}

#[cfg(unix)]
#[tokio::test]
async fn a_relative_link_moved_to_another_root_may_not_point_out_of_it() {
    let server = spawn_roots(&["A", "B"], |base, c| {
        write(base, "A/d/f.txt", "a");
        write(base, "A/beside.txt", "beside");
        write(base, "B/keep", SECRET);
        std::fs::create_dir(base.join("B/in")).unwrap();
        let link = |to: &str, at: &str| std::os::unix::fs::symlink(to, base.join(at)).unwrap();
        // Inside `A` where they are; from the top of `B` the first climbs out.
        link("../beside.txt", "A/d/up");
        link("f.txt", "A/d/near");
        c.auth = vec!["alice:pw".into()];
        c.write = true;
        c.webdav = true;
    })
    .await;
    server.get("/__serv/api/info").await;
    let before = contents(&server.base);
    let body = json!({"path": "/A/d/up", "dest": "/B"});
    let (status, answer) = post_as(&server, "alice", "move", body).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    let (status, answer) = dav_to(&server, "MOVE", "/A/d/up", "/B/up").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(contents(&server.base), before);

    // One folder down the same text stays inside `B`, and a link to a neighbour always does.
    for (path, dest) in [("/A/d/up", "/B/in"), ("/A/d/near", "/B")] {
        let body = json!({"path": path, "dest": dest});
        let (status, answer) = post_as(&server, "alice", "move", body).await;
        assert_eq!(status, StatusCode::OK, "{path}: {answer}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_move_destination_through_a_link_into_another_root_is_refused() {
    for follow in [false, true] {
        let server = spawn_roots(&["A", "B"], |base, c| {
            write(base, "A/f.txt", "a");
            write(base, "B/sub/g.txt", "g");
            link(base, "B/sub", "A/link");
            link(base, "B", "A/top");
            c.auth = vec!["alice:pw".into()];
            c.write = true;
            c.webdav = true;
            c.follow_external_symlinks = follow;
        })
        .await;
        server.get("/__serv/api/info").await;
        let before = contents(&server.base);
        for dest in ["/A/link", "/A/link/", "/A/top", "/A/top/sub"] {
            for route in ["move", "copy"] {
                let body = json!({"path": "/A/f.txt", "dest": dest});
                let (status, answer) = post_as(&server, "alice", route, body).await;
                let what = format!("{route} {dest} ({follow}): {answer}");
                assert_eq!(status, StatusCode::FORBIDDEN, "{what}");
            }
        }
        for verb in ["MOVE", "COPY"] {
            for dest in ["/A/link/f.txt", "/A/top/f.txt"] {
                let (status, answer) = dav_to(&server, verb, "/A/f.txt", dest).await;
                let what = format!("{verb} {dest} ({follow}): {answer}");
                assert_eq!(status, StatusCode::FORBIDDEN, "{what}");
            }
        }
        // Nor is a file moved out of `B` by way of the link.
        let body = json!({"path": "/A/link/g.txt", "dest": "/A"});
        let (status, answer) = post_as(&server, "alice", "move", body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{follow}: {answer}");
        assert_eq!(contents(&server.base), before);
    }
}

/// A WebDAV request for `/dav{path}` as `user`, with a `Destination` under `/dav` when `dest`
/// isn't empty: the status and the body.
async fn dav_as(
    server: &RootsServer,
    user: &str,
    verb: &str,
    path: &str,
    dest: &str,
    body: &str,
) -> (StatusCode, String) {
    let method = Method::from_bytes(verb.as_bytes()).unwrap();
    let mut request = server
        .client
        .request(method, format!("{}/dav{path}", server.url))
        .basic_auth(user, Some("pw"))
        .header("Depth", if verb == "PROPFIND" { "1" } else { "infinity" })
        .body(body.to_owned());
    if !dest.is_empty() {
        request = request.header("Destination", format!("/dav{dest}"));
    }
    let response = request.send().await.expect("request");
    (response.status(), response.text().await.expect("body"))
}

const LOCKINFO: &str = "<?xml version=\"1.0\" encoding=\"utf-8\"?><D:lockinfo xmlns:D=\"DAV:\">\
<D:lockscope><D:exclusive/></D:lockscope><D:locktype><D:write/></D:locktype></D:lockinfo>";

const PROPERTYUPDATE: &str = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
<D:propertyupdate xmlns:D=\"DAV:\" xmlns:Z=\"urn:x\"><D:set><D:prop><Z:a>1</Z:a></D:prop></D:set>\
</D:propertyupdate>";

#[tokio::test]
async fn dav_write_verbs_on_the_top_level_are_403() {
    // With and without a rule at `/` that grants everything there.
    for rule_at_top in ["all", "read"] {
        let server = spawn_roots(&["A", "B"], |base, c| {
            write(base, "A/f.txt", "a");
            write(base, "B/f.txt", "b");
            c.webdav = true;
            rules(
                c,
                &[
                    ("/", &[("alice", rule_at_top)]),
                    ("A", &[("alice", "all")]),
                    ("B", &[("alice", "all")]),
                ],
            );
        })
        .await;
        server.get("/__serv/api/info").await;
        let before = contents(&server.base);
        let refused = |verb: &str, what: String, (status, answer): (StatusCode, String)| {
            let what = format!("{verb} {what} ({rule_at_top}): {status} {answer}");
            assert_eq!(status, StatusCode::FORBIDDEN, "{what}");
            assert!(answer.contains(TOP_READ_ONLY), "{what}");
        };
        for (verb, paths, body) in [
            ("PUT", &["/x", "/A", "/A/", "/", "/%41"][..], "new"),
            ("MKCOL", &["/", "/new", "/A", "/A/"], ""),
            ("DELETE", &["/", "/A", "/A/", "/x", "/%41"], ""),
            ("PROPPATCH", &["/", "/A", "/A/"], PROPERTYUPDATE),
            ("LOCK", &["/", "/A", "/A/", "/new"], LOCKINFO),
            ("LOCK", &["/", "/A"], ""),
            ("UNLOCK", &["/", "/A"], ""),
        ] {
            for path in paths {
                let answer = dav_as(&server, "alice", verb, path, "", body).await;
                refused(verb, (*path).to_owned(), answer);
            }
        }
        for dest in ["/A/moved", "/B/moved"] {
            for from in ["/", "/A", "/A/"] {
                let answer = dav_as(&server, "alice", "MOVE", from, dest, "").await;
                refused("MOVE", format!("{from} to {dest}"), answer);
            }
        }
        for verb in ["MOVE", "COPY"] {
            for dest in ["/", "", "/x", "/x/", "/A", "/B/", "/%42"] {
                // An empty `dest` here is the mount without its slash.
                let dest = if dest.is_empty() { "?" } else { dest };
                let answer = dav_as(&server, "alice", verb, "/A/f.txt", dest, "").await;
                refused(verb, format!("/A/f.txt to {dest}"), answer);
            }
        }
        // Nothing was made, changed, removed or locked.
        assert_eq!(contents(&server.base), before);
        let (_, listing) = dav_as(&server, "alice", "PROPFIND", "/", "", "").await;
        assert!(!listing.contains("<D:activelock>"), "{listing}");
    }
}

#[tokio::test]
async fn propfind_hides_unreadable_roots() {
    let server = spawn_roots(&["A", "B"], |base, c| {
        write(base, "B/x", SECRET);
        c.webdav = true;
        closed_to_bob(c, "B");
    })
    .await;
    let (status, body) = dav_as(&server, "bob", "PROPFIND", "/", "", "").await;
    assert_eq!(status, StatusCode::MULTI_STATUS, "{body}");
    assert!(body.contains("<D:href>/dav/A/</D:href>"), "{body}");
    assert!(!body.contains("/dav/B"), "{body}");
    let (_, body) = dav_as(&server, "alice", "PROPFIND", "/", "", "").await;
    assert!(body.contains("<D:href>/dav/B/</D:href>"), "{body}");
    for verb in ["PROPFIND", "GET"] {
        let (status, body) = dav_as(&server, "bob", verb, "/B/", "", "").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{verb}: {body}");
    }

    // The top level itself needs `read` at `/`, whatever the roots grant.
    let server = spawn_roots(&["A", "B"], |_, c| {
        c.webdav = true;
        rules(c, &[("/", &[("alice", "read")]), ("A", &[("bob", "read")])]);
    })
    .await;
    for verb in ["PROPFIND", "GET"] {
        let (status, body) = dav_as(&server, "bob", verb, "/", "", "").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{verb}: {body}");
        assert!(!body.contains("/dav/A"), "{body}");
    }
    let (status, _) = dav_as(&server, "bob", "PROPFIND", "/A/", "", "").await;
    assert_eq!(status, StatusCode::MULTI_STATUS);
}

/// Roots `A` and `B`: `A/link` is `B/sub`, `A/file` is `B/sub/g.txt` and `A/own.txt` is a file.
#[cfg(unix)]
async fn linked_roots(follow: bool, f: impl FnOnce(&mut Config)) -> RootsServer {
    let server = spawn_roots(&["A", "B"], |base, c| {
        write(base, "A/own.txt", "a");
        write(base, "B/sub/g.txt", SECRET);
        link(base, "B/sub", "A/link");
        link(base, "B/sub/g.txt", "A/file");
        c.webdav = true;
        c.follow_external_symlinks = follow;
        f(c);
    })
    .await;
    server.get("/__serv/api/info").await;
    server
}

#[cfg(unix)]
#[tokio::test]
async fn propfind_skips_a_link_into_another_root_without_follow() {
    for follow in [false, true] {
        let server = linked_roots(follow, |c| rules(c, &[("/", &[("alice", "all")])])).await;
        let (status, body) = dav_as(&server, "alice", "PROPFIND", "/A/", "", "").await;
        assert_eq!(status, StatusCode::MULTI_STATUS, "{body}");
        assert!(body.contains("/dav/A/own.txt"), "{body}");
        for name in ["/dav/A/link", "/dav/A/file"] {
            assert_eq!(body.contains(name), follow, "{name} ({follow}): {body}");
        }
        for path in ["/A/link/", "/A/link/g.txt", "/A/file"] {
            for verb in ["PROPFIND", "GET"] {
                let (status, body) = dav_as(&server, "alice", verb, path, "", "").await;
                if !follow {
                    assert_eq!(status, StatusCode::FORBIDDEN, "{verb} {path}: {body}");
                    assert!(!body.contains(SECRET), "{body}");
                }
            }
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn dav_put_through_a_link_into_another_root_is_refused() {
    for follow in [false, true] {
        let server = linked_roots(follow, |c| rules(c, &[("/", &[("alice", "all")])])).await;
        let before = contents(&server.base);
        for (verb, path, body) in [
            ("PUT", "/A/link/g.txt", "new"),
            ("PUT", "/A/link/new.txt", "new"),
            ("PUT", "/A/file", "new"),
            ("MKCOL", "/A/link/new", ""),
            ("DELETE", "/A/link/g.txt", ""),
            ("LOCK", "/A/link/g.txt", LOCKINFO),
            ("LOCK", "/A/link/new.txt", LOCKINFO),
        ] {
            let (status, answer) = dav_as(&server, "alice", verb, path, "", body).await;
            let what = format!("{verb} {path} ({follow}): {status} {answer}");
            assert!(status.is_client_error(), "{what}");
            assert!(!answer.contains(SECRET), "{what}");
        }
        assert_eq!(contents(&server.base), before);
    }
}

/// With the flag a link into another root is read, so a property or lock verb through it goes by
/// the rules where the target really is.
#[cfg(unix)]
#[tokio::test]
async fn with_follow_dav_locks_and_properties_obey_the_other_roots_rules() {
    let server = linked_roots(true, |c| {
        rules(
            c,
            &[("/", &[("alice", "read")]), ("A", &[("alice", "all")])],
        );
    })
    .await;
    let before = contents(&server.base);
    for (verb, body) in [("PROPPATCH", PROPERTYUPDATE), ("LOCK", LOCKINFO)] {
        let (status, answer) = dav_as(&server, "alice", verb, "/A/link/g.txt", "", body).await;
        assert!(status.is_client_error(), "{verb}: {status} {answer}");
        // The same verb on the root's own file is fine.
        let (status, answer) = dav_as(&server, "alice", verb, "/A/own.txt", "", body).await;
        assert!(status.is_success(), "{verb}: {status} {answer}");
    }
    assert_eq!(contents(&server.base), before);
}

#[tokio::test]
async fn a_dav_destination_cannot_use_dot_dot_to_reach_another_root() {
    let server = spawn_roots(&["A", "B"], |base, c| {
        write(base, "A/f.txt", "a");
        write(base, "B/x", SECRET);
        c.webdav = true;
        rules(c, &[("/", &[("alice", "all")])]);
    })
    .await;
    server.get("/__serv/api/info").await;
    let before = contents(&server.base);
    for verb in ["MOVE", "COPY"] {
        for dest in [
            "/A/%2e%2e/B/x",
            "/A/%2E./B/x",
            "/A/..%2fB/x",
            "/A/%2e%2e%2fB%2fx",
            "/%2e%2e/B/x",
        ] {
            let (status, answer) = dav_as(&server, "alice", verb, "/A/f.txt", dest, "").await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{verb} {dest}: {answer}");
        }
    }
    assert_eq!(contents(&server.base), before);
}

// ---- the audit: every route against every way out of a root ----

/// Like [`get_as`] for any method, with the target on the wire as written: a URL library would
/// resolve the `..` itself. Returns the status and the whole response.
async fn wire(
    server: &RootsServer,
    user: &str,
    method: &str,
    target: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> (u16, String) {
    let host = server.url.trim_start_matches("http://");
    let mut stream = tokio::net::TcpStream::connect(host).await.expect("connect");
    let mut request = format!("{method} {target} HTTP/1.1\r\nHost: {host}\r\n");
    // `alice:pw` and `bob:pw`.
    match user {
        "alice" => request.push_str("Authorization: Basic YWxpY2U6cHc=\r\n"),
        "bob" => request.push_str("Authorization: Basic Ym9iOnB3\r\n"),
        _ => {}
    }
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str(&format!(
        "Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    ));
    stream.write_all(request.as_bytes()).await.expect("send");
    let mut response = Vec::new();
    stream.read_to_end(&mut response).await.expect("read");
    let response = String::from_utf8_lossy(&response).into_owned();
    let status = response.split_whitespace().nth(1).expect("a status");
    (status.parse().expect("a number"), response)
}

/// Every name a file route needs, in the folder `dir`.
#[cfg(unix)]
fn files_of_each_kind(base: &Path, dir: &str) {
    for name in ["x", "img.png", "v.mp4", "s.srt"] {
        write(base, &format!("{dir}/{name}"), SECRET);
    }
    let file = std::fs::File::create(base.join(dir).join("a.zip")).expect("zip");
    let mut zip = zip::ZipWriter::new(file);
    zip.start_file("e", zip::write::SimpleFileOptions::default())
        .expect("entry");
    std::io::Write::write_all(&mut zip, SECRET.as_bytes()).expect("bytes");
    zip.finish().expect("finish");
}

/// Roots `A` and `B`, with `C` beside them unserved and `outside` outside: each of `B`, `C` and
/// `outside` has a `dir` of secrets. `A` links into `B` and out of every root. With `follow`,
/// `B` is closed to `bob`, who has everything in `A`; without it, `alice` has everything
/// everywhere, so nothing but confinement stands in the way.
#[cfg(unix)]
async fn ways_out(follow: bool) -> (RootsServer, &'static str) {
    let server = spawn_roots(&["A", "B"], |base, c| {
        for dir in ["B/dir", "C/dir", "outside/dir"] {
            std::fs::create_dir_all(base.join(dir)).unwrap();
            files_of_each_kind(base, dir);
        }
        write(base, "A/own", "a");
        link(base, "B/dir", "A/link");
        link(base, "B/dir/x", "A/file");
        link(base, "outside/dir", "A/out");
        link(base, "outside/dir/x", "A/outfile");
        c.webdav = true;
        c.follow_external_symlinks = follow;
        if follow {
            rules(c, &[("/", &[("bob", "all")]), ("B", &[("alice", "all")])]);
        } else {
            rules(c, &[("/", &[("alice", "all")])]);
        }
    })
    .await;
    server.get("/__serv/api/info").await;
    (server, if follow { "bob" } else { "alice" })
}

/// The folders, and the single files, that lead out of the root they name. With `follow` a link
/// out of every root is an ordinary read, so it is left out.
fn attacks(follow: bool) -> (Vec<&'static str>, Vec<&'static str>) {
    let mut folders = vec![
        "/A/../B/dir",
        "/A/%2e%2e/B/dir",
        "/A/..%2fB/dir",
        "/A/link",
        "/b/dir",
        "/C/dir",
    ];
    let mut files = vec!["/A/file"];
    if !follow {
        folders.push("/A/out");
        files.push("/A/outfile");
    }
    (folders, files)
}

#[cfg(unix)]
#[tokio::test]
async fn every_read_route_stays_in_its_root() {
    for follow in [false, true] {
        let (server, user) = ways_out(follow).await;
        let (folders, files) = attacks(follow);
        let mut targets: Vec<(&str, String)> = Vec::new();
        for dir in &folders {
            for target in [
                dir.to_string(),
                format!("{dir}/"),
                format!("{dir}?raw"),
                format!("{dir}?simple"),
                format!("/__serv/api/list?path={dir}"),
                format!("/__serv/api/search?q=x&path={dir}"),
                format!("/__serv/api/size?path={dir}"),
                format!("/__serv/download?path={dir}"),
            ] {
                targets.push(("GET", target));
            }
            targets.push(("PROPFIND", format!("/dav{dir}")));
            for (route, name) in [
                ("/__serv/api/meta?path=", "img.png"),
                ("/__serv/thumb?size=128&path=", "img.png"),
                ("/__serv/api/zip/list?path=", "a.zip"),
                ("/__serv/zip/entry?entry=e&path=", "a.zip"),
                ("/__serv/api/subtitles?path=", "v.mp4"),
                ("/__serv/vtt?path=", "s.srt"),
            ] {
                targets.push(("GET", format!("{route}{dir}/{name}")));
            }
        }
        let inside = folders.iter().map(|dir| format!("{dir}/x"));
        for file in inside.chain(files.iter().map(|f| f.to_string())) {
            for target in [
                file.clone(),
                format!("{file}?hash"),
                format!("{file}?view"),
                format!("/dav{file}"),
                format!("/__serv/api/meta?path={file}"),
            ] {
                targets.push(("GET", target));
            }
            targets.push(("PROPFIND", format!("/dav{file}")));
        }
        for (method, target) in targets {
            let (status, response) = wire(&server, user, method, &target, &[], "").await;
            let what = format!("{method} {target} ({follow}): {response}");
            // A search of a folder the caller can't read finds nothing, and says no more.
            if status == 200 && target.starts_with("/__serv/api/search") {
                assert!(response.contains("\"results\":[]"), "{what}");
            } else {
                assert!((400..500).contains(&status), "{what}");
            }
            assert!(!response.contains(SECRET), "{what}");
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn every_write_route_stays_in_its_root() {
    let api = |route: &str, body: Value| {
        let target = format!("/__serv/api/fs/{route}");
        ("POST", target, body.to_string(), "")
    };
    for follow in [false, true] {
        let (server, user) = ways_out(follow).await;
        let before = contents(&server.base);
        let (folders, files) = attacks(follow);
        // Method, target, body and `Destination`.
        let mut requests: Vec<(&str, String, String, &str)> = Vec::new();
        for dir in &folders {
            let inside = format!("{dir}/x");
            let upload = format!("/__serv/api/fs/upload?path={dir}&name=new");
            let from_top = format!(
                "/__serv/api/fs/upload?path=/&name={}/new",
                dir.trim_start_matches('/')
            );
            for target in [upload, from_top] {
                requests.push(("PUT", target.clone(), "new".into(), ""));
                requests.push(("PATCH", target, "new".into(), ""));
            }
            requests.extend([
                (
                    "PUT",
                    format!("/__serv/api/fs/edit?path={dir}&name=x&onConflict=overwrite"),
                    "new".into(),
                    "",
                ),
                api("mkdir", json!({"path": dir, "name": "new"})),
                api("rename", json!({"path": inside, "newName": "y"})),
                api("delete", json!({"path": inside, "recursive": true})),
                api("move", json!({"path": inside, "dest": "/A"})),
                api("move", json!({"path": "/A/own", "dest": dir})),
                api("copy", json!({"path": inside, "dest": "/A"})),
                api("copy", json!({"path": "/A/own", "dest": dir})),
                ("PUT", format!("{dir}/new"), "new".into(), ""),
                ("PATCH", format!("{dir}/new"), "new".into(), ""),
                ("PUT", format!("/dav{dir}/new"), "new".into(), ""),
                ("MKCOL", format!("/dav{dir}/new"), String::new(), ""),
                ("DELETE", format!("/dav{inside}"), String::new(), ""),
                ("LOCK", format!("/dav{dir}/new"), LOCKINFO.into(), ""),
                (
                    "PROPPATCH",
                    format!("/dav{inside}"),
                    PROPERTYUPDATE.into(),
                    "",
                ),
            ]);
            for verb in ["MOVE", "COPY"] {
                requests.push((verb, format!("/dav{inside}"), String::new(), "/dav/A/new"));
                requests.push((verb, "/dav/A/own".into(), String::new(), dir));
            }
        }
        // A link to a file is no way to write to it.
        for file in &files {
            let name = &file["/A/".len()..];
            requests.extend([
                (
                    "PUT",
                    format!("/__serv/api/fs/upload?path=/A&name={name}&onConflict=overwrite"),
                    "new".into(),
                    "",
                ),
                (
                    "PUT",
                    format!("/__serv/api/fs/edit?path=/A&name={name}&onConflict=overwrite"),
                    "new".into(),
                    "",
                ),
                ("PUT", file.to_string(), "new".into(), ""),
                ("PUT", format!("/dav{file}"), "new".into(), ""),
                ("LOCK", format!("/dav{file}"), LOCKINFO.into(), ""),
            ]);
        }
        for (method, target, body, dest) in requests {
            // A folder as `Destination` takes the new name under it.
            let destination = match dest {
                "" => None,
                dest if dest.starts_with("/dav") => Some(dest.to_owned()),
                dir => Some(format!("/dav{dir}/new")),
            };
            let mut headers = vec![
                ("X-Serv-Write", "1"),
                ("Upload-Offset", "0"),
                ("Upload-Length", "3"),
                ("Depth", "infinity"),
            ];
            if body.starts_with('{') {
                headers.push(("Content-Type", "application/json"));
            }
            if let Some(destination) = &destination {
                headers.push(("Destination", destination));
            }
            let (status, response) = wire(&server, user, method, &target, &headers, &body).await;
            let what = format!("{method} {target} {destination:?} ({follow}): {response}");
            assert!((400..500).contains(&status), "{what}");
            assert!(!response.contains(SECRET), "{what}");
        }
        assert_eq!(contents(&server.base), before, "({follow})");
    }
}

/// Without `-I`, or through a link the write doors never follow, a name under a link into
/// another root answers the same whether it is there or not: otherwise a link in one root would
/// list a closed folder of another, one guess at a time.
#[cfg(unix)]
#[tokio::test]
async fn a_link_into_another_root_never_tells_which_names_exist() {
    for follow in [false, true] {
        let server = spawn_roots(&["A", "B"], |base, c| {
            write(base, "A/own", "a");
            write(base, "B/private/there.txt", SECRET);
            write(base, "B/private/folder/x", SECRET);
            link(base, "B/private", "A/link");
            link(base, "B", "A/whole");
            c.webdav = true;
            c.follow_external_symlinks = follow;
            rules(
                c,
                &[
                    ("/", &[("anyone", "read"), ("bob", "all")]),
                    ("B", &[("alice", "all")]),
                ],
            );
        })
        .await;
        server.get("/__serv/api/info").await;
        let before = contents(&server.base);

        // A name that is there, and one like it that isn't.
        let pairs = [
            ("there.txt", "absent.txt"),
            ("folder", "absent"),
            ("there.txt/y", "absent.txt/y"),
            ("folder/x", "absent/x"),
        ];
        for link in ["/A/link", "/A/whole/private"] {
            for (there, absent) in pairs {
                for user in ["", "bob"] {
                    let answers = probe(&server, user, link, there).await;
                    let others = probe(&server, user, link, absent).await;
                    for ((what, answer), (_, other)) in answers.iter().zip(&others) {
                        let answer = (answer.0, answer.1.replace(there, "NAME"));
                        let other = (other.0, other.1.replace(absent, "NAME"));
                        assert_eq!(answer, other, "{what} {user:?} {link}/{there} ({follow})");
                        // A search of a closed folder is an empty answer, not an error.
                        let empty = answer.0 == 200 && answer.1.contains("\"results\":[]");
                        assert!(
                            empty || (400..500).contains(&answer.0),
                            "{what}: {answer:?}"
                        );
                    }
                }
            }
        }
        assert_eq!(contents(&server.base), before);
    }
}

/// The status and body of every route that takes a path, asked about `name` under `link`.
#[cfg(unix)]
async fn probe(
    server: &RootsServer,
    user: &str,
    link: &str,
    name: &str,
) -> Vec<(String, (u16, String))> {
    let path = format!("{link}/{name}");
    let json = |route: &str, body: Value| {
        let target = format!("/__serv/api/fs/{route}");
        ("POST", target, body.to_string(), None)
    };
    let mut requests = vec![
        ("GET", path.clone(), String::new(), None),
        (
            "GET",
            format!("/__serv/api/list?path={path}"),
            String::new(),
            None,
        ),
        (
            "GET",
            format!("/__serv/api/meta?path={path}"),
            String::new(),
            None,
        ),
        (
            "GET",
            format!("/__serv/api/search?q=x&path={path}"),
            String::new(),
            None,
        ),
        (
            "GET",
            format!("/__serv/api/size?path={path}"),
            String::new(),
            None,
        ),
        (
            "GET",
            format!("/__serv/download?path={path}"),
            String::new(),
            None,
        ),
        ("PROPFIND", format!("/dav{path}"), String::new(), None),
    ];
    // Writes never follow the link, with the flag or without.
    if !user.is_empty() {
        let upload = format!("/__serv/api/fs/upload?path={path}&name=new");
        requests.extend([
            ("PUT", upload.clone(), "new".into(), None),
            ("PATCH", upload.clone(), "new".into(), None),
            ("HEAD", upload, String::new(), None),
            json("mkdir", json!({"path": path, "name": "new"})),
            json(
                "delete",
                json!({"path": format!("{path}/z"), "recursive": true}),
            ),
            json(
                "rename",
                json!({"path": format!("{path}/z"), "newName": "y"}),
            ),
            json("move", json!({"path": "/A/own", "dest": path})),
            json("copy", json!({"path": "/A/own", "dest": path})),
            ("PUT", format!("{path}/new"), "new".into(), None),
            ("PUT", format!("/dav{path}/new"), "new".into(), None),
            ("MKCOL", format!("/dav{path}/new"), String::new(), None),
            ("LOCK", format!("/dav{path}/new"), LOCKINFO.into(), None),
            (
                "MOVE",
                "/dav/A/own".into(),
                String::new(),
                Some(format!("/dav{path}/new")),
            ),
            (
                "COPY",
                "/dav/A/own".into(),
                String::new(),
                Some(format!("/dav{path}/new")),
            ),
        ]);
    }
    let mut out = Vec::new();
    for (method, target, body, destination) in requests {
        let mut headers = vec![
            ("X-Serv-Write", "1"),
            ("Upload-Offset", "0"),
            ("Upload-Length", "3"),
            ("Depth", "1"),
        ];
        if body.starts_with('{') {
            headers.push(("Content-Type", "application/json"));
        }
        if let Some(destination) = &destination {
            headers.push(("Destination", destination));
        }
        let (status, response) = wire(server, user, method, &target, &headers, &body).await;
        assert!(!response.contains(SECRET), "{method} {target}: {response}");
        let body = response.split_once("\r\n\r\n").map_or("", |(_, body)| body);
        let what = format!("{method} {}", target.replace(name, "NAME"));
        out.push((what, (status, body.to_owned())));
    }
    out
}

/// A `LOCK` through a link into another root is refused like any write through it, so nothing
/// is made or held, with the flag or without.
#[cfg(unix)]
#[tokio::test]
async fn a_lock_on_a_link_into_another_root_is_refused() {
    for follow in [false, true] {
        let server = linked_roots(follow, |c| rules(c, &[("/", &[("alice", "all")])])).await;
        let before = contents(&server.base);
        for path in ["/A/file", "/A/link", "/A/link/"] {
            let (status, answer) = dav_as(&server, "alice", "LOCK", path, "", LOCKINFO).await;
            // A folder's own URL gets the same answer as any folder URL with nothing to lock.
            assert!(status.is_client_error(), "{path} ({follow}): {answer}");
        }
        assert_eq!(contents(&server.base), before);
        // Nothing is held over the target.
        let (status, answer) = dav_as(&server, "alice", "PUT", "/B/sub/g.txt", "", "new").await;
        assert!(status.is_success(), "{status}: {answer}");
    }
}

/// A link that leaves every root leads where serv serves it as the asked path allows, but what
/// it finds back inside a root is judged by that root's rules.
#[cfg(unix)]
#[tokio::test]
async fn a_listing_outside_every_root_still_judges_what_is_in_one() {
    let server = spawn_roots(&["served/A", "served/B"], |base, c| {
        write(base, "served/B/private/x", SECRET);
        write(base, "beside/own", "o");
        link(base, "served/B/private", "beside/back");
        link(base, "served/B/private/x", "beside/back-file");
        link(base, "", "served/A/up");
        c.webdav = true;
        c.follow_external_symlinks = true;
        rules(
            c,
            &[("/", &[("anyone", "read")]), ("B", &[("alice", "all")])],
        );
    })
    .await;
    let path = "/A/up/beside/";
    assert_eq!(names(&server, "bob", path).await, ["own"]);
    assert_eq!(
        names(&server, "alice", path).await,
        ["back", "back-file", "own"]
    );
    assert_eq!(names(&server, "bob", "/A/up/served/").await, ["A"]);
    assert_eq!(names(&server, "alice", "/A/up/served/").await, ["A", "B"]);
    let (status, body) = dav_as(&server, "bob", "PROPFIND", path, "", "").await;
    assert_eq!(status, StatusCode::MULTI_STATUS, "{body}");
    assert!(body.contains("own") && !body.contains("back"), "{body}");
    let (_, body) = dav_as(&server, "bob", "PROPFIND", "/A/up/served/", "", "").await;
    assert!(!body.contains("/up/served/B"), "{body}");
}

#[cfg(unix)]
#[tokio::test]
async fn the_top_listing_leaves_out_a_root_under_a_swapped_folder() {
    let server = spawn_roots(&["p/A", "B"], |base, _| write(base, "p/A/x", "a")).await;
    server.get("/__serv/api/info").await;
    assert_eq!(names(&server, "", "/").await, ["A", "B"]);
    // Not the root itself but the folder above it: the root's path now goes through a link.
    std::fs::rename(server.path("p"), server.path("moved")).unwrap();
    link(&server.base, "moved", "p");
    assert_eq!(names(&server, "", "/").await, ["B"]);
    for path in ["/?simple", "/?raw"] {
        let (status, body) = get_as(&server, "", path).await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.contains("B") && !body.contains("A/"), "{path}: {body}");
    }
    assert_eq!(status(&server, "", "/A/x").await, StatusCode::FORBIDDEN);
}

/// An upload into `/` named after a root is that root's upload, under its rules and not those
/// of `/`.
#[tokio::test]
async fn an_upload_from_the_top_goes_by_its_roots_rules() {
    let server = spawn_roots(&["A", "B"], |_, c| {
        rules(
            c,
            &[("/", &[("alice", "all")]), ("B", &[("alice", "read")])],
        );
    })
    .await;
    let upload = |root: &str| format!("/__serv/api/fs/upload?path=/&name={root}/new");
    for method in [Method::PUT, Method::PATCH] {
        let (status, answer) = send(&server, method, &upload("B"), None).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    }
    let (status, _) = send(&server, Method::PUT, "/B/new", None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(!server.path("B/new").exists());
    let (status, answer) = send(&server, Method::PUT, &upload("A"), None).await;
    assert!(status.is_success(), "{status}: {answer}");
    assert!(server.path("A/new").exists());
}

#[tokio::test]
async fn a_single_path_is_unchanged() {
    let (_tmp, base) = multi_root_common::tree(&["share/A", "share/B"]);
    write(&base, "share/A/x", "x");
    write(&base, "share/top.txt", "t");
    let cache = tempfile::tempdir().unwrap();
    let mut config = Config::for_root(base.join("share"));
    config.cache_dir = cache.path().to_path_buf();
    config.write = true;
    let url = multi_root_common::serve(config).await;
    let client = reqwest::Client::new();
    let get = async |path: &str| {
        let response = client.get(format!("{url}{path}")).send().await.unwrap();
        response.text().await.unwrap()
    };
    let info: Value = serde_json::from_str(&get("/__serv/api/info").await).unwrap();
    assert_eq!(info.get("multiRoot"), None);
    assert_eq!(info["rootName"], "share");
    let listing: Value = serde_json::from_str(&get("/__serv/api/list?path=/").await).unwrap();
    let names: Vec<&Value> = listing["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| &e["name"])
        .collect();
    assert_eq!(names, ["A", "B", "top.txt"]);
    assert_eq!(listing["writable"], true);
    // A folder called like a would-be root is an ordinary folder, and `/` takes writes.
    assert_eq!(get("/A/x").await, "x");
    let response = client
        .put(format!("{url}/__serv/api/fs/upload?path=/&name=new.txt"))
        .header("X-Serv-Write", "1")
        .body("new")
        .send()
        .await
        .unwrap();
    assert!(response.status().is_success(), "{}", response.status());
    assert!(base.join("share/new.txt").exists());
}
