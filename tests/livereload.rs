mod common;

use std::time::Duration;

use bytes::Bytes;
use futures_util::StreamExt;
use reqwest::StatusCode;
use serv::livereload::{inject, maybe_inject, script_tag};
use serv::prefix::PathPrefix;
use serv::state::AppState;

const TAG: &str = r#"<script src="/__serv/livereload.js"></script>"#;

fn state(live: bool) -> (AppState, tempfile::TempDir) {
    let root = tempfile::tempdir().unwrap();
    let mut c = serv::config::Config::for_root(root.path());
    c.cache_dir = root.path().join(".cache-not-used");
    c.live_reload = live;
    let s = AppState::new(c, "127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap()).unwrap();
    (s, root)
}

fn inj(html: &str) -> String {
    String::from_utf8(inject(html.as_bytes(), &PathPrefix::default()).to_vec()).unwrap()
}

#[test]
fn injects_before_last_body() {
    assert_eq!(
        inj("<html><body>a</body><!-- </body> --></BODY></html>"),
        format!("<html><body>a</body><!-- </body> -->{TAG}</BODY></html>")
    );
}

#[test]
fn falls_back_to_last_html() {
    assert_eq!(
        inj("<html>a</html>b</HTML>"),
        format!("<html>a</html>b{TAG}</HTML>")
    );
}

#[test]
fn appends_when_no_closing_tags() {
    assert_eq!(inj("<p>hi"), format!("<p>hi{TAG}"));
    assert_eq!(inj(""), TAG);
}

#[tokio::test]
async fn maybe_inject_respects_the_flag() {
    let (off, _r1) = state(false);
    assert!(maybe_inject(&off, Bytes::from_static(b"<body></body>")).is_none());
    let (on, _r2) = state(true);
    let out = maybe_inject(&on, Bytes::from_static(b"<body></body>")).unwrap();
    assert_eq!(out, format!("<body>{TAG}</body>").into_bytes());
}

#[tokio::test]
async fn served_html_is_injected_with_matching_length() {
    let s = common::spawn(|c| c.live_reload = true).await;
    s.write("index.html", b"<html><body><h1>x</h1></body></html>");
    s.write("page.htm", b"<p>no tags");
    for (path, want) in [
        (
            "/index.html",
            format!("<html><body><h1>x</h1>{TAG}</body></html>"),
        ),
        ("/", format!("<html><body><h1>x</h1>{TAG}</body></html>")),
        ("/page.htm", format!("<p>no tags{TAG}")),
    ] {
        let res = s.get(path).await;
        assert_eq!(res.status(), StatusCode::OK, "{path}");
        let len: usize = res.headers()["content-length"]
            .to_str()
            .unwrap()
            .parse()
            .unwrap();
        let body = res.text().await.unwrap();
        assert_eq!(body, want, "{path}");
        assert_eq!(len, body.len(), "{path}");
    }
    // Non-HTML is untouched.
    s.write("a.txt", b"</body>");
    assert_eq!(s.get("/a.txt").await.text().await.unwrap(), "</body>");
}

#[tokio::test]
async fn html_is_not_injected_without_the_flag() {
    let s = common::spawn(|_| {}).await;
    s.write("index.html", b"<body></body>");
    assert_eq!(
        s.get("/index.html").await.text().await.unwrap(),
        "<body></body>"
    );
}

#[tokio::test]
async fn routes_404_without_the_flag() {
    let s = common::spawn(|_| {}).await;
    for path in ["/__serv/livereload", "/__serv/livereload.js"] {
        let res = s.get(path).await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "{path}");
        let body: serde_json::Value = res.json().await.unwrap();
        assert_eq!(body["error"], "not_found", "{path}");
    }
}

#[tokio::test]
async fn script_is_served_no_cache() {
    let s = common::spawn(|c| c.live_reload = true).await;
    let res = s.get("/__serv/livereload.js").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["cache-control"], "no-cache");
    assert!(
        res.headers()["content-type"]
            .to_str()
            .unwrap()
            .contains("javascript")
    );
    let js = res.text().await.unwrap();
    assert!(js.contains("new URL('livereload', src)"));
    assert!(js.contains("document.currentScript?.src"));
    assert!(js.contains("location.reload()"));
    assert!(js.contains("stylesheet"));
}

#[test]
fn script_tag_carries_the_prefix() {
    let p = PathPrefix::parse("/files").unwrap();
    assert_eq!(
        script_tag(&p),
        r#"<script src="/files/__serv/livereload.js"></script>"#
    );
    assert_eq!(script_tag(&PathPrefix::default()), TAG);
}

#[tokio::test]
async fn prefixed_html_is_injected_with_matching_length() {
    let s = common::spawn(|c| {
        c.live_reload = true;
        c.path_prefix = PathPrefix::parse("/files").unwrap();
    })
    .await;
    s.write("index.html", b"<html><body><h1>x</h1></body></html>");
    let tag = r#"<script src="/files/__serv/livereload.js"></script>"#;
    let res = s.get("/files/index.html").await;
    assert_eq!(res.status(), StatusCode::OK);
    let len: usize = res.headers()["content-length"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    let body = res.text().await.unwrap();
    assert_eq!(body, format!("<html><body><h1>x</h1>{tag}</body></html>"));
    assert_eq!(len, body.len());
}

#[tokio::test]
async fn prefixed_script_and_stream_are_served() {
    let s = common::spawn(|c| {
        c.live_reload = true;
        c.path_prefix = PathPrefix::parse("/files").unwrap();
    })
    .await;
    let res = s.get("/files/__serv/livereload.js").await;
    assert_eq!(res.status(), StatusCode::OK);
    let js = res.text().await.unwrap();
    // The root URL is only the fallback when there is no script URL to resolve against.
    assert!(js.contains("new URL('livereload', src)"), "{js}");
    assert!(js.contains("document.currentScript"));
    let res = s.get("/files/__serv/livereload").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert!(
        res.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/event-stream")
    );
    // Outside the prefix there is nothing.
    assert_eq!(
        s.get("/__serv/livereload.js").await.status(),
        StatusCode::NOT_FOUND
    );
}

/// Reads `(event, data)` pairs off an open SSE response.
struct Sse {
    stream: std::pin::Pin<Box<dyn futures_util::Stream<Item = reqwest::Result<Bytes>> + Send>>,
    buf: String,
}

impl Sse {
    async fn open(s: &common::TestServer) -> Sse {
        let res = s.get("/__serv/livereload").await;
        assert_eq!(res.status(), StatusCode::OK);
        assert!(
            res.headers()["content-type"]
                .to_str()
                .unwrap()
                .starts_with("text/event-stream")
        );
        Sse {
            stream: Box::pin(res.bytes_stream()),
            buf: String::new(),
        }
    }

    /// The next `(event, data)` pair. Panics if the stream ends.
    async fn next(&mut self) -> (String, String) {
        loop {
            while let Some(end) = self.buf.find("\n\n") {
                let block: String = self.buf.drain(..end + 2).collect();
                let mut event = None;
                let mut data = None;
                for line in block.lines() {
                    if let Some(v) = line.strip_prefix("event:") {
                        event = Some(v.trim().to_string());
                    } else if let Some(v) = line.strip_prefix("data:") {
                        data = Some(v.trim().to_string());
                    }
                }
                if let (Some(e), Some(d)) = (event, data) {
                    return (e, d);
                }
            }
            let chunk = self.stream.next().await.expect("SSE stream ended");
            self.buf.push_str(&String::from_utf8_lossy(&chunk.unwrap()));
        }
    }

    /// Flushes events left over from test setup so they can't share a batch with the
    /// test's own change.
    ///
    /// macOS FSEvents reports the temp root and folders made during setup late, even
    /// when they existed before the watcher started. It holds them until the next real
    /// change and delivers them with it, so within `DEBOUNCE` they join that change's
    /// batch and a CSS-only write turns into "reload". Writing a primer file pulls them
    /// out ahead of time; then we drain until nothing arrives for `QUIET`.
    async fn settle(&mut self, s: &common::TestServer) {
        const PRIMER: &str = "settle-primer.txt";
        const QUIET: Duration = Duration::from_millis(400);
        // Give the OS watcher a moment to start before the primer write.
        tokio::time::sleep(Duration::from_millis(300)).await;
        s.write(PRIMER, b"settle");
        let drain = async {
            while self.next().await.1 != PRIMER {}
            while tokio::time::timeout(QUIET, self.next()).await.is_ok() {}
        };
        tokio::time::timeout(Duration::from_secs(5), drain)
            .await
            .expect("watcher settles within 5 s");
    }
}

/// Opens the SSE stream, waits for setup events to settle, runs `act`, and returns the
/// first `(event, data)` pair whose data `want` accepts.
async fn event_where(
    s: &common::TestServer,
    act: impl FnOnce(),
    want: impl Fn(&str) -> bool,
) -> (String, String) {
    let mut sse = Sse::open(s).await;
    sse.settle(s).await;
    act();
    let read = async {
        loop {
            let (e, d) = sse.next().await;
            if want(&d) {
                return (e, d);
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(2), read)
        .await
        .expect("an SSE event within 2 s")
}

/// The first `(event, data)` pair after `act` runs.
async fn next_event(s: &common::TestServer, act: impl FnOnce()) -> (String, String) {
    event_where(s, act, |_| true).await
}

/// The first event whose data is `path` after `act` runs, skipping any other, such as
/// a late event for the root folder.
async fn event_for(s: &common::TestServer, path: &str, act: impl FnOnce()) -> (String, String) {
    event_where(s, act, |d| d == path).await
}

#[tokio::test]
async fn html_change_sends_reload() {
    // As in `css_change_sends_css`, the folder exists before the watcher starts. Otherwise
    // the first event is for the new folder, not the file.
    let s = common::spawn(|c| {
        c.live_reload = true;
        std::fs::create_dir(c.root.join("pages")).unwrap();
    })
    .await;
    let (event, data) = event_for(&s, "pages/a.html", || s.write("pages/a.html", b"<p>hi")).await;
    assert_eq!(event, "reload");
    assert_eq!(data, "pages/a.html");
}

#[tokio::test]
async fn css_change_sends_css() {
    // Create the folder before the watcher starts, so the only change after spawn is the
    // CSS write. Any late setup event is flushed by `Sse::settle`.
    let s = common::spawn(|c| {
        c.live_reload = true;
        std::fs::create_dir(c.root.join("styles")).unwrap();
    })
    .await;
    let (event, data) = event_for(&s, "styles/site.css", || {
        s.write("styles/site.css", b"body{}")
    })
    .await;
    assert_eq!(event, "css");
    assert_eq!(data, "styles/site.css");
}

#[cfg(unix)]
#[tokio::test]
async fn external_symlink_changes_are_not_watched_by_default() {
    let outside = tempfile::tempdir().unwrap();
    let s = common::spawn(|c| {
        c.live_reload = true;
        c.follow_external_symlinks = false;
        std::os::unix::fs::symlink(outside.path(), c.root.join("linked")).unwrap();
    })
    .await;
    let mut sse = Sse::open(&s).await;
    sse.settle(&s).await;

    std::fs::write(outside.path().join("site.css"), b"body{}").unwrap();
    let result = tokio::time::timeout(Duration::from_millis(800), sse.next()).await;
    assert!(result.is_err(), "unexpected live-reload event: {result:?}");
}

#[tokio::test]
async fn multibyte_name_keeps_live_reload_stream_open() {
    let s = common::spawn(|c| c.live_reload = true).await;
    let mut sse = Sse::open(&s).await;
    sse.settle(&s).await;

    tokio::time::timeout(Duration::from_secs(5), async {
        s.write("été", b"changed");
        loop {
            let (event, path) = sse.next().await;
            // Some macOS filesystems report names in decomposed form.
            if path == "été" || path == "e\u{301}te\u{301}" {
                assert_eq!(event, "reload");
                break;
            }
        }

        s.write("site.css", b"body{}");
        loop {
            let (event, path) = sse.next().await;
            if path == "site.css" {
                assert_eq!(event, "css");
                break;
            }
        }
    })
    .await
    .expect("both changes arrive on the same SSE stream within 5 s");
}

#[tokio::test]
async fn upload_part_files_are_ignored() {
    let s = common::spawn(|c| c.live_reload = true).await;
    let (event, data) = next_event(&s, || {
        s.write(".serv-upload-123.part", b"partial");
        std::thread::sleep(Duration::from_millis(250));
        s.write("x.css", b"a{}");
    })
    .await;
    assert_eq!((event.as_str(), data.as_str()), ("css", "x.css"));
}

#[tokio::test]
async fn single_file_html_change_sends_reload() {
    let mut file = std::path::PathBuf::new();
    let s = common::spawn(|c| {
        c.live_reload = true;
        file = c.root.join("doc.html");
        std::fs::write(&file, "<p>one").unwrap();
        c.root = file.clone();
    })
    .await;
    let sibling = s.path("sibling.html");
    // `settle` waits for its primer's event, but here the primer is a sibling, which must
    // produce none. So write one by hand and drain until quiet: macOS can deliver the setup
    // write of doc.html late, together with the next change in the folder (see `settle`).
    let mut sse = Sse::open(&s).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    std::fs::write(s.path("settle-primer.txt"), "settle").unwrap();
    let drain = async {
        while let Ok((_, path)) = tokio::time::timeout(Duration::from_millis(600), sse.next()).await
        {
            assert_eq!(path, "doc.html", "only the served file may send an event");
        }
    };
    tokio::time::timeout(Duration::from_secs(5), drain)
        .await
        .expect("watcher settles within 5 s");

    // A sibling change sends nothing.
    std::fs::write(&sibling, "x").unwrap();
    let got = tokio::time::timeout(Duration::from_millis(600), sse.next()).await;
    assert!(got.is_err(), "a sibling change must not reload: {got:?}");

    // Saving by rename-over (the atomic save most editors do) reloads with the file name.
    let tmp = s.path(".doc.html.tmp");
    std::fs::write(&tmp, "<p>two").unwrap();
    std::fs::rename(&tmp, &file).unwrap();
    let read = async {
        loop {
            let (e, d) = sse.next().await;
            if d == "doc.html" {
                return e;
            }
        }
    };
    let event = tokio::time::timeout(Duration::from_secs(2), read)
        .await
        .expect("an SSE event within 2 s");
    assert_eq!(event, "reload");
}

#[tokio::test]
async fn single_file_reload_is_not_delayed_by_sibling_activity() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    let mut file = std::path::PathBuf::new();
    let s = common::spawn(|c| {
        c.live_reload = true;
        file = c.root.join("doc.html");
        std::fs::write(&file, "<p>one").unwrap();
        c.root = file.clone();
    })
    .await;
    let mut sse = Sse::open(&s).await;
    tokio::time::sleep(Duration::from_millis(300)).await;

    // A sibling written every 50 ms, faster than the 100 ms debounce, must not hold the
    // reload back: those events are dropped before they reach the quiet timer.
    let stop = Arc::new(AtomicBool::new(false));
    let churn = {
        let (stop, sibling) = (stop.clone(), s.path("busy.log"));
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let _ = std::fs::write(&sibling, "x");
                std::thread::sleep(Duration::from_millis(50));
            }
        })
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    std::fs::write(&file, "<p>two").unwrap();
    let read = async {
        loop {
            let (e, d) = sse.next().await;
            if d == "doc.html" {
                return e;
            }
        }
    };
    let got = tokio::time::timeout(Duration::from_millis(1000), read).await;
    stop.store(true, Ordering::Relaxed);
    churn.join().unwrap();
    assert_eq!(
        got.expect("a reload within 1 s despite sibling writes"),
        "reload"
    );
}
