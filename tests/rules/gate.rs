//! The gate: who passes the auth layer before any route runs.
//!
//! With users defined, a request with no `Authorization` passes as anonymous only when some
//! rule grants `anyone` something. A bad login is always a 401.

use reqwest::{Method, StatusCode};

use super::{ALICE, common, get_as, request_as, spawn_with};

/// Routes that stand for every kind of route: a file, a folder, the API and the assets.
const ROUTES: [&str; 5] = [
    "/a.txt",
    "/",
    "/__serv/api/info",
    "/__serv/api/list?path=/",
    "/__serv/assets/app.js",
];

/// Users defined, no `--anonymous`: no rule grants `anyone` anything.
async fn closed() -> common::TestServer {
    let srv = spawn_with(&[], vec![], |_| {}).await;
    srv.write("a.txt", b"a");
    srv
}

/// Users defined and `--anonymous`: anyone can read.
async fn open() -> common::TestServer {
    let srv = spawn_with(&[], vec![], |c| c.anonymous = true).await;
    srv.write("a.txt", b"a");
    srv
}

fn challenge(res: &reqwest::Response) -> Option<&str> {
    res.headers()
        .get("www-authenticate")
        .map(|v| v.to_str().unwrap())
}

#[tokio::test]
async fn a_closed_gate_answers_401_with_the_challenge_on_every_route() {
    let srv = closed().await;
    for path in ROUTES {
        let res = get_as(&srv, path, None).await;
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(challenge(&res), Some("Basic realm=\"serv\""), "{path}");
        let body: serde_json::Value = res.json().await.unwrap();
        assert_eq!(body["error"], "unauthorized", "{path}");
    }
}

#[tokio::test]
async fn a_closed_gate_lets_a_good_login_in() {
    let srv = closed().await;
    let res = get_as(&srv, "/a.txt", Some(ALICE)).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await.unwrap(), "a");
}

#[tokio::test]
async fn an_open_gate_lets_an_anonymous_request_through() {
    let srv = open().await;
    let res = get_as(&srv, "/a.txt", None).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await.unwrap(), "a");
    assert_eq!(
        get_as(&srv, "/__serv/api/info", None).await.status(),
        StatusCode::OK
    );
    let assets = get_as(&srv, "/__serv/assets/app.js", None).await;
    assert_ne!(assets.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn an_open_gate_still_lets_a_good_login_in() {
    let srv = open().await;
    let res = get_as(&srv, "/a.txt", Some(ALICE)).await;
    assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
async fn wrong_credentials_are_401_on_every_route_even_at_an_open_gate() {
    let srv = open().await;
    for path in ROUTES {
        for who in [("alice", "nope"), ("nobody", "pw-a")] {
            let res = get_as(&srv, path, Some(who)).await;
            assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{path} {who:?}");
            assert_eq!(challenge(&res), Some("Basic realm=\"serv\""), "{path}");
        }
    }
}

#[tokio::test]
async fn a_header_that_is_not_basic_credentials_is_401() {
    let srv = open().await;
    for value in [
        "Bearer abc",
        "Basic !!!not-base64",
        "Basic",
        "Basic YWxpY2U=",
    ] {
        let res = request_as(&srv, Method::GET, "/a.txt", None)
            .header("authorization", value)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{value}");
        assert!(challenge(&res).is_some(), "{value}");
    }
}

#[tokio::test]
async fn the_challenge_follows_who_is_asking() {
    for srv in [closed().await, open().await] {
        // An unauthorised request to a path the open gate lets through can't be made, so use
        // a bad login, which is a 401 at both gates.
        let ask = |headers: &[(&'static str, &'static str)]| {
            let mut req = request_as(&srv, Method::GET, "/a.txt", Some(("alice", "nope")));
            for (k, v) in headers {
                req = req.header(*k, *v);
            }
            req.send()
        };
        let ui = ask(&[("x-serv-ui", "1")]).await.unwrap();
        assert_eq!(ui.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(challenge(&ui), None);
        let cors = ask(&[("sec-fetch-mode", "cors")]).await.unwrap();
        assert_eq!(challenge(&cors), None);
        let navigate = ask(&[("sec-fetch-mode", "navigate")]).await.unwrap();
        assert_eq!(challenge(&navigate), Some("Basic realm=\"serv\""));
        let plain = ask(&[]).await.unwrap();
        assert_eq!(challenge(&plain), Some("Basic realm=\"serv\""));
    }
}

#[tokio::test]
async fn the_sign_in_url_always_carries_the_challenge() {
    let srv = closed().await;
    for headers in [
        vec![],
        vec![("x-serv-ui", "1")],
        vec![("sec-fetch-mode", "cors")],
    ] {
        let mut req = request_as(&srv, Method::GET, "/__serv?login", None);
        for (k, v) in headers {
            req = req.header(k, v);
        }
        let res = req.send().await.unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(challenge(&res), Some("Basic realm=\"serv\""));
    }
    // Only that exact path and query: any other route keeps the rule.
    let res = request_as(&srv, Method::GET, "/a.txt?login", None)
        .header("x-serv-ui", "1")
        .send()
        .await
        .unwrap();
    assert_eq!(challenge(&res), None);
}

#[tokio::test]
async fn health_answers_without_credentials_and_with_wrong_ones() {
    for srv in [closed().await, open().await] {
        let path = "/__serv/health";
        assert_eq!(get_as(&srv, path, None).await.status(), StatusCode::OK);
        let wrong = get_as(&srv, path, Some(("alice", "nope"))).await;
        assert_eq!(wrong.status(), StatusCode::OK);
        let garbage = request_as(&srv, Method::GET, path, None)
            .header("authorization", "Bearer abc")
            .send()
            .await
            .unwrap();
        assert_eq!(garbage.status(), StatusCode::OK);
    }
}

#[tokio::test]
async fn health_is_matched_by_its_exact_path() {
    let srv = closed().await;
    let res = get_as(&srv, "/__serv/health/", None).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn with_no_users_authorization_is_ignored() {
    let srv = common::spawn(|_| {}).await;
    srv.write("a.txt", b"a");
    for value in ["Bearer abc", "Basic !!!", "Basic YWxpY2U6bm9wZQ=="] {
        let res = srv
            .client
            .get(srv.at("/a.txt"))
            .header("authorization", value)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK, "{value}");
    }
}
