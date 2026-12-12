//! The request log in every format, to a log file: what a line holds, when it is written, what
//! it never holds, and that writing it leaves responses alone.
//!
//! Lines are written when the response ends, which can be a moment after the client has the
//! reply, so every read goes through `wait_for_lines`.

mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use base64::Engine;
use reqwest::StatusCode;
use serde_json::Value;
use serv::config::Config;
use serv::prefix::PathPrefix;

use common::TestServer;

struct Logged {
    s: TestServer,
    /// Keeps the log file's folder alive.
    _dir: tempfile::TempDir,
    file: PathBuf,
}

/// A server that logs to a file in its own temp folder (outside the served root), with the
/// terminal log on (`silent = false`), in `format` (`None` is the default format).
async fn logged(format: Option<&str>, f: impl FnOnce(&mut Config)) -> Logged {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("access.log");
    let format = format.map(str::to_owned);
    let path = file.clone();
    let s = common::spawn(move |c| {
        c.silent = false;
        c.log_file = Some(path);
        c.log_format = format;
        f(c);
    })
    .await;
    Logged { s, _dir: dir, file }
}

/// The file's lines once there are at least `n`, or a failure after a deadline.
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
            "wanted {n} lines in {}, got {lines:#?}",
            file.display()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// `line` with the bracketed time replaced by `[T]`.
fn untimed(line: &str) -> String {
    let (open, close) = (line.find('[').unwrap(), line.find(']').unwrap());
    format!("{}[T]{}", &line[..open], &line[close + 1..])
}

fn basic(user: &str, pass: &str) -> String {
    let b64 = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pass}"));
    format!("Basic {b64}")
}

/// Sends `path` as alice (or without a login) and waits for its line, which is line number
/// `nth` (1-based).
async fn hit(l: &Logged, path: &str, login: bool, nth: usize) -> (StatusCode, String) {
    let mut req =
        l.s.client
            .get(l.s.at(path))
            .header("user-agent", "test-agent")
            .header("referer", "http://ref/");
    if login {
        req = req.header("authorization", basic("alice", "pw1"));
    }
    let res = req.send().await.unwrap();
    let status = res.status();
    res.bytes().await.unwrap();
    let lines = wait_for_lines(&l.file, nth).await;
    (status, lines[nth - 1].clone())
}

async fn three_requests(l: &Logged) -> Vec<String> {
    l.s.write("a.txt", b"hello");
    let (ok, a) = hit(l, "/a.txt", true, 1).await;
    let (missing, b) = hit(l, "/nope?x=1", true, 2).await;
    let (refused, c) = hit(l, "/a.txt", false, 3).await;
    assert_eq!(
        [ok, missing, refused],
        [
            StatusCode::OK,
            StatusCode::NOT_FOUND,
            StatusCode::UNAUTHORIZED
        ]
    );
    vec![a, b, c]
}

fn alice(c: &mut Config) {
    c.auth = vec!["alice:pw1".into()];
}

#[tokio::test]
async fn common_line_for_a_200_a_404_and_a_401() {
    let l = logged(Some("common"), alice).await;
    let lines = three_requests(&l).await;
    assert_eq!(
        untimed(&lines[0]),
        "127.0.0.1 - alice [T] \"GET /a.txt HTTP/1.1\" 200 5"
    );
    // The 404 body is serv's JSON or HTML error; only its status and size shape are fixed.
    let b = untimed(&lines[1]);
    assert!(
        b.starts_with("127.0.0.1 - alice [T] \"GET /nope?x=1 HTTP/1.1\" 404 "),
        "{b}"
    );
    let c = untimed(&lines[2]);
    assert!(
        c.starts_with("127.0.0.1 - - [T] \"GET /a.txt HTTP/1.1\" 401 "),
        "{c}"
    );
    // The time is `11/Dec/2026:10:00:00 -0800`.
    let time = &lines[0][lines[0].find('[').unwrap() + 1..lines[0].find(']').unwrap()];
    assert_eq!(time.len(), 26, "{time}");
}

#[tokio::test]
async fn combined_line_adds_referer_and_user_agent() {
    let l = logged(Some("combined"), alice).await;
    let lines = three_requests(&l).await;
    assert_eq!(
        untimed(&lines[0]),
        "127.0.0.1 - alice [T] \"GET /a.txt HTTP/1.1\" 200 5 \"http://ref/\" \"test-agent\""
    );
    assert!(
        lines[1].ends_with(" \"http://ref/\" \"test-agent\""),
        "{}",
        lines[1]
    );
    assert!(lines[2].contains("\" 401 "), "{}", lines[2]);
}

#[tokio::test]
async fn json_line_has_typed_values_in_a_fixed_order() {
    let l = logged(Some("json"), alice).await;
    let lines = three_requests(&l).await;
    let keys = [
        "time_iso8601",
        "remote_addr",
        "remote_user",
        "request_method",
        "request_uri",
        "server_protocol",
        "status",
        "body_bytes_sent",
        "request_time",
        "http_referer",
        "http_user_agent",
    ];
    for line in &lines {
        let mut at = 0;
        for key in keys {
            let found = line[at..].find(&format!("\"{key}\":")).unwrap_or_else(|| {
                panic!("`{key}` missing or out of order in {line}");
            });
            at += found;
        }
    }
    let a: Value = serde_json::from_str(&lines[0]).unwrap();
    assert_eq!(a["remote_addr"], "127.0.0.1");
    assert_eq!(a["remote_user"], "alice");
    assert_eq!(a["request_method"], "GET");
    assert_eq!(a["request_uri"], "/a.txt");
    assert_eq!(a["server_protocol"], "HTTP/1.1");
    assert_eq!(a["status"], 200);
    assert_eq!(a["body_bytes_sent"], 5);
    assert!(a["request_time"].is_number());
    assert_eq!(a["http_referer"], "http://ref/");
    assert_eq!(a["http_user_agent"], "test-agent");
    assert!(a["time_iso8601"].as_str().unwrap().contains('T'));

    let b: Value = serde_json::from_str(&lines[1]).unwrap();
    assert_eq!(
        (b["status"].clone(), b["request_uri"].clone()),
        (404.into(), "/nope?x=1".into())
    );
    let c: Value = serde_json::from_str(&lines[2]).unwrap();
    assert_eq!(c["status"], 401);
    assert!(c["remote_user"].is_null());
}

#[tokio::test]
async fn a_failed_login_logs_a_dash_never_the_name_tried() {
    let l = logged(Some("common"), alice).await;
    let res =
        l.s.client
            .get(l.s.at("/"))
            .header("authorization", basic("mallory", "guess"))
            .send()
            .await
            .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    let line = wait_for_lines(&l.file, 1).await.remove(0);
    assert!(line.starts_with("127.0.0.1 - - ["), "{line}");
    assert!(
        !line.contains("mallory") && !line.contains("guess"),
        "{line}"
    );
}

#[tokio::test]
async fn body_bytes_are_what_went_on_the_wire() {
    let l = logged(Some("$status $body_bytes_sent"), |_| {}).await;
    l.s.write("plain.txt", b"hello world");
    l.s.write("big.txt", "a".repeat(20_000).as_bytes());

    let res = l.s.get("/plain.txt").await;
    let plain = res.bytes().await.unwrap();
    assert_eq!(plain.len(), 11);
    let lines = wait_for_lines(&l.file, 1).await;
    assert_eq!(lines[0], "200 11");

    // Compressed: the count is the compressed size, not the file's.
    let res =
        l.s.client
            .get(l.s.at("/big.txt"))
            .header("accept-encoding", "gzip")
            .send()
            .await
            .unwrap();
    assert_eq!(res.headers()["content-encoding"], "gzip");
    let wire = res.bytes().await.unwrap().len();
    assert!(wire < 20_000, "{wire}");
    let lines = wait_for_lines(&l.file, 2).await;
    assert_eq!(lines[1], format!("200 {wire}"));

    // A HEAD sends no body.
    let res = l.s.client.head(l.s.at("/plain.txt")).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let lines = wait_for_lines(&l.file, 3).await;
    assert_eq!(lines[2], "200 0");
}

#[tokio::test]
async fn a_template_can_name_time_uri_args_and_host() {
    let l = logged(
        Some("$request_method $uri ? $args $http_host $request_time"),
        |_| {},
    )
    .await;
    l.s.write("a.txt", b"x");
    l.s.get("/a.txt?q=1&r=2").await.bytes().await.unwrap();
    let line = wait_for_lines(&l.file, 1).await.remove(0);
    let host = l.s.url.trim_start_matches("http://");
    let parts: Vec<&str> = line.split(' ').collect();
    assert_eq!(
        &parts[..5],
        ["GET", "/a.txt", "?", "q=1&r=2", host],
        "{line}"
    );
    let secs: f64 = parts[5].parse().unwrap();
    assert!((0.0..10.0).contains(&secs), "{line}");
    assert_eq!(parts[5].split('.').nth(1).map(str::len), Some(3), "{line}");
}

#[tokio::test]
async fn responses_are_not_disturbed() {
    let l = logged(Some("combined"), |_| {}).await;
    l.s.write("a.txt", b"0123456789");

    let res = l.s.get("/a.txt").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["content-length"], "10");
    assert!(res.headers().get("transfer-encoding").is_none());
    assert_eq!(res.text().await.unwrap(), "0123456789");

    let res =
        l.s.client
            .get(l.s.at("/a.txt"))
            .header("range", "bytes=2-5")
            .send()
            .await
            .unwrap();
    assert_eq!(res.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(res.headers()["content-range"], "bytes 2-5/10");
    assert_eq!(res.headers()["content-length"], "4");
    assert_eq!(res.text().await.unwrap(), "2345");

    let res = l.s.client.head(l.s.at("/a.txt")).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["content-length"], "10");

    let lines = wait_for_lines(&l.file, 3).await;
    assert!(lines[0].contains("\" 200 10 "), "{}", lines[0]);
    assert!(lines[1].contains("\" 206 4 "), "{}", lines[1]);
    assert!(lines[2].contains("\" 200 0 "), "{}", lines[2]);
}

#[tokio::test]
async fn the_file_is_appended_to_never_truncated() {
    let l = logged(Some("$status"), |_| {}).await;
    std::fs::write(&l.file, "seeded\n").unwrap();
    l.s.write("a.txt", b"x");
    l.s.get("/a.txt").await.bytes().await.unwrap();
    let lines = wait_for_lines(&l.file, 2).await;
    assert_eq!(lines, ["seeded", "200"]);

    // A second server on the same file keeps what the first wrote.
    let path = l.file.clone();
    let second = common::spawn(move |c| {
        c.silent = false;
        c.log_file = Some(path);
        c.log_format = Some("$status".into());
    })
    .await;
    second.get("/missing").await.bytes().await.unwrap();
    let lines = wait_for_lines(&l.file, 3).await;
    assert_eq!(lines, ["seeded", "200", "404"]);
    l.s.get("/a.txt").await.bytes().await.unwrap();
    let lines = wait_for_lines(&l.file, 4).await;
    assert_eq!(lines, ["seeded", "200", "404", "200"]);
}

#[tokio::test]
async fn the_file_has_no_colour() {
    for format in [None, Some("common"), Some("json")] {
        let l = logged(format, |_| {}).await;
        l.s.get("/").await.bytes().await.unwrap();
        l.s.get("/nope").await.bytes().await.unwrap();
        wait_for_lines(&l.file, 2).await;
        let bytes = std::fs::read(&l.file).unwrap();
        assert!(!bytes.contains(&0x1b), "{format:?}");
    }
}

#[tokio::test]
async fn off_writes_nothing_and_does_not_create_the_file() {
    let l = logged(Some(""), |_| {}).await;
    l.s.get("/").await.bytes().await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!l.file.exists());
    // `off` is the same, and wins over a format elsewhere.
    let l = logged(Some("off"), |_| {}).await;
    l.s.get("/").await.bytes().await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!l.file.exists());
}

#[tokio::test]
async fn silent_still_writes_a_log_file() {
    let l = logged(Some("$status"), |c| c.silent = true).await;
    l.s.get("/nope").await.bytes().await.unwrap();
    assert_eq!(wait_for_lines(&l.file, 1).await, ["404"]);
}

#[tokio::test]
async fn the_default_format_is_written_to_the_file_too() {
    let l = logged(None, alice).await;
    l.s.write("a.txt", b"x");
    let (_, line) = hit(&l, "/a.txt", true, 1).await;
    // `[date] user "METHOD /path" "ua"`: no address without `--log-ip`.
    assert!(line.starts_with('['), "{line}");
    assert!(
        line.ends_with("] alice \"GET /a.txt\" \"test-agent\""),
        "{line}"
    );
}

#[tokio::test]
async fn credentials_are_in_no_line_of_any_format() {
    let user_pass = "alice:t0psecretpw";
    let b64 = base64::engine::general_purpose::STANDARD.encode(user_pass);
    for format in [None, Some("common"), Some("combined"), Some("json")] {
        let l = logged(format, |c| c.auth = vec![user_pass.into()]).await;
        l.s.write("a.txt", b"x");
        for (i, (user, pass)) in [("alice", "t0psecretpw"), ("alice", "wrongpw")]
            .into_iter()
            .enumerate()
        {
            let res =
                l.s.client
                    .get(l.s.at("/a.txt"))
                    .header("authorization", basic(user, pass))
                    .header("cookie", "session=cookievalue")
                    .header("proxy-authorization", "Basic proxyvalue")
                    .send()
                    .await
                    .unwrap();
            res.bytes().await.unwrap();
            wait_for_lines(&l.file, i + 1).await;
        }
        let text = std::fs::read_to_string(&l.file).unwrap();
        for secret in [
            "t0psecretpw",
            user_pass,
            b64.as_str(),
            "wrongpw",
            "cookievalue",
            "proxyvalue",
        ] {
            assert!(!text.contains(secret), "{format:?} logged {secret}: {text}");
        }
    }
}

#[tokio::test]
async fn the_random_route_is_masked_in_every_format() {
    for format in [None, Some("combined"), Some("json")] {
        let prefix = PathPrefix::parse("")
            .unwrap()
            .with_random_segment()
            .unwrap();
        let route = prefix.as_str().to_owned();
        let segment = route.trim_start_matches('/').to_owned();
        let l = logged(format, move |c| {
            c.path_prefix = prefix;
            c.random_route = true;
        })
        .await;
        l.s.write("a.txt", b"x");
        let login = format!("/__serv?login&next=%2F{segment}%2F");
        for (path, referer) in [
            (format!("{route}/a.txt"), None),
            (login, None),
            (format!("{route}/a.txt"), Some(format!("http://h{route}/"))),
        ] {
            let mut req = l.s.client.get(l.s.at(&path));
            if let Some(referer) = referer {
                req = req.header("referer", referer);
            }
            req.send().await.unwrap().bytes().await.unwrap();
        }
        let lines = wait_for_lines(&l.file, 3).await;
        let text = lines.join("\n");
        assert!(
            !text.to_ascii_lowercase().contains(&segment),
            "{format:?}: {text}"
        );
        assert!(
            lines.iter().all(|l| l.contains("***")),
            "{format:?}: {text}"
        );
    }
}

#[tokio::test]
async fn a_user_from_the_auth_file_is_logged_as_remote_user() {
    let l = logged(Some("$remote_user $status"), |c| {
        c.auth_file = Some(serv::access::AuthFile::parse(
            Path::new("users.txt"),
            "filed:pw-filed\n",
        ));
    })
    .await;
    l.s.write("a.txt", b"x");
    let res =
        l.s.client
            .get(l.s.at("/a.txt"))
            .header("authorization", basic("filed", "pw-filed"))
            .send()
            .await
            .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    res.bytes().await.unwrap();
    assert_eq!(wait_for_lines(&l.file, 1).await, ["filed 200"]);
}

#[tokio::test]
async fn a_raw_put_under_the_random_route_is_masked() {
    for format in [None, Some("combined"), Some("json")] {
        let prefix = PathPrefix::parse("")
            .unwrap()
            .with_random_segment()
            .unwrap();
        let route = prefix.as_str().to_owned();
        let segment = route.trim_start_matches('/').to_owned();
        let l = logged(format, move |c| {
            c.path_prefix = prefix;
            c.random_route = true;
            alice(c);
            c.write = true;
        })
        .await;
        let res =
            l.s.client
                .put(l.s.at(&format!("{route}/up.txt")))
                .header("authorization", basic("alice", "pw1"))
                .header("referer", format!("http://h{route}/"))
                .body("hello")
                .send()
                .await
                .unwrap();
        assert_eq!(res.status(), StatusCode::CREATED, "{format:?}");
        res.bytes().await.unwrap();
        let lines = wait_for_lines(&l.file, 1).await;
        let text = lines.join("\n");
        assert!(text.contains("PUT"), "{format:?}: {text}");
        assert!(
            !text.to_ascii_lowercase().contains(&segment),
            "{format:?}: {text}"
        );
        assert!(text.contains("***/up.txt"), "{format:?}: {text}");
    }
}
