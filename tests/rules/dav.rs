//! WebDAV under rules: the read check on `GET` and `PROPFIND`, the depth-1 filter, and the
//! challenge every anonymous request under `/dav` gets once a user is defined.

#[cfg(unix)]
use std::os::unix::fs::symlink;

use reqwest::{Method, StatusCode};

use super::{ALICE, BOB, common::TestServer, request_as, spawn_with, standard};

async fn dav(
    srv: &TestServer,
    method: &str,
    path: &str,
    depth: &str,
    who: Option<(&str, &str)>,
) -> reqwest::Response {
    let method = Method::from_bytes(method.as_bytes()).unwrap();
    request_as(srv, method, path, who)
        .header("depth", depth)
        .send()
        .await
        .expect("send")
}

/// The `href` of every response in a multistatus body.
fn hrefs(body: &str) -> Vec<String> {
    body.split("<D:href>")
        .skip(1)
        .filter_map(|part| part.split("</D:href>").next())
        .map(str::to_owned)
        .collect()
}

async fn listed(srv: &TestServer, path: &str, who: Option<(&str, &str)>) -> Vec<String> {
    let res = dav(srv, "PROPFIND", path, "1", who).await;
    assert_eq!(res.status(), StatusCode::MULTI_STATUS, "{path}");
    hrefs(&res.text().await.unwrap())
}

async fn tree() -> TestServer {
    standard(|c| c.webdav = true).await
}

#[tokio::test]
async fn depth_1_lists_only_what_the_caller_can_read() {
    let srv = tree().await;
    let alice = listed(&srv, "/dav/", Some(ALICE)).await;
    for name in ["/dav/private/", "/dav/drop/", "/dav/pub/", "/dav/a.txt"] {
        assert!(
            alice.contains(&name.to_owned()),
            "alice: {name} in {alice:?}"
        );
    }
    let bob = listed(&srv, "/dav/", Some(BOB)).await;
    for name in ["/dav/pub/", "/dav/people/", "/dav/a.txt"] {
        assert!(bob.contains(&name.to_owned()), "bob: {name} in {bob:?}");
    }
    for name in ["/dav/private/", "/dav/drop/"] {
        assert!(!bob.contains(&name.to_owned()), "bob: {name} in {bob:?}");
    }
}

#[tokio::test]
async fn bob_sees_his_own_folder_under_people() {
    let srv = tree().await;
    let bob = listed(&srv, "/dav/people/", Some(BOB)).await;
    assert!(bob.contains(&"/dav/people/bob/".to_owned()), "{bob:?}");
}

#[tokio::test]
async fn a_folder_without_read_is_403_for_bob() {
    let srv = tree().await;
    let res = dav(&srv, "PROPFIND", "/dav/private/", "0", Some(BOB)).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let res = dav(&srv, "PROPFIND", "/dav/private/", "1", Some(BOB)).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let res = dav(&srv, "GET", "/dav/private/s.txt", "0", Some(BOB)).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let res = dav(&srv, "HEAD", "/dav/private/s.txt", "0", Some(BOB)).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let res = dav(&srv, "GET", "/dav/private/s.txt", "0", Some(ALICE)).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await.unwrap(), "s");
}

#[tokio::test]
async fn a_missing_path_in_a_closed_folder_is_refused_not_404() {
    let srv = tree().await;
    let res = dav(&srv, "PROPFIND", "/dav/private/nope.txt", "0", Some(BOB)).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let res = dav(&srv, "PROPFIND", "/dav/pub/nope.txt", "0", Some(BOB)).await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
}

#[cfg(unix)]
#[tokio::test]
async fn a_symlink_into_a_closed_folder_is_left_out_for_bob() {
    let srv = tree().await;
    symlink(srv.path("private"), srv.path("pub/link")).unwrap();
    symlink(srv.path("private/s.txt"), srv.path("pub/flink")).unwrap();
    let bob = listed(&srv, "/dav/pub/", Some(BOB)).await;
    assert!(bob.contains(&"/dav/pub/p.txt".to_owned()), "{bob:?}");
    assert!(!bob.iter().any(|h| h.contains("link")), "{bob:?}");
    let alice = listed(&srv, "/dav/pub/", Some(ALICE)).await;
    assert!(alice.contains(&"/dav/pub/link/".to_owned()), "{alice:?}");
    assert!(alice.contains(&"/dav/pub/flink".to_owned()), "{alice:?}");
    // Asking for the link directly is refused at its real location.
    let res = dav(&srv, "GET", "/dav/pub/flink", "0", Some(BOB)).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
}

#[cfg(unix)]
#[tokio::test]
async fn propfind_outside_the_root_leaves_out_links_into_a_closed_folder() {
    let srv = standard(|c| {
        c.webdav = true;
        c.follow_external_symlinks = true;
    })
    .await;
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("own.txt"), b"o").unwrap();
    symlink(outside.path(), srv.path("pub/out")).unwrap();
    symlink(srv.path("private"), outside.path().join("back")).unwrap();
    symlink(srv.path("private/s.txt"), outside.path().join("backfile")).unwrap();
    symlink(srv.path("pub"), outside.path().join("backpub")).unwrap();

    let mut bob = listed(&srv, "/dav/pub/out/", Some(BOB)).await;
    bob.sort();
    assert_eq!(
        bob,
        [
            "/dav/pub/out/",
            "/dav/pub/out/backpub/",
            "/dav/pub/out/own.txt",
        ]
    );
    let mut alice = listed(&srv, "/dav/pub/out/", Some(ALICE)).await;
    alice.sort();
    assert_eq!(
        alice,
        [
            "/dav/pub/out/",
            "/dav/pub/out/back/",
            "/dav/pub/out/backfile",
            "/dav/pub/out/backpub/",
            "/dav/pub/out/own.txt",
        ]
    );
    // Asking for the link directly is still refused.
    let res = dav(&srv, "PROPFIND", "/dav/pub/out/back/", "0", Some(BOB)).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn anonymous_webdav_is_always_challenged_once_a_user_is_defined() {
    let srv = tree().await;
    for (method, path) in [
        ("OPTIONS", "/dav/"),
        ("PROPFIND", "/dav/"),
        ("GET", "/dav/a.txt"),
        ("GET", "/dav"),
    ] {
        let res = dav(&srv, method, path, "1", None).await;
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{method} {path}");
        assert_eq!(
            res.headers()["www-authenticate"],
            "Basic realm=\"serv\"",
            "{method} {path}"
        );
    }
    // Not under /dav, `anyone` can still read the root.
    let res = request_as(&srv, Method::GET, "/a.txt", None)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    // A signed-in client gets through.
    let res = dav(&srv, "OPTIONS", "/dav/", "1", Some(BOB)).await;
    assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
async fn webdav_off_leaves_dav_an_ordinary_path_for_anonymous() {
    let srv = standard(|_| {}).await;
    srv.write("dav/x.txt", b"x");
    let res = request_as(&srv, Method::GET, "/dav/x.txt", None)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
async fn with_no_users_anonymous_webdav_works_as_before() {
    let srv = spawn_with(&[], vec![], |c| {
        c.webdav = true;
        c.auth = vec![];
    })
    .await;
    srv.write("a.txt", b"a");
    let res = dav(&srv, "OPTIONS", "/dav/", "1", None).await;
    assert_eq!(res.status(), StatusCode::OK);
    let list = listed(&srv, "/dav/", None).await;
    assert!(list.contains(&"/dav/a.txt".to_owned()), "{list:?}");
}

#[tokio::test]
async fn move_between_rules_checks_permissions_when_renaming_too() {
    let srv = spawn_with(
        &["from", "to"],
        vec![
            super::rule(
                "/from",
                &[("alice", "read"), ("alice", "delete"), ("bob", "rename")],
            ),
            super::rule("/to", &[("alice", "upload"), ("bob", "read")]),
        ],
        |c| c.webdav = true,
    )
    .await;
    srv.write("from/file.txt", b"file");

    for (who, status) in [(BOB, StatusCode::FORBIDDEN), (ALICE, StatusCode::CREATED)] {
        let r = request_as(
            &srv,
            Method::from_bytes(b"MOVE").unwrap(),
            "/dav/from/file.txt",
            Some(who),
        )
        .header("Destination", "/dav/to/renamed.txt")
        .send()
        .await
        .unwrap();
        assert_eq!(r.status(), status);
        if who == BOB {
            let error: serde_json::Value = r.json().await.unwrap();
            assert_eq!(error["error"], "forbidden");
            assert_eq!(error["message"], "read is not allowed in /from/");
        }
        assert_eq!(srv.path("from/file.txt").exists(), who == BOB);
        assert_eq!(srv.path("to/renamed.txt").exists(), who == ALICE);
    }
    assert_eq!(std::fs::read(srv.path("to/renamed.txt")).unwrap(), b"file");
}

#[tokio::test]
async fn move_between_rules_still_requires_read_at_the_source() {
    let srv = spawn_with(
        &["from", "to"],
        vec![
            super::rule("/from", &[("alice", "delete")]),
            super::rule("/to", &[("alice", "upload")]),
        ],
        |c| c.webdav = true,
    )
    .await;
    srv.write("from/file.txt", b"file");

    let r = request_as(
        &srv,
        Method::from_bytes(b"MOVE").unwrap(),
        "/dav/from/file.txt",
        Some(ALICE),
    )
    .header("Destination", "/dav/to/file.txt")
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let error: serde_json::Value = r.json().await.unwrap();
    assert_eq!(error["error"], "forbidden");
    assert_eq!(error["message"], "read is not allowed in /from/");
    assert!(srv.path("from/file.txt").is_file());
    assert!(!srv.path("to/file.txt").exists());
}
