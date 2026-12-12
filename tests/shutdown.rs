#![cfg(unix)]
//! Stopping the real binary: SIGTERM and SIGINT both end serv cleanly, remove a Unix socket, and
//! never wait longer than the drain limit for a request that won't finish.

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    time::{Duration, Instant},
};

/// The drain limit in `src/lib.rs` (`SHUTDOWN_GRACE`).
const GRACE: Duration = Duration::from_secs(5);

/// A running `serv` that is killed when the test ends, however it ends.
struct Serv {
    child: Child,
    /// The port from the banner's `Local:` line; `None` for a socket-only server.
    port: Option<u16>,
}

impl Drop for Serv {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Serv {
    fn start(args: &[&str], dir: &Path) -> Serv {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_serv"));
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("SERV_") {
                cmd.env_remove(key);
            }
        }
        let mut child = cmd
            .args(args)
            .arg(dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn serv");
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let mut port = None;
        let deadline = Instant::now() + Duration::from_secs(20);
        // The banner ends with "Hit Ctrl-C to stop."; the server is serving by then.
        while Instant::now() < deadline {
            let Some(Ok(line)) = lines.next() else { break };
            if let Some(url) = line.trim().strip_prefix("Local:") {
                let url = url.trim();
                port = url
                    .rsplit(':')
                    .next()
                    .and_then(|p| p.trim_end_matches('/').parse().ok());
            }
            if line.contains("Ctrl-C") {
                break;
            }
        }
        // Keep draining stdout so serv is never blocked on a full pipe.
        std::thread::spawn(move || for _ in lines {});
        Serv { child, port }
    }

    fn pid(&self) -> u32 {
        self.child.id()
    }

    fn signal(&self, name: &str) {
        let status = Command::new("kill")
            .arg(format!("-{name}"))
            .arg(self.pid().to_string())
            .status()
            .expect("run kill");
        assert!(status.success(), "kill -{name} failed");
    }

    /// Waits for the process to exit; panics after `limit`.
    fn wait_within(&mut self, limit: Duration) -> (ExitStatus, Duration) {
        let start = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().expect("try_wait") {
                return (status, start.elapsed());
            }
            assert!(
                start.elapsed() < limit,
                "serv was still running {limit:?} after the signal"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// `GET <path>` on a fresh connection; returns the whole response text.
    fn get(&self, path: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", self.port.expect("a TCP port"))).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        write!(
            s,
            "GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    }
}

fn tcp_server(dir: &Path) -> Serv {
    let serv = Serv::start(&["-a", "127.0.0.1", "-p", "0", "--no-qr"], dir);
    assert!(serv.port.is_some(), "no port in the banner");
    let health = serv.get("/__serv/health");
    assert!(health.starts_with("HTTP/1.1 200"), "{health}");
    serv
}

fn stops_cleanly(signal: &str) {
    let dir = tempfile::tempdir().unwrap();
    let mut serv = tcp_server(dir.path());
    serv.signal(signal);
    let (status, took) = serv.wait_within(Duration::from_secs(3));
    assert_eq!(status.code(), Some(0), "{status:?}");
    assert!(took < Duration::from_secs(3), "{took:?}");
}

/// A signal in the first moments after the banner, before any request: the handlers must already
/// be installed, or SIGTERM kills serv (status 143) instead of stopping it.
fn stops_cleanly_right_after_the_banner(signal: &str) {
    for _ in 0..5 {
        let dir = tempfile::tempdir().unwrap();
        let mut serv = Serv::start(&["-a", "127.0.0.1", "-p", "0", "--no-qr"], dir.path());
        serv.signal(signal);
        let (status, _) = serv.wait_within(Duration::from_secs(3));
        assert_eq!(status.code(), Some(0), "{status:?}");
    }
}

#[test]
fn sigterm_right_after_the_banner_is_a_clean_stop() {
    stops_cleanly_right_after_the_banner("TERM");
}

#[test]
fn sigint_right_after_the_banner_is_a_clean_stop() {
    stops_cleanly_right_after_the_banner("INT");
}

#[test]
fn sigterm_stops_serv_with_status_0() {
    stops_cleanly("TERM");
}

#[test]
fn sigint_stops_serv_with_status_0() {
    stops_cleanly("INT");
}

#[test]
fn sigterm_removes_the_unix_socket() {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("s.sock");
    let arg = format!("unix:{}", sock.display());
    let mut serv = Serv::start(&["-a", &arg, "--no-qr"], dir.path());
    assert!(sock.exists(), "the socket is there while serv runs");
    // No warm-up request: the signal comes right after the banner.
    serv.signal("TERM");
    let (status, _) = serv.wait_within(Duration::from_secs(3));
    assert_eq!(status.code(), Some(0), "{status:?}");
    assert!(!sock.exists(), "the socket is removed on SIGTERM");
}

#[test]
fn a_request_that_never_finishes_cannot_hold_serv_up() {
    let dir = tempfile::tempdir().unwrap();
    // Sparse, so it costs no disk, but far more than the socket buffers hold.
    let big = std::fs::File::create(dir.path().join("big.bin")).unwrap();
    big.set_len(64 * 1024 * 1024).unwrap();
    let mut serv = tcp_server(dir.path());

    // Ask for the file and never read it: the response stays open.
    let mut stuck = TcpStream::connect(("127.0.0.1", serv.port.unwrap())).unwrap();
    write!(stuck, "GET /big.bin HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    std::thread::sleep(Duration::from_millis(500));

    serv.signal("TERM");
    let (status, took) = serv.wait_within(GRACE + Duration::from_secs(4));
    assert_eq!(status.code(), Some(0), "{status:?}");
    assert!(took < GRACE + Duration::from_secs(4), "{took:?}");
    drop(stuck);
}
