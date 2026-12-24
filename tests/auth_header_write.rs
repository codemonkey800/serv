//! What a name from the proxy header may write. The header is ambient, like a cookie, so it goes
//! through the API's write routes and their guards and never through a door that only a password
//! opens: the raw `PUT` and `PATCH` and the WebDAV write verbs.
//!
//! The test client connects from `127.0.0.1`. Anyone may read `/`; `alice` and `bob` may do
//! everything there.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::extract::{Request, State};
use axum::response::IntoResponse;
use reqwest::header::{
    ACCESS_CONTROL_ALLOW_CREDENTIALS, ACCESS_CONTROL_ALLOW_ORIGIN, ACCESS_CONTROL_EXPOSE_HEADERS,
    ALLOW, AUTHORIZATION, HOST, ORIGIN, WWW_AUTHENTICATE,
};
use reqwest::{Method, RequestBuilder, Response, StatusCode};
use serde_json::{Value, json};
use serv::access::FileRule;
use serv::config::Config;

use common::{TestServer, snapshot};

const HEADER: &str = "X-Forwarded-User";
const ALICE: (&str, &str) = ("alice", "pw-a");
/// `alice` has a password and `bob` has none.
const MIXED: [&str; 2] = ["alice:pw-a", "bob"];
/// Nobody has a password, so there is nothing to challenge for, `/dav` included.
const NO_PASSWORDS: [&str; 2] = ["alice", "bob"];
/// The read verbs, which are all that a read-only mount lists.
const READ_VERBS: &str = "OPTIONS, GET, HEAD, PROPFIND";

const LOCKINFO: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<D:lockinfo xmlns:D="DAV:">
  <D:lockscope><D:exclusive/></D:lockscope>
  <D:locktype><D:write/></D:locktype>
</D:lockinfo>"#;

const PROPPATCH: &str = r#"<?xml version="1.0"?>
<D:propertyupdate xmlns:D="DAV:" xmlns:Z="urn:schemas-microsoft-com:">
  <D:set><D:prop>
    <Z:Win32LastModifiedTime>Thu, 01 Jan 2026 00:00:00 GMT</Z:Win32LastModifiedTime>
  </D:prop></D:set>
</D:propertyupdate>"#;

/// Every WebDAV write verb, on a file that exists and, where the verb creates one, on a new name.
const DAV_WRITES: [(&str, &str); 10] = [
    ("PUT", "/dav/new.txt"),
    ("PUT", "/dav/a.txt"),
    ("MKCOL", "/dav/newdir"),
    ("DELETE", "/dav/a.txt"),
    ("MOVE", "/dav/a.txt"),
    ("COPY", "/dav/a.txt"),
    ("LOCK", "/dav/a.txt"),
    ("LOCK", "/dav/new.txt"),
    ("UNLOCK", "/dav/a.txt"),
    ("PROPPATCH", "/dav/a.txt"),
];

async fn server(users: [&str; 2], f: impl FnOnce(&mut Config)) -> TestServer {
    let s = common::spawn(|c| {
        c.auth_header = Some(HEADER.into());
        c.trusted_proxy = vec!["127.0.0.1".parse().unwrap()];
        c.auth = users.iter().map(|u| u.to_string()).collect();
        c.file_access = vec![FileRule::new(
            "/",
            &[("anyone", "read"), ("alice", "all"), ("bob", "all")],
        )];
        f(c);
    })
    .await;
    s.write("a.txt", b"a");
    s
}

/// Moves the trusted proxy somewhere else, so the test client is a stranger.
fn untrusted(c: &mut Config) {
    c.trusted_proxy = vec!["10.255.255.1".parse().unwrap()];
}

fn request(s: &TestServer, method: &str, path: &str) -> RequestBuilder {
    let method = Method::from_bytes(method.as_bytes()).expect("a method");
    s.client.request(method, s.at(path))
}

/// `request` with what the verb needs to be a whole WebDAV request.
fn dav(s: &TestServer, method: &str, path: &str) -> RequestBuilder {
    let req = request(s, method, path);
    match method {
        "PUT" => req.body("new"),
        "PROPFIND" => req.header("depth", "1"),
        "MOVE" | "COPY" => req.header("destination", s.at("/dav/moved.txt")),
        "LOCK" => req.header("depth", "0").body(LOCKINFO),
        "UNLOCK" => req.header("lock-token", "<opaquelocktoken:none>"),
        "PROPPATCH" => req.body(PROPPATCH),
        _ => req,
    }
}

/// An API `mkdir` of `name` at the root, as the web UI sends it but for `X-Serv-Write`.
fn mkdir(s: &TestServer, name: &str) -> RequestBuilder {
    request(s, "POST", "/__serv/api/fs/mkdir").json(&json!({"path": "/", "name": name}))
}

async fn send(req: RequestBuilder) -> Response {
    req.send().await.expect("send")
}

/// Checks that `res` is the JSON refusal `code` with `status`, and gives its message.
async fn assert_error(res: Response, status: StatusCode, code: &str, what: &str) -> String {
    assert_eq!(res.status(), status, "{what}");
    let body: Value = res.json().await.expect("a JSON body");
    assert_eq!(body["error"], code, "{what}");
    body["message"].as_str().unwrap_or_default().to_owned()
}

#[tokio::test]
async fn a_raw_put_is_refused_for_a_header_identity() {
    let s = server(MIXED, |_| {}).await;
    let before = snapshot(s.root_path());
    // alice has a password, but the header's word for it is not her sending it.
    for name in ["bob", "alice"] {
        for path in ["/new.txt", "/a.txt"] {
            let put = request(&s, "PUT", path)
                .header(HEADER, name)
                .header("x-serv-write", "1")
                .body("new");
            let what = format!("{name} {path}");
            assert_error(
                send(put).await,
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                &what,
            )
            .await;
        }
    }
    assert_eq!(snapshot(s.root_path()), before);

    let put = request(&s, "PUT", "/new.txt")
        .basic_auth(ALICE.0, Some(ALICE.1))
        .body("new");
    assert_eq!(send(put).await.status(), StatusCode::CREATED);
    assert_eq!(std::fs::read(s.path("new.txt")).unwrap(), b"new");
}

#[tokio::test]
async fn the_raw_resumable_upload_is_refused_for_a_header_identity() {
    let s = server(MIXED, |_| {}).await;
    let patch = |offset: u32, body: &'static str| {
        request(&s, "PATCH", "/big.bin")
            .header("upload-offset", offset.to_string())
            .header("upload-length", "10")
            .body(body)
    };
    let head = |path: &str| request(&s, "HEAD", &format!("{path}?upload"));

    // alice starts an upload by password, which leaves a partial that the same name shares.
    let res = send(patch(0, "01234").basic_auth(ALICE.0, Some(ALICE.1))).await;
    assert!(res.status().is_success(), "{}", res.status());
    let res = send(head("/big.bin").basic_auth(ALICE.0, Some(ALICE.1))).await;
    assert_eq!(res.headers()["upload-offset"], "5");

    let before = snapshot(s.root_path());
    for name in ["alice", "bob"] {
        for req in [patch(5, "56789"), patch(0, "xxxxx")] {
            let res = send(req.header(HEADER, name)).await;
            assert_error(res, StatusCode::UNAUTHORIZED, "unauthorized", name).await;
        }
        for path in ["/big.bin", "/a.txt"] {
            let res = send(head(path).header(HEADER, name)).await;
            assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{name} {path}");
            assert!(
                !res.headers().contains_key("upload-offset"),
                "{name} {path}"
            );
        }
    }
    assert_eq!(snapshot(s.root_path()), before);
    assert!(!s.path("big.bin").exists());
}

/// The API door is open to the header: an upload stops, continues with its token as after a page
/// reload, and gives its answer again. The raw door never tells or changes anything about it.
#[tokio::test]
async fn the_api_resumes_an_upload_for_a_header_identity() {
    const ROUTE: &str = "/__serv/api/fs/upload?path=/&name=big.bin";
    const TOKEN: &str = "tok-1";
    let s = server(MIXED, |_| {}).await;
    let api = |method: &str, name: &str| {
        request(&s, method, ROUTE)
            .header(HEADER, name)
            .header("x-serv-write", "1")
            .header("upload-token", TOKEN)
    };
    let patch = |req: RequestBuilder, offset: u32, body: &'static str| {
        req.header("upload-offset", offset.to_string())
            .header("upload-length", "10")
            .body(body)
    };
    let raw_is_shut = |when: &'static str| {
        let raw = |method: &str, path: &str| {
            request(&s, method, path)
                .header(HEADER, "bob")
                .header("x-serv-write", "1")
                .header("upload-token", TOKEN)
        };
        let reqs = [
            raw("HEAD", "/big.bin?upload"),
            patch(raw("PATCH", "/big.bin"), 5, "xxxxx"),
            patch(raw("PATCH", "/big.bin"), 10, ""),
            raw("PUT", "/big.bin").body("new"),
        ];
        let root = s.root_path();
        async move {
            let before = snapshot(root);
            for req in reqs {
                let res = send(req).await;
                assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{when}");
                assert!(!res.headers().contains_key("upload-offset"), "{when}");
            }
            assert_eq!(snapshot(root), before, "{when}");
        }
    };

    let res = send(patch(api("PATCH", "bob"), 0, "01234")).await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert_eq!(res.headers()["upload-offset"], "5");
    raw_is_shut("half way").await;

    // The token is bob's: with it, alice has an upload of her own.
    let res = send(api("HEAD", "alice")).await;
    assert_eq!(res.headers()["upload-offset"], "0");
    let res = send(api("HEAD", "bob")).await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert_eq!(res.headers()["upload-offset"], "5");
    let res = send(patch(api("PATCH", "bob"), 5, "56789")).await;
    assert_eq!(res.status(), StatusCode::OK);
    let etag = res.headers()["etag"].clone();
    assert_eq!(std::fs::read(s.path("big.bin")).unwrap(), b"0123456789");

    // The answer was lost: it is given again while the file is there.
    raw_is_shut("finished").await;
    let res = send(api("HEAD", "bob")).await;
    assert_eq!(res.headers()["upload-offset"], "10");
    let res = send(patch(api("PATCH", "bob"), 10, "")).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["upload-offset"], "10");
    assert_eq!(res.headers()["etag"], etag);

    std::fs::remove_file(s.path("big.bin")).unwrap();
    let res = send(api("HEAD", "bob")).await;
    assert_eq!(res.headers()["upload-offset"], "0");
}

#[tokio::test]
async fn webdav_is_read_only_for_a_header_identity() {
    let s = server(NO_PASSWORDS, |c| c.webdav = true).await;
    let res = send(dav(&s, "PROPFIND", "/dav/").header(HEADER, "bob")).await;
    assert_eq!(res.status(), StatusCode::MULTI_STATUS);
    // With no password anywhere there is nothing to challenge for.
    let res = send(dav(&s, "PROPFIND", "/dav/")).await;
    assert_eq!(res.status(), StatusCode::MULTI_STATUS);
    assert!(!res.headers().contains_key(WWW_AUTHENTICATE));

    let res = send(dav(&s, "OPTIONS", "/dav/").header(HEADER, "bob")).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()[ALLOW], READ_VERBS);
    assert_eq!(res.headers()["dav"], "1");

    let before = snapshot(s.root_path());
    for (method, path) in DAV_WRITES {
        let res = send(dav(&s, method, path).header(HEADER, "bob")).await;
        assert_eq!(
            res.status(),
            StatusCode::METHOD_NOT_ALLOWED,
            "{method} {path}"
        );
        assert_eq!(res.headers()[ALLOW], READ_VERBS, "{method} {path}");
    }
    assert_eq!(snapshot(s.root_path()), before);

    // bob does hold `mkdir` here: it is the door that is shut to the header.
    let res = send(
        mkdir(&s, "by-api")
            .header(HEADER, "bob")
            .header("x-serv-write", "1"),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert!(s.path("by-api").is_dir());
}

#[tokio::test]
async fn webdav_asks_for_a_password_once_a_user_has_one() {
    let s = server(MIXED, |c| c.webdav = true).await;
    let before = snapshot(s.root_path());
    let reads = [
        ("OPTIONS", "/dav/"),
        ("GET", "/dav/a.txt"),
        ("PROPFIND", "/dav/"),
    ];
    for name in ["bob", "alice"] {
        for (method, path) in reads.into_iter().chain(DAV_WRITES) {
            let res = send(dav(&s, method, path).header(HEADER, name)).await;
            let what = format!("{name} {method} {path}");
            assert!(res.headers().contains_key(WWW_AUTHENTICATE), "{what}");
            assert_error(res, StatusCode::UNAUTHORIZED, "unauthorized", &what).await;
        }
    }
    assert_eq!(snapshot(s.root_path()), before);

    let res = send(dav(&s, "PUT", "/dav/new.txt").basic_auth(ALICE.0, Some(ALICE.1))).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    // With the header beside it, the password is still what counts.
    let res = send(
        dav(&s, "MKCOL", "/dav/newdir")
            .header(HEADER, "bob")
            .basic_auth(ALICE.0, Some(ALICE.1)),
    )
    .await;
    assert_eq!(res.status(), StatusCode::CREATED);
    assert_eq!(std::fs::read(s.path("new.txt")).unwrap(), b"new");
    assert!(s.path("newdir").is_dir());
}

#[tokio::test]
async fn the_api_takes_a_header_identity_with_its_guards() {
    let s = server(MIXED, |_| {}).await;
    let before = snapshot(s.root_path());
    let res = send(mkdir(&s, "n").header(HEADER, "bob")).await;
    assert_error(
        res,
        StatusCode::FORBIDDEN,
        "write_disabled",
        "no X-Serv-Write",
    )
    .await;
    let res = send(
        mkdir(&s, "n")
            .header(HEADER, "bob")
            .header("x-serv-write", "1")
            .header(ORIGIN, "http://evil.example"),
    )
    .await;
    assert_error(
        res,
        StatusCode::FORBIDDEN,
        "write_disabled",
        "another origin",
    )
    .await;
    assert_eq!(snapshot(s.root_path()), before);

    let res = send(
        mkdir(&s, "n")
            .header(HEADER, "bob")
            .header("x-serv-write", "1")
            .header(ORIGIN, s.url.as_str()),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert!(s.path("n").is_dir());
}

#[tokio::test]
async fn a_header_identity_on_an_unlisted_hostname_neither_writes_nor_reads() {
    let s = server(MIXED, |_| {}).await;
    let on_a_name = |req: RequestBuilder| req.header(HOST, "files.example");
    let before = snapshot(s.root_path());
    let write = mkdir(&s, "by-header").header("x-serv-write", "1");
    let read = request(&s, "GET", "/a.txt");
    for (req, what) in [(write, "a write"), (read, "a read")] {
        let res = send(on_a_name(req).header(HEADER, "bob")).await;
        assert_error(res, StatusCode::FORBIDDEN, "host_not_allowed", what).await;
    }
    assert_eq!(snapshot(s.root_path()), before);

    // A password is bound to the hostname by the browser.
    let write = mkdir(&s, "by-password").header("x-serv-write", "1");
    let res = send(on_a_name(write).basic_auth(ALICE.0, Some(ALICE.1))).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert!(s.path("by-password").is_dir());
}

#[tokio::test]
async fn allowed_hosts_opens_its_names_to_a_header_identity() {
    let s = server(MIXED, |c| {
        c.allowed_hosts = Some(vec!["files.example".into()]);
    })
    .await;
    let on = |host: &str, name: &str| {
        mkdir(&s, name)
            .header(HOST, host)
            .header(HEADER, "bob")
            .header("x-serv-write", "1")
    };
    let before = snapshot(s.root_path());
    let res = send(on("evil.example", "evil")).await;
    assert_error(res, StatusCode::FORBIDDEN, "host_not_allowed", "evil").await;
    assert_eq!(snapshot(s.root_path()), before);

    let res = send(on("files.example", "listed")).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert!(s.path("listed").is_dir());
}

#[tokio::test]
async fn a_stranger_writes_nothing_with_the_header() {
    let s = server(NO_PASSWORDS, |c| {
        untrusted(c);
        c.webdav = true;
    })
    .await;
    let before = snapshot(s.root_path());
    let api = mkdir(&s, "n").header("x-serv-write", "1");
    let put = request(&s, "PUT", "/new.txt").body("new");
    let writes = DAV_WRITES
        .into_iter()
        .map(|(method, path)| dav(&s, method, path));
    for req in writes.chain([api, put]) {
        let res = send(req.header(HEADER, "bob")).await;
        assert_error(
            res,
            StatusCode::FORBIDDEN,
            "auth_header_refused",
            "stranger",
        )
        .await;
    }
    assert_eq!(snapshot(s.root_path()), before);
}

/// A `-P` upstream that answers with the sign-in headers it was sent, and counts its requests.
struct Upstream {
    url: String,
    hits: Arc<AtomicUsize>,
}

async fn upstream() -> Upstream {
    async fn echo(State(hits): State<Arc<AtomicUsize>>, req: Request) -> String {
        hits.fetch_add(1, Ordering::SeqCst);
        let value = |name: &str| {
            req.headers()
                .get(name)
                .map(|v| v.to_str().expect("an ASCII header").to_owned())
        };
        json!({
            "user": value(HEADER),
            "authorization": value(AUTHORIZATION.as_str()),
        })
        .to_string()
    }
    let hits = Arc::new(AtomicUsize::new(0));
    let app = Router::new().fallback(echo).with_state(hits.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Upstream { url, hits }
}

#[tokio::test]
async fn the_header_goes_on_to_the_upstream() {
    let up = upstream().await;
    let s = server(MIXED, |c| c.proxy = Some(up.url.clone())).await;
    let before = snapshot(s.root_path());
    // With `-P` the raw door is off, so a `PUT` on a missing path is the upstream's too.
    for method in ["GET", "POST", "PUT"] {
        let res = send(request(&s, method, "/missing").header(HEADER, "bob")).await;
        assert_eq!(res.status(), StatusCode::OK, "{method}");
        let seen: Value = res.json().await.expect("the upstream's answer");
        assert_eq!(seen["user"], "bob", "{method}");
        assert_eq!(seen["authorization"], Value::Null, "{method}");
    }
    assert_eq!(up.hits.load(Ordering::SeqCst), 3);

    // A name nobody declared stops here.
    let res = send(request(&s, "GET", "/missing").header(HEADER, "carol")).await;
    assert_error(res, StatusCode::FORBIDDEN, "auth_header_refused", "carol").await;
    assert_eq!(up.hits.load(Ordering::SeqCst), 3);
    assert_eq!(snapshot(s.root_path()), before);
}

#[tokio::test]
async fn a_header_on_an_unlisted_hostname_never_reaches_the_upstream() {
    let up = upstream().await;
    let s = server(MIXED, |c| c.proxy = Some(up.url.clone())).await;
    for method in ["GET", "POST", "PUT"] {
        for name in ["bob", "carol"] {
            let req = request(&s, method, "/missing")
                .header(HOST, "evil.example")
                .header(HEADER, name);
            let what = format!("{method} {name}");
            assert_error(
                send(req).await,
                StatusCode::FORBIDDEN,
                "host_not_allowed",
                &what,
            )
            .await;
        }
    }
    assert_eq!(up.hits.load(Ordering::SeqCst), 0);
}

/// A `-P` upstream that lets every site read its answers, with the visitor's cookies.
async fn cors_upstream() -> String {
    async fn answer() -> impl IntoResponse {
        (
            [
                (ACCESS_CONTROL_ALLOW_ORIGIN, "https://app.example"),
                (ACCESS_CONTROL_ALLOW_CREDENTIALS, "true"),
                (ACCESS_CONTROL_EXPOSE_HEADERS, "x-total"),
            ],
            "from the upstream",
        )
    }
    let app = Router::new().fallback(answer);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    url
}

#[tokio::test]
async fn an_upstreams_cors_headers_stop_at_a_header_identity() {
    let up = cors_upstream().await;
    for cors in [false, true] {
        let s = server(MIXED, |c| {
            c.proxy = Some(up.clone());
            c.cors = cors.then(Vec::new);
        })
        .await;
        for method in ["GET", "POST", "OPTIONS"] {
            let res = send(request(&s, method, "/missing").header(HEADER, "bob")).await;
            assert_eq!(res.status(), StatusCode::OK, "cors={cors} {method}");
            for name in res.headers().keys() {
                assert!(
                    !name.as_str().starts_with("access-control-"),
                    "cors={cors} {method}: {name}"
                );
            }
        }
        // Anyone else gets what they got before: `--cors` says any origin, over the upstream.
        let expected = if cors { "*" } else { "https://app.example" };
        let anonymous = request(&s, "GET", "/missing");
        let password = request(&s, "GET", "/missing").basic_auth(ALICE.0, Some(ALICE.1));
        for req in [anonymous, password] {
            let res = send(req).await;
            assert_eq!(res.headers()[ACCESS_CONTROL_ALLOW_ORIGIN], expected);
            assert_eq!(res.headers()[ACCESS_CONTROL_ALLOW_CREDENTIALS], "true");
        }
    }
}

#[tokio::test]
async fn a_strangers_header_never_reaches_the_upstream() {
    let up = upstream().await;
    let s = server(MIXED, |c| {
        untrusted(c);
        c.proxy = Some(up.url.clone());
    })
    .await;
    let before = snapshot(s.root_path());
    for method in ["GET", "POST", "PUT"] {
        let res = send(request(&s, method, "/missing").header(HEADER, "bob")).await;
        assert_error(res, StatusCode::FORBIDDEN, "auth_header_refused", method).await;
    }
    assert_eq!(up.hits.load(Ordering::SeqCst), 0);
    assert_eq!(snapshot(s.root_path()), before);

    // Without the header the same request is forwarded.
    assert_eq!(s.get("/missing").await.status(), StatusCode::OK);
    assert_eq!(up.hits.load(Ordering::SeqCst), 1);
}
