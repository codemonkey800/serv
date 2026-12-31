//! A server over several folders under one top level.

mod common;
mod multi_root_common;

use axum::Router;
use multi_root_common::{RootsServer, config, spawn_roots, tree};
use reqwest::header::{ACCEPT, ALLOW, CONTENT_DISPOSITION, CONTENT_TYPE, LOCATION, RANGE};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use serv::safe_path::PathError;
use serv::state::AppState;

async fn json_of(response: reqwest::Response) -> Value {
    assert_eq!(response.status(), StatusCode::OK);
    response.json().await.expect("JSON")
}

#[tokio::test]
async fn info_says_multi_root_and_calls_the_top_serv() {
    let server = spawn_roots(&["A", "B"], |_, c| c.write = true).await;
    let info = json_of(server.get("/__serv/api/info").await).await;
    assert_eq!(info["multiRoot"], true);
    assert_eq!(info["rootName"], "serv");
    assert_eq!(info["file"], Value::Null);
    // The top level is read-only whatever the flags; the roots can be written.
    assert_eq!(info["can"], json!(["read"]));
    assert_eq!(info["writable"], true);
}

#[tokio::test]
async fn info_has_no_multi_root_key_for_one_path() {
    let server = common::spawn(|c| c.write = true).await;
    let info = json_of(server.get("/__serv/api/info").await).await;
    let info = info.as_object().expect("an object");
    assert!(!info.contains_key("multiRoot"), "{info:?}");
    let folder = server.root_path().canonicalize().unwrap();
    let folder = folder.file_name().unwrap().to_str().unwrap();
    assert_eq!(info["rootName"], folder);
    assert_eq!(info["can"].as_array().unwrap().len(), 6);
}

#[tokio::test]
async fn the_cache_is_hidden_only_in_the_root_that_holds_it() {
    let (_tmp, base) = tree(&["A/cache", "B/cache"]);
    let mut config = config(&base, &["A", "B"]);
    config.cache_dir = base.join("B/cache");
    let state = AppState::new(config, None).unwrap();
    let opts = state.resolve_opts();
    state.roots.resolve("/A/cache", &opts).unwrap();
    for hidden in ["/B/cache", "/B/cache/thumbs"] {
        let found = state.roots.resolve(hidden, &opts);
        assert_eq!(found.unwrap_err(), PathError::NotFound, "{hidden}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn trash_makes_a_trash_folder_in_every_root() {
    let server = spawn_roots(&["A", "B"], |_, c| {
        c.write = true;
        c.trash = true;
    })
    .await;
    // An answered request means the startup work is done.
    server.get("/__serv/api/info").await;
    for root in ["A", "B"] {
        assert!(server.path(root).join(".serv-trash").is_dir(), "{root}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn startup_fails_when_one_roots_trash_cannot_be_made() {
    let (_tmp, base) = tree(&["A", "B"]);
    let cache = tempfile::tempdir().unwrap();
    std::fs::write(base.join("B/.serv-trash"), b"mine").unwrap();
    let mut config = config(&base, &["A", "B"]);
    config.cache_dir = cache.path().to_path_buf();
    config.write = true;
    config.trash = true;
    let error = AppState::new(config, None).err().expect("startup passed");
    let message = format!("{error:#}");
    let root = base.join("B").display().to_string();
    assert!(
        message.contains(&format!("cannot prepare the trash folder of {root}")),
        "{message}"
    );
    assert_eq!(std::fs::read(base.join("B/.serv-trash")).unwrap(), b"mine");
}

const HTML: &str = "text/html";

fn write(base: &std::path::Path, rel: &str, bytes: &str) {
    let path = base.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

async fn send(server: &RootsServer, method: Method, path: &str, accept: &str) -> reqwest::Response {
    let url = format!("{}{path}", server.url);
    let request = server.client.request(method, url).header(ACCEPT, accept);
    request.send().await.expect("request")
}

async fn text(server: &RootsServer, path: &str) -> (StatusCode, String) {
    let response = server.get(path).await;
    (response.status(), response.text().await.expect("body"))
}

async fn listing(server: &RootsServer, path: &str) -> Value {
    json_of(server.get(&format!("/__serv/api/list?path={path}")).await).await
}

fn entry_names(listing: &Value) -> Vec<&str> {
    let entries = listing["entries"].as_array().expect("entries");
    entries
        .iter()
        .map(|e| e["name"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn the_top_level_lists_one_folder_per_root() {
    let server = spawn_roots(&["b10", "b2", "A"], |base, _| {
        write(base, "A/a.txt", "a");
        write(base, "beside.txt", "not served");
    })
    .await;
    let top = listing(&server, "/").await;
    // Natural name order, not the order given.
    assert_eq!(entry_names(&top), ["A", "b2", "b10"]);
    let a = &top["entries"][0];
    assert_eq!(a["path"], "/A/");
    assert_eq!(a["isDir"], true);
    assert_eq!(a["isSymlink"], false);
    assert_eq!(a["hidden"], false);
    assert_eq!(a["size"], 0);
    assert!(a["mtime"].as_u64().unwrap() > 0);
    assert!(a.get("linkTarget").is_none(), "{a}");
    // No path at all is the top level too.
    let bare = json_of(server.get("/__serv/api/list").await).await;
    assert_eq!(bare, top);
    let raw = send(&server, Method::GET, "/", "application/json").await;
    assert_eq!(json_of(raw).await, top);
    // A browser gets the UI shell.
    let page = send(&server, Method::GET, "/", HTML).await;
    assert_eq!(page.status(), StatusCode::OK);
    assert!(page.text().await.unwrap().contains("<div id=\"root\""));
}

#[tokio::test]
async fn the_top_listing_is_read_only_json() {
    let server = spawn_roots(&["A", "B"], |_, c| c.write = true).await;
    let top = listing(&server, "/").await;
    assert_eq!(top["path"], "/");
    assert_eq!(top["parent"], Value::Null);
    assert_eq!(top["can"], json!(["read"]));
    assert_eq!(top["writable"], false);
    // Inside a root the write flags hold as usual.
    let a = listing(&server, "/A/").await;
    assert_eq!(a["can"].as_array().unwrap().len(), 6);
    assert_eq!(a["writable"], true);
    for method in [Method::POST, Method::PUT, Method::PATCH, Method::DELETE] {
        let response = send(&server, method.clone(), "/", "*/*").await;
        assert_eq!(
            response.status(),
            StatusCode::METHOD_NOT_ALLOWED,
            "{method}"
        );
        assert_eq!(response.headers()[ALLOW], "GET, HEAD", "{method}");
    }
}

#[tokio::test]
async fn a_root_behaves_like_a_served_folder() {
    let server = spawn_roots(&["A", "B"], |base, c| {
        c.index = true;
        c.ext = "html".into();
        write(base, "A/a.txt", "hello");
        write(base, "A/page.html", "<p>page</p>");
        write(base, "A/site/index.html", "<p>index</p>");
    })
    .await;
    assert_eq!(
        text(&server, "/A/a.txt").await,
        (StatusCode::OK, "hello".into())
    );

    let url = format!("{}/A/a.txt", server.url);
    let part = server.client.get(&url).header(RANGE, "bytes=1-3");
    let part = part.send().await.unwrap();
    assert_eq!(part.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(part.text().await.unwrap(), "ell");

    let download = server.get("/A/a.txt?download").await;
    let disposition = download.headers()[CONTENT_DISPOSITION].to_str().unwrap();
    assert!(disposition.starts_with("attachment; filename=\"a.txt\""));

    let (status, hash) = text(&server, "/A/a.txt?hash").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        hash,
        "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
    );

    let view = send(&server, Method::GET, "/A/a.txt?view", HTML).await;
    assert_eq!(view.status(), StatusCode::OK);
    let ty = view.headers()[CONTENT_TYPE].to_str().unwrap().to_owned();
    assert!(ty.starts_with("text/html"), "{ty}");

    assert_eq!(text(&server, "/A/site/").await.1, "<p>index</p>");
    assert_eq!(text(&server, "/A/page").await.1, "<p>page</p>");
    let listed = listing(&server, "/A/").await;
    assert_eq!(entry_names(&listed), ["site", "a.txt", "page.html"]);
}

#[tokio::test]
async fn a_root_without_a_slash_redirects() {
    let server = spawn_roots(&["My Videos", "B"], |_, _| {}).await;
    let response = server.get("/My%20Videos?hidden=1").await;
    assert_eq!(response.status(), StatusCode::MOVED_PERMANENTLY);
    assert_eq!(response.headers()[LOCATION], "/My%20Videos/?hidden=1");
}

#[tokio::test]
async fn the_top_has_no_index_html_readme_or_hash() {
    let server = spawn_roots(&["A", "B"], |base, c| {
        c.index = true;
        write(base, "index.html", "beside the roots");
        write(base, "README.md", "beside the roots");
        write(base, "A/index.html", "A's own");
    })
    .await;
    let top = send(&server, Method::GET, "/", HTML).await;
    let body = top.text().await.unwrap();
    assert!(
        !body.contains("beside") && !body.contains("A's own"),
        "{body}"
    );
    assert_eq!(server.get("/?hash").await.status(), StatusCode::BAD_REQUEST);
    for path in ["/index.html", "/README.md"] {
        assert_eq!(
            server.get(path).await.status(),
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }
}

#[tokio::test]
async fn raw_and_simple_list_the_roots() {
    let server = spawn_roots(&["B", "A"], |_, _| {}).await;
    assert_eq!(
        text(&server, "/?simple").await,
        (StatusCode::OK, "A/\nB/\n".into())
    );
    let (status, page) = text(&server, "/?raw").await;
    assert_eq!(status, StatusCode::OK);
    assert!(page.contains("<a href=\"/A/?raw\">A/</a>"), "{page}");
    assert!(!page.contains("../"), "{page}");
    // And a root links back up.
    let (_, page) = text(&server, "/A/?raw").await;
    assert!(page.contains("<a href=\"/?raw\">../</a>"), "{page}");
}

#[tokio::test]
async fn no_listings_hides_the_top_level() {
    let server = spawn_roots(&["A", "B"], |base, c| {
        c.show_dir = false;
        write(base, "A/a.txt", "hello");
    })
    .await;
    for path in ["/", "/?simple", "/A/", "/__serv/api/list?path=/"] {
        assert_eq!(
            server.get(path).await.status(),
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }
    assert_eq!(text(&server, "/A/a.txt").await.0, StatusCode::OK);
}

#[tokio::test]
async fn a_miss_gets_the_builtin_404_not_a_roots_404_html() {
    let server = spawn_roots(&["A", "B"], |base, _| {
        write(base, "A/404.html", "A's own 404");
        write(base, "404.html", "beside the roots");
    })
    .await;
    for path in ["/nope", "/A/nope", "/B/nope", "/404.html"] {
        let response = send(&server, Method::GET, path, HTML).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
        let body = response.text().await.unwrap();
        assert!(body.contains("<h1>404</h1>"), "{path}: {body}");
    }
    // The file itself is an ordinary file of its root.
    assert_eq!(text(&server, "/A/404.html").await.1, "A's own 404");
}

#[tokio::test]
async fn a_miss_goes_to_the_proxy_and_post_on_the_top_is_405() {
    let app = Router::new().fallback(|| async { "upstream" });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await });
    let server = spawn_roots(&["A", "B"], |_, c| c.proxy = Some(upstream)).await;
    for path in ["/nope", "/nope/deeper", "/A/nope"] {
        assert_eq!(text(&server, path).await.1, "upstream", "{path}");
        let posted = send(&server, Method::POST, path, "*/*").await;
        assert_eq!(posted.text().await.unwrap(), "upstream", "{path}");
    }
    assert!(text(&server, "/?simple").await.1.starts_with("A/"));
    for method in [Method::POST, Method::PUT, Method::DELETE] {
        let response = send(&server, method.clone(), "/", "*/*").await;
        assert_eq!(
            response.status(),
            StatusCode::METHOD_NOT_ALLOWED,
            "{method}"
        );
    }
}

#[tokio::test]
async fn a_dot_named_root_is_listed_not_hidden() {
    let server = spawn_roots(&[".config", "B"], |base, _| {
        write(base, ".config/a.txt", "a");
    })
    .await;
    let top = listing(&server, "/").await;
    assert_eq!(entry_names(&top), [".config", "B"]);
    assert_eq!(top["entries"][0]["hidden"], false);
    assert_eq!(text(&server, "/?simple").await.1, ".config/\nB/\n");
    assert_eq!(entry_names(&listing(&server, "/.config/").await), ["a.txt"]);
}

#[tokio::test]
async fn parent_of_a_root_is_the_top() {
    let server = spawn_roots(&["A", "B"], |base, _| {
        std::fs::create_dir(base.join("A/sub")).unwrap();
    })
    .await;
    assert_eq!(listing(&server, "/A/").await["parent"], "/");
    assert_eq!(listing(&server, "/A/sub/").await["parent"], "/A/");
}
