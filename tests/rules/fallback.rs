//! The fallback chain (`--spa`, `-P`, `404.html`) under rules: a file the caller can't read counts
//! as missing, and a request the caller can't read is never proxied.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::common::TestServer;
use axum::Router;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use serv::config::Config;

use super::{ALICE, get_as, rule, spawn_with};

const HTML: &str = "text/html,application/xhtml+xml,*/*;q=0.8";

/// `/` gives anyone nothing, `/pub` gives anyone `read`. Alice can do everything.
async fn closed_root(f: impl FnOnce(&mut Config)) -> TestServer {
    spawn_with(
        &["pub", "private"],
        vec![
            rule("/", &[("alice", "all")]),
            rule("/pub", &[("anyone", "read"), ("alice", "all")]),
        ],
        f,
    )
    .await
}

async fn html(srv: &TestServer, path: &str, who: Option<(&str, &str)>) -> reqwest::Response {
    let mut req = srv.client.get(srv.at(path)).header("accept", HTML);
    if let Some((name, password)) = who {
        req = req.basic_auth(name, Some(password));
    }
    req.send().await.expect("GET")
}

#[tokio::test]
async fn an_unreadable_spa_file_is_a_missing_one() {
    let srv = closed_root(|c| c.spa = Some("app.html".into())).await;
    srv.write("app.html", b"the spa");

    let anon = html(&srv, "/pub/missing", None).await;
    assert_eq!(anon.status(), 404);
    let body = anon.text().await.unwrap();
    assert!(body.contains("Nothing at"), "not the built-in 404: {body}");
    assert!(!body.contains("the spa"));

    let alice = html(&srv, "/pub/missing", Some(ALICE)).await;
    assert_eq!(alice.status(), 200);
    assert_eq!(alice.text().await.unwrap(), "the spa");
}

#[tokio::test]
async fn an_unreadable_404_html_is_a_missing_one() {
    let srv = closed_root(|_| {}).await;
    srv.write("404.html", b"custom 404");

    let anon = html(&srv, "/pub/missing", None).await;
    assert_eq!(anon.status(), 404);
    let body = anon.text().await.unwrap();
    assert!(body.contains("Nothing at"), "not the built-in 404: {body}");
    assert!(!body.contains("custom 404"));

    let alice = html(&srv, "/pub/missing", Some(ALICE)).await;
    assert_eq!(alice.status(), 404);
    assert_eq!(alice.text().await.unwrap(), "custom 404");
}

#[tokio::test]
async fn a_readable_spa_file_and_404_html_still_serve_anonymous_callers() {
    // `anyone = read` at the root, so the root files are readable and nothing changes.
    let srv = spawn_with(
        &["pub"],
        vec![
            rule("/", &[("anyone", "read"), ("alice", "all")]),
            rule("/pub", &[("alice", "all")]),
        ],
        |c| c.spa = Some("app.html".into()),
    )
    .await;
    srv.write("app.html", b"the spa");
    srv.write("404.html", b"custom 404");

    let spa = html(&srv, "/route", None).await;
    assert_eq!(spa.status(), 200);
    assert_eq!(spa.text().await.unwrap(), "the spa");

    let json = get_as(&srv, "/missing.txt", None).await;
    assert_eq!(json.status(), 404);
    assert_eq!(json.text().await.unwrap(), "custom 404");
}

async fn echo(State(hits): State<Arc<AtomicUsize>>, req: Request) -> impl IntoResponse {
    hits.fetch_add(1, Ordering::SeqCst);
    (StatusCode::CREATED, req.uri().path().to_owned())
}

/// A local upstream that answers 201 with the path it was asked for, and counts hits.
async fn upstream() -> (String, Arc<AtomicUsize>) {
    let hits = Arc::new(AtomicUsize::new(0));
    let app = Router::new().fallback(echo).with_state(hits.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), hits)
}

#[tokio::test]
async fn the_proxy_only_sees_requests_the_caller_may_read() {
    let (url, hits) = upstream().await;
    let srv = closed_root(|c| c.proxy = Some(url)).await;

    // Readable by anyone: proxied.
    let res = get_as(&srv, "/pub/x", None).await;
    assert_eq!(res.status(), 201);
    assert_eq!(res.text().await.unwrap(), "/pub/x");
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    // Not readable: a refusal, and the upstream sees nothing.
    let res = get_as(&srv, "/private/x", None).await;
    assert_eq!(res.status(), 401);
    assert!(res.headers().contains_key("www-authenticate"));
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    // A signed-in caller who may read it is proxied.
    let res = get_as(&srv, "/private/x", Some(ALICE)).await;
    assert_eq!(res.status(), 201);
    assert_eq!(hits.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_signed_in_caller_without_read_gets_403_and_no_proxying() {
    let (url, hits) = upstream().await;
    let srv = closed_root(|c| c.proxy = Some(url)).await;

    let res = get_as(&srv, "/private/x", Some(super::BOB)).await;
    assert_eq!(res.status(), 403);
    assert_eq!(hits.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn other_methods_are_not_proxied_when_the_path_is_unreadable() {
    let (url, hits) = upstream().await;
    let srv = closed_root(|c| c.proxy = Some(url)).await;

    let res = srv
        .client
        .post(srv.at("/private/x"))
        .send()
        .await
        .expect("POST");
    assert_eq!(res.status(), 401);
    assert_eq!(hits.load(Ordering::SeqCst), 0);

    let res = srv
        .client
        .post(srv.at("/pub/x"))
        .send()
        .await
        .expect("POST");
    assert_eq!(res.status(), 201);
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_hidden_name_does_not_skip_the_read_check_before_the_proxy() {
    let (url, hits) = upstream().await;
    let srv = closed_root(|c| {
        c.proxy = Some(url);
        c.dotfiles = false;
        c.hide = vec!["*.secret".parse().unwrap()];
    })
    .await;

    for path in ["/private/.env", "/private/x.secret", "/private/.git/config"] {
        let res = get_as(&srv, path, None).await;
        assert_eq!(res.status(), 401, "{path}");
        let res = get_as(&srv, path, Some(super::BOB)).await;
        assert_eq!(res.status(), 403, "{path}");
        // Other methods take the same route.
        let res = srv.client.post(srv.at(path)).send().await.expect("POST");
        assert_eq!(res.status(), 401, "POST {path}");
    }
    assert_eq!(hits.load(Ordering::SeqCst), 0);

    // Readable by the caller: a hidden name is still proxied, as before.
    let res = get_as(&srv, "/pub/.env", None).await;
    assert_eq!(res.status(), 201);
    let res = get_as(&srv, "/private/.env", Some(ALICE)).await;
    assert_eq!(res.status(), 201);
    assert_eq!(hits.load(Ordering::SeqCst), 2);
}
