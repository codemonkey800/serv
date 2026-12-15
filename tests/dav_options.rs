//! `OPTIONS` and every 405 under `/dav/`, per caller and path: `Allow` lists only the verbs the
//! caller may use there, and `DAV: 1, 2` goes only to callers who can write there. The answer
//! comes from the rules alone, so a missing path answers like an existing one.

mod common;

use reqwest::{Method, StatusCode, header};
use serv::access::FileRule;
use serv::prefix::PathPrefix;

use common::{TestServer, spawn};

const READ: &str = "OPTIONS, GET, HEAD, PROPFIND";
const FULL: &str =
    "OPTIONS, GET, HEAD, PROPFIND, PUT, MKCOL, DELETE, MOVE, COPY, LOCK, UNLOCK, PROPPATCH";

fn method(name: &str) -> Method {
    Method::from_bytes(name.as_bytes()).unwrap()
}

/// Everyone reads; alice holds everything; each other user holds one operation in one folder.
async fn rules_server(f: impl FnOnce(&mut serv::config::Config)) -> TestServer {
    spawn(|c| {
        for d in ["drop", "mk", "del", "ren", "ed"] {
            std::fs::create_dir_all(c.root.join(d)).unwrap();
        }
        c.webdav = true;
        c.auth = ["alice", "bob", "carol", "dave", "erin", "frank", "reader"]
            .iter()
            .map(|u| format!("{u}:pw-{u}"))
            .collect();
        c.file_access = vec![
            FileRule::new("/", &[("anyone", "read"), ("alice", "all")]),
            FileRule::new("/drop", &[("anyone", "read"), ("bob", "upload")]),
            FileRule::new("/mk", &[("anyone", "read"), ("carol", "mkdir")]),
            FileRule::new("/del", &[("anyone", "read"), ("dave", "delete")]),
            FileRule::new("/ren", &[("anyone", "read"), ("erin", "rename")]),
            FileRule::new("/ed", &[("anyone", "read"), ("frank", "edit")]),
        ];
        f(c);
    })
    .await
}

async fn ask(srv: &TestServer, user: &str, verb: &str, path: &str) -> reqwest::Response {
    srv.client
        .request(method(verb), srv.at(path))
        .basic_auth(user, Some(format!("pw-{user}")))
        .send()
        .await
        .expect(verb)
}

/// `(DAV, Allow)` of an `OPTIONS` answer.
async fn options(srv: &TestServer, user: &str, path: &str) -> (String, String) {
    let res = ask(srv, user, "OPTIONS", path).await;
    assert_eq!(res.status(), StatusCode::OK, "{user} {path}");
    assert_eq!(res.headers()["ms-author-via"], "DAV", "{user} {path}");
    assert_eq!(res.headers()[header::CONTENT_LENGTH], "0", "{user} {path}");
    let text = |name: &str| res.headers()[name].to_str().unwrap().to_owned();
    (text("dav"), text("allow"))
}

#[tokio::test]
async fn a_read_only_caller_gets_class_one_and_the_read_verbs() {
    let srv = rules_server(|_| {}).await;
    for path in [
        "/dav",
        "/dav/",
        "/dav/drop/",
        "/dav/a/b.txt",
        "/dav/missing",
    ] {
        let (dav, allow) = options(&srv, "reader", path).await;
        assert_eq!((dav.as_str(), allow.as_str()), ("1", READ), "{path}");
    }
}

#[tokio::test]
async fn a_full_writer_gets_class_two_and_every_verb() {
    let srv = rules_server(|_| {}).await;
    for path in ["/dav", "/dav/", "/dav/a.txt", "/dav/drop/", "/dav/mk"] {
        let (dav, allow) = options(&srv, "alice", path).await;
        assert_eq!((dav.as_str(), allow.as_str()), ("1, 2", FULL), "{path}");
    }
}

#[tokio::test]
async fn upload_in_one_folder_gives_put_and_lock_there_and_class_one_at_the_root() {
    let srv = rules_server(|_| {}).await;
    let here = format!("{READ}, PUT, COPY, LOCK, UNLOCK, PROPPATCH");
    for path in [
        "/dav/drop",
        "/dav/drop/",
        "/dav/drop/new.txt",
        "/dav/drop/a/b",
    ] {
        let (dav, allow) = options(&srv, "bob", path).await;
        assert_eq!(
            (dav.as_str(), allow.as_str()),
            ("1, 2", here.as_str()),
            "{path}"
        );
    }
    // Nothing is writable at the mount root or beside the folder: the mount is class 1 there,
    // though COPY (upload anywhere) is listed.
    let elsewhere = format!("{READ}, COPY");
    for path in ["/dav", "/dav/", "/dav/mk/", "/dav/other.txt"] {
        let (dav, allow) = options(&srv, "bob", path).await;
        assert_eq!(
            (dav.as_str(), allow.as_str()),
            ("1", elsewhere.as_str()),
            "{path}"
        );
    }
}

#[tokio::test]
async fn each_single_operation_caller_gets_exactly_that_verb() {
    let srv = rules_server(|_| {}).await;
    let tail = "LOCK, UNLOCK, PROPPATCH";
    for (user, folder, verbs) in [
        ("carol", "mk", "MKCOL, COPY"),
        ("dave", "del", "DELETE"),
        ("erin", "ren", "MOVE"),
        ("frank", "ed", "PUT"),
    ] {
        let want = format!("{READ}, {verbs}, {tail}");
        for path in [format!("/dav/{folder}/"), format!("/dav/{folder}/f.txt")] {
            let (dav, allow) = options(&srv, user, &path).await;
            assert_eq!(
                (dav.as_str(), allow.as_str()),
                ("1, 2", want.as_str()),
                "{user} {path}"
            );
        }
        // At the root they hold nothing: class 1.
        let (dav, allow) = options(&srv, user, "/dav/").await;
        assert_eq!(dav, "1", "{user}");
        assert!(!allow.contains("LOCK"), "{user}: {allow}");
    }
}

#[tokio::test]
async fn the_answer_never_touches_the_disk() {
    let srv = rules_server(|_| {}).await;
    srv.write("drop/real.txt", b"x");
    let real = options(&srv, "bob", "/dav/drop/real.txt").await;
    let missing = options(&srv, "bob", "/dav/drop/no/such/file").await;
    assert_eq!(real, missing);
    // Not even an unreadable or odd path changes it: `..` and probe names answer too.
    for path in ["/dav/drop/%2e%2e/x", "/dav/drop/.DS_Store", "/dav/drop/%ff"] {
        let res = ask(&srv, "bob", "OPTIONS", path).await;
        assert_eq!(res.status(), StatusCode::OK, "{path}");
    }
}

#[tokio::test]
async fn write_mode_off_changes_nothing() {
    // A user and a rule that grants nobody a write operation: signed in or not, class 1.
    let srv = spawn(|c| {
        c.webdav = true;
        c.auth = vec!["alice:pw-alice".into()];
    })
    .await;
    let (dav, allow) = options(&srv, "alice", "/dav/a.txt").await;
    assert_eq!((dav.as_str(), allow.as_str()), ("1", READ));
}

#[tokio::test]
async fn anonymous_with_no_users_and_write_stays_class_one() {
    let srv = spawn(|c| {
        c.webdav = true;
        c.write = true;
    })
    .await;
    for path in ["/dav/", "/dav/a.txt", "/dav/new/"] {
        let res = srv
            .client
            .request(Method::OPTIONS, srv.at(path))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK, "{path}");
        assert_eq!(res.headers()["dav"], "1", "{path}");
        assert_eq!(res.headers()[header::ALLOW], READ, "{path}");
    }
}

#[tokio::test]
async fn a_405_carries_the_callers_allow() {
    let srv = rules_server(|_| {}).await;
    for (user, path, allow) in [
        ("alice", "/dav/a.txt", FULL.to_owned()),
        (
            "bob",
            "/dav/drop/a.txt",
            format!("{READ}, PUT, COPY, LOCK, UNLOCK, PROPPATCH"),
        ),
        ("bob", "/dav/", format!("{READ}, COPY")),
        ("reader", "/dav/a.txt", READ.to_owned()),
    ] {
        for verb in ["POST", "PATCH"] {
            let res = ask(&srv, user, verb, path).await;
            assert_eq!(
                res.status(),
                StatusCode::METHOD_NOT_ALLOWED,
                "{user} {verb} {path}"
            );
            assert_eq!(
                res.headers()[header::ALLOW],
                allow.as_str(),
                "{user} {verb} {path}"
            );
        }
    }
}

#[tokio::test]
async fn a_verbs_own_405_carries_the_callers_allow() {
    let srv = rules_server(|_| {}).await;
    // MKCOL on a name that exists: the verb's own 405.
    let res = ask(&srv, "alice", "MKCOL", "/dav/drop").await;
    assert_eq!(res.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(res.headers()[header::ALLOW], FULL);
    // The closed door keeps the read-only list.
    let res = ask(&srv, "reader", "MKCOL", "/dav/drop").await;
    assert_eq!(res.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(res.headers()[header::ALLOW], READ);
    let res = ask(&srv, "reader", "PUT", "/dav/x").await;
    assert_eq!(res.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(res.headers()[header::ALLOW], READ);
}

#[tokio::test]
async fn it_works_under_a_path_prefix() {
    let srv = rules_server(|c| c.path_prefix = PathPrefix::parse("/files").unwrap()).await;
    let (dav, allow) = options(&srv, "alice", "/files/dav/x").await;
    assert_eq!((dav.as_str(), allow.as_str()), ("1, 2", FULL));
    let (dav, allow) = options(&srv, "reader", "/files/dav/").await;
    assert_eq!((dav.as_str(), allow.as_str()), ("1", READ));
    let (dav, _) = options(&srv, "bob", "/files/dav/drop/").await;
    assert_eq!(dav, "1, 2");
}

#[tokio::test]
async fn move_is_listed_with_local_delete_and_upload_elsewhere() {
    let srv = rules_server(|c| {
        c.file_access.retain(|r| r.path != "/del");
        c.file_access.push(FileRule::new(
            "/del",
            &[("anyone", "read"), ("bob", "delete"), ("dave", "delete")],
        ));
    })
    .await;
    for (user, listed) in [("bob", true), ("dave", false)] {
        let (_, allow) = options(&srv, user, "/dav/del/file.txt").await;
        assert_eq!(
            allow.split(", ").any(|verb| verb == "MOVE"),
            listed,
            "{user}: {allow}"
        );
    }
}
