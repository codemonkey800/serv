//! `--sort` and `--order`: the shell tells the web UI the order to start in. The JSON `list` and
//! the info API are not affected.

mod common;

use common::TestServer;
use serde_json::Value;
use serv::sort::{Sort, SortKey, SortOrder};

async fn sorted(key: Option<SortKey>, order: Option<SortOrder>) -> TestServer {
    common::spawn(|c| c.sort = Sort::new(key, order)).await
}

async fn shell(s: &TestServer) -> String {
    let res = s.get("/?browse").await;
    assert_eq!(res.status(), 200);
    res.text().await.unwrap()
}

#[tokio::test]
async fn shell_has_no_sort_tag_by_default() {
    let s = common::spawn(|_| {}).await;
    assert!(!shell(&s).await.contains("serv-sort"));
}

#[tokio::test]
async fn shell_has_no_sort_tag_for_an_explicit_name_asc() {
    for (key, order) in [
        (Some(SortKey::Name), None),
        (Some(SortKey::Name), Some(SortOrder::Asc)),
        (None, Some(SortOrder::Asc)),
    ] {
        let s = sorted(key, order).await;
        assert!(!shell(&s).await.contains("serv-sort"));
    }
}

#[tokio::test]
async fn shell_carries_the_resolved_sort() {
    let s = sorted(Some(SortKey::Date), None).await;
    let html = shell(&s).await;
    assert!(
        html.contains("<meta name=\"serv-sort\" content=\"date desc\" />"),
        "{html}"
    );
    assert_eq!(html.matches("serv-sort").count(), 1);

    let s = sorted(Some(SortKey::Size), Some(SortOrder::Asc)).await;
    let html = shell(&s).await;
    assert!(
        html.contains("<meta name=\"serv-sort\" content=\"size asc\" />"),
        "{html}"
    );

    let s = sorted(None, Some(SortOrder::Desc)).await;
    let html = shell(&s).await;
    assert!(
        html.contains("<meta name=\"serv-sort\" content=\"name desc\" />"),
        "{html}"
    );
}

#[tokio::test]
async fn sort_tag_comes_after_the_prefix_tag_and_before_the_first_script() {
    let s = sorted(Some(SortKey::Kind), Some(SortOrder::Desc)).await;
    let html = shell(&s).await;
    let prefix = html.find("serv-path-prefix").expect(&html);
    let sort = html.find("serv-sort").expect(&html);
    assert!(prefix < sort, "{html}");
    assert!(sort < html.find("<script").expect(&html), "{html}");
}

#[tokio::test]
async fn sort_tag_is_present_under_a_prefix_and_on_a_view_url() {
    let s = common::spawn(|c| {
        c.sort = Sort::new(Some(SortKey::Date), None);
        c.path_prefix = serv::prefix::PathPrefix::parse("/files").unwrap();
    })
    .await;
    s.write("a.txt", b"hello");
    let tag = "<meta name=\"serv-sort\" content=\"date desc\" />";

    let html = s
        .client
        .get(s.at("/files/"))
        .header("accept", "text/html")
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(html.contains(tag), "{html}");

    let res = s
        .client
        .get(s.at("/files/a.txt?view"))
        .header("accept", "text/html")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let html = res.text().await.unwrap();
    assert!(html.contains(tag), "{html}");
    assert!(
        html.contains("<meta name=\"serv-path-prefix\" content=\"/files\""),
        "{html}"
    );
}

#[tokio::test]
async fn info_and_list_ignore_the_flags() {
    let plain = common::spawn(|_| {}).await;
    let s = sorted(Some(SortKey::Date), Some(SortOrder::Desc)).await;
    for srv in [&plain, &s] {
        srv.write("b.txt", b"bbbbbb");
        srv.write("a.txt", b"a");
        srv.write("c.txt", b"cc");
        srv.mkdir("z-dir");
        srv.mkdir("m-dir");
    }

    let list: Value = s.get("/__serv/api/list").await.json().await.unwrap();
    let names: Vec<&str> = list["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["m-dir", "z-dir", "a.txt", "b.txt", "c.txt"]);

    let info: Value = s.get("/__serv/api/info").await.json().await.unwrap();
    let base: Value = plain.get("/__serv/api/info").await.json().await.unwrap();
    assert!(
        info.get("sort").is_none() && info.get("order").is_none(),
        "{info}"
    );
    let keys = |v: &Value| {
        let mut k: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
        k.sort();
        k
    };
    assert_eq!(keys(&info), keys(&base));
}
