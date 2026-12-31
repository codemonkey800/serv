//! `PROPPATCH` under `/dav/`: the minimal answer. Every property the body names comes back in a
//! `403 Forbidden` propstat of a well-formed 207, and nothing is stored or changed on disk.

mod common;

use std::time::{Duration, SystemTime};

use reqwest::{Method, StatusCode, header};
use serv::access::FileRule;

use common::{TestServer, spawn};

const READ_ONLY_ALLOW: &str = "OPTIONS, GET, HEAD, PROPFIND";

/// What Windows' Mini-Redirector sends after a `PUT`.
const WIN32: &str = r#"<?xml version="1.0" encoding="utf-8" ?>
<D:propertyupdate xmlns:D="DAV:" xmlns:Z="urn:schemas-microsoft-com:">
  <D:set><D:prop>
    <Z:Win32CreationTime>Thu, 01 Jan 2026 00:00:00 GMT</Z:Win32CreationTime>
    <Z:Win32LastAccessTime>Thu, 01 Jan 2026 00:00:00 GMT</Z:Win32LastAccessTime>
    <Z:Win32LastModifiedTime>Thu, 01 Jan 2026 00:00:00 GMT</Z:Win32LastModifiedTime>
    <Z:Win32FileAttributes>00000020</Z:Win32FileAttributes>
  </D:prop></D:set>
</D:propertyupdate>"#;

const LIVE: &str = r#"<?xml version="1.0"?>
<D:propertyupdate xmlns:D="DAV:">
  <D:set><D:prop><D:getlastmodified>Thu, 01 Jan 2026 00:00:00 GMT</D:getlastmodified></D:prop></D:set>
  <D:remove><D:prop><D:displayname/></D:prop></D:remove>
</D:propertyupdate>"#;

const LOCKINFO: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<D:lockinfo xmlns:D="DAV:">
  <D:lockscope><D:exclusive/></D:lockscope>
  <D:locktype><D:write/></D:locktype>
</D:lockinfo>"#;

fn method(name: &str) -> Method {
    Method::from_bytes(name.as_bytes()).unwrap()
}

async fn send(
    srv: &TestServer,
    user: &str,
    verb: &str,
    path: &str,
    body: &str,
    headers: &[(&str, &str)],
) -> reqwest::Response {
    let mut req = srv
        .client
        .request(method(verb), srv.at(path))
        .basic_auth(user, Some(format!("pw-{user}")))
        .body(body.to_owned());
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    req.send().await.expect(verb)
}

async fn patch(srv: &TestServer, path: &str, body: &str) -> reqwest::Response {
    send(srv, "alice", "PROPPATCH", path, body, &[]).await
}

/// A `--webdav --write` server where alice holds every operation.
async fn writable() -> TestServer {
    spawn(|c| {
        c.webdav = true;
        c.write = true;
        c.auth = vec!["alice:pw-alice".into()];
    })
    .await
}

/// Anyone reads, alice holds everything, bob may only `upload` in `/drop`.
async fn with_rules() -> TestServer {
    spawn(|c| {
        std::fs::create_dir_all(c.root.join("drop")).unwrap();
        c.webdav = true;
        c.auth = vec!["alice:pw-alice".into(), "bob:pw-bob".into()];
        c.file_access = vec![
            FileRule::new("/", &[("anyone", "read"), ("alice", "all")]),
            FileRule::new("/drop", &[("anyone", "read"), ("bob", "upload")]),
        ];
    })
    .await
}

/// The `(property local name, status line)` pairs of a 207, plus its hrefs.
async fn refused(res: reqwest::Response) -> (Vec<String>, Vec<String>) {
    assert_eq!(res.status(), StatusCode::MULTI_STATUS);
    let body = res.text().await.unwrap();
    let doc = roxmltree::Document::parse(&body).expect("well-formed XML");
    let hrefs: Vec<String> = doc
        .descendants()
        .filter(|n| n.has_tag_name(("DAV:", "href")))
        .map(|n| n.text().unwrap_or_default().to_owned())
        .collect();
    let mut names = Vec::new();
    for stat in doc
        .descendants()
        .filter(|n| n.has_tag_name(("DAV:", "propstat")))
    {
        let status = stat
            .children()
            .find(|n| n.has_tag_name(("DAV:", "status")))
            .and_then(|n| n.text())
            .unwrap();
        assert_eq!(status, "HTTP/1.1 403 Forbidden", "{body}");
        let prop = stat
            .children()
            .find(|n| n.has_tag_name(("DAV:", "prop")))
            .unwrap();
        names.extend(
            prop.children()
                .filter(|n| n.is_element())
                .map(|n| n.tag_name().name().to_owned()),
        );
    }
    (names, hrefs)
}

async fn error_code(res: reqwest::Response) -> String {
    let body: serde_json::Value = res.json().await.expect("a JSON error");
    body["error"].as_str().unwrap_or_default().to_owned()
}

#[tokio::test]
async fn win32_timestamps_are_refused_in_a_207_and_nothing_changes() {
    let srv = writable().await;
    srv.write("a.txt", b"keep");
    let mtime = std::fs::metadata(srv.path("a.txt"))
        .unwrap()
        .modified()
        .unwrap();
    // A beat later, so a touched file would show it.
    tokio::time::sleep(Duration::from_millis(30)).await;

    let res = patch(&srv, "/dav/a.txt", WIN32).await;
    assert_eq!(
        res.headers()[header::CONTENT_TYPE],
        "application/xml; charset=utf-8"
    );
    let (names, hrefs) = refused(res).await;
    assert_eq!(
        names,
        [
            "Win32CreationTime",
            "Win32LastAccessTime",
            "Win32LastModifiedTime",
            "Win32FileAttributes"
        ]
    );
    assert_eq!(hrefs, ["/dav/a.txt"]);
    let meta = std::fs::metadata(srv.path("a.txt")).unwrap();
    assert_eq!(meta.modified().unwrap(), mtime);
    assert!(meta.modified().unwrap() < SystemTime::now() - Duration::from_millis(20));
    assert_eq!(std::fs::read(srv.path("a.txt")).unwrap(), b"keep");
}

#[tokio::test]
async fn a_live_property_is_refused_too() {
    let srv = writable().await;
    srv.write("a.txt", b"keep");
    let (names, _) = refused(patch(&srv, "/dav/a.txt", LIVE).await).await;
    assert_eq!(names, ["getlastmodified", "displayname"]);
    // The real value is still what PROPFIND says.
    let res = send(
        &srv,
        "alice",
        "PROPFIND",
        "/dav/a.txt",
        "",
        &[("depth", "0")],
    )
    .await;
    assert!(!res.text().await.unwrap().contains("01 Jan 2026"));
}

#[tokio::test]
async fn a_folder_and_the_mount_answer_at_their_own_url() {
    let srv = writable().await;
    srv.mkdir("d");
    let (_, hrefs) = refused(patch(&srv, "/dav/d", WIN32).await).await;
    assert_eq!(hrefs, ["/dav/d/"]);
    let (_, hrefs) = refused(patch(&srv, "/dav/", WIN32).await).await;
    assert_eq!(hrefs, ["/dav/"]);
}

#[tokio::test]
async fn a_name_with_a_space_answers_encoded() {
    let srv = writable().await;
    srv.write("my file.txt", b"x");
    let (_, hrefs) = refused(patch(&srv, "/dav/my%20file.txt", WIN32).await).await;
    assert_eq!(hrefs, ["/dav/my%20file.txt"]);
}

#[tokio::test]
async fn a_missing_hidden_or_probe_path_is_404() {
    let srv = writable().await;
    for path in ["/dav/missing", "/dav/d/missing", "/dav/.serv-upload-x.part"] {
        let res = patch(&srv, path, WIN32).await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "{path}");
    }
}

#[tokio::test]
async fn proppatch_caps_property_names() {
    let srv = writable().await;
    srv.write("a.txt", b"x");
    for (count, status) in [
        (10, StatusCode::MULTI_STATUS),
        (1_000, StatusCode::BAD_REQUEST),
    ] {
        let names: String = (0..count).map(|i| format!("<p{i}/>")).collect();
        let body = format!(
            "<propertyupdate xmlns=\"DAV:\"><set><prop>{names}</prop></set></propertyupdate>"
        );
        let res = patch(&srv, "/dav/a.txt", &body).await;
        assert_eq!(res.status(), status, "{count} property names");
        if status == StatusCode::BAD_REQUEST {
            let error: serde_json::Value = res.json().await.unwrap();
            assert_eq!(error["message"], "too many property names (maximum 256)");
        }
    }
}

#[tokio::test]
async fn a_malformed_body_is_400() {
    let srv = writable().await;
    srv.write("a.txt", b"x");
    let bodies = [
        "",
        "not xml",
        "<D:propertyupdate xmlns:D=\"DAV:\"><D:set>",
        r#"<D:propfind xmlns:D="DAV:"><D:prop/></D:propfind>"#,
        r#"<D:propertyupdate xmlns:D="DAV:"/>"#,
        r#"<!DOCTYPE x [<!ENTITY a "b">]><D:propertyupdate xmlns:D="DAV:"><D:set><D:prop/></D:set></D:propertyupdate>"#,
    ];
    for body in bodies {
        let res = patch(&srv, "/dav/a.txt", body).await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST, "{body}");
    }
    // The path lookup returns 404 before the malformed body is parsed.
    assert_eq!(
        patch(&srv, "/dav/missing", "").await.status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn an_oversized_body_is_413() {
    let srv = writable().await;
    srv.write("a.txt", b"x");
    let pad = " ".repeat(70 * 1024);
    let body = format!(
        r#"<D:propertyupdate xmlns:D="DAV:">{pad}<D:set><D:prop/></D:set></D:propertyupdate>"#
    );
    let sent = srv
        .client
        .request(method("PROPPATCH"), srv.at("/dav/a.txt"))
        .basic_auth("alice", Some("pw-alice"))
        .body(body.clone())
        .send()
        .await;
    if let Ok(res) = sent {
        assert_eq!(res.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(error_code(res).await, "too_large");
    }
    // Streamed with no declared length.
    let chunks: Vec<Result<Vec<u8>, std::io::Error>> = body
        .as_bytes()
        .chunks(8192)
        .map(|c| Ok(c.to_vec()))
        .collect();
    let res = srv
        .client
        .request(method("PROPPATCH"), srv.at("/dav/a.txt"))
        .basic_auth("alice", Some("pw-alice"))
        .body(reqwest::Body::wrap_stream(futures_util::stream::iter(
            chunks,
        )))
        .send()
        .await;
    common::assert_refused(res, StatusCode::PAYLOAD_TOO_LARGE, "streamed");
}

#[tokio::test]
async fn a_caller_with_no_write_op_in_that_folder_is_403() {
    let srv = with_rules().await;
    srv.write("a.txt", b"x");
    srv.write("drop/b.txt", b"x");
    // Bob uploads into /drop only.
    let res = send(&srv, "bob", "PROPPATCH", "/dav/a.txt", WIN32, &[]).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(res).await, "forbidden");
    let res = send(&srv, "bob", "PROPPATCH", "/dav/drop/b.txt", WIN32, &[]).await;
    refused(res).await;
    // The rule at the path or at its folder counts (D29): `/drop` itself is where bob writes.
    let res = send(&srv, "bob", "PROPPATCH", "/dav/drop", WIN32, &[]).await;
    refused(res).await;
    refused(patch(&srv, "/dav/a.txt", WIN32).await).await;
}

/// The refusal names the path like a URL, with `/` on every platform.
#[tokio::test]
async fn a_refusal_names_a_nested_path_with_slashes() {
    let srv = with_rules().await;
    srv.write("a/b/c.txt", b"x");
    // Bob uploads into /drop only.
    for (url, shown) in [("/dav/a/b/c.txt", "/a/b/c.txt"), ("/dav/", "/")] {
        let res = send(&srv, "bob", "PROPPATCH", url, WIN32, &[]).await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "{url}");
        let body: serde_json::Value = res.json().await.expect("a JSON error");
        assert_eq!(
            body["message"],
            format!("changing properties is not allowed at {shown}"),
            "{url}"
        );
    }
}

#[tokio::test]
async fn a_caller_without_write_is_refused_before_parsing_properties() {
    let srv = with_rules().await;
    srv.write("a.txt", b"x");
    let res = send(&srv, "bob", "PROPPATCH", "/dav/a.txt", "not xml", &[]).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(res).await, "forbidden");
}

#[tokio::test]
async fn a_lock_is_checked_before_parsing_properties() {
    let srv = writable().await;
    srv.write("a.txt", b"x");
    let res = send(&srv, "alice", "LOCK", "/dav/a.txt", LOCKINFO, &[]).await;
    assert_eq!(res.status(), StatusCode::OK);

    for body in [WIN32, "not xml", ""] {
        let res = patch(&srv, "/dav/a.txt", body).await;
        assert_eq!(res.status(), StatusCode::LOCKED, "{body:?}");
        assert_eq!(error_code(res).await, "locked");
    }
}

#[tokio::test]
async fn the_door_is_closed_for_everyone_who_cannot_write() {
    let off = spawn(|c| {
        c.webdav = true;
        c.auth = vec!["alice:pw-alice".into()];
    })
    .await;
    let anon = spawn(|c| {
        c.webdav = true;
        c.write = true;
    })
    .await;
    let reader = spawn(|c| {
        c.webdav = true;
        c.auth = vec!["alice:pw-alice".into(), "bob:pw-bob".into()];
        c.file_access = vec![FileRule::new(
            "/",
            &[("anyone", "read"), ("alice", "all"), ("bob", "read")],
        )];
    })
    .await;
    for (srv, who) in [(&off, "alice"), (&anon, ""), (&reader, "bob")] {
        srv.write("a.txt", b"x");
        for path in ["/dav/a.txt", "/dav/missing"] {
            let mut req = srv
                .client
                .request(method("PROPPATCH"), srv.at(path))
                .body(WIN32);
            if !who.is_empty() {
                req = req.basic_auth(who, Some(format!("pw-{who}")));
            }
            let res = req.send().await.unwrap();
            assert_eq!(res.status(), StatusCode::METHOD_NOT_ALLOWED, "{who} {path}");
            assert_eq!(
                res.headers()[header::ALLOW],
                READ_ONLY_ALLOW,
                "{who} {path}"
            );
        }
    }
}

#[tokio::test]
async fn an_anonymous_caller_is_challenged_once_a_user_is_defined() {
    let srv = writable().await;
    srv.write("a.txt", b"x");
    let res = srv
        .client
        .request(method("PROPPATCH"), srv.at("/dav/a.txt"))
        .body(WIN32)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_lock_without_its_token_is_423() {
    let srv = writable().await;
    srv.write("a.txt", b"x");
    let res = send(&srv, "alice", "LOCK", "/dav/a.txt", LOCKINFO, &[]).await;
    assert_eq!(res.status(), StatusCode::OK);
    let token = res.headers()["lock-token"]
        .to_str()
        .unwrap()
        .trim_matches(|c| c == '<' || c == '>')
        .to_owned();

    let res = patch(&srv, "/dav/a.txt", WIN32).await;
    assert_eq!(res.status(), StatusCode::LOCKED);
    assert_eq!(error_code(res).await, "locked");
    let wrong = "(<opaquelocktoken:00000000-0000-4000-8000-000000000000>)";
    let res = send(
        &srv,
        "alice",
        "PROPPATCH",
        "/dav/a.txt",
        WIN32,
        &[("if", wrong)],
    )
    .await;
    assert_eq!(res.status(), StatusCode::PRECONDITION_FAILED);
    let ok = format!("(<{token}>)");
    let res = send(
        &srv,
        "alice",
        "PROPPATCH",
        "/dav/a.txt",
        WIN32,
        &[("if", &ok)],
    )
    .await;
    refused(res).await;
    let tagged = format!("<{}> (<{token}>)", srv.at("/dav/a.txt"));
    let res = send(
        &srv,
        "alice",
        "PROPPATCH",
        "/dav/a.txt",
        WIN32,
        &[("if", &tagged)],
    )
    .await;
    refused(res).await;
    let res = send(
        &srv,
        "alice",
        "PROPPATCH",
        "/dav/a.txt",
        WIN32,
        &[("if", "(bad")],
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_lock_on_a_folder_covers_a_file_below_it() {
    let srv = writable().await;
    srv.mkdir("d");
    srv.write("d/a.txt", b"x");
    let res = send(
        &srv,
        "alice",
        "LOCK",
        "/dav/d",
        LOCKINFO,
        &[("depth", "infinity")],
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let res = patch(&srv, "/dav/d/a.txt", WIN32).await;
    assert_eq!(res.status(), StatusCode::LOCKED);
}
