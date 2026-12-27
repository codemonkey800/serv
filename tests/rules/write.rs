//! Write routes under rules: 401 for a caller who could sign in, the rebinding guard for every
//! anonymous write, and `linkTarget` withheld when the caller can't read the target.

use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use super::{ALICE, BOB, TestServer, request_as, rule, spawn_with, standard};

type Who = Option<(&'static str, &'static str)>;

/// A write request with the `X-Serv-Write: 1` header, signed in as `who` when given.
fn write_req(srv: &TestServer, method: Method, path: &str, who: Who) -> reqwest::RequestBuilder {
    request_as(srv, method, path, who).header("X-Serv-Write", "1")
}

async fn upload(srv: &TestServer, query: &str, who: Who) -> reqwest::Response {
    write_req(
        srv,
        Method::PUT,
        &format!("/__serv/api/fs/upload?{query}"),
        who,
    )
    .body("x")
    .send()
    .await
    .expect("PUT")
}

async fn edit(srv: &TestServer, query: &str, who: Who) -> reqwest::Response {
    write_req(
        srv,
        Method::PUT,
        &format!("/__serv/api/fs/edit?{query}"),
        who,
    )
    .body("x")
    .send()
    .await
    .expect("PUT")
}

async fn post(srv: &TestServer, op: &str, body: Value, who: Who) -> reqwest::Response {
    write_req(srv, Method::POST, &format!("/__serv/api/fs/{op}"), who)
        .json(&body)
        .send()
        .await
        .expect("POST")
}

async fn error_of(r: reqwest::Response) -> (String, String) {
    let v: Value = r.json().await.expect("error JSON");
    (
        v["error"].as_str().expect("error code").to_string(),
        v["message"].as_str().expect("message").to_string(),
    )
}

#[tokio::test]
async fn an_anonymous_write_where_upload_is_not_granted_is_a_401_with_the_challenge() {
    let srv = standard(|_| {}).await;
    let r = upload(&srv, "path=/pub/&name=n.txt", None).await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    assert!(r.headers().contains_key("www-authenticate"));
    assert_eq!(error_of(r).await.0, "unauthorized");
    assert!(!srv.path("pub/n.txt").exists());
}

#[tokio::test]
async fn an_anonymous_write_of_a_kind_held_nowhere_is_a_401() {
    let srv = standard(|_| {}).await;
    // Step 2: anonymous holds `upload` in /drop, but not `mkdir` anywhere.
    let r = post(&srv, "mkdir", json!({"path": "/", "name": "n"}), None).await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    assert!(r.headers().contains_key("www-authenticate"));
    // The UI's own calls get the 401 without the login dialog.
    let r = write_req(&srv, Method::POST, "/__serv/api/fs/mkdir", None)
        .header("X-Serv-UI", "1")
        .json(&json!({"path": "/", "name": "n"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    assert!(!r.headers().contains_key("www-authenticate"));
}

#[tokio::test]
async fn a_signed_in_caller_without_the_right_gets_a_403_naming_the_folder() {
    let srv = standard(|_| {}).await;
    let r = upload(&srv, "path=/pub/&name=n.txt", Some(BOB)).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let (code, message) = error_of(r).await;
    assert_eq!(code, "forbidden");
    assert_eq!(message, "upload is not allowed in /pub/");
    assert!(!srv.path("pub/n.txt").exists());
}

#[tokio::test]
async fn a_user_writes_in_the_folder_their_rule_names_and_alice_everywhere() {
    let srv = standard(|_| {}).await;
    let r = upload(&srv, "path=/people/bob/&name=n.txt", Some(BOB)).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(srv.path("people/bob/n.txt").exists());
    for path in ["/pub/", "/private/", "/people/bob/", "/drop/", "/"] {
        let r = upload(&srv, &format!("path={path}&name=alice.txt"), Some(ALICE)).await;
        assert_eq!(r.status(), StatusCode::OK, "{path}");
    }
}

#[tokio::test]
async fn an_anonymous_upload_needs_an_ip_or_localhost_even_with_users_defined() {
    let srv = standard(|_| {}).await;
    let r = upload(&srv, "path=/drop/&name=n.txt", None).await;
    assert_eq!(r.status(), StatusCode::OK, "127.0.0.1 host");

    let url = format!("{}/__serv/api/fs/upload?path=/drop/&name=h.txt", srv.url);
    let host = |who: Who| {
        let mut req = srv
            .client
            .put(&url)
            .header("X-Serv-Write", "1")
            .header("Host", "files.example.com")
            .body("x");
        if let Some((name, pw)) = who {
            req = req.basic_auth(name, Some(pw));
        }
        req.send()
    };
    let r = host(None).await.unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let (code, message) = error_of(r).await;
    assert_eq!(code, "write_disabled");
    assert!(message.contains("aren't signed in"), "{message}");
    assert!(!srv.path("drop/h.txt").exists());

    let r = host(Some(ALICE)).await.unwrap();
    assert_eq!(r.status(), StatusCode::OK, "signed in, hostname in Host");
    assert!(srv.path("drop/h.txt").exists());
}

#[tokio::test]
async fn an_anonymous_upload_works_on_a_listed_host_and_the_raw_doors_stay_shut() {
    let srv = standard(|c| {
        c.allowed_hosts = Some(vec!["files.example.com".into()]);
        c.webdav = true;
    })
    .await;
    let send = |method: Method, path: &str, host: &str| {
        srv.client
            .request(method, format!("{}{path}", srv.url))
            .header("Host", host)
            .body("x")
    };
    let upload_to = |path: &str, host: &str| {
        send(
            Method::PUT,
            &format!("/__serv/api/fs/upload?path={path}&name=h.txt"),
            host,
        )
    };
    let listed = "files.example.com";

    // The other guards still hold, so these go first, while the name is free.
    let r = upload_to("/drop/", listed).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN, "no X-Serv-Write");
    assert_eq!(error_of(r).await.0, "write_disabled");
    let r = upload_to("/drop/", listed)
        .header("X-Serv-Write", "1")
        .header("Origin", "http://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN, "foreign Origin");
    assert_eq!(error_of(r).await.0, "write_disabled");
    let r = upload_to("/drop/", "evil.example")
        .header("X-Serv-Write", "1")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN, "unlisted host");
    assert_eq!(error_of(r).await.0, "host_not_allowed");
    assert!(!srv.path("drop/h.txt").exists());

    let r = upload_to("/drop/", listed)
        .header("X-Serv-Write", "1")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK, "listed host");
    assert!(srv.path("drop/h.txt").exists());

    // The rules still decide where an anonymous caller may upload.
    let by_name = upload_to("/", listed)
        .header("X-Serv-Write", "1")
        .send()
        .await
        .unwrap();
    let by_ip = upload(&srv, "path=/&name=h.txt", None).await;
    assert_eq!(by_name.status(), by_ip.status());
    assert!(!by_name.status().is_success(), "{}", by_name.status());
    assert!(!srv.path("h.txt").exists());

    // The raw doors need a signed-in caller, listed name or not.
    let mkcol = Method::from_bytes(b"MKCOL").unwrap();
    for (method, path, made) in [
        (Method::PUT, "/drop/raw.txt", "drop/raw.txt"),
        (Method::PUT, "/dav/drop/dav.txt", "drop/dav.txt"),
        (mkcol, "/dav/drop/made", "drop/made"),
    ] {
        let r = send(method, path, listed)
            .header("Origin", "http://files.example.com")
            .header("Sec-Fetch-Site", "same-origin")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED, "{path}");
        assert!(!srv.path(made).exists(), "{path}");
    }
}

#[tokio::test]
async fn the_drop_box_takes_files_and_shows_nothing() {
    let srv = standard(|_| {}).await;
    // A taken name is a conflict, and `rename` picks a numbered one.
    let r = upload(&srv, "path=/drop/&name=d.txt", None).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    let r = upload(&srv, "path=/drop/&name=d.txt&onConflict=rename", None).await;
    assert_eq!(r.status(), StatusCode::OK);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["name"], "d (1).txt");
    assert!(srv.path("drop/d (1).txt").exists());
    // Nothing there can be read back.
    for path in ["/drop/d.txt", "/drop/", "/__serv/api/list?path=/drop/"] {
        let r = request_as(&srv, Method::GET, path, None)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED, "{path}");
    }
}

#[tokio::test]
async fn overwrite_needs_delete_under_a_per_user_rule() {
    let srv = standard(|_| {}).await;
    // The drop box's anonymous caller holds upload only.
    let r = upload(&srv, "path=/drop/&name=d.txt&onConflict=overwrite", None).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(std::fs::read(srv.path("drop/d.txt")).unwrap(), b"d");
    // Bob holds every operation in his own folder, so he may.
    let r = upload(
        &srv,
        "path=/people/bob/&name=b.txt&onConflict=overwrite",
        Some(BOB),
    )
    .await;
    assert_eq!(r.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_folder_with_a_rule_at_or_below_it_is_kept_even_from_alice() {
    let srv = standard(|_| {}).await;
    for folder in ["/people", "/people/bob"] {
        let r = post(
            &srv,
            "delete",
            json!({"path": folder, "recursive": true}),
            Some(ALICE),
        )
        .await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "delete {folder}");
        let r = post(
            &srv,
            "rename",
            json!({"path": folder, "newName": "other"}),
            Some(ALICE),
        )
        .await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "rename {folder}");
        let r = post(
            &srv,
            "move",
            json!({"path": folder, "dest": "/pub/"}),
            Some(ALICE),
        )
        .await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "move {folder}");
        assert!(srv.path(folder).is_dir(), "{folder} is still there");
    }
    assert!(srv.path("people/bob/b.txt").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn a_renamed_link_names_its_target_only_to_a_caller_who_can_read_it() {
    let srv = standard(|_| {}).await;
    std::os::unix::fs::symlink(
        srv.path("private/s.txt"),
        srv.path("people/bob/link-to-secret"),
    )
    .unwrap();
    std::os::unix::fs::symlink(srv.path("a.txt"), srv.path("people/bob/link-to-a")).unwrap();

    let rename = |from: &'static str, to: &'static str, who: Who| {
        let srv = &srv;
        async move {
            let r = post(
                srv,
                "rename",
                json!({"path": format!("/people/bob/{from}"), "newName": to}),
                who,
            )
            .await;
            assert_eq!(r.status(), StatusCode::OK, "{from}");
            r.json::<Value>().await.unwrap()
        }
    };

    // Bob can't read /private: the entry is the link, with no target.
    let v = rename("link-to-secret", "renamed-secret", Some(BOB)).await;
    assert_eq!(v["name"], "renamed-secret");
    assert!(v.get("linkTarget").is_none_or(Value::is_null), "{v}");
    // He can read /a.txt, so that target is still named.
    let v = rename("link-to-a", "renamed-a", Some(BOB)).await;
    assert_eq!(v["linkTarget"], "/a.txt", "{v}");
    // Alice can read both.
    let v = rename("renamed-secret", "again", Some(ALICE)).await;
    assert_eq!(v["linkTarget"], "/private/s.txt", "{v}");
}

#[tokio::test]
async fn with_no_write_grant_anywhere_writes_are_off() {
    let srv = spawn_with(
        &["pub"],
        vec![rule("/", &[("anyone", "read"), ("alice", "read")])],
        |_| {},
    )
    .await;
    for who in [None, Some(ALICE)] {
        let r = upload(&srv, "path=/pub/&name=n.txt", who).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{who:?}");
        assert_eq!(error_of(r).await.0, "write_disabled", "{who:?}");
    }
}

// ---- raw `PUT` on a file's own path (`curl -T`) ----

/// `PUT path` with a body and no `X-Serv-Write` header, signed in as `who` when given.
async fn raw_put(srv: &TestServer, path: &str, who: Who) -> reqwest::Response {
    request_as(srv, Method::PUT, path, who)
        .body("x")
        .send()
        .await
        .expect("PUT")
}

#[tokio::test]
async fn raw_put_follows_the_folder_rules() {
    let srv = standard(|_| {}).await;
    let r = raw_put(&srv, "/people/bob/n.txt", Some(BOB)).await;
    assert_eq!(r.status(), StatusCode::CREATED);
    assert!(srv.path("people/bob/n.txt").exists());

    let r = raw_put(&srv, "/pub/n.txt", Some(BOB)).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let (code, message) = error_of(r).await;
    assert_eq!(code, "forbidden");
    assert_eq!(message, "upload is not allowed in /pub/");
    assert!(!srv.path("pub/n.txt").exists());

    // The API door says the same thing for the same request.
    let api = upload(&srv, "path=/pub/&name=n.txt", Some(BOB)).await;
    assert_eq!(api.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_of(api).await.1, message);

    for path in ["/n.txt", "/pub/n.txt", "/private/n.txt", "/drop/n.txt"] {
        let r = raw_put(&srv, path, Some(ALICE)).await;
        assert_eq!(r.status(), StatusCode::CREATED, "{path}");
    }
}

/// The door is on once any rule grants `upload`, so a user who holds it nowhere gets the 403 of
/// the operation and not the 405 of a path with no door. With no rule granting it, there is no
/// door at all.
#[tokio::test]
async fn raw_put_door_follows_whether_a_rule_grants_upload() {
    let srv = spawn_with(
        &[],
        vec![rule(
            "/",
            &[("anyone", "read"), ("alice", "all"), ("bob", "read")],
        )],
        |_| {},
    )
    .await;
    let r = raw_put(&srv, "/n.txt", Some(BOB)).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_of(r).await.0, "forbidden");
    assert!(!srv.path("n.txt").exists());

    let srv = spawn_with(
        &[],
        vec![rule("/", &[("anyone", "read"), ("alice", "mkdir")])],
        |_| {},
    )
    .await;
    let r = raw_put(&srv, "/n.txt", Some(ALICE)).await;
    assert_eq!(r.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(r.headers()["allow"], "GET, HEAD");
    assert!(!srv.path("n.txt").exists());
}

#[tokio::test]
async fn raw_put_is_never_for_a_visitor_who_is_not_signed_in() {
    let srv = standard(|_| {}).await;
    // `anyone = upload` in /drop: the drop box.
    let r = raw_put(&srv, "/drop/n.txt", None).await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    assert!(r.headers().contains_key("www-authenticate"));
    assert_eq!(error_of(r).await.0, "unauthorized");
    assert!(!srv.path("drop/n.txt").exists());

    // The API door still serves the drop box.
    let r = upload(&srv, "path=/drop/&name=n.txt", None).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(srv.path("drop/n.txt").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn raw_put_through_a_link_into_a_closed_folder_is_refused() {
    let srv = standard(|_| {}).await;
    std::os::unix::fs::symlink(srv.path("private"), srv.path("people/bob/in")).unwrap();
    let r = raw_put(&srv, "/people/bob/in/n.txt", Some(BOB)).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert!(!srv.path("private/n.txt").exists());
}

// ---- `PUT /__serv/api/fs/edit` ----

/// A per-user `edit` grant works for that user, in that folder, and for nobody else.
#[tokio::test]
async fn a_per_user_edit_grant_works_for_that_user_only() {
    let srv = spawn_with(
        &["notes"],
        vec![
            rule("/", &[("anyone", "read"), ("alice", "all")]),
            rule("/notes", &[("anyone", "read"), ("bob", "edit")]),
        ],
        |_| {},
    )
    .await;
    // Bob holds `edit` and nothing else in /notes: he creates, then replaces.
    let r = edit(&srv, "path=/notes&name=n.txt", Some(BOB)).await;
    assert_eq!(r.status(), StatusCode::OK);
    let r = edit(
        &srv,
        "path=/notes&name=n.txt&onConflict=overwrite",
        Some(BOB),
    )
    .await;
    assert_eq!(r.status(), StatusCode::OK);
    // Only in /notes.
    let r = edit(&srv, "path=/&name=n.txt", Some(BOB)).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let (code, message) = error_of(r).await;
    assert_eq!(code, "forbidden");
    assert_eq!(message, "edit is not allowed in /");
    assert!(!srv.path("n.txt").exists());
    // Not for a caller who isn't signed in, who could sign in.
    let r = edit(&srv, "path=/notes&name=anon.txt", None).await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    assert!(!srv.path("notes/anon.txt").exists());
    // Alice holds everything.
    let r = edit(&srv, "path=/&name=a.txt", Some(ALICE)).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(std::fs::read(srv.path("a.txt")).unwrap(), b"x");
}

/// The raw door stays an upload: `edit` alone doesn't open it.
#[tokio::test]
async fn edit_alone_does_not_open_the_raw_put_door() {
    let srv = spawn_with(
        &[],
        vec![rule("/", &[("anyone", "read"), ("alice", "edit")])],
        |_| {},
    )
    .await;
    let r = raw_put(&srv, "/n.txt", Some(ALICE)).await;
    assert_eq!(r.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert!(!srv.path("n.txt").exists());
    let r = edit(&srv, "path=/&name=n.txt", Some(ALICE)).await;
    assert_eq!(r.status(), StatusCode::OK);
}

#[cfg(unix)]
#[tokio::test]
async fn an_edit_through_a_link_into_a_folder_without_edit_is_refused() {
    let srv = standard(|_| {}).await;
    std::os::unix::fs::symlink(srv.path("private"), srv.path("people/bob/in")).unwrap();
    let r = edit(&srv, "path=/people/bob/in&name=n.txt", Some(BOB)).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert!(!srv.path("private/n.txt").exists());
    // The same name in Bob's own folder works.
    let r = edit(&srv, "path=/people/bob&name=n.txt", Some(BOB)).await;
    assert_eq!(r.status(), StatusCode::OK);
}

#[tokio::test]
async fn move_between_rules_uses_source_and_destination_permissions() {
    let srv = spawn_with(
        &["from/folder", "from/sub", "to"],
        vec![
            rule(
                "/from",
                &[("alice", "read"), ("alice", "delete"), ("bob", "rename")],
            ),
            rule("/to", &[("alice", "upload"), ("bob", "read")]),
        ],
        |_| {},
    )
    .await;
    srv.write("from/file.txt", b"file");
    srv.write("from/folder/child.txt", b"child");
    srv.write("from/local.txt", b"local");

    let r = post(
        &srv,
        "move",
        json!({"path": "/from/file.txt", "dest": "/to"}),
        Some(BOB),
    )
    .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        error_of(r).await,
        ("forbidden".into(), "read is not allowed in /from/".into())
    );
    assert!(srv.path("from/file.txt").exists());
    assert!(!srv.path("to/file.txt").exists());

    let r = post(
        &srv,
        "move",
        json!({"path": "/from/file.txt", "dest": "/to"}),
        Some(ALICE),
    )
    .await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(!srv.path("from/file.txt").exists());
    assert_eq!(std::fs::read(srv.path("to/file.txt")).unwrap(), b"file");

    let r = post(
        &srv,
        "move",
        json!({"path": "/from/folder", "dest": "/to"}),
        Some(ALICE),
    )
    .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        error_of(r).await,
        ("forbidden".into(), "mkdir is not allowed in /to/".into())
    );
    assert!(srv.path("from/folder/child.txt").exists());
    assert!(!srv.path("to/folder").exists());

    let r = post(
        &srv,
        "move",
        json!({"path": "/from/local.txt", "dest": "/from/sub"}),
        Some(BOB),
    )
    .await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(!srv.path("from/local.txt").exists());
    assert_eq!(
        std::fs::read(srv.path("from/sub/local.txt")).unwrap(),
        b"local"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn move_between_rules_uses_the_real_destination_rule() {
    let srv = spawn_with(
        &["to"],
        vec![
            rule(
                "/",
                &[
                    ("alice", "rename"),
                    ("alice", "read"),
                    ("alice", "delete"),
                    ("alice", "upload"),
                ],
            ),
            rule("/to", &[("alice", "upload")]),
        ],
        |_| {},
    )
    .await;
    std::os::unix::fs::symlink("to", srv.path("alias")).unwrap();
    srv.write("file.txt", b"file");

    let r = post(
        &srv,
        "move",
        json!({"path": "/file.txt", "dest": "/alias/"}),
        Some(ALICE),
    )
    .await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(!srv.path("file.txt").exists());
    assert_eq!(std::fs::read(srv.path("to/file.txt")).unwrap(), b"file");
}

#[tokio::test]
async fn move_between_rules_still_requires_read_and_write_grants() {
    let srv = spawn_with(
        &["from", "to"],
        vec![
            rule("/from", &[("alice", "delete"), ("bob", "read")]),
            rule("/to", &[("alice", "upload")]),
        ],
        |_| {},
    )
    .await;
    srv.write("from/file.txt", b"file");

    for (who, message) in [
        (ALICE, "read is not allowed in /from/"),
        (
            BOB,
            "rename is not allowed; start serv with --allow-rename or --write",
        ),
    ] {
        let r = post(
            &srv,
            "move",
            json!({"path": "/from/file.txt", "dest": "/to"}),
            Some(who),
        )
        .await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
        assert_eq!(error_of(r).await, ("forbidden".into(), message.into()));
        assert!(srv.path("from/file.txt").is_file());
        assert!(!srv.path("to/file.txt").exists());
    }
}

#[cfg(unix)]
#[tokio::test]
async fn writes_refuse_missing_and_existing_folders_behind_a_restricted_link() {
    let srv = spawn_with(
        &["open", "closed/present"],
        vec![
            rule("/", &[("alice", "all")]),
            rule("/open", &[("bob", "all")]),
            rule("/closed", &[("alice", "all")]),
        ],
        |_| {},
    )
    .await;
    std::os::unix::fs::symlink(srv.path("closed"), srv.path("open/alias")).unwrap();
    srv.write("closed/present/file.txt", b"closed");
    srv.write("open/file.txt", b"open");

    for folder in ["present", "missing"] {
        let path = format!("/open/alias/{folder}");
        for (op, body, permission) in [
            ("mkdir", json!({"path": path, "name": "new"}), "mkdir"),
            (
                "rename",
                json!({"path": format!("{path}/file.txt"), "newName": "new"}),
                "rename",
            ),
            (
                "move",
                json!({"path": "/open/file.txt", "dest": path}),
                "upload",
            ),
        ] {
            let r = post(&srv, op, body, Some(BOB)).await;
            assert_eq!(r.status(), StatusCode::FORBIDDEN, "{op} {path}");
            assert_eq!(
                error_of(r).await,
                (
                    "forbidden".into(),
                    format!("{permission} is not allowed in {path}/")
                )
            );
        }

        let r = write_req(
            &srv,
            Method::DELETE,
            &format!("/__serv/api/fs/upload?path={path}&name=file.txt"),
            Some(BOB),
        )
        .send()
        .await
        .unwrap();
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "partial {path}");
        assert_eq!(
            error_of(r).await,
            (
                "forbidden".into(),
                format!("upload is not allowed in {path}/")
            )
        );
    }

    let r = post(
        &srv,
        "mkdir",
        json!({"path": "/open/missing", "name": "new"}),
        Some(BOB),
    )
    .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn upload_and_edit_conflict_details_require_read() {
    let srv = spawn_with(
        &["drop/folder"],
        vec![rule(
            "/drop",
            &[("alice", "all"), ("bob", "upload"), ("bob", "edit")],
        )],
        |_| {},
    )
    .await;
    srv.write("drop/file.txt", b"text");
    srv.write("drop/binary", &[0xff]);
    srv.write("drop/large.txt", &vec![b'x'; 1024 * 1024 + 1]);

    for (who, readable) in [(BOB, false), (ALICE, true)] {
        let conditional = write_req(
            &srv,
            Method::PUT,
            "/__serv/api/fs/upload?path=/drop&name=file.txt&onConflict=rename",
            Some(who),
        )
        .header("If-Match", "\"stale\"")
        .body("x")
        .send()
        .await
        .unwrap();
        let no_read = "the target can't be written";
        for (response, detailed_status, detailed_message) in [
            (
                upload(&srv, "path=/drop&name=file.txt", Some(who)).await,
                StatusCode::CONFLICT,
                "the file already exists",
            ),
            (
                upload(&srv, "path=/drop&name=folder", Some(who)).await,
                StatusCode::CONFLICT,
                "a folder has that name",
            ),
            (
                edit(
                    &srv,
                    "path=/drop&name=binary&onConflict=overwrite",
                    Some(who),
                )
                .await,
                StatusCode::CONFLICT,
                "the file isn't UTF-8 text",
            ),
            (
                edit(
                    &srv,
                    "path=/drop&name=large.txt&onConflict=overwrite",
                    Some(who),
                )
                .await,
                StatusCode::CONFLICT,
                "the file is over 1 MiB, too big to edit",
            ),
            (
                conditional,
                StatusCode::PRECONDITION_FAILED,
                "the file changed, or the precondition doesn't hold",
            ),
        ] {
            let (status, message) = if readable {
                (detailed_status, detailed_message)
            } else {
                (StatusCode::CONFLICT, no_read)
            };
            assert_eq!(response.status(), status, "{detailed_message}");
            assert_eq!(
                response.json::<Value>().await.unwrap(),
                json!({"error": "conflict", "message": message})
            );
        }
    }
}

// ---- `POST /__serv/api/fs/copy` ----

/// Every path under the root and what is in it. A link is its target.
fn contents(root: &std::path::Path) -> std::collections::BTreeMap<std::path::PathBuf, Vec<u8>> {
    let mut out = std::collections::BTreeMap::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for item in std::fs::read_dir(folder).expect("read folder") {
            let path = item.expect("entry").path();
            let meta = std::fs::symlink_metadata(&path).expect("stat");
            let bytes = if meta.is_symlink() {
                let target = std::fs::read_link(&path).expect("read link");
                target.to_string_lossy().into_owned().into_bytes()
            } else if meta.is_dir() {
                folders.push(path.clone());
                Vec::new()
            } else {
                std::fs::read(&path).expect("read file")
            };
            out.insert(path, bytes);
        }
    }
    out
}

/// A copy that is refused with `status` and changes nothing. Returns the message.
async fn copy_refused(srv: &TestServer, body: Value, who: Who, status: StatusCode) -> String {
    let before = contents(srv.root_path());
    let r = post(srv, "copy", body.clone(), who).await;
    assert_eq!(r.status(), status, "{body} as {who:?}");
    assert_eq!(contents(srv.root_path()), before, "{body} as {who:?}");
    error_of(r).await.1
}

#[tokio::test]
async fn copy_needs_read_on_the_source_as_asked() {
    let srv = standard(|_| {}).await;
    srv.write("private/deep/x.txt", b"x");
    for path in [
        "/private/s.txt",
        "/private/deep",
        "/private",
        "/drop/d.txt",
        // Missing names there are refused too, not reported missing.
        "/private/nope",
        "/private/nope/deeper",
    ] {
        let body = json!({"path": path, "dest": "/people/bob/"});
        let message = copy_refused(&srv, body, Some(BOB), StatusCode::FORBIDDEN).await;
        assert_eq!(message, format!("read is not allowed at {path}"));
        // A caller who could sign in gets the 401.
        let body = json!({"path": path, "dest": "/drop/"});
        copy_refused(&srv, body, None, StatusCode::UNAUTHORIZED).await;
    }
    // Alice may, and so may bob where he can read.
    let body = json!({"path": "/private/s.txt", "dest": "/pub/"});
    let r = post(&srv, "copy", body, Some(ALICE)).await;
    assert_eq!(r.status(), StatusCode::OK);
    let body = json!({"path": "/pub/p.txt", "dest": "/people/bob/"});
    let r = post(&srv, "copy", body, Some(BOB)).await;
    assert_eq!(r.status(), StatusCode::OK);
}

#[cfg(unix)]
#[tokio::test]
async fn copy_checks_the_source_at_its_real_location() {
    let srv = standard(|_| {}).await;
    srv.write("private/deep/x.txt", b"x");
    std::os::unix::fs::symlink(srv.path("private"), srv.path("people/bob/in")).unwrap();
    for path in [
        "/people/bob/in",
        "/people/bob/in/s.txt",
        "/people/bob/in/deep",
        "/people/bob/in/deep/x.txt",
        "/people/bob/in/nope",
    ] {
        let body = json!({"path": path, "dest": "/people/bob/", "newName": "got"});
        let message = copy_refused(&srv, body, Some(BOB), StatusCode::FORBIDDEN).await;
        assert_eq!(message, format!("read is not allowed at {path}"));
    }
}

#[tokio::test]
async fn copy_leaves_out_what_the_caller_cant_read_without_naming_it() {
    let srv = spawn_with(
        &["pub/open", "pub/vault", "closed", "mine"],
        vec![
            rule("/", &[("anyone", "read"), ("alice", "all")]),
            rule("/pub/vault", &[("alice", "all")]),
            rule("/closed", &[("alice", "all")]),
            rule("/mine", &[("bob", "all")]),
        ],
        |_| {},
    )
    .await;
    srv.write("pub/a.txt", b"a");
    srv.write("pub/open/b.txt", b"b");
    srv.write("pub/vault/v.txt", b"v");
    srv.write("closed/c.txt", b"c");
    // Links into a folder bob can't read are left out like the folder, not reported.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("../closed/c.txt", srv.path("pub/to_closed_file")).unwrap();
        std::os::unix::fs::symlink("../closed", srv.path("pub/to_closed")).unwrap();
    }
    let body = json!({"path": "/pub", "dest": "/mine/"});
    let r = post(&srv, "copy", body, Some(BOB)).await;
    assert_eq!(r.status(), StatusCode::OK);
    let text = r.text().await.unwrap();
    assert!(!text.contains("vault"), "{text}");
    assert!(!text.contains("closed"), "{text}");
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["copied"], json!({"files": 2, "folders": 2}));
    assert_eq!(v["failed"], json!([]));
    assert_eq!(v["stopped"], false);
    let made: Vec<_> = contents(&srv.path("mine/pub"))
        .into_keys()
        .map(|p| p.strip_prefix(srv.path("mine/pub")).unwrap().to_owned())
        .collect();
    let want = ["a.txt", "open", "open/b.txt"].map(std::path::PathBuf::from);
    assert_eq!(made, want);
}

#[tokio::test]
async fn copy_needs_upload_or_mkdir_in_the_destination() {
    let srv = standard(|_| {}).await;
    srv.write("people/bob/dir/f.txt", b"f");
    for dest in ["/pub/", "/pub", "/private/", "/"] {
        let folder = match dest.trim_matches('/') {
            "" => "/".to_owned(),
            name => format!("/{name}/"),
        };
        for (path, op) in [
            ("/people/bob/b.txt", "upload"),
            ("/people/bob/dir", "mkdir"),
        ] {
            let body = json!({
                "path": path, "dest": dest, "newName": "new", "onConflict": "rename",
            });
            let message = copy_refused(&srv, body, Some(BOB), StatusCode::FORBIDDEN).await;
            assert_eq!(message, format!("{op} is not allowed in {folder}"));
        }
    }
    // The drop box holds `upload` alone: a file goes in, a folder doesn't.
    let body = json!({"path": "/pub", "dest": "/drop/"});
    copy_refused(&srv, body, None, StatusCode::UNAUTHORIZED).await;
    let body = json!({"path": "/a.txt", "dest": "/drop/"});
    let r = post(&srv, "copy", body, None).await;
    assert_eq!(r.status(), StatusCode::OK);
}

#[cfg(unix)]
#[tokio::test]
async fn copy_checks_the_destination_at_its_real_location() {
    let srv = standard(|_| {}).await;
    srv.write("people/bob/dir/f.txt", b"f");
    std::os::unix::fs::symlink(srv.path("pub"), srv.path("people/bob/out")).unwrap();
    for (path, op) in [
        ("/people/bob/b.txt", "upload"),
        ("/people/bob/dir", "mkdir"),
    ] {
        for dest in ["/people/bob/out", "/people/bob/out/"] {
            let body = json!({"path": path, "dest": dest});
            let message = copy_refused(&srv, body, Some(BOB), StatusCode::FORBIDDEN).await;
            // The folder is named as asked, never where the link leads.
            assert_eq!(message, format!("{op} is not allowed in /people/bob/out/"));
        }
    }
}

/// A link into a closed folder must not tell what is behind it: a file there, a folder and a
/// missing name are all the same refusal.
#[cfg(unix)]
#[tokio::test]
async fn copy_to_a_destination_behind_a_closed_link_doesnt_tell_what_is_there() {
    let srv = standard(|_| {}).await;
    srv.mkdir("private/folder");
    srv.write("people/bob/dir/f.txt", b"f");
    std::os::unix::fs::symlink(srv.path("private"), srv.path("people/bob/in")).unwrap();
    for (path, op) in [
        ("/people/bob/b.txt", "upload"),
        ("/people/bob/dir", "mkdir"),
    ] {
        for name in ["s.txt", "folder", "nope"] {
            let dest = format!("/people/bob/in/{name}");
            let body = json!({"path": path, "dest": dest});
            let message = copy_refused(&srv, body, Some(BOB), StatusCode::FORBIDDEN).await;
            assert_eq!(message, format!("{op} is not allowed in {dest}/"), "{name}");
        }
    }
}

#[tokio::test]
async fn copy_with_mkdir_and_no_upload_makes_the_folders_and_fails_the_files() {
    let srv = spawn_with(
        &["from/sub", "box"],
        vec![
            rule("/", &[("anyone", "read")]),
            rule("/box", &[("anyone", "read"), ("bob", "mkdir")]),
        ],
        |_| {},
    )
    .await;
    srv.write("from/a.txt", b"a");
    srv.write("from/sub/b.txt", b"b");
    let body = json!({"path": "/from/a.txt", "dest": "/box/"});
    let message = copy_refused(&srv, body, Some(BOB), StatusCode::FORBIDDEN).await;
    assert_eq!(message, "upload is not allowed in /box/");

    let body = json!({"path": "/from", "dest": "/box/"});
    let r = post(&srv, "copy", body, Some(BOB)).await;
    assert_eq!(r.status(), StatusCode::MULTI_STATUS);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["copied"], json!({"files": 0, "folders": 2}));
    let mut failed: Vec<(&str, &str)> = v["failed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            assert_eq!(f["status"], 403, "{f}");
            (f["path"].as_str().unwrap(), f["message"].as_str().unwrap())
        })
        .collect();
    failed.sort_unstable();
    assert_eq!(
        failed,
        [
            ("/box/from/a.txt", "upload is not allowed in /box/from/"),
            (
                "/box/from/sub/b.txt",
                "upload is not allowed in /box/from/sub/"
            ),
        ]
    );
    assert!(srv.path("box/from/sub").is_dir());
    assert!(!srv.path("box/from/a.txt").exists());
    assert!(!srv.path("box/from/sub/b.txt").exists());
}

#[tokio::test]
async fn copy_says_a_name_is_taken_the_same_with_and_without_read() {
    let srv = standard(|_| {}).await;
    let body = json!({"path": "/a.txt", "dest": "/drop/", "newName": "d.txt"});
    // Anonymous can't read the drop box, alice can.
    let blind = copy_refused(&srv, body.clone(), None, StatusCode::CONFLICT).await;
    let sighted = copy_refused(&srv, body, Some(ALICE), StatusCode::CONFLICT).await;
    assert_eq!(blind, "the name is taken in the destination");
    assert_eq!(sighted, blind);
}
