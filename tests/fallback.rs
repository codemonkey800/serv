//! Fallback rules: `--spa`, `-P` proxy, root `404.html`, built-in 404.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use common::spawn;

const HTML: &str = "text/html,application/xhtml+xml,*/*;q=0.8";

/// An upstream that echoes the request as JSON and counts hits.
struct Upstream {
    url: String,
    hits: Arc<AtomicUsize>,
}

async fn echo(State(hits): State<Arc<AtomicUsize>>, req: Request) -> impl IntoResponse {
    hits.fetch_add(1, Ordering::SeqCst);
    let method = req.method().to_string();
    let path = req.uri().path().to_owned();
    let query = req.uri().query().map(str::to_owned);
    let headers: serde_json::Map<String, Value> = req
        .headers()
        .iter()
        .map(|(k, v)| (k.to_string(), json!(v.to_str().unwrap_or(""))))
        .collect();
    let body = axum::body::to_bytes(req.into_body(), usize::MAX)
        .await
        .unwrap_or_default();
    let mut out = HeaderMap::new();
    out.insert("x-upstream", "yes".parse().unwrap());
    (
        StatusCode::CREATED,
        out,
        axum::Json(json!({
            "method": method,
            "path": path,
            "query": query,
            "headers": headers,
            "body": String::from_utf8_lossy(&body),
        })),
    )
}

async fn upstream() -> Upstream {
    let hits = Arc::new(AtomicUsize::new(0));
    let app = Router::new().fallback(echo).with_state(hits.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Upstream {
        url: format!("http://{addr}"),
        hits,
    }
}

/// A port nothing listens on.
/// A URL nothing answers on. The socket is bound but never listens, so
/// connects are refused, and holding it keeps the OS from handing the
/// port to a parallel test's upstream (dropping it raced on Windows).
fn dead_url() -> (String, tokio::net::TcpSocket) {
    let sock = tokio::net::TcpSocket::new_v4().unwrap();
    sock.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let addr = sock.local_addr().unwrap();
    (format!("http://{addr}"), sock)
}

#[tokio::test]
async fn spa_serves_file_for_extensionless_html_get() {
    let srv = spawn(|c| c.spa = Some("app.html".into())).await;
    srv.write("app.html", b"<p>spa</p>");
    let res = srv
        .client
        .get(srv.at("/deep/route"))
        .header("accept", HTML)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()["cache-control"], "no-cache");
    assert!(
        res.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/html")
    );
    assert_eq!(res.text().await.unwrap(), "<p>spa</p>");
}

#[tokio::test]
async fn oversized_spa_uses_builtin_404() {
    let srv = spawn(|c| c.spa = Some("app.html".into())).await;
    srv.write("app.html", &vec![b'x'; 4 * 1024 * 1024 + 1]);
    let res = srv
        .client
        .get(srv.at("/route"))
        .header("accept", HTML)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 404);
    assert!(res.text().await.unwrap().contains("<h1>404</h1>"));
}

#[tokio::test]
async fn spa_skips_paths_with_an_extension() {
    let srv = spawn(|c| c.spa = Some("app.html".into())).await;
    srv.write("app.html", b"spa");
    let res = srv
        .client
        .get(srv.at("/missing.js"))
        .header("accept", HTML)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 404);
    assert_ne!(res.text().await.unwrap(), "spa");
}

#[tokio::test]
async fn spa_skips_non_html_accept_and_post() {
    let srv = spawn(|c| c.spa = Some("app.html".into())).await;
    srv.write("app.html", b"spa");
    let res = srv
        .client
        .get(srv.at("/route"))
        .header("accept", "application/json")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 404);
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["error"], "not_found");

    let res = srv
        .client
        .post(srv.at("/route"))
        .header("accept", HTML)
        .send()
        .await
        .unwrap();
    assert_ne!(res.status(), 200);
}

#[tokio::test]
async fn spa_then_proxy_when_both_set() {
    let up = upstream().await;
    let url = up.url.clone();
    let srv = spawn(|c| {
        c.spa = Some("app.html".into());
        c.proxy = Some(url);
    })
    .await;
    srv.write("app.html", b"spa");

    let res = srv
        .client
        .get(srv.at("/route"))
        .header("accept", HTML)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(res.text().await.unwrap(), "spa");
    assert_eq!(up.hits.load(Ordering::SeqCst), 0);

    let res = srv
        .client
        .get(srv.at("/api/items"))
        .header("accept", "application/json")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 201);
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["path"], "/api/items");
    assert_eq!(up.hits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn proxy_rejects_options_asterisk() {
    let up = upstream().await;
    let srv = spawn(|c| c.proxy = Some(format!("{}/base", up.url))).await;
    let host = srv.url.trim_start_matches("http://");
    let mut stream = tokio::net::TcpStream::connect(host).await.unwrap();
    let request = format!("OPTIONS * HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    assert_eq!(response.split_whitespace().nth(1), Some("400"));
    assert_eq!(up.hits.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn proxy_forwards_path_query_headers_and_status() {
    let up = upstream().await;
    let url = up.url.clone();
    let srv = spawn(|c| c.proxy = Some(url)).await;
    let host = srv.url.trim_start_matches("http://").to_string();

    let res = srv
        .client
        .get(srv.at("/api/a%20b?x=1&y=two%20words"))
        .header("x-custom", "kept")
        .header("x-forwarded-for", "10.0.0.9")
        .header("connection", "x-drop")
        .header("x-drop", "gone")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 201);
    assert_eq!(res.headers()["x-upstream"], "yes");
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["method"], "GET");
    assert_eq!(body["path"], "/api/a%20b");
    assert_eq!(body["query"], "x=1&y=two%20words");
    let h = &body["headers"];
    assert_eq!(h["x-custom"], "kept");
    assert_eq!(h["x-forwarded-for"], "10.0.0.9, 127.0.0.1");
    assert_eq!(h["x-forwarded-host"], host.as_str());
    assert_eq!(h["x-forwarded-proto"], "http");
    assert!(h.get("x-drop").is_none(), "Connection-named header leaked");
    assert_eq!(h["host"], up.url.trim_start_matches("http://"));
}

/// With users defined, a good login's `Authorization` is serv's own credential and stays out of
/// the upstream's request. With no users, a bearer token is the upstream's and must reach it.
#[tokio::test]
async fn proxy_does_not_forward_servs_login_but_forwards_tokens_without_users() {
    let up = upstream().await;
    let url = up.url.clone();
    let srv = spawn(|c| {
        c.proxy = Some(url);
        c.auth = vec!["alice:pw1".into(), "bob:pw2".into()];
    })
    .await;
    let res = srv
        .client
        .get(srv.at("/api/x"))
        .header("x-custom", "kept")
        .basic_auth("alice", Some("pw1"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 201);
    let body: Value = res.json().await.unwrap();
    let h = &body["headers"];
    assert!(h.get("authorization").is_none(), "login forwarded: {h}");
    assert_eq!(h["x-custom"], "kept");
    assert_eq!(up.hits.load(Ordering::SeqCst), 1);

    // A refused login never reaches the upstream.
    let res = srv
        .client
        .get(srv.at("/api/x"))
        .basic_auth("alice", Some("wrong"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 401);
    assert_eq!(up.hits.load(Ordering::SeqCst), 1);

    let up = upstream().await;
    let url = up.url.clone();
    let open = spawn(|c| c.proxy = Some(url)).await;
    let res = open
        .client
        .get(open.at("/api/x"))
        .header("authorization", "Bearer upstream-token")
        .send()
        .await
        .unwrap();
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["headers"]["authorization"], "Bearer upstream-token");
}

#[tokio::test]
async fn proxy_forwards_post_body() {
    let up = upstream().await;
    let url = up.url.clone();
    let srv = spawn(|c| c.proxy = Some(url)).await;
    let payload = "a".repeat(200_000);
    let res = srv
        .client
        .post(srv.at("/submit?id=7"))
        .header("content-type", "text/plain")
        .body(payload.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 201);
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["method"], "POST");
    assert_eq!(body["path"], "/submit");
    assert_eq!(body["query"], "id=7");
    assert_eq!(body["body"].as_str().unwrap().len(), payload.len());
    assert_eq!(body["headers"]["content-type"], "text/plain");
}

#[tokio::test]
async fn proxy_unreachable_gives_502_json() {
    let (dead, _held) = dead_url();
    let srv = spawn(|c| c.proxy = Some(dead)).await;
    let res = srv.get("/anything").await;
    assert_eq!(res.status(), 502);
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["error"], "bad_gateway");
    assert!(body["message"].is_string());
}

#[tokio::test]
async fn existing_file_is_never_proxied() {
    let up = upstream().await;
    let url = up.url.clone();
    let srv = spawn(|c| c.proxy = Some(url)).await;
    srv.write("here.txt", b"local");

    let res = srv.get("/here.txt").await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.text().await.unwrap(), "local");

    let res = srv.client.post(srv.at("/here.txt")).send().await.unwrap();
    assert_eq!(res.status(), 405);

    let res = srv.get("/").await;
    assert_ne!(res.status(), 201);
    assert_eq!(up.hits.load(Ordering::SeqCst), 0);
}

/// With `-P` the raw `PATCH` and `HEAD ?upload` doors are off too: a `PATCH` on a missing path is
/// the upstream's, and nothing is stored here.
#[tokio::test]
async fn a_raw_patch_goes_upstream_with_a_proxy_and_stores_nothing() {
    let up = upstream().await;
    let url = up.url.clone();
    let srv = spawn(|c| {
        c.proxy = Some(url);
        c.auth = vec!["alice:pw1".into()];
        c.write = true;
    })
    .await;
    let res = srv
        .client
        .patch(srv.at("/new.bin"))
        .basic_auth("alice", Some("pw1"))
        .header("Upload-Offset", "0")
        .header("Upload-Length", "3")
        .body("abc")
        .send()
        .await
        .unwrap();
    assert_eq!(res.headers()["x-upstream"], "yes");
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["method"], "PATCH");
    assert_eq!(up.hits.load(Ordering::SeqCst), 1);
    assert!(!srv.path("new.bin").exists());
    assert!(std::fs::read_dir(srv.root_path()).unwrap().next().is_none());
}

/// With `-P` the raw `PUT` door is off: a `PUT` on a missing path is the upstream's (an upload
/// almost always targets a path that doesn't exist yet), and on an existing file it is the
/// usual 405. Nothing is saved here, whatever the login and the write switch say.
#[tokio::test]
async fn a_raw_put_goes_upstream_with_a_proxy_and_never_saves_a_file() {
    let up = upstream().await;
    let url = up.url.clone();
    let srv = spawn(|c| {
        c.proxy = Some(url);
        c.auth = vec!["alice:pw1".into()];
        c.write = true;
    })
    .await;
    srv.write("here.txt", b"local");

    let res = srv
        .client
        .put(srv.at("/new.txt"))
        .basic_auth("alice", Some("pw1"))
        .body("uploaded")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 201);
    assert_eq!(res.headers()["x-upstream"], "yes");
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["method"], "PUT");
    assert_eq!(body["path"], "/new.txt");
    assert_eq!(body["body"], "uploaded");
    assert_eq!(up.hits.load(Ordering::SeqCst), 1);
    assert!(!srv.path("new.txt").exists());

    // A missing folder path goes upstream too, and creates no folder here.
    let res = srv
        .client
        .put(srv.at("/deep/new.txt"))
        .basic_auth("alice", Some("pw1"))
        .body("uploaded")
        .send()
        .await
        .unwrap();
    assert_eq!(res.headers()["x-upstream"], "yes");
    assert_eq!(up.hits.load(Ordering::SeqCst), 2);
    assert!(!srv.path("deep").exists());

    // An existing file is never proxied and never replaced.
    let res = srv
        .client
        .put(srv.at("/here.txt"))
        .basic_auth("alice", Some("pw1"))
        .body("PWNED")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 405);
    assert_eq!(res.headers()["allow"], "GET, HEAD");
    assert_eq!(up.hits.load(Ordering::SeqCst), 2);
    assert_eq!(std::fs::read(srv.path("here.txt")).unwrap(), b"local");

    // The login is still required: a refused caller never reaches the upstream.
    let res = srv
        .client
        .put(srv.at("/new.txt"))
        .body("x")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 401);
    assert_eq!(up.hits.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn root_404_html_is_served_with_404() {
    let srv = spawn(|_| {}).await;
    srv.write("404.html", b"<h1>custom missing</h1>");
    let res = srv
        .client
        .get(srv.at("/nope/x.png"))
        .header("accept", HTML)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 404);
    assert!(
        res.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/html")
    );
    assert_eq!(res.text().await.unwrap(), "<h1>custom missing</h1>");
}

#[tokio::test]
async fn oversized_404_uses_builtin_page() {
    let srv = spawn(|_| {}).await;
    srv.write("404.html", &vec![b'x'; 4 * 1024 * 1024 + 1]);
    let res = srv
        .client
        .get(srv.at("/missing"))
        .header("accept", HTML)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 404);
    assert!(res.text().await.unwrap().contains("<h1>404</h1>"));
}

#[tokio::test]
async fn proxy_wins_over_404_html() {
    let up = upstream().await;
    let url = up.url.clone();
    let srv = spawn(|c| c.proxy = Some(url)).await;
    srv.write("404.html", b"custom");
    let res = srv.get("/missing").await;
    assert_eq!(res.status(), 201);
}

#[tokio::test]
async fn default_404_is_json_when_preferred() {
    let srv = spawn(|_| {}).await;
    let res = srv
        .client
        .get(srv.at("/missing"))
        .header("accept", "application/json, text/html;q=0.5")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 404);
    let body: Value = res.json().await.unwrap();
    assert_eq!(body, json!({"error": "not_found", "message": "not found"}));
}

#[tokio::test]
async fn default_404_is_html_page_with_path_and_home_link() {
    let srv = spawn(|_| {}).await;
    let res = srv
        .client
        .get(srv.at("/no/%3Cb%3Ehere%3C%2Fb%3E"))
        .header("accept", HTML)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 404);
    assert!(
        res.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/html")
    );
    let text = res.text().await.unwrap();
    assert!(text.contains("/no/&lt;b&gt;here&lt;/b&gt;"), "{text}");
    assert!(!text.contains("<b>here"));
    assert!(text.contains(r#"href="/""#));
    assert!(text.contains("prefers-color-scheme: dark"));

    // No Accept header at all also gets the HTML page.
    let res = srv.get("/missing").await;
    assert_eq!(res.status(), 404);
    let bytes: Bytes = res.bytes().await.unwrap();
    assert!(String::from_utf8_lossy(&bytes).contains("/missing"));
}

#[tokio::test]
async fn proxy_under_a_prefix_forwards_the_inner_path_and_the_prefix() {
    let up = upstream().await;
    let url = up.url.clone();
    let srv = spawn(|c| {
        c.proxy = Some(url);
        c.path_prefix = serv::prefix::PathPrefix::parse("/files").unwrap();
    })
    .await;
    let res = srv.get("/files/api/x?q=1").await;
    assert_eq!(res.status(), 201);
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["path"], "/api/x");
    assert_eq!(body["query"], "q=1");
    assert_eq!(body["headers"]["x-forwarded-prefix"], "/files");

    // Outside the prefix never reaches the upstream.
    let hits = up.hits.load(Ordering::SeqCst);
    assert_eq!(srv.get("/api/x").await.status(), 404);
    assert_eq!(up.hits.load(Ordering::SeqCst), hits);
}

#[tokio::test]
async fn proxy_without_a_prefix_sends_no_forwarded_prefix() {
    let up = upstream().await;
    let url = up.url.clone();
    let srv = spawn(|c| c.proxy = Some(url)).await;
    let body: Value = srv.get("/api/x").await.json().await.unwrap();
    assert!(body["headers"].get("x-forwarded-prefix").is_none());

    // A client-sent value is dropped, not passed through.
    let body: Value = srv
        .client
        .get(srv.at("/api/x"))
        .header("x-forwarded-prefix", "/evil")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(body["headers"].get("x-forwarded-prefix").is_none());
}

#[tokio::test]
async fn default_404_page_under_a_prefix_shows_the_full_path_and_links_to_the_prefix() {
    let srv = spawn(|c| c.path_prefix = serv::prefix::PathPrefix::parse("/files").unwrap()).await;
    let res = srv
        .client
        .get(srv.at("/files/missing"))
        .header("accept", HTML)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 404);
    let text = res.text().await.unwrap();
    assert!(text.contains("<code>/files/missing</code>"), "{text}");
    assert!(text.contains(r#"href="/files/""#), "{text}");
}
