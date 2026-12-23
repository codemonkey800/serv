//! Signing in through a trusted proxy's header, on a real server. The test client connects from
//! `127.0.0.1`, so it is the proxy or a stranger depending on what `--trusted-proxy` names.
//!
//! `alice` has a password and `bob` has none. Anyone may read `/`; `/private` is closed to all
//! but the two of them.

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use reqwest::header::{
    ACCESS_CONTROL_ALLOW_METHODS, ACCESS_CONTROL_ALLOW_ORIGIN, ACCESS_CONTROL_REQUEST_METHOD,
    CACHE_CONTROL, HOST, LOCATION, ORIGIN, RETRY_AFTER, WWW_AUTHENTICATE,
};
use reqwest::{Method, RequestBuilder, Response, StatusCode};
use serde_json::{Value, json};
use serv::access::FileRule;
use serv::config::Config;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use common::TestServer;

const HEADER: &str = "X-Forwarded-User";
const ALICE: (&str, &str) = ("alice", "pw-a");

/// Routes that stand for every kind of route: a file, a folder, the API and the assets.
const ROUTES: [&str; 5] = [
    "/a.txt",
    "/",
    "/__serv/api/info",
    "/__serv/api/list?path=/",
    "/__serv/assets/app.js",
];

async fn server(proxy: &str, f: impl FnOnce(&mut Config)) -> TestServer {
    let proxy = proxy.parse().expect("a proxy address");
    let s = common::spawn(|c| {
        std::fs::create_dir(c.root.join("private")).expect("create a rule folder");
        c.auth_header = Some(HEADER.into());
        c.trusted_proxy = vec![proxy];
        c.auth = vec!["alice:pw-a".into(), "bob".into()];
        c.file_access = vec![
            FileRule::new("/", &[("anyone", "read")]),
            FileRule::new("/private", &[("bob", "all"), ("alice", "all")]),
        ];
        f(c);
    })
    .await;
    s.write("a.txt", b"a");
    s.write("private/s.txt", b"s");
    s
}

/// A server that believes the test client.
async fn trusted() -> TestServer {
    server("127.0.0.1", |_| {}).await
}

/// A server whose proxy is somewhere else, so the test client is a stranger.
async fn untrusted() -> TestServer {
    server("10.255.255.1", |_| {}).await
}

fn get(s: &TestServer, path: &str) -> RequestBuilder {
    s.client.get(s.at(path))
}

/// A `GET` of `path` with the header naming `name`.
fn named(s: &TestServer, path: &str, name: &str) -> RequestBuilder {
    get(s, path).header(HEADER, name)
}

async fn send(req: RequestBuilder) -> Response {
    req.send().await.expect("send")
}

async fn body(res: Response) -> Value {
    res.json().await.expect("a JSON body")
}

/// Checks that `res` is the JSON refusal `code` with `status`.
async fn assert_error(res: Response, status: StatusCode, code: &str, what: &str) {
    assert_eq!(res.status(), status, "{what}");
    assert_eq!(body(res).await["error"], code, "{what}");
}

async fn assert_header_refused(res: Response, what: &str) {
    assert_error(res, StatusCode::FORBIDDEN, "auth_header_refused", what).await;
}

async fn info(req: RequestBuilder) -> Value {
    let res = send(req).await;
    assert_eq!(res.status(), StatusCode::OK);
    body(res).await
}

#[tokio::test]
async fn a_trusted_proxy_names_the_caller() {
    let s = trusted().await;
    let res = send(named(&s, "/private/s.txt", "bob")).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await.unwrap(), "s");
    let v = info(named(&s, "/__serv/api/info", "bob")).await;
    assert_eq!(v["user"], "bob");
    assert_eq!(v["signIn"], Value::Null);

    // With no header the proxy signed nobody in.
    assert_eq!(s.get("/a.txt").await.status(), StatusCode::OK);
    let res = s.get("/private/s.txt").await;
    assert!(res.headers().contains_key(WWW_AUTHENTICATE));
    assert_error(res, StatusCode::UNAUTHORIZED, "unauthorized", "no header").await;
}

#[tokio::test]
async fn an_empty_header_is_the_same_as_none() {
    let s = trusted().await;
    let res = send(named(&s, "/a.txt", "")).await;
    assert_eq!(res.status(), StatusCode::OK);
    let res = send(named(&s, "/private/s.txt", "")).await;
    assert_error(res, StatusCode::UNAUTHORIZED, "unauthorized", "empty").await;
    let v = info(named(&s, "/__serv/api/info", "")).await;
    assert_eq!(v["user"], Value::Null);
    assert!(v["signIn"].is_string(), "{v}");
}

#[tokio::test]
async fn the_header_name_matches_in_any_case() {
    let s = trusted().await;
    // By hand: an HTTP client would pick the case itself.
    let addr = s.url.strip_prefix("http://").unwrap();
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let request = format!(
        "GET /private/s.txt HTTP/1.1\r\nHost: {addr}\r\nX-fOrWaRdEd-UsEr: bob\r\n\
         Connection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut reply = String::new();
    stream.read_to_string(&mut reply).await.unwrap();
    assert!(reply.starts_with("HTTP/1.1 200 "), "{reply}");
}

#[tokio::test]
async fn a_stranger_who_sends_the_header_gets_nothing() {
    let s = untrusted().await;
    for path in ROUTES {
        let res = send(named(&s, path, "bob")).await;
        assert_header_refused(res, path).await;
        let res = send(named(&s, path, "bob").basic_auth(ALICE.0, Some(ALICE.1))).await;
        assert_header_refused(res, path).await;
        assert_header_refused(send(named(&s, path, "")).await, path).await;
    }
    let res = send(named(&s, "/private/s.txt", "bob")).await;
    assert_header_refused(res, "a closed folder").await;
    let res = send(named(&s, "/__serv/health", "bob")).await;
    assert_eq!(res.status(), StatusCode::OK);

    // Without the header the same server works as usual.
    assert_eq!(s.get("/a.txt").await.status(), StatusCode::OK);
    let res = s.get("/private/s.txt").await;
    assert_error(res, StatusCode::UNAUTHORIZED, "unauthorized", "anonymous").await;
    let res = send(get(&s, "/private/s.txt").basic_auth(ALICE.0, Some(ALICE.1))).await;
    assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_name_nobody_declared_is_refused_and_never_anonymous() {
    // The gate is open: anyone may read `/a.txt` without the header.
    let s = trusted().await;
    for name in ["carol", "anyone", "users", "Bob", "bob, alice"] {
        for path in ["/a.txt", "/__serv/api/info"] {
            assert_header_refused(send(named(&s, path, name)).await, name).await;
        }
    }
}

#[tokio::test]
async fn a_repeated_header_is_refused() {
    let s = trusted().await;
    for (first, second) in [("bob", "bob"), ("bob", "alice"), ("", "bob"), ("bob", "")] {
        let res = send(named(&s, "/a.txt", first).header(HEADER, second)).await;
        assert_header_refused(res, &format!("{first:?} then {second:?}")).await;
    }
}

#[tokio::test]
async fn a_password_wins_over_the_header() {
    let s = trusted().await;
    let login = named(&s, "/__serv/api/info", "bob").basic_auth(ALICE.0, Some(ALICE.1));
    assert_eq!(info(login).await["user"], "alice");

    // Only a password sign-in opens the raw `PUT` door.
    let put = |name: &str| {
        s.client
            .request(Method::PUT, s.at(name))
            .header(HEADER, "bob")
            .body("new")
    };
    let res = send(put("/private/by-header.txt")).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert!(!s.path("private/by-header.txt").exists());
    let res = send(put("/private/by-password.txt").basic_auth(ALICE.0, Some(ALICE.1))).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    assert_eq!(
        std::fs::read(s.path("private/by-password.txt")).unwrap(),
        b"new"
    );

    // A wrong password never falls back to the header's name.
    let res = send(named(&s, "/private/s.txt", "bob").basic_auth(ALICE.0, Some("no"))).await;
    assert!(res.headers().contains_key(WWW_AUTHENTICATE));
    assert_error(res, StatusCode::UNAUTHORIZED, "unauthorized", "wrong").await;
}

#[tokio::test]
async fn a_user_without_a_password_cannot_sign_in_with_one() {
    for s in [trusted().await, untrusted().await] {
        for password in ["", "bob", "anything"] {
            let res = send(get(&s, "/private/s.txt").basic_auth("bob", Some(password))).await;
            assert_error(res, StatusCode::UNAUTHORIZED, "unauthorized", password).await;
        }
    }
}

#[tokio::test]
async fn a_lockout_leaves_header_sign_ins_working() {
    let s = trusted().await;
    for i in 0..10 {
        let res = send(get(&s, "/a.txt").basic_auth(ALICE.0, Some("no"))).await;
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "attempt {i}");
    }
    let res = send(named(&s, "/private/s.txt", "bob")).await;
    assert_eq!(res.status(), StatusCode::OK);
    // Checked after the header sign-in, which shows that one came during the lockout.
    let res = send(named(&s, "/private/s.txt", "bob").basic_auth(ALICE.0, Some(ALICE.1))).await;
    assert!(res.headers().contains_key(RETRY_AFTER));
    assert_error(res, StatusCode::TOO_MANY_REQUESTS, "too_many_attempts", "").await;
}

#[tokio::test]
async fn a_refused_header_is_not_a_failed_sign_in() {
    let s = trusted().await;
    for _ in 0..20 {
        assert_header_refused(send(named(&s, "/a.txt", "carol")).await, "carol").await;
    }
    let res = send(get(&s, "/private/s.txt").basic_auth(ALICE.0, Some(ALICE.1))).await;
    assert_eq!(res.status(), StatusCode::OK);
}

/// The names in a listing.
fn names(listing: &Value) -> Vec<&str> {
    listing["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .map(|e| e["name"].as_str().expect("name"))
        .collect()
}

#[tokio::test]
async fn rules_apply_to_the_name() {
    let s = trusted().await;
    let root = "/__serv/api/list?path=/";
    let bobs = info(named(&s, root, "bob")).await;
    assert!(names(&bobs).contains(&"private"), "{bobs}");
    let anonymous = info(get(&s, root)).await;
    assert!(!names(&anonymous).contains(&"private"), "{anonymous}");

    let private = info(named(&s, "/__serv/api/list?path=/private/", "bob")).await;
    assert_eq!(
        private["can"],
        json!(["read", "upload", "mkdir", "rename", "delete", "edit"])
    );
}

/// The log's lines once there are at least `n`: a line is written after the response ends.
async fn wait_for_lines(file: &Path, n: usize) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let text = std::fs::read_to_string(file).unwrap_or_default();
        let lines: Vec<String> = text.lines().map(str::to_owned).collect();
        if lines.len() >= n {
            return lines;
        }
        assert!(
            Instant::now() < deadline,
            "wanted {n} lines, got {lines:#?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn the_log_names_the_caller_the_proxy_named() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("access.log");
    let s = server("127.0.0.1", |c| {
        c.silent = false;
        c.log_file = Some(file.clone());
        c.log_format = Some("$status $remote_user $request_uri".into());
    })
    .await;

    send(named(&s, "/private/s.txt", "bob"))
        .await
        .bytes()
        .await
        .unwrap();
    let lines = wait_for_lines(&file, 1).await;
    assert_eq!(lines[0], "200 bob /private/s.txt");

    send(named(&s, "/a.txt", "carol"))
        .await
        .bytes()
        .await
        .unwrap();
    let lines = wait_for_lines(&file, 2).await;
    assert_eq!(lines[1], "403 - /a.txt");
}

#[tokio::test]
async fn a_cached_file_is_private_for_a_named_caller() {
    let s = server("127.0.0.1", |c| c.cache = Some(60)).await;
    let res = send(named(&s, "/a.txt", "bob")).await;
    assert_eq!(res.headers()[CACHE_CONTROL], "private, max-age=60");
    let res = s.get("/a.txt").await;
    assert_eq!(res.headers()[CACHE_CONTROL], "max-age=60");
}

#[tokio::test]
async fn no_challenge_when_no_user_has_a_password() {
    for (auth, challenged) in [(vec!["bob"], false), (vec!["bob", "alice:pw-a"], true)] {
        let s = server("127.0.0.1", |c| {
            c.auth = auth.iter().map(|a| a.to_string()).collect();
            c.file_access = vec![
                FileRule::new("/", &[("anyone", "read")]),
                FileRule::new("/private", &[("bob", "all")]),
            ];
        })
        .await;
        // A navigation, which gets the challenge wherever there is one to give.
        let res = send(get(&s, "/private/s.txt").header("sec-fetch-mode", "navigate")).await;
        assert_eq!(
            res.headers().contains_key(WWW_AUTHENTICATE),
            challenged,
            "{auth:?}"
        );
        assert_error(res, StatusCode::UNAUTHORIZED, "unauthorized", "anonymous").await;
    }
}

/// The ways to get at the closed folder, and who is signed in.
const PRIVATE: [&str; 5] = [
    "/private/s.txt",
    "/private/",
    "/private/?simple",
    "/__serv/api/list?path=/private",
    "/__serv/api/info",
];

#[tokio::test]
async fn the_header_is_refused_on_a_hostname_that_isnt_listed() {
    // What a page on `evil.example` can send once its name points at serv: it is same-origin,
    // so it sets the header itself, from the trusted address.
    let s = trusted().await;
    let host = "evil.example:8080";
    for path in PRIVATE {
        let res = send(named(&s, path, "bob").header(HOST, host)).await;
        assert!(!res.headers().contains_key(WWW_AUTHENTICATE), "{path}");
        assert_error(res, StatusCode::FORBIDDEN, "host_not_allowed", path).await;
    }
    // The same answer for a name nobody declared, so the page can't find out who is.
    for name in ["carol", "anyone"] {
        let res = send(named(&s, "/a.txt", name).header(HOST, host)).await;
        assert_error(res, StatusCode::FORBIDDEN, "host_not_allowed", name).await;
    }
    let res = send(named(&s, "/a.txt", "bob").header(HOST, host)).await;
    assert!(
        body(res).await["message"]
            .as_str()
            .is_some_and(|m| m.contains("--allowed-hosts"))
    );

    // With nothing claimed, or a password, the hostname plays no part.
    for req in [get(&s, "/a.txt"), named(&s, "/a.txt", "")] {
        assert_eq!(send(req.header(HOST, host)).await.status(), StatusCode::OK);
    }
    let req = named(&s, "/private/s.txt", "bob").basic_auth(ALICE.0, Some(ALICE.1));
    assert_eq!(send(req.header(HOST, host)).await.status(), StatusCode::OK);
}

#[tokio::test]
async fn the_header_is_taken_on_a_host_that_dns_cant_rebind() {
    let listed = server("127.0.0.1", |c| {
        c.allowed_hosts = Some(vec!["files.example".into()]);
    })
    .await;
    let unlisted = trusted().await;
    for s in [&unlisted, &listed] {
        for host in ["127.0.0.1", "[::1]:8080", "localhost:8080"] {
            for path in PRIVATE {
                let res = send(named(s, path, "bob").header(HOST, host)).await;
                assert_eq!(res.status(), StatusCode::OK, "{host} {path}");
            }
        }
    }
    for path in PRIVATE {
        let res = send(named(&listed, path, "bob").header(HOST, "files.example")).await;
        assert_eq!(res.status(), StatusCode::OK, "{path}");
        let res = send(named(&listed, path, "bob").header(HOST, "evil.example")).await;
        assert_error(res, StatusCode::FORBIDDEN, "host_not_allowed", path).await;
    }
}

fn assert_no_cors(res: &Response, what: &str) {
    for name in res.headers().keys() {
        assert!(
            !name.as_str().starts_with("access-control-"),
            "{what}: {name}"
        );
    }
}

/// A preflight for a `GET` of `path` from another site.
fn preflight(s: &TestServer, path: &str) -> RequestBuilder {
    s.client
        .request(Method::OPTIONS, s.at(path))
        .header(ORIGIN, "http://other.example")
        .header(ACCESS_CONTROL_REQUEST_METHOD, "GET")
}

#[tokio::test]
async fn cors_never_opens_a_header_identity_to_another_site() {
    // A proxy that knows people by their connection adds the header to any site's `fetch`.
    let s = server("127.0.0.1", |c| c.cors = Some(Vec::new())).await;
    for path in PRIVATE.into_iter().chain(["/a.txt", "/private/missing"]) {
        let res = send(named(&s, path, "bob").header(ORIGIN, "http://other.example")).await;
        assert_no_cors(&res, path);
        let res = send(preflight(&s, path).header(HEADER, "bob")).await;
        assert_no_cors(&res, path);
    }

    // Everyone else keeps what `--cors` gives.
    let anonymous = get(&s, "/a.txt");
    let password = get(&s, "/private/s.txt").basic_auth(ALICE.0, Some(ALICE.1));
    for req in [anonymous, password] {
        let res = send(req.header(ORIGIN, "http://other.example")).await;
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.headers()[ACCESS_CONTROL_ALLOW_ORIGIN], "*");
    }
    let res = send(preflight(&s, "/a.txt")).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()[ACCESS_CONTROL_ALLOW_ORIGIN], "*");
    assert_eq!(
        res.headers()[ACCESS_CONTROL_ALLOW_METHODS],
        "GET,HEAD,OPTIONS"
    );
}

#[tokio::test]
async fn the_folder_slash_redirect_is_not_kept_by_a_cache() {
    // Only someone who may read the folder gets it, and a 301 that says nothing may be stored.
    for cache in [None, Some(3600)] {
        let s = server("127.0.0.1", |c| c.cache = cache).await;
        let res = send(named(&s, "/private", "bob")).await;
        assert_eq!(res.status(), StatusCode::MOVED_PERMANENTLY, "{cache:?}");
        assert_eq!(res.headers()[LOCATION], "/private/");
        assert_eq!(res.headers()[CACHE_CONTROL], "no-cache", "{cache:?}");
    }
}
