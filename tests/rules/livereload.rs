//! Live reload under rules: each stream gets only the changes its caller can read.

use std::time::Duration;

use bytes::Bytes;
use futures_util::StreamExt;

use super::{ALICE, BOB, common, request_as, standard};

/// Reads `(event, data)` pairs off an open event stream.
struct Stream {
    stream: std::pin::Pin<Box<dyn futures_util::Stream<Item = reqwest::Result<Bytes>> + Send>>,
    buf: String,
}

impl Stream {
    async fn open(srv: &common::TestServer, who: Option<(&str, &str)>) -> Stream {
        let res = request_as(srv, reqwest::Method::GET, "/__serv/livereload", who)
            .send()
            .await
            .expect("GET livereload");
        assert_eq!(res.status(), 200);
        Stream {
            stream: Box::pin(res.bytes_stream()),
            buf: String::new(),
        }
    }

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
            let chunk = self.stream.next().await.expect("stream ended");
            self.buf.push_str(&String::from_utf8_lossy(&chunk.unwrap()));
        }
    }

    /// Reads until an event for `path` arrives and returns it. Fails on an event for a path
    /// that starts with one of `never`, or after five seconds.
    async fn until(&mut self, path: &str, never: &[&str]) -> (String, String) {
        let read = async {
            loop {
                let (e, d) = self.next().await;
                assert!(
                    !never.iter().any(|n| d.starts_with(n)),
                    "an event leaked {d:?}"
                );
                if d == path {
                    return (e, d);
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(5), read)
            .await
            .unwrap_or_else(|_| panic!("no event for {path} within 5 s"))
    }
}

/// Opens one stream per caller and waits until each has seen a primer write, so setup events
/// can't mix into the test's own changes.
async fn open_settled(srv: &common::TestServer, callers: &[Option<(&str, &str)>]) -> Vec<Stream> {
    let mut streams = Vec::new();
    for who in callers {
        streams.push(Stream::open(srv, *who).await);
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    srv.write("settle-primer.txt", b"settle");
    for s in &mut streams {
        s.until("settle-primer.txt", &[]).await;
    }
    // Let any late setup event pass.
    tokio::time::sleep(Duration::from_millis(400)).await;
    streams
}

#[tokio::test]
async fn a_private_change_reaches_only_those_who_can_read_it() {
    let srv = standard(|c| c.live_reload = true).await;
    let mut streams = open_settled(&srv, &[None, Some(ALICE), Some(BOB)]).await;
    let mut bob = streams.pop().unwrap();
    let mut alice = streams.pop().unwrap();
    let mut anon = streams.pop().unwrap();

    srv.write("private/x.html", b"<p>x");
    let (event, _) = alice.until("private/x.html", &[]).await;
    assert_eq!(event, "reload");

    // The next public change reaches everyone, and no stream saw the private one first.
    srv.write("pub/x.css", b"a{}");
    let (event, _) = anon.until("pub/x.css", &["private"]).await;
    assert_eq!(event, "css");
    bob.until("pub/x.css", &["private"]).await;
    alice.until("pub/x.css", &[]).await;
}

#[tokio::test]
async fn bob_sees_changes_in_his_own_folder() {
    let srv = standard(|c| c.live_reload = true).await;
    let mut streams = open_settled(&srv, &[None, Some(BOB)]).await;
    let mut bob = streams.pop().unwrap();
    let mut anon = streams.pop().unwrap();

    srv.write("people/bob/n.html", b"<p>n");
    bob.until("people/bob/n.html", &[]).await;

    srv.write("pub/y.html", b"<p>y");
    anon.until("pub/y.html", &["people/bob", "private"]).await;
}

#[tokio::test]
async fn a_batch_of_private_and_public_changes_is_narrowed_per_stream() {
    let srv = standard(|c| c.live_reload = true).await;
    let mut streams = open_settled(&srv, &[None, Some(ALICE)]).await;
    let mut alice = streams.pop().unwrap();
    let mut anon = streams.pop().unwrap();

    // Written together, so they share one batch: a private page and a public stylesheet.
    // The anonymous stream must see a css change, not a reload.
    srv.write("private/x.html", b"<p>x");
    srv.write("pub/site.css", b"a{}");
    let (event, data) = anon.until("pub/site.css", &["private"]).await;
    assert_eq!((event.as_str(), data.as_str()), ("css", "pub/site.css"));
    alice.until("pub/site.css", &[]).await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_change_in_a_closed_folder_does_not_leak_through_a_link() {
    let srv = standard(|c| c.live_reload = true).await;
    // `/pub` is readable by anyone, and the link points at `/private`, which isn't.
    std::os::unix::fs::symlink("../private", srv.path("pub/link")).unwrap();
    let mut streams = open_settled(&srv, &[None, Some(BOB), Some(ALICE)]).await;
    let mut alice = streams.pop().unwrap();
    let mut bob = streams.pop().unwrap();
    let mut anon = streams.pop().unwrap();

    srv.write("private/topsecret-name.txt", b"x");
    // Alice can read it, as given or at its real location.
    let (_, data) = alice.next().await;
    assert!(data.ends_with("topsecret-name.txt"), "{data}");

    // The next public change reaches everyone else, and no stream saw the private name first.
    srv.write("pub/x.css", b"a{}");
    anon.until("pub/x.css", &["private", "pub/link"]).await;
    bob.until("pub/x.css", &["private", "pub/link"]).await;
}
