mod common;

use std::net::SocketAddr;

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Extension, Router};
use base64::Engine;
use serv::access::{Caller, Scheme};
use serv::config::Config;
use serv::state::AppState;
use tower::ServiceExt;

const BIG: usize = 8 * 1024;

fn text(n: usize) -> String {
    "serv compresses text nicely. ".repeat(n / 29 + 1)[..n].to_string()
}

/// Serves `router` wrapped in `layers::apply` with a test config changed by `f`, so the
/// compression rules can be checked against fixed responses.
async fn spawn_layers(f: impl FnOnce(&mut Config)) -> (String, tempfile::TempDir) {
    let root = tempfile::tempdir().unwrap();
    let mut config = Config::for_root(root.path());
    config.cache_dir = root.path().join(".cache");
    f(&mut config);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr: SocketAddr = listener.local_addr().unwrap();
    let state = AppState::new(config, addr).unwrap();
    let router = Router::new()
        .route(
            "/big.txt",
            get(|| async { ([(header::CONTENT_TYPE, "text/plain")], text(BIG)) }),
        )
        .route(
            "/small.txt",
            get(|| async { ([(header::CONTENT_TYPE, "text/plain")], text(500)) }),
        )
        .route(
            "/logo.svg",
            get(|| async { ([(header::CONTENT_TYPE, "image/svg+xml")], text(BIG)) }),
        )
        .route(
            "/photo.png",
            get(|| async { ([(header::CONTENT_TYPE, "image/png")], text(BIG)) }),
        )
        .route(
            "/clip.mp4",
            get(|| async { ([(header::CONTENT_TYPE, "video/mp4")], text(BIG)) }),
        )
        .route(
            "/song.mp3",
            get(|| async { ([(header::CONTENT_TYPE, "audio/mpeg")], text(BIG)) }),
        )
        .route(
            "/a.zip",
            get(|| async { ([(header::CONTENT_TYPE, "application/zip")], text(BIG)) }),
        )
        .route(
            "/f.woff2",
            get(|| async { ([(header::CONTENT_TYPE, "font/woff2")], text(BIG)) }),
        )
        .route(
            "/events",
            get(|| async { ([(header::CONTENT_TYPE, "text/event-stream")], text(BIG)) }),
        )
        .route(
            "/partial",
            get(|| async {
                let mut res = (
                    StatusCode::PARTIAL_CONTENT,
                    [(header::CONTENT_TYPE, "text/plain")],
                    text(BIG),
                )
                    .into_response();
                res.headers_mut().insert(
                    header::CONTENT_RANGE,
                    HeaderValue::from_str(&format!("bytes 0-{}/{}", BIG - 1, BIG * 2)).unwrap(),
                );
                res
            }),
        )
        .route(
            "/encoded",
            get(|| async {
                (
                    [
                        (header::CONTENT_TYPE, "text/plain"),
                        (header::CONTENT_ENCODING, "gzip"),
                    ],
                    text(BIG),
                )
            }),
        );
    let app = serv::layers::apply(router, &state);
    tokio::spawn(serv::server::serve_plain(
        listener,
        app,
        std::future::pending(),
    ));
    (format!("http://{addr}"), root)
}

async fn encoding(url: &str, accept: &str) -> (StatusCode, Option<String>, usize) {
    let res = reqwest::Client::new()
        .get(url)
        .header("accept-encoding", accept)
        .send()
        .await
        .unwrap();
    let status = res.status();
    let enc = res
        .headers()
        .get("content-encoding")
        .map(|v| v.to_str().unwrap().to_string());
    let len = res.bytes().await.unwrap().len();
    (status, enc, len)
}

#[tokio::test]
async fn gzip_and_br_apply_to_large_text() {
    let (url, _root) = spawn_layers(|_| {}).await;
    let (_, enc, len) = encoding(&format!("{url}/big.txt"), "gzip").await;
    assert_eq!(enc.as_deref(), Some("gzip"));
    assert!(len < BIG, "gzip body should be smaller: {len}");
    let (_, enc, len) = encoding(&format!("{url}/big.txt"), "br").await;
    assert_eq!(enc.as_deref(), Some("br"));
    assert!(len < BIG, "br body should be smaller: {len}");
    let (_, enc, len) = encoding(&format!("{url}/big.txt"), "identity").await;
    assert_eq!(enc, None);
    assert_eq!(len, BIG);
    let (_, enc, _) = encoding(&format!("{url}/logo.svg"), "gzip").await;
    assert_eq!(enc.as_deref(), Some("gzip"), "svg is compressible");
}

#[tokio::test]
async fn compression_skips_small_partial_encoded_and_media() {
    let (url, _root) = spawn_layers(|_| {}).await;
    for path in [
        "/small.txt",
        "/photo.png",
        "/clip.mp4",
        "/song.mp3",
        "/a.zip",
        "/f.woff2",
        "/events",
    ] {
        let (status, enc, len) = encoding(&format!("{url}{path}"), "gzip, br").await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert_eq!(enc, None, "{path} must not be compressed");
        assert!(len > 0, "{path}");
    }
    let (status, enc, len) = encoding(&format!("{url}/partial"), "gzip, br").await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(enc, None, "206 must not be compressed");
    assert_eq!(len, BIG);
    let (_, enc, len) = encoding(&format!("{url}/encoded"), "gzip, br").await;
    assert_eq!(enc.as_deref(), Some("gzip"), "existing encoding is kept");
    assert_eq!(len, BIG, "not compressed twice");
}

#[tokio::test]
async fn no_compress_turns_compression_off() {
    let (url, _root) = spawn_layers(|c| c.compress = false).await;
    let (_, enc, len) = encoding(&format!("{url}/big.txt"), "gzip, br").await;
    assert_eq!(enc, None);
    assert_eq!(len, BIG);
}

#[tokio::test]
async fn allowed_hosts_refuses_foreign_host() {
    let s = common::spawn(|c| c.allowed_hosts = Some(vec!["files.example".into()])).await;
    let res = s
        .client
        .get(s.at("/__serv/api/info"))
        .header(header::HOST, "evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        res.json::<serde_json::Value>().await.unwrap()["error"],
        "host_not_allowed"
    );
}

#[tokio::test]
async fn allowed_hosts_is_off_by_default() {
    let s = common::spawn(|_| {}).await;
    let res = s
        .client
        .get(s.at("/__serv/api/info"))
        .header(header::HOST, "evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
async fn allowed_hosts_matches_exact_wildcard_and_builtin_names() {
    for (entry, cases) in [
        (
            "files.example",
            &[
                ("files.example:8080", StatusCode::OK),
                ("FILES.EXAMPLE", StatusCode::OK),
                ("files.example.", StatusCode::OK),
                ("sub.files.example", StatusCode::FORBIDDEN),
                ("127.0.0.1:8080", StatusCode::OK),
                ("[::1]", StatusCode::OK),
                ("localhost", StatusCode::OK),
                ("app.localhost", StatusCode::OK),
            ][..],
        ),
        (
            "*.FILES.EXAMPLE",
            &[
                ("a.files.example", StatusCode::OK),
                ("b.a.files.example", StatusCode::OK),
                ("files.example", StatusCode::FORBIDDEN),
                ("notfiles.example", StatusCode::FORBIDDEN),
            ][..],
        ),
    ] {
        let s = common::spawn(|c| c.allowed_hosts = Some(vec![entry.into()])).await;
        for &(host, status) in cases {
            let res = s
                .client
                .get(s.at("/__serv/api/info"))
                .header(header::HOST, host)
                .send()
                .await
                .unwrap();
            assert_eq!(res.status(), status, "{entry} with {host}");
        }
    }
}

#[tokio::test]
async fn allowed_hosts_covers_router_and_fallback_before_auth() {
    let root = tempfile::tempdir().unwrap();
    let mut config = Config::for_root(root.path());
    config.cache_dir = root.path().join(".cache");
    config.allowed_hosts = Some(vec!["files.example".into()]);
    config.username = Some("alice".into());
    config.password = Some("pw".into());
    config.webdav = true;
    config.proxy = Some("http://127.0.0.1:1".into());
    config.header = vec!["X-Test: present".into()];
    let state = AppState::new(config, None).unwrap();
    let router = serv::app(state);
    for (method, uri, host, status) in [
        (
            "GET",
            "/__serv/api/info",
            Some("evil.example"),
            StatusCode::FORBIDDEN,
        ),
        (
            "GET",
            "/file.txt",
            Some("evil.example"),
            StatusCode::FORBIDDEN,
        ),
        (
            "PROPFIND",
            "/dav/",
            Some("evil.example"),
            StatusCode::FORBIDDEN,
        ),
        (
            "GET",
            "/upstream",
            Some("evil.example"),
            StatusCode::FORBIDDEN,
        ),
        ("GET", "/", None, StatusCode::FORBIDDEN),
        (
            "GET",
            "https://files.example:8080/",
            None,
            StatusCode::UNAUTHORIZED,
        ),
        (
            "GET",
            "https://files.example/",
            Some("evil.example"),
            StatusCode::FORBIDDEN,
        ),
    ] {
        let mut request = axum::http::Request::builder().method(method).uri(uri);
        if let Some(host) = host {
            request = request.header(header::HOST, host);
        }
        let response = router
            .clone()
            .oneshot(request.body(axum::body::Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), status, "{method} {uri} with {host:?}");
        assert_eq!(response.headers()["x-test"], "present");
    }
}

/// Over HTTP/2 the host travels in `:authority` with no `Host` header: the host layer and the
/// `Origin` check both read it, and it survives the prefix rewrite.
#[tokio::test]
async fn anonymous_writes_on_a_listed_host_over_http2() {
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use hyper_util::rt::{TokioExecutor, TokioIo};

    let server = common::spawn(|c| {
        c.write = true;
        c.allowed_hosts = Some(vec!["files.example".into()]);
        c.path_prefix = serv::prefix::PathPrefix::parse("/files").unwrap();
    })
    .await;
    let addr = server.url.split_once("://").unwrap().1;
    let stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let (client, conn) =
        hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(stream))
            .await
            .unwrap();
    let connection = tokio::spawn(conn);

    for (host, origin, name, status, code) in [
        (
            "files.example",
            "http://files.example",
            "made",
            StatusCode::OK,
            None,
        ),
        (
            "evil.example",
            "http://evil.example",
            "evil",
            StatusCode::FORBIDDEN,
            Some("host_not_allowed"),
        ),
        (
            "files.example",
            "http://evil.example",
            "cross",
            StatusCode::FORBIDDEN,
            Some("write_disabled"),
        ),
    ] {
        let request = Request::post(format!("http://{host}/files/__serv/api/fs/mkdir"))
            .header("x-serv-write", "1")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ORIGIN, origin)
            .body(Body::from(
                serde_json::json!({ "path": "/", "name": name }).to_string(),
            ))
            .unwrap();
        let response = client.clone().send_request(request).await.unwrap();
        let got = response.status();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let body = String::from_utf8_lossy(&body);
        assert_eq!(got, status, "{host} from {origin}: {body}");
        if let Some(code) = code {
            assert!(body.contains(code), "{host} from {origin}: {body}");
        }
        assert_eq!(server.path(name).is_dir(), code.is_none(), "{name}");
    }
    connection.abort();
}

#[test]
fn allowed_hosts_validates_entries() {
    let root = tempfile::tempdir().unwrap();
    let mut config = Config::for_root(root.path());
    for bad in [
        "",
        "*",
        "files.*",
        "https://files.example",
        "files.example:8080",
        "files.example/path",
        "a..example",
    ] {
        config.allowed_hosts = Some(vec![bad.into()]);
        let err = config.validate().unwrap_err().to_string();
        assert!(err.contains("--allowed-hosts"), "{bad:?}: {err}");
    }
}

#[tokio::test]
async fn cors_headers_on_and_off() {
    let off = common::spawn(|_| {}).await;
    let res = off
        .client
        .get(off.at("/__serv/api/info"))
        .header("origin", "http://elsewhere.test")
        .send()
        .await
        .unwrap();
    assert!(res.headers().get("access-control-allow-origin").is_none());

    let on = common::spawn(|c| c.cors = Some(vec!["X-Custom".into()])).await;
    let res = on
        .client
        .get(on.at("/__serv/api/info"))
        .header("origin", "http://elsewhere.test")
        .send()
        .await
        .unwrap();
    assert_eq!(res.headers()["access-control-allow-origin"], "*");

    let pre = on
        .client
        .request(reqwest::Method::OPTIONS, on.at("/some/file.txt"))
        .header("origin", "http://elsewhere.test")
        .header("access-control-request-method", "GET")
        .header("access-control-request-headers", "x-custom")
        .send()
        .await
        .unwrap();
    assert!(pre.status().is_success(), "{}", pre.status());
    assert_eq!(pre.headers()["access-control-allow-origin"], "*");
    let methods = pre.headers()["access-control-allow-methods"]
        .to_str()
        .unwrap()
        .to_ascii_uppercase();
    for m in ["GET", "HEAD", "OPTIONS"] {
        assert!(methods.contains(m), "{methods}");
    }
    assert!(!methods.contains("POST"), "{methods}");
    let headers = pre.headers()["access-control-allow-headers"]
        .to_str()
        .unwrap()
        .to_ascii_lowercase();
    assert!(headers.contains("x-custom"), "{headers}");
    assert!(headers.contains("range"), "{headers}");
}

#[tokio::test]
async fn cors_never_on_fs_routes() {
    let s = common::spawn(|c| c.cors = Some(vec![])).await;
    for path in [
        "/__serv/api/fs/mkdir",
        "/__serv/api/fs/rename",
        "/__serv/api/fs/move",
        "/__serv/api/fs/copy",
        "/__serv/api/fs/delete",
    ] {
        let res = s
            .client
            .post(s.at(path))
            .header("origin", "http://evil.test")
            .body("{}")
            .send()
            .await
            .unwrap();
        assert!(
            res.headers().get("access-control-allow-origin").is_none(),
            "{path}"
        );
        let pre = s
            .client
            .request(reqwest::Method::OPTIONS, s.at(path))
            .header("origin", "http://evil.test")
            .header("access-control-request-method", "POST")
            .header("access-control-request-headers", "x-serv-write")
            .send()
            .await
            .unwrap();
        assert!(
            pre.headers().get("access-control-allow-origin").is_none(),
            "preflight on {path}"
        );
    }
    let res = s
        .client
        .put(s.at("/__serv/api/fs/upload?path=/&name=a"))
        .header("origin", "http://evil.test")
        .send()
        .await
        .unwrap();
    assert!(res.headers().get("access-control-allow-origin").is_none());
}

fn basic(user: &str, pass: &str) -> String {
    let token = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pass}"));
    format!("Basic {token}")
}

#[tokio::test]
async fn basic_auth_protects_every_route() {
    let s = common::spawn(|c| {
        c.username = Some("alice".into());
        c.password = Some("s3cret".into());
        c.robots = Some("User-agent: *".into());
    })
    .await;

    for path in [
        "/",
        "/robots.txt",
        "/__serv/api/info",
        "/__serv/assets/app.js",
        "/__serv/livereload",
    ] {
        let res = s.get(path).await;
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(res.headers()["www-authenticate"], "Basic realm=\"serv\"");
        let body: serde_json::Value = res.json().await.unwrap();
        assert_eq!(body["error"], "unauthorized");
    }

    let opt = s
        .client
        .request(reqwest::Method::OPTIONS, s.at("/"))
        .send()
        .await
        .unwrap();
    assert_eq!(opt.status(), StatusCode::UNAUTHORIZED, "OPTIONS");

    for auth in [
        basic("alice", "wrong"),
        basic("bob", "s3cret"),
        basic("alice", "s3cret2"),
        basic("alice", ""),
        "Basic !!!notbase64".into(),
        "Bearer abc".into(),
    ] {
        let res = s
            .client
            .get(s.at("/robots.txt"))
            .header("authorization", &auth)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{auth}");
    }

    let ok = s
        .client
        .get(s.at("/robots.txt"))
        .header("authorization", basic("alice", "s3cret"))
        .send()
        .await
        .unwrap();
    assert_eq!(ok.status(), StatusCode::OK);
    assert_eq!(ok.text().await.unwrap(), "User-agent: *");

    let asset = s
        .client
        .get(s.at("/__serv/assets/app.js"))
        .header("authorization", basic("alice", "s3cret"))
        .send()
        .await
        .unwrap();
    assert_ne!(asset.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn auth_password_may_contain_colons() {
    let s = common::spawn(|c| {
        c.username = Some("u".into());
        c.password = Some("a:b:c".into());
        c.robots = Some("x".into());
    })
    .await;
    let ok = s
        .client
        .get(s.at("/robots.txt"))
        .header("authorization", basic("u", "a:b:c"))
        .send()
        .await
        .unwrap();
    assert_eq!(ok.status(), StatusCode::OK);
}

/// Three users: the `--username` pair, then two `--auth` values (one with a colon in the
/// password).
fn three_users(c: &mut Config) {
    c.username = Some("carol".into());
    c.password = Some("pw3".into());
    c.auth = vec!["alice:pw1".into(), "bob:pw:2".into()];
    c.robots = Some("x".into());
}

#[tokio::test]
async fn every_user_can_sign_in() {
    let s = common::spawn(three_users).await;
    let get = |auth: Option<String>| {
        let s = &s;
        async move {
            let mut req = s.client.get(s.at("/robots.txt"));
            if let Some(a) = auth {
                req = req.header("authorization", a);
            }
            req.send().await.unwrap()
        }
    };

    for (user, pass) in [("alice", "pw1"), ("bob", "pw:2"), ("carol", "pw3")] {
        let res = get(Some(basic(user, pass))).await;
        assert_eq!(res.status(), StatusCode::OK, "{user}");
    }
    for auth in [
        None,
        Some(basic("alice", "pw:2")),
        Some(basic("bob", "pw1")),
        Some(basic("mallory", "pw1")),
        Some(basic("alice", "")),
    ] {
        let res = get(auth.clone()).await;
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{auth:?}");
        assert_eq!(res.headers()["www-authenticate"], "Basic realm=\"serv\"");
    }
}

#[tokio::test]
async fn hashed_and_plain_users_sign_in() {
    let sha256 = Scheme::Sha256.hash(b"pw1");
    let sha512 = Scheme::Sha512.hash(b"pw2");
    let s = common::spawn(|c| {
        c.auth = vec![
            format!("alice:{sha256}"),
            format!("bob:{sha512}"),
            "carol:pw3".into(),
        ];
        c.robots = Some("x".into());
    })
    .await;
    let status = |user: &str, pass: &str| {
        let req = s
            .client
            .get(s.at("/robots.txt"))
            .header("authorization", basic(user, pass));
        async move { req.send().await.unwrap().status() }
    };

    for (user, pass) in [("alice", "pw1"), ("bob", "pw2"), ("carol", "pw3")] {
        assert_eq!(status(user, pass).await, StatusCode::OK, "{user}");
    }
    // The hash string is not the password.
    assert_eq!(status("alice", &sha256).await, StatusCode::UNAUTHORIZED);
    assert_eq!(status("bob", &sha512).await, StatusCode::UNAUTHORIZED);
    for user in ["alice", "bob", "carol"] {
        assert_eq!(
            status(user, "wrong").await,
            StatusCode::UNAUTHORIZED,
            "{user}"
        );
    }
}

#[tokio::test]
async fn no_users_ignores_authorization() {
    let s = common::spawn(|c| c.robots = Some("x".into())).await;
    for auth in ["Bearer x".to_string(), basic("alice", "wrong")] {
        let res = s
            .client
            .get(s.at("/robots.txt"))
            .header("authorization", &auth)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK, "{auth}");
    }
}

/// Sends `req` through `layers::apply` in process, around a route that echoes the request's
/// `Caller` name.
async fn caller_through_layers(
    f: impl FnOnce(&mut Config),
    authorization: Option<String>,
) -> axum::response::Response {
    let root = tempfile::tempdir().unwrap();
    let mut config = Config::for_root(root.path());
    config.cache_dir = root.path().join(".cache");
    f(&mut config);
    let addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
    let state = AppState::new(config, addr).unwrap();
    let router = Router::new().route(
        "/who",
        get(|Extension(caller): Extension<Caller>| async move {
            caller.name().unwrap_or("(anonymous)").to_string()
        }),
    );
    let router = serv::layers::apply(router, &state);
    let mut req = axum::http::Request::builder().uri("/who");
    if let Some(a) = authorization {
        req = req.header(header::AUTHORIZATION, a);
    }
    router
        .oneshot(req.body(axum::body::Body::empty()).unwrap())
        .await
        .unwrap()
}

async fn body_text(res: axum::response::Response) -> String {
    let bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap();
    String::from_utf8(bytes.to_vec()).unwrap()
}

#[tokio::test]
async fn caller_reaches_the_handler_and_the_response() {
    let res = caller_through_layers(three_users, Some(basic("bob", "pw:2"))).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        res.extensions().get::<Caller>(),
        Some(&Caller::User("bob".into()))
    );
    assert_eq!(body_text(res).await, "bob");

    let res = caller_through_layers(|_| {}, None).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.extensions().get::<Caller>(), Some(&Caller::Anonymous));
    assert_eq!(body_text(res).await, "(anonymous)");

    // With no users, the header is not read, even a basic one.
    let res = caller_through_layers(|_| {}, Some(basic("alice", "pw1"))).await;
    assert_eq!(res.extensions().get::<Caller>(), Some(&Caller::Anonymous));
}

#[tokio::test]
async fn failed_sign_in_carries_no_caller() {
    for auth in [None, Some(basic("bob", "wrong"))] {
        let res = caller_through_layers(three_users, auth).await;
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
        assert!(res.extensions().get::<Caller>().is_none());
    }
}

#[tokio::test]
async fn robots_body() {
    let s = common::spawn(|c| c.robots = Some(serv::config::DEFAULT_ROBOTS.into())).await;
    let res = s.get("/robots.txt").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert!(
        res.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/plain")
    );
    assert_eq!(res.text().await.unwrap(), serv::config::DEFAULT_ROBOTS);

    let custom = common::spawn(|c| c.robots = Some("User-agent: *\nAllow: /".into())).await;
    assert_eq!(
        custom.get("/robots.txt").await.text().await.unwrap(),
        "User-agent: *\nAllow: /"
    );
}

#[tokio::test]
async fn tls_serves_with_self_signed_cert() {
    let certs = tempfile::tempdir().unwrap();
    let ck =
        rcgen::generate_simple_self_signed(vec!["127.0.0.1".into(), "localhost".into()]).unwrap();
    let cert_pem = ck.cert.pem();
    let cert_path = certs.path().join("cert.pem");
    let key_path = certs.path().join("key.pem");
    std::fs::write(&cert_path, &cert_pem).unwrap();
    std::fs::write(&key_path, ck.signing_key.serialize_pem()).unwrap();

    let s = common::spawn(|c| {
        c.tls = true;
        c.cert = cert_path.clone();
        c.key = key_path.clone();
        c.robots = Some("tls robots".into());
    })
    .await;
    assert!(s.url.starts_with("https://"), "{}", s.url);

    let client = reqwest::Client::builder()
        .tls_certs_only([reqwest::Certificate::from_pem(cert_pem.as_bytes()).unwrap()])
        .build()
        .unwrap();
    let res = client.get(s.at("/robots.txt")).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await.unwrap(), "tls robots");

    // A client that doesn't trust the cert is refused.
    let untrusted = reqwest::Client::new();
    assert!(untrusted.get(s.at("/robots.txt")).send().await.is_err());
}

#[tokio::test]
async fn tls_shuts_down_gracefully() {
    let certs = tempfile::tempdir().unwrap();
    let ck = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    let mut config = Config::for_root(certs.path());
    config.cert = certs.path().join("cert.pem");
    config.key = certs.path().join("key.pem");
    std::fs::write(&config.cert, ck.cert.pem()).unwrap();
    std::fs::write(&config.key, ck.signing_key.serialize_pem()).unwrap();
    config.tls = true;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let state = AppState::new(config.clone(), addr).unwrap();
    let app = serv::app(state);
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        serv::server::serve_tls(listener, app, &config, async {
            let _ = rx.await;
        })
        .await
    });
    tx.send(()).unwrap();
    let out = tokio::time::timeout(std::time::Duration::from_secs(5), server)
        .await
        .expect("server stops after shutdown")
        .unwrap();
    assert!(out.is_ok(), "{out:?}");
}

#[test]
fn log_line_format() {
    use axum::http::Method;
    let line = serv::layers::log_line(
        "Tue, 01 Dec 2026 18:00:00 GMT",
        None,
        None,
        &Method::GET,
        "/a b.txt?x=1",
        "curl/8",
    );
    assert_eq!(
        line,
        "[Tue, 01 Dec 2026 18:00:00 GMT] \"GET /a b.txt?x=1\" \"curl/8\""
    );
    let line = serv::layers::log_line(
        "d",
        Some("10.0.0.2".parse().unwrap()),
        None,
        &Method::HEAD,
        "/",
        "",
    );
    assert_eq!(line, "[d] 10.0.0.2 \"HEAD /\" \"\"");
    let line = serv::layers::log_line(
        "d",
        Some("10.0.0.2".parse().unwrap()),
        Some("alice"),
        &Method::GET,
        "/a",
        "ua",
    );
    assert_eq!(line, "[d] 10.0.0.2 alice \"GET /a\" \"ua\"");
    let line = serv::layers::log_line("d", None, Some("alice"), &Method::GET, "/a", "ua");
    assert_eq!(line, "[d] alice \"GET /a\" \"ua\"");
}

#[test]
fn log_dates_utc_and_local() {
    use jiff::{
        Timestamp,
        tz::{Offset, TimeZone},
    };
    use serv::layers::{format_local, format_utc};
    // 2026-12-01T18:00:00Z is a Tuesday.
    let t = 1_796_148_000;
    let at = |secs| Timestamp::from_second(secs).unwrap();
    assert_eq!(format_utc(&at(t)), "Tue, 01 Dec 2026 18:00:00 GMT");
    assert_eq!(format_utc(&at(0)), "Thu, 01 Jan 1970 00:00:00 GMT");
    assert_eq!(
        format_utc(&at(951_782_400)),
        "Tue, 29 Feb 2000 00:00:00 GMT"
    );

    let pst = TimeZone::fixed(jiff::tz::offset(-8));
    assert_eq!(
        format_local(&at(t).to_zoned_datetime(pst)),
        "Tue Dec 01 2026 10:00:00 GMT-0800"
    );
    let ist = TimeZone::fixed(Offset::from_seconds(5 * 3600 + 30 * 60).unwrap());
    assert_eq!(
        format_local(&at(t).to_zoned_datetime(ist)),
        "Tue Dec 01 2026 23:30:00 GMT+0530"
    );
    let utc = TimeZone::UTC;
    assert_eq!(
        format_local(&at(t).to_zoned_datetime(utc)),
        "Tue Dec 01 2026 18:00:00 GMT+0000"
    );
}

/// The system-local formatter keeps the `Www Mmm dd yyyy hh:mm:ss GMT+hhmm` layout.
#[test]
fn local_log_date_layout() {
    let s = serv::layers::format_local(&jiff::ZonedDateTime::now());
    let b = s.as_bytes();
    assert_eq!(s.len(), 33, "{s}");
    for (i, c) in [
        (3, b' '),
        (7, b' '),
        (10, b' '),
        (15, b' '),
        (18, b':'),
        (21, b':'),
        (24, b' '),
    ] {
        assert_eq!(b[i], c, "{s}");
    }
    assert_eq!(&s[25..28], "GMT", "{s}");
    assert!(matches!(b[28], b'+' | b'-'), "{s}");
    for i in [8, 9, 11, 12, 13, 14, 16, 17, 19, 20, 22, 23, 29, 30, 31, 32] {
        assert!(b[i].is_ascii_digit(), "{s}");
    }
    let days = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    assert!(days.contains(&&s[..3]), "{s}");
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    assert!(months.contains(&&s[4..7]), "{s}");
}

#[test]
fn compressible_types() {
    use serv::layers::compressible_type;
    assert!(compressible_type("text/html; charset=utf-8"));
    assert!(compressible_type("application/json"));
    assert!(compressible_type("image/svg+xml"));
    assert!(!compressible_type("image/jpeg"));
    assert!(!compressible_type("video/webm"));
    assert!(!compressible_type("audio/ogg"));
    assert!(!compressible_type("application/zip"));
    assert!(!compressible_type("font/woff2"));
    assert!(!compressible_type("text/event-stream"));
}

#[tokio::test]
async fn request_log_does_not_disturb_responses() {
    for utc in [false, true] {
        let s = common::spawn(|c| {
            c.silent = false;
            c.log_ip = true;
            c.utc = utc;
            c.robots = Some("logged".into());
        })
        .await;
        let res = s.get("/robots.txt").await;
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.text().await.unwrap(), "logged");
    }
}

/// Kills the child when dropped, so a failed assertion can't leave a server running.
struct KillOnDrop(std::process::Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Reads lines from the server's stdout until one satisfies `pred`, or fails after a deadline
/// so a missing line can't hang the test.
fn wait_for_line(
    rx: &std::sync::mpsc::Receiver<String>,
    seen: &mut Vec<String>,
    what: &str,
    pred: impl Fn(&str) -> bool,
) -> String {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        match rx.recv_timeout(left) {
            Ok(line) => {
                seen.push(line.clone());
                if pred(&line) {
                    return line;
                }
            }
            Err(e) => panic!("no line for {what} ({e}); stdout so far: {seen:#?}"),
        }
    }
}

/// `--auth` from the command line to the name in the request log. The log goes to stdout, which
/// an in-process test can't read, so this runs the real binary.
#[tokio::test]
async fn auth_flags_name_the_user_in_the_request_log() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::time::Duration;

    let root = tempfile::tempdir().unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_serv"))
        .env_remove("SERV_USERNAME")
        .env_remove("SERV_PASSWORD")
        .args(["-a", "127.0.0.1", "-p", "0", "--no-qr"])
        .args(["--auth", "alice:pw1", "--auth", "bob:pw2"])
        .arg(root.path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut child = KillOnDrop(child);

    let stdout = child.0.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });

    let mut seen = Vec::new();
    let banner = wait_for_line(&rx, &mut seen, "the banner's Local line", |l| {
        l.trim_start().starts_with("Local:")
    });
    let base = banner
        .trim_start()
        .trim_start_matches("Local:")
        .trim()
        .trim_end_matches('/')
        .to_string();
    assert!(base.starts_with("http://127.0.0.1:"), "{banner}");

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .unwrap();

    let res = client
        .get(format!("{base}/"))
        .basic_auth("alice", Some("pw1"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    wait_for_line(&rx, &mut seen, "alice's request", |l| {
        l.contains(" alice \"GET /")
    });

    let res = client
        .get(format!("{base}/"))
        .basic_auth("bob", Some("pw2"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    wait_for_line(&rx, &mut seen, "bob's request", |l| {
        l.contains(" bob \"GET /")
    });

    let res = client.get(format!("{base}/")).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    let line = wait_for_line(&rx, &mut seen, "the refused request", |l| {
        l.contains("] \"GET /")
    });
    assert!(!line.contains("alice") && !line.contains("bob"), "{line}");

    // A health probe needs no login and is logged like any other request, without a name.
    let res = client
        .get(format!("{base}/__serv/health"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let line = wait_for_line(&rx, &mut seen, "the health probe", |l| {
        l.contains("\"GET /__serv/health")
    });
    assert!(!line.contains("alice") && !line.contains("bob"), "{line}");
}

/// A signed-in request that is dropped before serv answers is still logged with its name, so
/// it doesn't look like a refused login. Here the `-P` upstream accepts the connection and
/// never answers, and the client gives up.
#[tokio::test]
async fn dropped_signed_in_request_is_logged_with_its_name() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::time::Duration;

    // Holds every connection open without replying.
    let stalled = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream = format!("http://{}", stalled.local_addr().unwrap());
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((conn, _)) = stalled.accept().await {
            held.push(conn);
        }
    });

    let root = tempfile::tempdir().unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_serv"))
        .env_remove("SERV_USERNAME")
        .env_remove("SERV_PASSWORD")
        .args(["-a", "127.0.0.1", "-p", "0", "--no-qr"])
        .args(["--auth", "alice:pw1", "-P", &upstream])
        .arg(root.path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut child = KillOnDrop(child);

    let stdout = child.0.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });

    let mut seen = Vec::new();
    let banner = wait_for_line(&rx, &mut seen, "the banner's Local line", |l| {
        l.trim_start().starts_with("Local:")
    });
    let base = banner
        .trim_start()
        .trim_start_matches("Local:")
        .trim()
        .trim_end_matches('/')
        .to_string();
    assert!(base.starts_with("http://127.0.0.1:"), "{banner}");

    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(500))
        .build()
        .unwrap();
    let err = client
        .get(format!("{base}/no-such-file"))
        .basic_auth("alice", Some("pw1"))
        .send()
        .await
        .unwrap_err();
    assert!(err.is_timeout(), "{err}");
    // Close the connection now: the wait below blocks this thread, and the runtime has to run
    // the connection task for the socket to close.
    drop(client);
    tokio::time::sleep(Duration::from_millis(200)).await;
    wait_for_line(&rx, &mut seen, "the dropped request", |l| {
        l.contains(" alice \"GET /no-such-file\"")
    });
}

/// Runs the binary with `--random-route` and `extra` args, makes two requests under the route and
/// returns the route (from the banner) and the log lines for those requests.
async fn route_log(extra: &[&str]) -> (String, Vec<String>) {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::time::Duration;

    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("a.txt"), "x").unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_serv"))
        .args(["-a", "127.0.0.1", "-p", "0", "--no-qr", "--random-route"])
        .args(extra)
        .arg(root.path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut child = KillOnDrop(child);
    let stdout = child.0.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });

    let mut seen = Vec::new();
    let banner = wait_for_line(&rx, &mut seen, "the banner's Local line", |l| {
        l.trim_start().starts_with("Local:")
    });
    let base = banner
        .trim_start()
        .trim_start_matches("Local:")
        .trim()
        .trim_end_matches('/')
        .to_string();
    let route = base.rsplit('/').next().unwrap().to_string();
    assert_eq!(route.len(), 32, "{banner}");

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .unwrap();
    for path in ["a.txt", "missing"] {
        client
            .get(format!("{base}/{path}"))
            .header("referer", format!("{base}/"))
            .send()
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap();
    }
    let mut lines = Vec::new();
    for want in ["a.txt", "missing"] {
        lines.push(wait_for_line(&rx, &mut seen, want, |l| l.contains(want)));
    }
    (route, lines)
}

/// The `--random-route` secret is the one thing the banner shows and the log must not.
#[tokio::test]
async fn request_log_masks_the_random_route() {
    let (route, lines) = route_log(&[]).await;
    for line in &lines {
        assert!(line.contains("/***/"), "{line}");
        assert!(!line.contains(&route), "{line}");
    }

    let (route, lines) = route_log(&["--log-format", "json"]).await;
    for line in &lines {
        assert!(!line.contains(&route), "{line}");
        let json: serde_json::Value = serde_json::from_str(line).unwrap();
        assert!(json["request_uri"].as_str().unwrap().starts_with("/***/"));
        assert!(json["http_referer"].as_str().unwrap().contains("/***/"));
    }
}
