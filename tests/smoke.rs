mod common;

use serde_json::Value;
use serv::prefix::PathPrefix;

#[tokio::test]
async fn info_route_answers_json() {
    let srv = common::spawn(|_| {}).await;
    let res = srv.get("/__serv/api/info").await;
    assert_eq!(res.status(), 200);
    assert!(
        res.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("application/json")
    );
    let body: Value = res.json().await.unwrap();
    assert!(body["version"].is_string());
}

#[tokio::test]
async fn unknown_serv_route_is_json_404() {
    let srv = common::spawn(|_| {}).await;
    for path in [
        "/__serv/nope",
        "/__serv/",
        "/__serv",
        "/__serv/api/nope/deeper",
    ] {
        let res = srv.get(path).await;
        assert_eq!(res.status(), 404, "{path}");
        let body: Value = res.json().await.unwrap();
        assert_eq!(body["error"], "not_found", "{path}");
    }
}

#[tokio::test]
async fn wrong_method_on_known_route_is_json_405() {
    let srv = common::spawn(|_| {}).await;
    let res = srv.get("/__serv/api/fs/mkdir").await;
    assert_eq!(res.status(), 405);
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["error"], "bad_request");
}

#[tokio::test]
async fn harness_writes_files_under_the_root() {
    let srv = common::spawn(|_| {}).await;
    srv.write("a/b/c.txt", b"hi");
    srv.mkdir("empty/dir");
    assert_eq!(std::fs::read(srv.path("/a/b/c.txt")).unwrap(), b"hi");
    assert!(srv.path("empty/dir").is_dir());
}

#[tokio::test]
async fn info_under_a_prefix_has_no_lan_urls_on_a_loopback_bind() {
    let srv = common::spawn(|c| c.path_prefix = PathPrefix::parse("/files").unwrap()).await;
    let res = srv.get("/files/__serv/api/info").await;
    assert_eq!(res.status(), 200);
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["lanUrls"], serde_json::json!([]));
}
