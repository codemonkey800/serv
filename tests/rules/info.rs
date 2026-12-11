//! `info`: who the caller is, and where an anonymous one signs in.

use serde_json::Value;
use serv::prefix::PathPrefix;

use super::{ALICE, BOB, common, get_as, spawn_with, standard};

async fn info(srv: &common::TestServer, who: Option<(&str, &str)>, prefix: &str) -> Value {
    get_as(srv, &format!("{prefix}/__serv/api/info"), who)
        .await
        .json()
        .await
        .unwrap()
}

#[tokio::test]
async fn an_anonymous_caller_at_an_open_gate_is_offered_the_sign_in_link() {
    let srv = spawn_with(&[], vec![], |c| c.anonymous = true).await;
    let v = info(&srv, None, "").await;
    assert_eq!(v["user"], Value::Null);
    assert_eq!(v["signIn"], "/__serv?login");
    assert_eq!(v["writable"], false);
}

#[tokio::test]
async fn a_signed_in_caller_gets_their_name_and_no_link() {
    let srv = spawn_with(&[], vec![], |c| {
        c.anonymous = true;
        c.write = true;
    })
    .await;
    let v = info(&srv, Some(ALICE), "").await;
    assert_eq!(v["user"], "alice");
    assert_eq!(v["signIn"], Value::Null);
    assert_eq!(v["writable"], true);
}

#[tokio::test]
async fn with_no_users_both_are_null() {
    let srv = common::spawn(|_| {}).await;
    let v: Value = srv.get("/__serv/api/info").await.json().await.unwrap();
    assert_eq!(v["user"], Value::Null);
    assert_eq!(v["signIn"], Value::Null);
}

#[tokio::test]
async fn the_sign_in_link_carries_the_path_prefix() {
    let prefix = PathPrefix::parse("/files").unwrap();
    let srv = spawn_with(&[], vec![], |c| {
        c.anonymous = true;
        c.path_prefix = prefix;
    })
    .await;
    let v = info(&srv, None, "/files").await;
    assert_eq!(v["signIn"], "/files/__serv?login");
}

#[tokio::test]
async fn bob_can_write_under_his_folder_but_only_reads_the_root() {
    let srv = standard(|_| {}).await;
    let v = info(&srv, Some(BOB), "").await;
    assert_eq!(v["user"], "bob");
    assert_eq!(v["writable"], true);
    assert_eq!(v["can"], serde_json::json!(["read"]));
}
