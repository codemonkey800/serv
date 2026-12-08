//! `GET /__serv/health`: always on, answers `ok`, needs no login.

mod common;

use base64::Engine;
use reqwest::{Method, StatusCode};
use serde_json::Value;
use serv::prefix::PathPrefix;

use common::{TestServer, spawn};

fn basic(user: &str, pass: &str) -> String {
    let token = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pass}"));
    format!("Basic {token}")
}

async fn send(s: &TestServer, method: Method, path: &str, auth: Option<&str>) -> reqwest::Response {
    let mut req = s.client.request(method, s.at(path));
    if let Some(a) = auth {
        req = req.header("Authorization", a);
    }
    req.send().await.expect("send")
}

/// GET and HEAD of `path` with `auth` are 200, `ok`, and never ask for a login.
async fn assert_health_ok(s: &TestServer, path: &str, auth: Option<&str>) {
    let res = send(s, Method::GET, path, auth).await;
    assert_eq!(res.status(), StatusCode::OK, "GET {path} with {auth:?}");
    assert!(
        res.headers().get("www-authenticate").is_none(),
        "GET {path} with {auth:?}"
    );
    assert_eq!(res.text().await.unwrap(), "ok", "GET {path} with {auth:?}");

    let res = send(s, Method::HEAD, path, auth).await;
    assert_eq!(res.status(), StatusCode::OK, "HEAD {path} with {auth:?}");
    assert!(
        res.headers().get("www-authenticate").is_none(),
        "HEAD {path} with {auth:?}"
    );
    assert!(res.bytes().await.unwrap().is_empty(), "HEAD {path}");
}

#[tokio::test]
async fn health_answers_ok() {
    let s = spawn(|_| {}).await;

    let res = s.get("/__serv/health").await;
    assert_eq!(res.status(), StatusCode::OK);
    let ct = res.headers()["content-type"].to_str().unwrap().to_string();
    assert!(ct.starts_with("text/plain"), "{ct}");
    assert_eq!(res.headers()["cache-control"], "no-store");
    assert_eq!(res.bytes().await.unwrap().as_ref(), b"ok");

    let res = send(&s, Method::HEAD, "/__serv/health", None).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["content-length"], "2");
    assert_eq!(res.headers()["cache-control"], "no-store");
    assert!(res.bytes().await.unwrap().is_empty());
}

#[tokio::test]
async fn health_needs_no_credentials_with_auth_on() {
    let flags = spawn(|c| {
        c.username = Some("alice".into());
        c.password = Some("s3cret".into());
    })
    .await;
    let auth = spawn(|c| c.auth = vec!["alice:s3cret".into(), "bob:hunter2".into()]).await;

    for s in [&flags, &auth] {
        let wrong = basic("alice", "nope");
        let right = basic("alice", "s3cret");
        for creds in [
            None,
            Some(wrong.as_str()),
            Some("Bearer x"),
            Some("Basic !!!not-base64"),
            Some(right.as_str()),
        ] {
            assert_health_ok(s, "/__serv/health", creds).await;
        }

        // Everything else is still behind the login.
        for path in ["/__serv/api/info", "/"] {
            let res = s.get(path).await;
            assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{path}");
            assert!(res.headers().get("www-authenticate").is_some(), "{path}");
        }
    }
}

#[tokio::test]
async fn health_works_under_a_path_prefix() {
    for prefix in ["/files", "/a/b"] {
        let parsed = PathPrefix::parse(prefix).unwrap();
        let s = spawn(move |c| {
            c.path_prefix = parsed;
            c.auth = vec!["alice:s3cret".into()];
        })
        .await;

        assert_health_ok(&s, &format!("{prefix}/__serv/health"), None).await;

        // Outside the prefix it is a 404, and nobody is asked to sign in for it.
        let res = s.get("/__serv/health").await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "{prefix}");
        assert!(res.headers().get("www-authenticate").is_none(), "{prefix}");

        let res = s.get(&format!("{prefix}/__serv/api/info")).await;
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{prefix}");
    }
}

#[tokio::test]
async fn health_works_with_and_without_the_request_log() {
    for silent in [true, false] {
        let s = spawn(move |c| {
            c.silent = silent;
            c.log_ip = !silent;
        })
        .await;
        assert_health_ok(&s, "/__serv/health", None).await;
    }
}

#[tokio::test]
async fn health_wrong_method_is_405() {
    let s = spawn(|c| c.auth = vec!["alice:s3cret".into()]).await;

    let res = send(&s, Method::POST, "/__serv/health", None).await;
    assert_eq!(res.status(), StatusCode::METHOD_NOT_ALLOWED);
    let body = res.text().await.unwrap();
    let json: Value = serde_json::from_str(&body).expect("a JSON error body");
    assert_eq!(json["error"], "bad_request", "{body}");
    assert_ne!(body, "ok");
}

#[tokio::test]
async fn health_gets_cors_headers_with_cors_on() {
    let s = spawn(|c| c.cors = Some(Vec::new())).await;

    let res = s
        .client
        .get(s.at("/__serv/health"))
        .header("Origin", "https://example.com")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["access-control-allow-origin"], "*");
    assert_eq!(res.text().await.unwrap(), "ok");

    // With --cors the CORS layer answers a preflight itself, so OPTIONS is not the 405 that
    // every other method gets.
    let pre = s
        .client
        .request(Method::OPTIONS, s.at("/__serv/health"))
        .header("Origin", "https://example.com")
        .header("Access-Control-Request-Method", "GET")
        .send()
        .await
        .unwrap();
    assert_eq!(pre.status(), StatusCode::OK);
    assert_eq!(pre.headers()["access-control-allow-origin"], "*");
}
