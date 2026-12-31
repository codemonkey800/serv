//! A request names one root and never leaves it, and a rule of one root never applies to, or is
//! walked around through, another.

mod multi_root_common;

use std::path::Path;

use multi_root_common::{RootsServer, spawn_roots};
use reqwest::header::CONTENT_SECURITY_POLICY;
use reqwest::{Method, StatusCode};
use serde_json::Value;
use serv::access::FileRule;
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
