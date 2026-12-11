//! Integration tests for per-folder rules (`[[access]]`, `--anonymous`): the gate, the read
//! check on every route, and the filters. One module per area, all built on the helpers here.
#![allow(dead_code)]

#[path = "../common/mod.rs"]
mod common;

mod dav;
mod download;
mod fallback;
mod files;
mod gate;
mod info;
mod list;
mod livereload;
mod login;
mod media;
mod sandbox;
mod search;
mod security;
mod write;

use common::TestServer;
use reqwest::Method;
use serv::access::FileRule;
use serv::config::Config;

pub const ALICE: (&str, &str) = ("alice", "pw-a");
pub const BOB: (&str, &str) = ("bob", "pw-b");

/// A rule from `(who, word)` pairs, like `rule("/drop", &[("anyone", "upload")])`.
pub fn rule(path: &str, allow: &[(&str, &str)]) -> FileRule {
    FileRule::new(path, allow)
}

/// A server with alice and bob defined and `rules` as its `[[access]]` table. `dirs` are made
/// under the root first, because a rule's folder must exist when the config is checked. `f`
/// changes the config last.
pub async fn spawn_with(
    dirs: &[&str],
    rules: Vec<FileRule>,
    f: impl FnOnce(&mut Config),
) -> TestServer {
    common::spawn(|config| {
        for dir in dirs {
            std::fs::create_dir_all(config.root.join(dir.trim_start_matches('/')))
                .expect("create a rule folder");
        }
        config.auth = [ALICE, BOB]
            .iter()
            .map(|(name, pw)| format!("{name}:{pw}"))
            .collect();
        config.file_access = rules;
        f(config);
    })
    .await
}

/// The standard test tree: alice and bob, the four rules below and five files.
///
/// | Folder | Rule |
/// | --- | --- |
/// | `/` | `anyone = read`, `alice = all` |
/// | `/private` | `alice = all` |
/// | `/people/bob` | `bob = all`, `alice = all` |
/// | `/drop` | `anyone = upload`, `alice = all` |
///
/// Files: `/a.txt`, `/pub/p.txt`, `/private/s.txt`, `/people/bob/b.txt`, `/drop/d.txt`.
pub async fn standard(f: impl FnOnce(&mut Config)) -> TestServer {
    let srv = spawn_with(
        &["pub", "private", "people/bob", "drop"],
        vec![
            rule("/", &[("anyone", "read"), ("alice", "all")]),
            rule("/private", &[("alice", "all")]),
            rule("/people/bob", &[("bob", "all"), ("alice", "all")]),
            rule("/drop", &[("anyone", "upload"), ("alice", "all")]),
        ],
        f,
    )
    .await;
    srv.write("a.txt", b"a");
    srv.write("pub/p.txt", b"p");
    srv.write("private/s.txt", b"s");
    srv.write("people/bob/b.txt", b"b");
    srv.write("drop/d.txt", b"d");
    srv
}

/// A request with `method`, signed in as `who` when given.
pub fn request_as(
    srv: &TestServer,
    method: Method,
    path: &str,
    who: Option<(&str, &str)>,
) -> reqwest::RequestBuilder {
    let req = srv.client.request(method, srv.at(path));
    match who {
        Some((name, password)) => req.basic_auth(name, Some(password)),
        None => req,
    }
}

/// `GET path`, signed in as `who` when given.
pub async fn get_as(srv: &TestServer, path: &str, who: Option<(&str, &str)>) -> reqwest::Response {
    request_as(srv, Method::GET, path, who)
        .send()
        .await
        .expect("GET")
}

#[tokio::test]
async fn the_standard_tree_starts() {
    let srv = standard(|_| {}).await;
    let r = get_as(&srv, "/a.txt", Some(ALICE)).await;
    assert_eq!(r.status(), 200);
    assert_eq!(r.text().await.unwrap(), "a");
    let r = get_as(&srv, "/private/s.txt", Some(ALICE)).await;
    assert_eq!(r.status(), 200);
}
