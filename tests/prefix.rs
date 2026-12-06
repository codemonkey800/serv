//! `--path-prefix`: everything is served under the prefix, the rest is 404.

mod common;

use base64::Engine;
use reqwest::StatusCode;
use serde_json::Value;
use serv::prefix::PathPrefix;

use common::TestServer;

async fn spawn_with(prefix: &str, f: impl FnOnce(&mut serv::config::Config)) -> TestServer {
    let prefix = PathPrefix::parse(prefix).unwrap();
    common::spawn(move |c| {
        c.path_prefix = prefix;
        f(c);
    })
    .await
}

async fn get_json(s: &TestServer, path: &str) -> reqwest::Response {
    s.client
        .get(s.at(path))
        .header("accept", "application/json")
        .send()
        .await
        .unwrap()
}

/// The checks every prefix shape has to pass.
async fn serves_under(prefix: &str) {
    let s = spawn_with(prefix, |_| {}).await;
    s.write("a.txt", b"hello");
    s.mkdir("sub");
    s.write("sub/b.txt", b"bee");
    let p = PathPrefix::parse(prefix).unwrap();
    let p = p.as_str();

    let res = s.get(&format!("{p}/a.txt")).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await.unwrap(), "hello");

    let res = s.get(&format!("{p}/__serv/api/info")).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert!(
        res.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("application/json")
    );

    let res = s.get(&format!("{p}/__serv/api/list?path=/")).await;
    assert_eq!(res.status(), StatusCode::OK);
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["path"], "/");
    let paths: Vec<&str> = body["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["path"].as_str().unwrap())
        .collect();
    assert!(paths.contains(&"/a.txt"), "{paths:?}");
    assert!(paths.contains(&"/sub/"), "{paths:?}");
    assert!(paths.iter().all(|p| p.starts_with('/')), "{paths:?}");

    let res = s.get(&format!("{p}/sub/b.txt")).await;
    assert_eq!(res.text().await.unwrap(), "bee");

    for outside in ["/", "/a.txt", "/__serv/api/info"] {
        assert_eq!(
            s.get(outside).await.status(),
            StatusCode::NOT_FOUND,
            "{outside}"
        );
    }
}

#[tokio::test]
async fn serves_files_and_the_api_under_the_prefix() {
    let s = spawn_with("/files", |_| {}).await;
    s.write("a.txt", b"hello");

    let res = s.get("/files/a.txt").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await.unwrap(), "hello");

    let res = s.get("/files/__serv/api/info").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert!(
        res.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("application/json")
    );
    let _: Value = res.json().await.unwrap();

    let res = s.get("/files/__serv/api/list?path=/").await;
    assert_eq!(res.status(), StatusCode::OK);
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["path"], "/");
    let entries = body["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["path"], "/a.txt");
}

#[tokio::test]
async fn the_bare_prefix_redirects_to_the_slash() {
    let s = spawn_with("/files", |_| {}).await;
    for (from, to) in [("/files", "/files/"), ("/files?browse", "/files/?browse")] {
        let res = s.get(from).await;
        assert_eq!(res.status(), StatusCode::MOVED_PERMANENTLY, "{from}");
        assert_eq!(res.headers()["location"], to, "{from}");
    }
    let res = s.get("/files/").await;
    assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
async fn outside_the_prefix_is_404_without_naming_it() {
    let s = spawn_with("/files", |_| {}).await;
    s.write("a.txt", b"hello");

    for path in [
        "/",
        "/a.txt",
        "/filesx/a.txt",
        "/__serv/api/info",
        "/FILES/a.txt",
    ] {
        let res = get_json(&s, path).await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "{path}");
        let body = res.text().await.unwrap();
        assert!(body.contains("not_found"), "{path}: {body}");
        assert!(!body.contains("files"), "{path}: {body}");

        let res = s
            .client
            .get(s.at(path))
            .header("accept", "text/html")
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "{path}");
        let html = res.text().await.unwrap();
        assert!(html.contains("404"), "{path}: {html}");
        assert!(!html.contains("files"), "{path}: {html}");
        assert!(!html.contains("href="), "no link home: {path}: {html}");
    }
}

#[tokio::test]
async fn outside_the_prefix_ignores_spa_and_404_html() {
    let s = spawn_with("/files", |c| c.spa = Some("index.html".into())).await;
    s.write("index.html", b"<h1>SPA-MARKER</h1>");
    s.write("404.html", b"<h1>CUSTOM-MARKER</h1>");

    let res = s
        .client
        .get(s.at("/nope"))
        .header("accept", "text/html")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    let html = res.text().await.unwrap();
    assert!(
        !html.contains("SPA-MARKER") && !html.contains("CUSTOM-MARKER"),
        "{html}"
    );
}

#[tokio::test]
async fn auth_is_not_asked_outside_the_prefix() {
    let s = spawn_with("/files", |c| {
        c.username = Some("alice".into());
        c.password = Some("s3cret".into());
    })
    .await;
    s.write("a.txt", b"hello");

    for path in ["/", "/a.txt", "/files"] {
        let res = s.get(path).await;
        assert!(
            res.headers().get("www-authenticate").is_none(),
            "{path} asked for credentials"
        );
    }
    assert_eq!(s.get("/a.txt").await.status(), StatusCode::NOT_FOUND);

    let res = s.get("/files/a.txt").await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert!(res.headers().get("www-authenticate").is_some());

    let token = base64::engine::general_purpose::STANDARD.encode("alice:s3cret");
    let res = s
        .client
        .get(s.at("/files/a.txt"))
        .header("authorization", format!("Basic {token}"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
async fn write_routes_work_under_the_prefix() {
    let s = spawn_with("/files", |c| c.write = true).await;
    let res = s
        .client
        .post(s.at("/files/__serv/api/fs/mkdir"))
        .header("x-serv-write", "1")
        .json(&serde_json::json!({ "path": "/", "name": "made" }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        res.status(),
        StatusCode::OK,
        "{}",
        res.text().await.unwrap()
    );
    assert!(s.path("made").is_dir());
}

#[tokio::test]
async fn a_nested_prefix_works_the_same_way() {
    serves_under("/a/b").await;

    let s = spawn_with("a/b/", |_| {}).await;
    s.write("a.txt", b"hello");
    let res = s.get("/a/b").await;
    assert_eq!(res.status(), StatusCode::MOVED_PERMANENTLY);
    assert_eq!(res.headers()["location"], "/a/b/");
    for outside in ["/a", "/a/", "/a/bx/a.txt", "/b/a.txt"] {
        assert_eq!(
            s.get(outside).await.status(),
            StatusCode::NOT_FOUND,
            "{outside}"
        );
    }
}

#[tokio::test]
async fn no_prefix_behaves_as_before() {
    let s = common::spawn(|_| {}).await;
    s.write("a.txt", b"hello");
    assert_eq!(s.get("/a.txt").await.status(), StatusCode::OK);
    assert_eq!(s.get("/files/a.txt").await.status(), StatusCode::NOT_FOUND);
}
