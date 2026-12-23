#![cfg(unix)]
//! The proxy header over a Unix socket, whose peers have no address: it is believed only with
//! `--trusted-proxy unix`, and that says nothing about the TCP listeners beside it.
//!
//! `alice` has a password and `bob` has none. Anyone may read `/`; `/private` is closed to all
//! but the two of them.

mod common;

use std::path::Path;

use reqwest::header::HOST;
use reqwest::{Client, Method, RequestBuilder, Response, StatusCode};
use serde_json::{Value, json};
use serv::access::FileRule;
use serv::bind::{BindAddr, Listener, bind_sockets};
use serv::config::Config;
use serv::trusted_proxy::TrustedProxy;

use common::snapshot;

const HEADER: &str = "X-Forwarded-User";
const ALICE: (&str, &str) = ("alice", "pw-a");

struct Server {
    root: tempfile::TempDir,
    /// The cache and the socket live here.
    _dirs: [tempfile::TempDir; 2],
    /// Sends every request over the socket.
    socket: Client,
    /// The base URL of the TCP listener, when there is one.
    tcp: Option<String>,
}

fn config_in(root: &Path, trusted: &str) -> Config {
    let mut c = Config::for_root(root);
    c.auth_header = Some(HEADER.into());
    c.trusted_proxy = vec![trusted.parse().expect("a proxy entry")];
    c.auth = vec!["alice:pw-a".into(), "bob".into()];
    c.file_access = vec![
        FileRule::new("/", &[("anyone", "read"), ("bob", "all"), ("alice", "all")]),
        FileRule::new("/private", &[("bob", "all"), ("alice", "all")]),
    ];
    c
}

/// Serves on a Unix socket, and on `127.0.0.1` as well when `with_tcp`, believing `trusted`.
async fn serve(trusted: &str, with_tcp: bool) -> Server {
    let [root, cache, dir] = [(); 3].map(|()| tempfile::tempdir().expect("temp folder"));
    std::fs::create_dir(root.path().join("private")).expect("create a rule folder");
    std::fs::write(root.path().join("a.txt"), "a").expect("write");
    std::fs::write(root.path().join("private/s.txt"), "s").expect("write");

    let path = dir.path().join("s.sock");
    let mut config = config_in(root.path(), trusted);
    config.cache_dir = cache.path().to_path_buf();
    // `validate` reads the addresses, so they are the ones really bound.
    config.address = vec![BindAddr::Unix(path.clone())];
    let mut listeners = bind_sockets(&config.address).expect("bind the socket");
    let mut tcp = None;
    if with_tcp {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        config.address.push(BindAddr::Ip(addr.ip()));
        listeners.push(Listener::from(listener));
        tcp = Some(format!("http://{addr}"));
    }
    config.validate().expect("test config must validate");
    tokio::spawn(async move {
        if let Err(e) = serv::serve_all(listeners, config).await {
            eprintln!("test server exited: {e:#}");
        }
    });
    Server {
        root,
        _dirs: [cache, dir],
        socket: Client::builder()
            .unix_socket(path)
            .build()
            .expect("a socket client"),
        tcp,
    }
}

impl Server {
    fn over_socket(&self, method: Method, path: &str) -> RequestBuilder {
        self.socket
            .request(method, format!("http://localhost{path}"))
    }

    fn over_tcp(&self, method: Method, path: &str) -> RequestBuilder {
        let url = self.tcp.as_ref().expect("a TCP listener");
        Client::new().request(method, format!("{url}{path}"))
    }

    fn get(&self, path: &str) -> RequestBuilder {
        self.over_socket(Method::GET, path)
    }
}

/// An API `mkdir` of `name` at the root, sent with `req`.
fn mkdir(req: RequestBuilder, name: &str) -> RequestBuilder {
    req.header("x-serv-write", "1")
        .json(&json!({"path": "/", "name": name}))
}

async fn send(req: RequestBuilder) -> Response {
    req.send().await.expect("send")
}

/// Checks that `res` is the JSON refusal `code` with `status`.
async fn assert_error(res: Response, status: StatusCode, code: &str, what: &str) {
    assert_eq!(res.status(), status, "{what}");
    let body: Value = res.json().await.expect("a JSON body");
    assert_eq!(body["error"], code, "{what}");
}

async fn assert_header_refused(res: Response, what: &str) {
    assert_error(res, StatusCode::FORBIDDEN, "auth_header_refused", what).await;
}

/// Checks that `res` is `bob`'s view of the closed folder.
async fn assert_is_bob(res: Response) {
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await.unwrap(), "s");
}

#[tokio::test]
async fn with_the_opt_in_the_socket_is_the_proxy() {
    let s = serve("unix", false).await;
    assert_is_bob(send(s.get("/private/s.txt").header(HEADER, "bob")).await).await;
    let res = send(s.get("/__serv/api/info").header(HEADER, "bob")).await;
    assert_eq!(res.json::<Value>().await.unwrap()["user"], "bob");

    let res = send(s.get("/a.txt").header(HEADER, "carol")).await;
    assert_header_refused(res, "carol").await;
    let res = send(s.get("/a.txt").header(HEADER, "bob").header(HEADER, "bob")).await;
    assert_header_refused(res, "twice").await;

    assert_eq!(send(s.get("/a.txt")).await.status(), StatusCode::OK);
    let res = send(s.get("/private/s.txt")).await;
    assert_error(res, StatusCode::UNAUTHORIZED, "unauthorized", "no header").await;
}

#[tokio::test]
async fn without_the_opt_in_the_socket_is_a_stranger() {
    let s = serve("127.0.0.1", true).await;
    let req = s.over_tcp(Method::GET, "/private/s.txt");
    assert_is_bob(send(req.header(HEADER, "bob")).await).await;

    let before = snapshot(s.root.path());
    let res = send(s.get("/private/s.txt").header(HEADER, "bob")).await;
    assert_header_refused(res, "a read").await;
    let req = s.over_socket(Method::POST, "/__serv/api/fs/mkdir");
    let res = send(mkdir(req, "n").header(HEADER, "bob")).await;
    assert_header_refused(res, "a write").await;
    assert_eq!(snapshot(s.root.path()), before);

    // The socket itself works.
    assert_eq!(send(s.get("/a.txt")).await.status(), StatusCode::OK);
    let res = send(s.get("/private/s.txt").basic_auth(ALICE.0, Some(ALICE.1))).await;
    assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
async fn trusting_the_socket_trusts_no_address() {
    let s = serve("unix", true).await;
    assert_is_bob(send(s.get("/private/s.txt").header(HEADER, "bob")).await).await;

    let before = snapshot(s.root.path());
    let req = s.over_tcp(Method::GET, "/private/s.txt");
    assert_header_refused(send(req.header(HEADER, "bob")).await, "a read").await;
    let req = s.over_tcp(Method::POST, "/__serv/api/fs/mkdir");
    let res = send(mkdir(req, "n").header(HEADER, "bob")).await;
    assert_header_refused(res, "a write").await;
    assert_eq!(snapshot(s.root.path()), before);
}

#[tokio::test]
async fn a_lockout_on_the_socket_leaves_header_sign_ins_working() {
    let s = serve("unix", false).await;
    for i in 0..10 {
        let res = send(s.get("/a.txt").basic_auth(ALICE.0, Some("no"))).await;
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "attempt {i}");
    }
    let res = send(s.get("/a.txt").basic_auth(ALICE.0, Some(ALICE.1))).await;
    assert_error(res, StatusCode::TOO_MANY_REQUESTS, "too_many_attempts", "").await;
    assert_is_bob(send(s.get("/private/s.txt").header(HEADER, "bob")).await).await;
}

#[tokio::test]
async fn writes_over_the_socket_keep_the_header_off_the_raw_door() {
    let s = serve("unix", false).await;
    let before = snapshot(s.root.path());
    let put = s.over_socket(Method::PUT, "/new.txt").body("new");
    let res = send(put.header(HEADER, "bob")).await;
    assert_error(res, StatusCode::UNAUTHORIZED, "unauthorized", "raw PUT").await;
    // A socket is not a browser, but the host check is the same for every header identity.
    let req = s.over_socket(Method::POST, "/__serv/api/fs/mkdir");
    for req in [mkdir(req, "n"), s.get("/private/s.txt")] {
        let res = send(req.header(HOST, "files.example").header(HEADER, "bob")).await;
        assert_error(res, StatusCode::FORBIDDEN, "host_not_allowed", "a hostname").await;
    }
    assert_eq!(snapshot(s.root.path()), before);

    let req = s.over_socket(Method::POST, "/__serv/api/fs/mkdir");
    let res = send(mkdir(req, "n").header(HEADER, "bob")).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert!(s.root.path().join("n").is_dir());

    let put = s.over_socket(Method::PUT, "/new.txt").body("new");
    let res = send(put.basic_auth(ALICE.0, Some(ALICE.1))).await;
    assert_eq!(res.status(), StatusCode::CREATED);
}

/// What `validate` says about a server that trusts `trusted` and listens on `address`.
fn startup_error(trusted: &str, address: BindAddr) -> String {
    let root = tempfile::tempdir().expect("temp root");
    let mut config = config_in(root.path(), trusted);
    // The `/private` rule needs its folder.
    std::fs::create_dir(root.path().join("private")).expect("create a rule folder");
    config.address = vec![address];
    format!("{:#}", config.validate().expect_err("refused at startup"))
}

#[test]
fn startup_needs_a_listener_that_the_proxy_could_reach() {
    let socket = BindAddr::Unix("/run/serv.sock".into());
    let error = startup_error("127.0.0.1", socket);
    assert!(error.contains("only on Unix sockets"), "{error}");

    let loopback = BindAddr::Ip("127.0.0.1".parse().unwrap());
    let error = startup_error(&TrustedProxy::Unix.to_string(), loopback);
    assert!(error.contains("no unix: address"), "{error}");
}
