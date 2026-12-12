//! `--random-route`: everything is served under a random path under `--path-prefix`, and the rest
//! is the same 404 a path outside a prefix gets.

mod common;

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc;

use reqwest::StatusCode;
use serv::prefix::PathPrefix;

use common::TestServer;

/// A server whose prefix is `base` plus a random segment, and that segment's full prefix.
async fn spawn_routed(
    base: &str,
    f: impl FnOnce(&mut serv::config::Config),
) -> (TestServer, String) {
    let prefix = PathPrefix::parse(base)
        .unwrap()
        .with_random_segment()
        .unwrap();
    let route = prefix.as_str().to_string();
    // `random_route` stays off: test configs are silent, and `check_random_route` refuses the pair.
    let s = common::spawn(move |c| {
        c.path_prefix = prefix;
        f(c);
    })
    .await;
    (s, route)
}

async fn get_as(s: &TestServer, path: &str, accept: &str, login: bool) -> reqwest::Response {
    let mut req = s.client.get(s.at(path)).header("accept", accept);
    if login {
        req = req.basic_auth("alice", Some("s3cret"));
    }
    req.send().await.unwrap()
}

#[tokio::test]
async fn serves_under_the_route_and_404s_everywhere_else() {
    let (s, route) = spawn_routed("", |c| c.auth = vec!["alice:s3cret".into()]).await;
    s.write("a.txt", b"hello");
    let segment = route.trim_start_matches('/').to_string();
    assert_eq!(segment.len(), 32, "{route}");

    for path in [format!("{route}/a.txt"), format!("{route}/__serv/api/info")] {
        let res = get_as(&s, &path, "*/*", true).await;
        assert_eq!(res.status(), StatusCode::OK, "{path}");
    }

    let other = if segment.starts_with('0') {
        "1".repeat(32)
    } else {
        "0".repeat(32)
    };
    let outside = [
        "/".to_string(),
        "/a.txt".to_string(),
        "/__serv/api/info".to_string(),
        "/__serv/health".to_string(),
        route[..route.len() - 1].to_string(),
        format!("{route}x"),
        format!("/{other}/a.txt"),
    ];
    for path in &outside {
        for accept in ["application/json", "text/html"] {
            let res = get_as(&s, path, accept, false).await;
            assert_eq!(res.status(), StatusCode::NOT_FOUND, "{path} {accept}");
            assert!(res.headers().get("www-authenticate").is_none(), "{path}");
            assert!(res.headers().get("location").is_none(), "{path}");
            let body = res.text().await.unwrap();
            assert!(!body.contains(&segment), "{path}: {body}");
        }
    }

    let res = get_as(&s, &route, "*/*", true).await;
    assert_eq!(res.status(), StatusCode::MOVED_PERMANENTLY);
    assert_eq!(
        res.headers()["location"].to_str().unwrap(),
        format!("{route}/")
    );
}

#[tokio::test]
async fn the_route_goes_under_a_fixed_prefix() {
    let (s, route) = spawn_routed("/files", |_| {}).await;
    s.write("a.txt", b"hello");
    assert!(route.starts_with("/files/"), "{route}");
    let segment = route.trim_start_matches("/files/");

    let res = s.get(&format!("{route}/a.txt")).await;
    assert_eq!(res.status(), StatusCode::OK);
    for path in [
        "/files".to_string(),
        "/files/".to_string(),
        "/files/a.txt".to_string(),
        format!("/{segment}/a.txt"),
    ] {
        assert_eq!(s.get(&path).await.status(), StatusCode::NOT_FOUND, "{path}");
    }
}

/// A raw `PUT` (`curl -T`) is served under the random segment only: anywhere else is the 404
/// every other path gets, before any login, and nothing is created.
#[tokio::test]
async fn a_raw_put_works_under_the_route_and_404s_without_it() {
    for base in ["", "/files"] {
        let (s, route) = spawn_routed(base, |c| {
            c.auth = vec!["alice:s3cret".into()];
            c.write = true;
        })
        .await;
        let segment = route.rsplit('/').next().unwrap().to_string();
        let other = if segment.starts_with('0') {
            "1".repeat(32)
        } else {
            "0".repeat(32)
        };
        let put = |path: String, login: bool| {
            let mut req = s.client.put(s.at(&path)).body("hello");
            if login {
                req = req.basic_auth("alice", Some("s3cret"));
            }
            req.send()
        };

        let mut outside = vec![
            "/a.txt".to_string(),
            format!("/{other}/a.txt"),
            format!("{route}x/a.txt"),
        ];
        if !base.is_empty() {
            outside.push(format!("{base}/a.txt"));
        }
        for path in &outside {
            for login in [false, true] {
                let res = put(path.clone(), login).await.unwrap();
                assert_eq!(res.status(), StatusCode::NOT_FOUND, "{path} {login}");
                assert!(res.headers().get("www-authenticate").is_none(), "{path}");
                let body = res.text().await.unwrap();
                assert!(!body.contains(&segment), "{path}: {body}");
            }
        }
        assert!(!s.path("a.txt").exists(), "{base}");
        assert!(!s.path(&format!("{other}/a.txt")).exists(), "{base}");
        assert!(!s.path("x").exists(), "{base}");

        let res = put(format!("{route}/a.txt"), false).await.unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{base}");
        assert!(!s.path("a.txt").exists());

        let res = put(format!("{route}/a.txt"), true).await.unwrap();
        assert_eq!(res.status(), StatusCode::CREATED, "{base}");
        assert_eq!(
            res.headers()["location"].to_str().unwrap(),
            format!("{route}/a.txt")
        );
        assert_eq!(std::fs::read(s.path("a.txt")).unwrap(), b"hello");
        let res = put(format!("{route}/a.txt"), true).await.unwrap();
        assert_eq!(res.status(), StatusCode::NO_CONTENT, "{base}");
    }
}

#[tokio::test]
async fn health_moves_under_the_route() {
    let (s, route) = spawn_routed("", |c| c.auth = vec!["alice:s3cret".into()]).await;
    let res = s.get(&format!("{route}/__serv/health")).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await.unwrap(), "ok");
    assert_eq!(
        s.get("/__serv/health").await.status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn sign_in_redirects_and_links_under_the_route() {
    let (s, route) = spawn_routed("/files", |c| {
        c.auth = vec!["alice:s3cret".into()];
        c.anonymous = true;
    })
    .await;
    let res = get_as(
        &s,
        &format!("{route}/__serv?login&next=%2Fa.txt"),
        "*/*",
        true,
    )
    .await;
    assert_eq!(res.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        res.headers().get("location").unwrap().to_str().unwrap(),
        format!("{route}/a.txt")
    );

    let res = get_as(
        &s,
        &format!("{route}/__serv/api/info"),
        "application/json",
        false,
    )
    .await;
    let v: serde_json::Value = res.json().await.unwrap();
    assert_eq!(v["signIn"], format!("{route}/__serv?login"));
}

/// Kills the child when the test ends, however it ends.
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
    rx: &mpsc::Receiver<String>,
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

/// A running `serv --random-route`: its guard, the `Local:` URL and the `Route:` line.
struct Started {
    _child: KillOnDrop,
    local: String,
    route: String,
}

/// Drops every `SERV_*` variable, so neither a developer's settings nor another test's leak in.
fn remove_serv_env(cmd: &mut Command) {
    for (k, _) in std::env::vars().filter(|(k, _)| k.starts_with("SERV_")) {
        cmd.env_remove(k);
    }
}

fn start(root: &std::path::Path) -> Started {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_serv"));
    remove_serv_env(&mut cmd);
    let child = cmd
        .args(["-a", "127.0.0.1", "-p", "0", "--no-qr", "--random-route"])
        .arg(root)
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
    let local = wait_for_line(&rx, &mut seen, "the banner's Local line", |l| {
        l.trim_start().starts_with("Local:")
    });
    let route = wait_for_line(&rx, &mut seen, "the banner's Route line", |l| {
        l.trim_start().starts_with("Route:")
    });
    Started {
        _child: child,
        local: local
            .trim_start()
            .trim_start_matches("Local:")
            .trim()
            .to_string(),
        route: route
            .trim_start()
            .trim_start_matches("Route:")
            .trim()
            .to_string(),
    }
}

/// The 32 hex digits in `http://127.0.0.1:<port>/<segment>/`, and the origin before them.
fn split_local(local: &str) -> (&str, &str) {
    let rest = local.strip_prefix("http://127.0.0.1:").expect(local);
    let slash = rest.find('/').expect(local);
    let origin_len = "http://127.0.0.1:".len() + slash;
    let origin = &local[..origin_len];
    let segment = local[origin_len..]
        .strip_prefix('/')
        .and_then(|p| p.strip_suffix('/'))
        .expect(local);
    (origin, segment)
}

#[tokio::test]
async fn the_binary_prints_a_fresh_route_on_every_start() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("a.txt"), "hello").unwrap();

    let first = start(root.path());
    let (origin, segment) = split_local(&first.local);
    assert_eq!(segment.len(), 32, "{}", first.local);
    assert!(
        segment
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
        "{segment}"
    );
    assert_eq!(
        first.route,
        format!("/{segment}/ (random, new on every start)")
    );

    let client = reqwest::Client::new();
    let res = client.get(&first.local).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let res = client.get(format!("{origin}/")).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);

    let second = start(root.path());
    let (_, other) = split_local(&second.local);
    assert_ne!(segment, other);
}

#[test]
fn the_binary_refuses_random_route_with_silent() {
    let root = tempfile::tempdir().unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_serv"));
    remove_serv_env(&mut cmd);
    let out = cmd
        .args(["--random-route", "-s"])
        .arg(root.path())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("--random-route"), "{stderr}");
}
