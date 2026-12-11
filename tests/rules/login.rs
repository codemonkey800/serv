//! The sign-in URL, `GET /__serv?login&next=<path>`: a challenge for a caller who isn't signed
//! in, a redirect for one who is.

use reqwest::{Method, StatusCode};
use serv::prefix::PathPrefix;

use super::{ALICE, common, request_as, spawn_with};

/// Users defined and `--anonymous`, so the gate lets an anonymous request reach the route.
async fn open() -> common::TestServer {
    spawn_with(&[], vec![], |c| c.anonymous = true).await
}

fn challenge(res: &reqwest::Response) -> Option<&str> {
    res.headers()
        .get("www-authenticate")
        .map(|v| v.to_str().unwrap())
}

fn location(res: &reqwest::Response) -> &str {
    res.headers().get("location").unwrap().to_str().unwrap()
}

async fn login(
    srv: &common::TestServer,
    query: &str,
    who: Option<(&str, &str)>,
) -> reqwest::Response {
    request_as(srv, Method::GET, &format!("/__serv?{query}"), who)
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn an_anonymous_caller_gets_the_challenge_however_it_asks() {
    let srv = open().await;
    let plain = login(&srv, "login", None).await;
    assert_eq!(plain.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(challenge(&plain), Some("Basic realm=\"serv\""));
    let body: serde_json::Value = plain.json().await.unwrap();
    assert_eq!(body["error"], "unauthorized");

    for (name, value) in [("x-serv-ui", "1"), ("sec-fetch-mode", "cors")] {
        let res = request_as(&srv, Method::GET, "/__serv?login", None)
            .header(name, value)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{name}");
        assert_eq!(challenge(&res), Some("Basic realm=\"serv\""), "{name}");
    }
}

#[tokio::test]
async fn head_gets_the_challenge_too() {
    let srv = open().await;
    let res = request_as(&srv, Method::HEAD, "/__serv?login", None)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert!(challenge(&res).is_some());
}

#[tokio::test]
async fn a_signed_in_caller_is_sent_to_next() {
    let srv = open().await;
    let res = login(&srv, "login", Some(ALICE)).await;
    assert_eq!(res.status(), StatusCode::SEE_OTHER);
    assert_eq!(location(&res), "/");
    assert_eq!(res.headers()["cache-control"], "no-store");
    assert!(res.bytes().await.unwrap().is_empty());

    let res = login(&srv, "login&next=%2Fdocs%2Fa%2520b.md%3Fview", Some(ALICE)).await;
    assert_eq!(res.status(), StatusCode::SEE_OTHER);
    assert_eq!(location(&res), "/docs/a%20b.md?view");
}

#[tokio::test]
async fn a_next_that_could_leave_the_origin_goes_to_the_root() {
    let srv = open().await;
    for next in [
        "%2F%2Fevil.example",
        "%2F%09%2Fevil.example",
        "%2F%5Cevil.example",
        "https%3A%2F%2Fevil.example",
        "%2Fa%2F%2Fb",
        "%2Fa%0d%0aX%3A%20y",
        "%ff",
    ] {
        let res = login(&srv, &format!("login&next={next}"), Some(ALICE)).await;
        assert_eq!(res.status(), StatusCode::SEE_OTHER, "{next}");
        assert_eq!(location(&res), "/", "{next}");
    }
}

#[tokio::test]
async fn a_double_encoded_control_character_stays_on_this_origin() {
    let srv = open().await;
    let res = login(&srv, "login&next=%2F%2509%2Fevil.example", Some(ALICE)).await;
    assert_eq!(res.status(), StatusCode::SEE_OTHER);
    assert_eq!(location(&res), "/%09/evil.example");
}

#[tokio::test]
async fn a_path_prefix_is_in_the_url_and_in_the_location() {
    let prefix = PathPrefix::parse("/files").unwrap();
    let srv = spawn_with(&[], vec![], move |c| {
        c.anonymous = true;
        c.path_prefix = prefix;
    })
    .await;
    let res = request_as(&srv, Method::GET, "/files/__serv?login", None)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert!(challenge(&res).is_some());

    let res = request_as(
        &srv,
        Method::GET,
        "/files/__serv?login&next=%2Fa.txt",
        Some(ALICE),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(res.status(), StatusCode::SEE_OTHER);
    assert_eq!(location(&res), "/files/a.txt");
}

#[tokio::test]
async fn without_the_login_key_the_route_is_unknown() {
    let srv = open().await;
    for query in ["", "next=%2F", "loginx", "logins=1"] {
        for who in [None, Some(ALICE)] {
            let res = login(&srv, query, who).await;
            assert_eq!(res.status(), StatusCode::NOT_FOUND, "{query:?} {who:?}");
            let body: serde_json::Value = res.json().await.unwrap();
            assert_eq!(body["error"], "not_found");
        }
    }
}

#[tokio::test]
async fn other_methods_are_unknown() {
    let srv = open().await;
    for method in [Method::POST, Method::PUT, Method::DELETE] {
        let res = request_as(&srv, method.clone(), "/__serv?login", Some(ALICE))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "{method}");
    }
}

#[tokio::test]
async fn with_no_user_defined_the_route_is_unknown() {
    let srv = common::spawn(|_| {}).await;
    let res = srv.get("/__serv?login").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    let body: serde_json::Value = res.json().await.unwrap();
    assert_eq!(body["error"], "not_found");
}

#[tokio::test]
async fn a_closed_gate_still_challenges_and_still_redirects() {
    let srv = spawn_with(&[], vec![], |_| {}).await;
    let res = login(&srv, "login&next=%2Fa.txt", None).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(challenge(&res), Some("Basic realm=\"serv\""));
    let res = login(&srv, "login&next=%2Fa.txt", Some(ALICE)).await;
    assert_eq!(res.status(), StatusCode::SEE_OTHER);
    assert_eq!(location(&res), "/a.txt");
}

#[tokio::test]
async fn a_closed_gate_with_ui_headers_still_challenges() {
    let srv = spawn_with(&[], vec![], |_| {}).await;
    let res = request_as(&srv, Method::GET, "/__serv?login", None)
        .header("x-serv-ui", "1")
        .header("sec-fetch-mode", "cors")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert!(challenge(&res).is_some());
}
