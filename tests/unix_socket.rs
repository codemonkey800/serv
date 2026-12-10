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
