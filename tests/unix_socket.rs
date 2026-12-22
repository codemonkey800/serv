#![cfg(unix)]
//! Binding a Unix socket: its mode, stale-socket replacement, and cleanup on drop.

use std::{
    fs,
    io::ErrorKind,
    os::unix::{fs::PermissionsExt, net::UnixListener as StdUnixListener},
    path::{Path, PathBuf},
};

use serv::bind::{BindAddr, Listener, SOCKET_MODE, UnixSocket, bind_sockets};

/// A fresh temp dir and a short socket path inside it (macOS temp paths are long, and socket
/// paths are limited to about 100 bytes).
fn sock_in(dir: &tempfile::TempDir, name: &str) -> PathBuf {
    dir.path().join(name)
}

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().permissions().mode() & 0o777
}

#[tokio::test]
async fn fresh_bind_creates_a_socket_with_mode_660() {
    let dir = tempfile::tempdir().unwrap();
    let path = sock_in(&dir, "s.sock");
    let _sock = UnixSocket::bind(&path).unwrap();
    assert_eq!(mode(&path), 0o660);
    assert_eq!(SOCKET_MODE, 0o660);
}

#[tokio::test]
async fn stale_socket_is_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let path = sock_in(&dir, "s.sock");
    drop(StdUnixListener::bind(&path).unwrap());
    assert!(path.exists(), "the file stays after the listener is gone");

    let sock = UnixSocket::bind(&path).expect("a stale socket is replaced");
    assert_eq!(mode(&path), 0o660);
    // The new socket accepts connections.
    let client = tokio::net::UnixStream::connect(&path).await.unwrap();
    let (_accepted, _) = sock.listener().accept().await.unwrap();
    drop(client);
}

#[tokio::test]
async fn live_socket_is_an_error_and_keeps_working() {
    let dir = tempfile::tempdir().unwrap();
    let path = sock_in(&dir, "s.sock");
    let live = StdUnixListener::bind(&path).unwrap();

    let err = UnixSocket::bind(&path).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::AddrInUse, "{err}");
    assert!(err.to_string().contains("another process"), "{err}");

    // The other listener is untouched and still accepts.
    let _client = std::os::unix::net::UnixStream::connect(&path).unwrap();
    live.accept().unwrap();
}

#[tokio::test]
async fn regular_file_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = sock_in(&dir, "s.sock");
    fs::write(&path, "precious").unwrap();

    let err = UnixSocket::bind(&path).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::AlreadyExists, "{err}");
    assert!(err.to_string().contains("not a socket"), "{err}");
    assert_eq!(fs::read_to_string(&path).unwrap(), "precious");
}

#[tokio::test]
async fn folder_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = sock_in(&dir, "s.sock");
    fs::create_dir(&path).unwrap();
    fs::write(path.join("inner"), "x").unwrap();

    let err = UnixSocket::bind(&path).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::AlreadyExists, "{err}");
    assert_eq!(fs::read_to_string(path.join("inner")).unwrap(), "x");
}

#[tokio::test]
async fn symlink_to_a_socket_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let target = sock_in(&dir, "t.sock");
    let link = sock_in(&dir, "l.sock");
    // A stale target: following the link would let serv remove it.
    drop(StdUnixListener::bind(&target).unwrap());
    std::os::unix::fs::symlink(&target, &link).unwrap();

    let err = UnixSocket::bind(&link).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::AlreadyExists, "{err}");
    assert!(
        fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(fs::symlink_metadata(&target).is_ok());
}

#[tokio::test]
async fn missing_parent_folder_is_not_found() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nope").join("s.sock");
    let err = UnixSocket::bind(&path).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::NotFound, "{err}");
}

#[tokio::test]
async fn dropping_the_socket_removes_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = sock_in(&dir, "s.sock");
    let sock = UnixSocket::bind(&path).unwrap();
    assert!(path.exists());
    drop(sock);
    assert!(!path.exists());
}

#[tokio::test]
async fn the_guard_leaves_a_replacement_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = sock_in(&dir, "s.sock");
    let sock = UnixSocket::bind(&path).unwrap();
    fs::remove_file(&path).unwrap();
    fs::write(&path, "not mine").unwrap();
    drop(sock);
    assert_eq!(fs::read_to_string(&path).unwrap(), "not mine");
}

#[tokio::test]
async fn the_guard_leaves_another_socket_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = sock_in(&dir, "s.sock");
    let sock = UnixSocket::bind(&path).unwrap();
    fs::remove_file(&path).unwrap();
    let _other = StdUnixListener::bind(&path).unwrap();
    drop(sock);
    assert!(
        path.exists(),
        "a different socket at the path is not removed"
    );
}

#[tokio::test]
async fn bind_sockets_binds_only_the_sockets() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (sock_in(&dir, "a.sock"), sock_in(&dir, "b.sock"));
    let addrs = vec![
        BindAddr::Ip("127.0.0.1".parse().unwrap()),
        BindAddr::Unix(a.clone()),
        BindAddr::Unix(b.clone()),
    ];
    let listeners = bind_sockets(&addrs).unwrap();
    assert_eq!(listeners.len(), 2);
    assert!(matches!(listeners[0], Listener::Unix(_)));
    assert_eq!(listeners[0].addr().unwrap(), BindAddr::Unix(a.clone()));
    assert_eq!(listeners[1].addr().unwrap(), BindAddr::Unix(b.clone()));
    assert_eq!(listeners[0].tcp_addr().unwrap(), None);
    assert!(a.exists() && b.exists());
}

#[tokio::test]
async fn bind_sockets_failure_removes_the_sockets_made_before_it() {
    let dir = tempfile::tempdir().unwrap();
    let (first, second) = (sock_in(&dir, "a.sock"), sock_in(&dir, "b.sock"));
    fs::write(&second, "in the way").unwrap();
    let addrs = vec![
        BindAddr::Unix(first.clone()),
        BindAddr::Unix(second.clone()),
    ];

    let err = bind_sockets(&addrs).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::AlreadyExists);
    let text = err.to_string();
    assert!(text.contains("unix:"), "{text}");
    assert!(text.contains(second.to_str().unwrap()), "{text}");
    assert!(!first.exists(), "the first socket is removed again");
    assert_eq!(fs::read_to_string(&second).unwrap(), "in the way");
}

// ---- Serving on the socket ----

use std::time::Duration;

use serv::config::Config;

/// A config over a fresh root and cache folder.
fn config_in(root: &tempfile::TempDir, cache: &tempfile::TempDir) -> Config {
    let mut config = Config::for_root(root.path());
    config.cache_dir = cache.path().to_path_buf();
    config
}

/// A client that sends every request over the socket at `path`.
fn socket_client(path: &Path) -> reqwest::Client {
    reqwest::Client::builder()
        .unix_socket(path)
        .build()
        .unwrap()
}

#[tokio::test]
async fn round_trip_over_the_socket() {
    let (root, cache, dir) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    fs::write(root.path().join("hello.txt"), "hello over a socket").unwrap();
    let path = sock_in(&dir, "s.sock");
    let config = config_in(&root, &cache);
    let listeners = bind_sockets(&[BindAddr::Unix(path.clone())]).unwrap();
    let server = tokio::spawn(serv::serve_all(listeners, config));

    let client = socket_client(&path);
    let res = client
        .get("http://localhost/__serv/health")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(res.text().await.unwrap(), "ok");

    let res = client
        .get("http://localhost/hello.txt")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(res.text().await.unwrap(), "hello over a socket");
    server.abort();
}

#[tokio::test]
async fn anonymous_writes_on_a_listed_host_work_over_the_socket() {
    let (root, cache, dir) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    let path = sock_in(&dir, "s.sock");
    let mut config = config_in(&root, &cache);
    config.write = true;
    config.allowed_hosts = Some(vec!["files.example".into()]);
    let listeners = bind_sockets(&[BindAddr::Unix(path.clone())]).unwrap();
    let server = tokio::spawn(serv::serve_all(listeners, config));

    // The client takes `Host` from the URL.
    let client = socket_client(&path);
    let mkdir = |client: &reqwest::Client, host: &str, name: &str| {
        client
            .post(format!("http://{host}/__serv/api/fs/mkdir"))
            .json(&serde_json::json!({ "path": "/", "name": name }))
    };

    let res = mkdir(&client, "files.example", "made")
        .header("x-serv-write", "1")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    assert!(root.path().join("made").is_dir());

    let res = mkdir(&client, "evil.example", "evil")
        .header("x-serv-write", "1")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 403);
    let body: serde_json::Value = res.json().await.unwrap();
    assert_eq!(body["error"], "host_not_allowed");
    assert!(!root.path().join("evil").exists());

    let res = mkdir(&client, "files.example", "unmarked")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 403);
    let body: serde_json::Value = res.json().await.unwrap();
    assert_eq!(body["error"], "write_disabled");
    assert!(!root.path().join("unmarked").exists());

    // Without `--allowed-hosts`, only a literal host takes a write that isn't signed in.
    let (root, cache) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let path = sock_in(&dir, "unlisted.sock");
    let mut config = config_in(&root, &cache);
    config.write = true;
    let listeners = bind_sockets(&[BindAddr::Unix(path.clone())]).unwrap();
    let unlisted = tokio::spawn(serv::serve_all(listeners, config));
    let client = socket_client(&path);

    let res = mkdir(&client, "files.example", "refused")
        .header("x-serv-write", "1")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 403);
    let body: serde_json::Value = res.json().await.unwrap();
    assert_eq!(body["error"], "write_disabled");
    assert!(!root.path().join("refused").exists());

    let res = mkdir(&client, "localhost", "local")
        .header("x-serv-write", "1")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    assert!(root.path().join("local").is_dir());

    server.abort();
    unlisted.abort();
}

#[tokio::test]
async fn info_over_a_socket_only_server_has_no_lan_urls() {
    let (root, cache, dir) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    let path = sock_in(&dir, "s.sock");
    let listeners = bind_sockets(&[BindAddr::Unix(path.clone())]).unwrap();
    let server = tokio::spawn(serv::serve_all(listeners, config_in(&root, &cache)));

    let res = socket_client(&path)
        .get("http://localhost/__serv/api/info")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let info: serde_json::Value = res.json().await.unwrap();
    assert_eq!(info["lanUrls"], serde_json::json!([]));
    server.abort();
}

#[tokio::test]
async fn a_single_file_is_served_over_a_socket() {
    let (root, cache, dir) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    fs::write(root.path().join("report.txt"), "just this file").unwrap();
    fs::write(root.path().join("secret.txt"), "decoy").unwrap();
    let path = sock_in(&dir, "s.sock");
    let mut config = config_in(&root, &cache);
    config.root = root.path().join("report.txt");
    config.validate().unwrap();
    let listeners = bind_sockets(&[BindAddr::Unix(path.clone())]).unwrap();
    let server = tokio::spawn(serv::serve_all(listeners, config));

    let client = socket_client(&path);
    for url in ["http://localhost/", "http://localhost/report.txt"] {
        let res = client.get(url).send().await.unwrap();
        assert_eq!(res.status(), 200, "{url}");
        assert_eq!(res.text().await.unwrap(), "just this file", "{url}");
    }
    let res = client
        .get("http://localhost/secret.txt")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 404);

    let info: serde_json::Value = client
        .get("http://localhost/__serv/api/info")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(info["lanUrls"], serde_json::json!([]));
    assert_eq!(info["rootName"], "report.txt");
    assert_eq!(info["file"]["path"], "/report.txt");
    server.abort();
}

#[tokio::test]
async fn one_server_answers_on_tcp_and_on_a_socket() {
    let (root, cache, dir) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    let path = sock_in(&dir, "s.sock");
    let mut config = config_in(&root, &cache);
    config.port = Some(0);
    config.address = vec![
        BindAddr::Ip("127.0.0.1".parse().unwrap()),
        BindAddr::Unix(path.clone()),
    ];
    let mut listeners: Vec<Listener> = serv::server::bind(&config)
        .await
        .unwrap()
        .into_iter()
        .map(Listener::from)
        .collect();
    listeners.extend(bind_sockets(&config.address).unwrap());
    let port = listeners[0].tcp_addr().unwrap().unwrap().port();
    let server = tokio::spawn(serv::serve_all(listeners, config));

    let tcp = reqwest::get(format!("http://127.0.0.1:{port}/__serv/health"))
        .await
        .unwrap();
    assert_eq!(tcp.text().await.unwrap(), "ok");
    let unix = socket_client(&path)
        .get("http://localhost/__serv/health")
        .send()
        .await
        .unwrap();
    assert_eq!(unix.text().await.unwrap(), "ok");
    server.abort();
}

#[tokio::test]
async fn graceful_shutdown_removes_the_socket() {
    let (root, cache, dir) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    let path = sock_in(&dir, "s.sock");
    let app = {
        let state = serv::state::AppState::new(config_in(&root, &cache), None).unwrap();
        serv::app(state)
    };
    let socket = UnixSocket::bind(&path).unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(socket.serve(app, async {
        let _ = rx.await;
    }));

    // It serves before the signal.
    let res = socket_client(&path)
        .get("http://localhost/__serv/health")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    assert!(path.exists());

    tx.send(()).unwrap();
    let out = tokio::time::timeout(Duration::from_secs(5), server)
        .await
        .expect("server stops after shutdown")
        .unwrap();
    assert!(out.is_ok(), "{out:?}");
    assert!(!path.exists(), "the socket is removed on shutdown");
}

#[tokio::test]
async fn aborting_serve_all_removes_the_socket() {
    let (root, cache, dir) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    let path = sock_in(&dir, "s.sock");
    let listeners = bind_sockets(&[BindAddr::Unix(path.clone())]).unwrap();
    let server = tokio::spawn(serv::serve_all(listeners, config_in(&root, &cache)));
    let res = socket_client(&path)
        .get("http://localhost/__serv/health")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);

    server.abort();
    assert!(server.await.unwrap_err().is_cancelled());
    assert!(
        !path.exists(),
        "the socket is removed when the task is dropped"
    );
}

#[tokio::test]
async fn tls_with_a_socket_is_refused() {
    let (root, cache, dir) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    let ck = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let mut config = config_in(&root, &cache);
    config.cert = dir.path().join("cert.pem");
    config.key = dir.path().join("key.pem");
    fs::write(&config.cert, ck.cert.pem()).unwrap();
    fs::write(&config.key, ck.signing_key.serialize_pem()).unwrap();
    config.tls = true;

    let path = sock_in(&dir, "s.sock");
    let listeners = bind_sockets(&[BindAddr::Unix(path.clone())]).unwrap();
    let err = serv::serve_all(listeners, config).await.unwrap_err();
    assert!(err.to_string().contains("--tls"), "{err:#}");
    assert!(!path.exists(), "the socket is removed again");
}

#[test]
fn binary_refuses_a_regular_file_at_the_socket_path() {
    let (root, dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let file = dir.path().join("precious");
    fs::write(&file, "keep me").unwrap();

    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_serv"));
    for (k, _) in std::env::vars().filter(|(k, _)| k.starts_with("SERV_")) {
        cmd.env_remove(k);
    }
    // No `-o`: it would open a browser if the bind unexpectedly worked.
    let out = cmd
        .arg("-a")
        .arg(format!("unix:{}", file.display()))
        .arg(root.path())
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("not a socket"), "{stderr}");
    assert_eq!(fs::read_to_string(&file).unwrap(), "keep me");
}
