//! Live reload with several roots: every root is watched, a published path starts with its
//! root's name, and each stream gets only what its caller can read and serv shows.

mod multi_root_common;

use std::fs;
use std::path::Path;
use std::time::Duration;

use bytes::Bytes;
use futures_util::StreamExt;
use multi_root_common::{RootsServer, spawn_roots};
use serv::access::FileRule;
use serv::config::Config;

/// Every stream is open to these, so their writes there are what setup is drained against.
const PRIMER: &str = "A/settle-primer.txt";

/// Reads `(event, data)` pairs off an open event stream.
struct Stream {
    stream: std::pin::Pin<Box<dyn futures_util::Stream<Item = reqwest::Result<Bytes>> + Send>>,
    buf: String,
}

impl Stream {
    /// The stream `user` gets (nobody when empty).
    async fn open(server: &RootsServer, user: &str) -> Stream {
        let mut request = server
            .client
            .get(format!("{}/__serv/livereload", server.url));
        if !user.is_empty() {
            request = request.basic_auth(user, Some("pw"));
        }
        let response = request.send().await.expect("GET livereload");
        assert_eq!(response.status(), 200);
        Stream {
            stream: Box::pin(response.bytes_stream()),
            buf: String::new(),
        }
    }

    async fn next(&mut self) -> (String, String) {
        loop {
            while let Some(end) = self.buf.find("\n\n") {
                let block: String = self.buf.drain(..end + 2).collect();
                let field = |name| block.lines().find_map(|line| line.strip_prefix(name));
                if let (Some(event), Some(data)) = (field("event:"), field("data:")) {
                    return (event.trim().to_string(), data.trim().to_string());
                }
            }
            let chunk = self.stream.next().await.expect("stream ended");
            self.buf.push_str(&String::from_utf8_lossy(&chunk.unwrap()));
        }
    }

    /// The event for `path`. Fails on an event for a path that `never` rejects, or after five
    /// seconds.
    async fn until(&mut self, path: &str, never: impl Fn(&str) -> bool) -> String {
        let read = async {
            loop {
                let (event, data) = self.next().await;
                assert!(!never(&data), "an event leaked {data:?}");
                if data == path {
                    return event;
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(5), read)
            .await
            .unwrap_or_else(|_| panic!("no event for {path} within 5 s"))
    }
}

fn write(server: &RootsServer, rel: &str, bytes: &str) {
    fs::write(server.path(rel), bytes).unwrap();
}

/// One stream per user, each past the events left over from setup (see `tests/livereload.rs`).
async fn settled(server: &RootsServer, users: &[&str]) -> Vec<Stream> {
    let mut streams = Vec::new();
    for user in users {
        streams.push(Stream::open(server, user).await);
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    write(server, PRIMER, "settle");
    for stream in &mut streams {
        stream.until(PRIMER, |_| false).await;
        while tokio::time::timeout(Duration::from_millis(400), stream.next())
            .await
            .is_ok()
        {}
    }
    streams
}

/// Roots `A` and `B` with live reload, after `f` has added to them and to the config.
async fn spawn(f: impl FnOnce(&Path, &mut Config)) -> RootsServer {
    spawn_roots(&["A", "B"], |base, config| {
        config.live_reload = true;
        f(base, config);
    })
    .await
}

fn folders(base: &Path, rels: &[&str]) {
    for rel in rels {
        fs::create_dir_all(base.join(rel)).unwrap();
    }
}

#[tokio::test]
async fn a_change_in_any_root_reloads() {
    let server = spawn(|_, _| {}).await;
    let mut stream = settled(&server, &[""]).await.remove(0);
    for rel in ["B/page.html", "A/page.html"] {
        write(&server, rel, "<p>hi");
        assert_eq!(stream.until(rel, |_| false).await, "reload", "{rel}");
    }
}

#[tokio::test]
async fn the_event_path_names_the_root() {
    let server = spawn(|base, _| folders(base, &["A/sub", "B/sub"])).await;
    let mut stream = settled(&server, &[""]).await.remove(0);
    for rel in ["A/sub/x.txt", "B/sub/x.txt"] {
        write(&server, rel, "x");
        // Never the path inside the root, which two roots can share.
        stream.until(rel, |path| path.starts_with("sub")).await;
    }
}

#[tokio::test]
async fn css_only_changes_still_reload_in_place() {
    let server = spawn(|base, _| folders(base, &["B/styles"])).await;
    let mut stream = settled(&server, &[""]).await.remove(0);
    write(&server, "B/styles/site.css", "body{}");
    assert_eq!(
        stream.until("B/styles/site.css", |_| false).await,
        "css",
        "a css change in a root"
    );
}

#[tokio::test]
async fn a_change_in_a_root_the_caller_cannot_read_sends_nothing() {
    let server = spawn(|_, config| {
        config.auth = vec!["alice:pw".into(), "bob:pw".into()];
        config.file_access = vec![
            FileRule::new("/", &[("anyone", "read")]),
            FileRule::new("/B", &[("alice", "all")]),
        ];
    })
    .await;
    let mut streams = settled(&server, &["bob", "", "alice"]).await;
    write(&server, "B/secret.html", "x");
    assert_eq!(streams[2].until("B/secret.html", |_| false).await, "reload");
    // The marker comes later, so anything about `B` would have arrived before it.
    write(&server, "A/marker.css", "a{}");
    for stream in &mut streams[..2] {
        let event = stream
            .until("A/marker.css", |path| path.starts_with('B'))
            .await;
        assert_eq!(event, "css");
    }
}

#[tokio::test]
async fn a_caller_who_reads_only_one_root_gets_only_its_changes() {
    let server = spawn(|_, config| {
        config.auth = vec!["alice:pw".into()];
        config.file_access = vec![
            FileRule::new("/A", &[("anyone", "read")]),
            FileRule::new("/B", &[("alice", "all")]),
        ];
    })
    .await;
    let mut stream = settled(&server, &[""]).await.remove(0);
    write(&server, "B/secret.html", "x");
    tokio::time::sleep(Duration::from_millis(300)).await;
    write(&server, "A/marker.txt", "x");
    stream
        .until("A/marker.txt", |path| path.starts_with('B'))
        .await;
}

#[tokio::test]
async fn a_hidden_name_in_any_root_sends_nothing() {
    let server = spawn(|base, config| {
        folders(
            base,
            &["A/.dot", "B/.dot", "B/node_modules", "B/.serv-trash"],
        );
        config.dotfiles = false;
        config.hide = vec!["node_modules".parse().unwrap()];
    })
    .await;
    let mut stream = settled(&server, &[""]).await.remove(0);
    for rel in [
        "A/.dot/a.html",
        "B/.dot/b.html",
        "B/node_modules/c.html",
        "B/.serv-trash/d.html",
        "B/.serv-upload-1.part",
    ] {
        write(&server, rel, "x");
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    write(&server, "A/marker.txt", "x");
    stream
        .until("A/marker.txt", |path| {
            [".dot", "node_modules", ".serv-"]
                .iter()
                .any(|hidden| path.contains(hidden))
        })
        .await;
}

#[tokio::test]
async fn a_cache_inside_a_root_is_silent_in_that_root_only() {
    let server = spawn(|base, config| {
        folders(base, &["A/cache", "B/cache"]);
        config.cache_dir = base.join("B/cache");
    })
    .await;
    let mut stream = settled(&server, &[""]).await.remove(0);
    write(&server, "B/cache/hidden.txt", "x");
    tokio::time::sleep(Duration::from_millis(300)).await;
    write(&server, "A/cache/shown.txt", "x");
    stream
        .until("A/cache/shown.txt", |path| path.starts_with("B/cache/"))
        .await;
}

/// A link into another root is an external one: without the flag nothing behind it is watched.
#[cfg(unix)]
#[tokio::test]
async fn a_link_into_another_root_is_not_walked_by_default() {
    let server = spawn(|base, _| {
        folders(base, &["B/shared"]);
        std::os::unix::fs::symlink(base.join("B/shared"), base.join("A/to-b")).unwrap();
    })
    .await;
    let mut stream = settled(&server, &[""]).await.remove(0);
    write(&server, "B/shared/x.txt", "x");
    stream
        .until("B/shared/x.txt", |path| path.starts_with("A/to-b/"))
        .await;
    write(&server, "A/marker.txt", "x");
    stream
        .until("A/marker.txt", |path| path.starts_with("A/to-b/"))
        .await;
}

/// With the flag the link is followed, and a change behind it needs both roots' rules.
#[cfg(unix)]
#[tokio::test]
async fn a_link_into_another_root_is_judged_by_both_roots() {
    let server = spawn(|base, config| {
        folders(base, &["B/shared"]);
        std::os::unix::fs::symlink(base.join("B/shared"), base.join("A/to-b")).unwrap();
        config.follow_external_symlinks = true;
        config.auth = vec!["alice:pw".into()];
        config.file_access = vec![
            FileRule::new("/", &[("anyone", "read")]),
            FileRule::new("/B", &[("alice", "all")]),
        ];
    })
    .await;
    let mut streams = settled(&server, &["", "alice"]).await;
    write(&server, "B/shared/x.txt", "x");
    // A batch names one path: the file's own, or the one through the link.
    let alice = async { while !streams[1].next().await.1.ends_with("x.txt") {} };
    tokio::time::timeout(Duration::from_secs(5), alice)
        .await
        .expect("alice hears of the change");
    write(&server, "A/marker.txt", "x");
    streams[0]
        .until("A/marker.txt", |path| {
            path.starts_with('B') || path.starts_with("A/to-b/")
        })
        .await;
}
