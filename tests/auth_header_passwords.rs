//! What a user without a password changes: the places that need a password sign-in, not just a
//! user, stay shut when no user has one.
//!
//! No request here sends the header. It is set because `validate` wants it beside a user without
//! a password.

mod common;

use common::{TestServer, spawn};
use reqwest::{Method, StatusCode, header};
use serv::config::Config;

/// The header on, `anyone` reading, the signed-in users uploading.
fn header_on(c: &mut Config, users: &[&str]) {
    c.auth_header = Some("X-Forwarded-User".into());
    c.trusted_proxy = vec!["127.0.0.1".parse().unwrap()];
    c.auth = users.iter().map(|u| u.to_string()).collect();
    c.anonymous = true;
    c.allow_upload = true;
}

async fn info(server: &TestServer) -> serde_json::Value {
    let res = server.get("/__serv/api/info").await;
    assert_eq!(res.status(), StatusCode::OK);
    res.json().await.expect("info is JSON")
}

/// A raw `PUT` of `/new.txt`, with `login` as `name` and `password` when given.
async fn put(server: &TestServer, login: Option<(&str, &str)>) -> reqwest::Response {
    let mut req = server
        .client
        .request(Method::PUT, server.at("/new.txt"))
        .body("new");
    if let Some((name, password)) = login {
        req = req.basic_auth(name, Some(password));
    }
    req.send().await.expect("PUT")
}

#[tokio::test]
async fn with_no_password_there_is_no_sign_in_url_and_no_raw_put() {
    let server = spawn(|c| header_on(c, &["bob"])).await;

    let info = info(&server).await;
    assert_eq!(info["auth"], true);
    assert_eq!(info["user"], serde_json::Value::Null);
    assert_eq!(info["signIn"], serde_json::Value::Null);

    let login = server.get("/__serv?login").await;
    assert_eq!(login.status(), StatusCode::NOT_FOUND);
    assert!(!login.headers().contains_key(header::WWW_AUTHENTICATE));

    // The door is off, so this is the answer to any `PUT`, not a request to sign in.
    let res = put(&server, None).await;
    assert_eq!(res.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert!(!server.path("new.txt").exists());
}

#[tokio::test]
async fn one_password_brings_back_the_sign_in_url_and_the_raw_put() {
    let server = spawn(|c| header_on(c, &["alice:pw-a", "bob"])).await;

    let info = info(&server).await;
    assert_eq!(info["auth"], true);
    assert_eq!(info["signIn"], "/__serv?login");

    let login = server.get("/__serv?login").await;
    assert_eq!(login.status(), StatusCode::UNAUTHORIZED);
    assert!(login.headers().contains_key(header::WWW_AUTHENTICATE));

    let anonymous = put(&server, None).await;
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    assert!(!server.path("new.txt").exists());

    let alice = put(&server, Some(("alice", "pw-a"))).await;
    assert_eq!(alice.status(), StatusCode::CREATED);
    assert_eq!(std::fs::read(server.path("new.txt")).unwrap(), b"new");
}
