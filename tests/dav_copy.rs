//! `COPY` under `/dav/`: what it copies, what it refuses, the 207 for entries that fail, and who
//! may use it. The write verbs are open only to a signed-in caller who holds a write operation
//! somewhere; for everyone else they are the 405 of a read-only mount.

mod common;

use reqwest::{Method, StatusCode, header};
use serv::access::FileRule;
use serv::prefix::PathPrefix;

use common::{TestServer, spawn};

fn copy_method() -> Method {
    Method::from_bytes(b"COPY").unwrap()
}

/// `COPY src` to `dest` (a path or a URL) as `user`, with extra `headers`.
async fn copy_as(
    srv: &TestServer,
    user: (&str, &str),
    src: &str,
    dest: &str,
    headers: &[(&str, &str)],
) -> reqwest::Response {
    let mut req = srv
        .client
        .request(copy_method(), srv.at(src))
        .basic_auth(user.0, Some(user.1))
        .header("Destination", dest);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    req.send().await.expect("COPY")
}

async fn alice_copy(
    srv: &TestServer,
    src: &str,
    dest: &str,
    headers: &[(&str, &str)],
) -> reqwest::Response {
    copy_as(srv, ("alice", "pw1"), src, dest, headers).await
}

/// A `--webdav --write` server where alice holds every operation.
async fn writable(f: impl FnOnce(&mut serv::config::Config)) -> TestServer {
    spawn(|c| {
        c.webdav = true;
        c.write = true;
        c.auth = vec!["alice:pw1".into()];
        f(c);
    })
    .await
}

/// A `--webdav` server with a per-folder rule table: anyone reads, alice holds everything and
/// bob holds `bob_ops` at the root. `extra` rules come after the root's.
async fn with_rules(
    bob_ops: &[&'static str],
    dirs: &[&str],
    extra: Vec<FileRule>,
    f: impl FnOnce(&mut serv::config::Config),
) -> TestServer {
    spawn(|c| {
        for dir in dirs {
            std::fs::create_dir_all(c.root.join(dir.trim_start_matches('/'))).unwrap();
        }
        c.webdav = true;
        c.auth = vec!["alice:pw1".into(), "bob:pw2".into()];
        let mut allow = vec![("anyone", "read"), ("alice", "all")];
        allow.extend(bob_ops.iter().map(|op| ("bob", *op)));
        let mut rules = vec![FileRule::new("/", &allow)];
        rules.extend(extra);
        c.file_access = rules;
        f(c);
    })
    .await
}

fn read(srv: &TestServer, rel: &str) -> String {
    std::fs::read_to_string(srv.path(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

fn exists(srv: &TestServer, rel: &str) -> bool {
    std::fs::symlink_metadata(srv.path(rel)).is_ok()
}

/// Every `.serv-upload-*.part` under the root.
fn parts(srv: &TestServer) -> Vec<String> {
    fn walk(dir: &std::path::Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let e = e.unwrap();
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with(".serv-upload-") && name.ends_with(".part") {
                out.push(name);
            }
            if e.file_type().unwrap().is_dir() {
                walk(&e.path(), out);
            }
        }
    }
    let mut out = Vec::new();
    walk(srv.root_path(), &mut out);
    out
}

/// The `(href, status line)` of every response in a 207 body.
async fn failures(res: reqwest::Response) -> Vec<(String, String)> {
    assert_eq!(res.status(), StatusCode::MULTI_STATUS);
    let body = res.text().await.unwrap();
    let doc = roxmltree::Document::parse(&body).expect("well-formed XML");
    let mut out: Vec<(String, String)> = doc
        .descendants()
        .filter(|n| n.has_tag_name(("DAV:", "response")))
        .map(|r| {
            let text = |tag| {
                r.children()
                    .find(|c| c.has_tag_name(("DAV:", tag)))
                    .and_then(|c| c.text())
                    .unwrap_or_default()
                    .to_owned()
            };
            (text("href"), text("status"))
        })
        .collect();
    out.sort();
    out
}

async fn error_code(res: reqwest::Response) -> String {
    let body: serde_json::Value = res.json().await.expect("a JSON error");
    body["error"].as_str().unwrap_or_default().to_owned()
}

// ---- files ----

#[tokio::test]
async fn copying_a_file_creates_it_and_leaves_the_source() {
    let srv = writable(|_| {}).await;
    srv.write("a.txt", b"hello");
    let res = alice_copy(&srv, "/dav/a.txt", "/dav/b.txt", &[]).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    assert_eq!(res.headers()[header::LOCATION], "/dav/b.txt");
    assert_eq!(read(&srv, "a.txt"), "hello");
    assert_eq!(read(&srv, "b.txt"), "hello");
    // Readable through the mount.
    let got = srv
        .client
        .get(srv.at("/dav/b.txt"))
        .basic_auth("alice", Some("pw1"))
        .send()
        .await
        .unwrap();
    assert_eq!(got.text().await.unwrap(), "hello");
    assert!(parts(&srv).is_empty());
}

#[tokio::test]
async fn the_destination_can_be_a_url_a_path_or_percent_encoded() {
    let srv = writable(|_| {}).await;
    srv.write("a.txt", b"x");
    srv.mkdir("my docs");
    let url = format!("{}/dav/my%20docs/c%20d.txt", srv.url);
    let res = alice_copy(&srv, "/dav/a.txt", &url, &[]).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    assert_eq!(res.headers()[header::LOCATION], "/dav/my%20docs/c%20d.txt");
    assert_eq!(read(&srv, "my docs/c d.txt"), "x");
    let res = alice_copy(&srv, "/dav/a.txt", "/dav/e.txt", &[]).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    // Another host, outside /dav and no header at all.
    for dest in ["http://elsewhere.example/dav/z.txt", "/not-dav/z.txt"] {
        let res = alice_copy(&srv, "/dav/a.txt", dest, &[]).await;
        assert_eq!(res.status(), StatusCode::BAD_GATEWAY, "{dest}");
    }
    let res = srv
        .client
        .request(copy_method(), srv.at("/dav/a.txt"))
        .basic_auth("alice", Some("pw1"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert!(!exists(&srv, "z.txt"));
}

#[tokio::test]
async fn overwrite_decides_whether_an_existing_file_is_replaced() {
    let srv = writable(|_| {}).await;
    srv.write("a.txt", b"new");
    srv.write("b.txt", b"old");
    let res = alice_copy(&srv, "/dav/a.txt", "/dav/b.txt", &[("Overwrite", "F")]).await;
    assert_eq!(res.status(), StatusCode::PRECONDITION_FAILED);
    assert_eq!(read(&srv, "b.txt"), "old");
    let res = alice_copy(&srv, "/dav/a.txt", "/dav/b.txt", &[("Overwrite", "T")]).await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert_eq!(read(&srv, "b.txt"), "new");
    assert_eq!(read(&srv, "a.txt"), "new");
    // The default is `T`.
    srv.write("b.txt", b"old again");
    let res = alice_copy(&srv, "/dav/a.txt", "/dav/b.txt", &[]).await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert_eq!(read(&srv, "b.txt"), "new");
    let res = alice_copy(&srv, "/dav/a.txt", "/dav/b.txt", &[("Overwrite", "maybe")]).await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert!(parts(&srv).is_empty());
}

#[tokio::test]
async fn a_file_replaces_a_folder_and_a_folder_replaces_a_file() {
    let srv = writable(|_| {}).await;
    srv.write("f.txt", b"file");
    srv.write("d/inner.txt", b"inner");
    srv.write("src/x.txt", b"x");
    let res = alice_copy(&srv, "/dav/f.txt", "/dav/d", &[]).await;
    if cfg!(unix) {
        assert_eq!(res.status(), StatusCode::NO_CONTENT);
        assert_eq!(read(&srv, "d"), "file");
    } else {
        assert_eq!(res.status(), StatusCode::CONFLICT);
        assert_eq!(read(&srv, "d/inner.txt"), "inner");
    }
    let res = alice_copy(&srv, "/dav/src", "/dav/f.txt", &[]).await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert_eq!(read(&srv, "f.txt/x.txt"), "x");
}

// ---- folders ----

#[tokio::test]
async fn a_folder_is_copied_with_everything_in_it() {
    let srv = writable(|_| {}).await;
    srv.write("src/a.txt", b"a");
    srv.write("src/d/e/b.txt", b"b");
    srv.mkdir("src/empty");
    let res = alice_copy(&srv, "/dav/src/", "/dav/dst/", &[]).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    assert_eq!(res.headers()[header::LOCATION], "/dav/dst/");
    assert_eq!(read(&srv, "dst/a.txt"), "a");
    assert_eq!(read(&srv, "dst/d/e/b.txt"), "b");
    assert!(srv.path("dst/empty").is_dir());
    assert_eq!(read(&srv, "src/d/e/b.txt"), "b");
    assert!(parts(&srv).is_empty());
}

#[tokio::test]
async fn a_folder_over_a_folder_replaces_it() {
    let srv = writable(|_| {}).await;
    srv.write("src/a.txt", b"a");
    srv.write("dst/stale.txt", b"stale");
    let res = alice_copy(&srv, "/dav/src", "/dav/dst", &[("Overwrite", "F")]).await;
    assert_eq!(res.status(), StatusCode::PRECONDITION_FAILED);
    assert_eq!(read(&srv, "dst/stale.txt"), "stale");
    let res = alice_copy(&srv, "/dav/src", "/dav/dst", &[]).await;
    if !cfg!(unix) {
        assert_eq!(res.status(), StatusCode::CONFLICT);
        assert_eq!(read(&srv, "dst/stale.txt"), "stale");
        assert!(!exists(&srv, "dst/a.txt"));
        return;
    }
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert!(!exists(&srv, "dst/stale.txt"));
    assert_eq!(read(&srv, "dst/a.txt"), "a");
}

#[tokio::test]
async fn replacing_a_folder_clears_its_locks() {
    let srv = writable(|_| {}).await;
    srv.write("src/a.txt", b"new");
    srv.write("dst/a.txt", b"old");

    let mut conditions = Vec::new();
    for path in ["/dav/dst/", "/dav/dst/a.txt"] {
        let res = srv
            .client
            .request(Method::from_bytes(b"LOCK").unwrap(), srv.at(path))
            .basic_auth("alice", Some("pw1"))
            .header("Depth", "0")
            .body(concat!(
                r#"<lockinfo xmlns="DAV:"><lockscope><exclusive/></lockscope>"#,
                "<locktype><write/></locktype></lockinfo>",
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let token = res.headers()["lock-token"].to_str().unwrap();
        conditions.push(format!("<{}> ({token})", srv.at(path)));
    }
    let conditions = conditions.join(" ");
    let res = alice_copy(
        &srv,
        "/dav/src",
        "/dav/dst",
        &[("Overwrite", "T"), ("If", &conditions)],
    )
    .await;
    if !cfg!(unix) {
        assert_eq!(res.status(), StatusCode::CONFLICT);
        assert_eq!(read(&srv, "dst/a.txt"), "old");
        return;
    }
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert_eq!(read(&srv, "dst/a.txt"), "new");

    let res = srv
        .client
        .request(Method::from_bytes(b"DELETE").unwrap(), srv.at("/dav/dst"))
        .basic_auth("alice", Some("pw1"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert!(!exists(&srv, "dst"));
}

#[tokio::test]
async fn a_reserved_destination_refusal_preserves_the_file_and_lock() {
    let srv = writable(|_| {}).await;
    srv.write("src/a.txt", b"new");
    srv.write("DaV", b"old");
    let path = "/dav/DaV";

    let res = srv
        .client
        .request(Method::from_bytes(b"LOCK").unwrap(), srv.at(path))
        .basic_auth("alice", Some("pw1"))
        .header("Depth", "0")
        .body(concat!(
            r#"<lockinfo xmlns="DAV:"><lockscope><exclusive/></lockscope>"#,
            "<locktype><write/></locktype></lockinfo>",
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let token = res.headers()["lock-token"].to_str().unwrap();
    let conditions = format!("<{}> ({token})", srv.at(path));

    let refused = alice_copy(
        &srv,
        "/dav/src",
        path,
        &[("Overwrite", "F"), ("If", &conditions)],
    )
    .await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert_eq!(read(&srv, "DaV"), "old");

    let unlocked = srv
        .client
        .request(Method::from_bytes(b"UNLOCK").unwrap(), srv.at(path))
        .basic_auth("alice", Some("pw1"))
        .header("Lock-Token", token)
        .send()
        .await
        .unwrap();
    assert_eq!(unlocked.status(), StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn depth_zero_copies_the_folder_only_and_depth_one_is_400() {
    let srv = writable(|_| {}).await;
    srv.write("src/a.txt", b"a");
    let res = alice_copy(&srv, "/dav/src", "/dav/dst", &[("Depth", "0")]).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    assert!(srv.path("dst").is_dir());
    assert!(!exists(&srv, "dst/a.txt"));
    let res = alice_copy(&srv, "/dav/src", "/dav/other", &[("Depth", "1")]).await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert!(!exists(&srv, "other"));
    let res = alice_copy(&srv, "/dav/src", "/dav/inf", &[("Depth", "infinity")]).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    assert_eq!(read(&srv, "inf/a.txt"), "a");
    // A file ignores `Depth: 0`.
    srv.write("f.txt", b"f");
    let res = alice_copy(&srv, "/dav/f.txt", "/dav/g.txt", &[("Depth", "0")]).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    assert_eq!(read(&srv, "g.txt"), "f");
}

#[tokio::test]
async fn hidden_and_probe_children_are_skipped() {
    let srv = writable(|c| {
        c.dotfiles = false;
        c.hide = vec!["*.secret".parse().unwrap()];
    })
    .await;
    srv.write("src/keep.txt", b"k");
    srv.write("src/.DS_Store", b"x");
    srv.write("src/._keep.txt", b"x");
    srv.write("src/.env", b"x");
    srv.write("src/a.secret", b"x");
    srv.write("src/d/.Trashes/x", b"x");
    let res = alice_copy(&srv, "/dav/src", "/dav/dst", &[]).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    assert_eq!(read(&srv, "dst/keep.txt"), "k");
    for gone in [".DS_Store", "._keep.txt", ".env", "a.secret", "d/.Trashes"] {
        assert!(!exists(&srv, &format!("dst/{gone}")), "{gone}");
    }
    assert!(srv.path("dst/d").is_dir());
}

#[tokio::test]
async fn an_unreadable_subfolder_is_skipped_without_a_word() {
    let srv = with_rules(
        &["read", "upload", "mkdir"],
        &["src/private"],
        vec![FileRule::new("/src/private", &[("alice", "all")])],
        |_| {},
    )
    .await;
    srv.write("src/open.txt", b"o");
    srv.write("src/private/secret.txt", b"s");
    let res = copy_as(&srv, ("bob", "pw2"), "/dav/src", "/dav/dst", &[]).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    assert_eq!(read(&srv, "dst/open.txt"), "o");
    assert!(!exists(&srv, "dst/private"));
    // Alice sees all of it.
    let res = alice_copy(&srv, "/dav/src", "/dav/dst2", &[]).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    assert_eq!(read(&srv, "dst2/private/secret.txt"), "s");
}

// ---- symlinks ----

#[cfg(unix)]
#[tokio::test]
async fn a_symlink_source_is_403_and_nothing_is_created() {
    use std::os::unix::fs::symlink;
    let srv = writable(|_| {}).await;
    srv.write("a.txt", b"a");
    srv.mkdir("d");
    symlink("a.txt", srv.path("link.txt")).unwrap();
    symlink("d", srv.path("dlink")).unwrap();
    for src in ["/dav/link.txt", "/dav/dlink"] {
        let res = alice_copy(&srv, src, "/dav/out", &[]).await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "{src}");
        assert_eq!(error_code(res).await, "forbidden");
    }
    assert!(!exists(&srv, "out"));
}

#[cfg(unix)]
#[tokio::test]
async fn a_symlink_inside_the_tree_is_a_207_entry_and_never_followed() {
    use std::os::unix::fs::symlink;
    let srv = writable(|_| {}).await;
    srv.write("src/a.txt", b"a");
    srv.write("src/d/b.txt", b"b");
    srv.write("outside/secret.txt", b"s");
    symlink("../outside", srv.path("src/out")).unwrap();
    symlink("../a.txt", srv.path("src/d/alias.txt")).unwrap();
    let res = alice_copy(&srv, "/dav/src", "/dav/dst", &[]).await;
    let list = failures(res).await;
    assert_eq!(
        list,
        [
            (
                "/dav/src/d/alias.txt".to_owned(),
                "HTTP/1.1 403 Forbidden".to_owned()
            ),
            (
                "/dav/src/out".to_owned(),
                "HTTP/1.1 403 Forbidden".to_owned()
            ),
        ]
    );
    // The rest is there, the links aren't, and what they point at is untouched.
    assert_eq!(read(&srv, "dst/a.txt"), "a");
    assert_eq!(read(&srv, "dst/d/b.txt"), "b");
    assert!(!exists(&srv, "dst/out"));
    assert!(!exists(&srv, "dst/d/alias.txt"));
    assert_eq!(read(&srv, "outside/secret.txt"), "s");
    assert!(!exists(&srv, "outside/a.txt"));
}

// ---- partial failures ----

#[tokio::test]
async fn entries_that_fail_are_a_207_and_the_rest_is_copied() {
    // Bob may make folders in `/inbox` but not upload there: the folders are made, every file
    // going into them is refused, and the answer lists each of them.
    let srv = with_rules(
        &["read", "upload", "mkdir"],
        &["inbox"],
        vec![FileRule::new(
            "/inbox",
            &[("anyone", "read"), ("alice", "all"), ("bob", "mkdir")],
        )],
        |_| {},
    )
    .await;
    srv.write("src/a.txt", b"a");
    srv.write("src/sub/b.txt", b"b");
    let res = copy_as(&srv, ("bob", "pw2"), "/dav/src", "/dav/inbox/copy", &[]).await;
    let forbidden = "HTTP/1.1 403 Forbidden";
    assert_eq!(
        failures(res).await,
        [
            ("/dav/inbox/copy/a.txt".to_owned(), forbidden.to_owned()),
            ("/dav/inbox/copy/sub/b.txt".to_owned(), forbidden.to_owned()),
        ]
    );
    assert!(srv.path("inbox/copy/sub").is_dir());
    assert!(!exists(&srv, "inbox/copy/a.txt"));
    assert!(!exists(&srv, "inbox/copy/sub/b.txt"));
    assert!(parts(&srv).is_empty());
    // Where bob may upload, the same tree copies whole.
    let res = copy_as(&srv, ("bob", "pw2"), "/dav/src", "/dav/whole", &[]).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    assert_eq!(read(&srv, "whole/sub/b.txt"), "b");
}

#[tokio::test]
async fn a_file_over_max_upload_is_a_207_entry_and_the_rest_is_copied() {
    let srv = writable(|c| c.max_upload = Some("10".into())).await;
    srv.write("src/ok.txt", b"ok");
    srv.write("src/d/big.txt", b"much longer than ten bytes");
    srv.write("src/d/small.txt", b"s");
    let res = alice_copy(&srv, "/dav/src", "/dav/dst", &[]).await;
    assert_eq!(
        failures(res).await,
        [(
            "/dav/dst/d/big.txt".to_owned(),
            "HTTP/1.1 413 Payload Too Large".to_owned()
        )]
    );
    assert_eq!(read(&srv, "dst/ok.txt"), "ok");
    assert_eq!(read(&srv, "dst/d/small.txt"), "s");
    assert!(!exists(&srv, "dst/d/big.txt"));
    assert!(parts(&srv).is_empty());
}

#[tokio::test]
async fn a_failure_of_the_top_file_is_a_plain_status() {
    let srv = writable(|c| c.max_upload = Some("4".into())).await;
    srv.write("big.txt", b"too long for four");
    let res = alice_copy(&srv, "/dav/big.txt", "/dav/copy.txt", &[]).await;
    assert_eq!(res.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert!(!exists(&srv, "copy.txt"));
    assert!(parts(&srv).is_empty());
}

// ---- refusals ----

#[tokio::test]
async fn the_destination_may_not_be_inside_or_around_the_source() {
    let srv = writable(|_| {}).await;
    srv.write("src/a.txt", b"a");
    srv.write("src/deep/b.txt", b"b");
    for (src, dest) in [
        ("/dav/src", "/dav/src/in"),
        ("/dav/src", "/dav/src/deep/in"),
        ("/dav/src", "/dav/src"),
        ("/dav/src/", "/dav/src/"),
        ("/dav/src/deep/b.txt", "/dav/src/deep"),
        ("/dav/src/deep", "/dav/src"),
        ("/dav/src/a.txt", "/dav/src/a.txt"),
    ] {
        let res = alice_copy(&srv, src, dest, &[]).await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "{src} -> {dest}");
    }
    assert!(!exists(&srv, "src/in"));
    assert_eq!(read(&srv, "src/a.txt"), "a");
    assert_eq!(read(&srv, "src/deep/b.txt"), "b");
}

#[tokio::test]
async fn a_missing_source_is_404_and_a_missing_destination_parent_409() {
    let srv = writable(|_| {}).await;
    srv.write("a.txt", b"a");
    let res = alice_copy(&srv, "/dav/nope.txt", "/dav/b.txt", &[]).await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    let res = alice_copy(&srv, "/dav/a.txt", "/dav/nodir/b.txt", &[]).await;
    assert_eq!(res.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(res).await, "conflict");
    assert!(!exists(&srv, "nodir"));
    // A destination under the source file is the source's own business: refused.
    let res = alice_copy(&srv, "/dav/a.txt", "/dav/a.txt/b.txt", &[]).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    // A destination whose parent is some other file is a missing folder.
    srv.write("f.txt", b"f");
    let res = alice_copy(&srv, "/dav/a.txt", "/dav/f.txt/b.txt", &[]).await;
    assert_eq!(res.status(), StatusCode::CONFLICT);
    // The mount itself is neither a source nor a destination.
    let res = alice_copy(&srv, "/dav/", "/dav/all", &[]).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let res = alice_copy(&srv, "/dav/a.txt", "/dav/", &[]).await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn reserved_hidden_and_probe_destinations_are_403() {
    let srv = writable(|c| {
        c.dotfiles = false;
        c.hide = vec!["*.secret".parse().unwrap()];
    })
    .await;
    srv.write("a.txt", b"a");
    srv.write("src/x.txt", b"x");
    srv.mkdir("d");
    for dest in [
        "/dav/dav/x",
        "/dav/__serv/x",
        "/dav/d/.serv-upload-abc.part",
        "/dav/.env",
        "/dav/a.secret",
        "/dav/.DS_Store",
        "/dav/d/._x.txt",
    ] {
        for src in ["/dav/a.txt", "/dav/src"] {
            let res = alice_copy(&srv, src, dest, &[]).await;
            assert_eq!(res.status(), StatusCode::FORBIDDEN, "{src} -> {dest}");
        }
    }
    assert!(!exists(&srv, ".env"));
    assert!(!exists(&srv, "a.secret"));
    // A probe name is a plain 404 as a source.
    let res = alice_copy(&srv, "/dav/.DS_Store", "/dav/x", &[]).await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn read_is_needed_at_the_source() {
    let srv = with_rules(
        &["read", "upload", "mkdir", "delete"],
        &["shut"],
        vec![FileRule::new("/shut", &[("alice", "all")])],
        |_| {},
    )
    .await;
    srv.write("shut/a.txt", b"secret");
    srv.mkdir("open");
    for src in ["/dav/shut/a.txt", "/dav/shut"] {
        let res = copy_as(&srv, ("bob", "pw2"), src, "/dav/open/x", &[]).await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "{src}");
    }
    assert!(!exists(&srv, "open/x"));
}

#[tokio::test]
async fn upload_or_mkdir_is_needed_at_the_destination() {
    // Bob reads everywhere, may upload but not make folders, and holds nothing in `/ro`.
    let srv = with_rules(
        &["read", "upload"],
        &["ro"],
        vec![FileRule::new(
            "/ro",
            &[("anyone", "read"), ("alice", "all")],
        )],
        |_| {},
    )
    .await;
    srv.write("a.txt", b"a");
    srv.write("src/x.txt", b"x");
    srv.mkdir("ro");
    let bob = ("bob", "pw2");
    // A file goes where `upload` holds, not into `/ro`.
    let res = copy_as(&srv, bob, "/dav/a.txt", "/dav/b.txt", &[]).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    let res = copy_as(&srv, bob, "/dav/a.txt", "/dav/ro/b.txt", &[]).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert!(!exists(&srv, "ro/b.txt"));
    // A folder needs `mkdir`.
    let res = copy_as(&srv, bob, "/dav/src", "/dav/dst", &[]).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert!(!exists(&srv, "dst"));
}

#[tokio::test]
async fn replacing_needs_delete_and_removes_nothing_without_it() {
    let srv = with_rules(&["read", "upload", "mkdir"], &[], vec![], |_| {}).await;
    srv.write("a.txt", b"new");
    srv.write("b.txt", b"old");
    srv.write("src/x.txt", b"x");
    srv.write("dst/keep.txt", b"keep");
    let bob = ("bob", "pw2");
    let res = copy_as(&srv, bob, "/dav/a.txt", "/dav/b.txt", &[]).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert_eq!(read(&srv, "b.txt"), "old");
    let res = copy_as(&srv, bob, "/dav/src", "/dav/dst", &[]).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert_eq!(read(&srv, "dst/keep.txt"), "keep");
    // `Overwrite: F` says 412 whatever else is missing: nothing is removed either way.
    let res = copy_as(&srv, bob, "/dav/a.txt", "/dav/b.txt", &[("Overwrite", "F")]).await;
    assert_eq!(res.status(), StatusCode::PRECONDITION_FAILED);
    assert_eq!(read(&srv, "b.txt"), "old");
}

#[tokio::test]
async fn a_pinned_destination_folder_is_kept() {
    let srv = with_rules(
        &[],
        &["pin/inner"],
        vec![FileRule::new(
            "/pin/inner",
            &[("anyone", "read"), ("alice", "all")],
        )],
        |_| {},
    )
    .await;
    srv.write("src/x.txt", b"x");
    srv.write("pin/inner/keep.txt", b"keep");
    let res = alice_copy(&srv, "/dav/src", "/dav/pin", &[]).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert_eq!(read(&srv, "pin/inner/keep.txt"), "keep");
}

#[cfg(unix)]
#[tokio::test]
async fn the_upload_mode_is_applied_to_copies() {
    use std::os::unix::fs::PermissionsExt;
    let mode = serv::write::UploadMode::parse("640").unwrap();
    let srv = writable(move |c| c.upload_mode = Some(mode)).await;
    srv.write("src/a.txt", b"a");
    srv.write("f.txt", b"f");
    let res = alice_copy(&srv, "/dav/src", "/dav/dst", &[]).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    let res = alice_copy(&srv, "/dav/f.txt", "/dav/g.txt", &[]).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    for rel in ["dst/a.txt", "g.txt"] {
        let m = std::fs::metadata(srv.path(rel))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(m & 0o777, 0o640, "{rel}");
    }
    assert!(parts(&srv).is_empty());
}

#[tokio::test]
async fn copy_works_under_a_path_prefix() {
    let srv = writable(|c| c.path_prefix = PathPrefix::parse("/files").unwrap()).await;
    srv.write("a.txt", b"a");
    let res = alice_copy(&srv, "/files/dav/a.txt", "/files/dav/b.txt", &[]).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    assert_eq!(res.headers()[header::LOCATION], "/files/dav/b.txt");
    assert_eq!(read(&srv, "b.txt"), "a");
    // A destination that skips the prefix is not ours.
    let res = alice_copy(&srv, "/files/dav/a.txt", "/dav/c.txt", &[]).await;
    assert_eq!(res.status(), StatusCode::BAD_GATEWAY);
}

// ---- the door ----

#[tokio::test]
async fn copy_is_405_when_the_door_is_closed() {
    // Write switch off.
    let off = spawn(|c| {
        c.webdav = true;
        c.auth = vec!["alice:pw1".into()];
    })
    .await;
    // Write on, but nobody signed in, no user defined: anonymous never writes over DAV.
    let anon = spawn(|c| {
        c.webdav = true;
        c.write = true;
    })
    .await;
    // Rules where bob may only read.
    let reader = with_rules(&["read"], &[], vec![], |_| {}).await;
    for (srv, who) in [
        (&off, Some(("alice", "pw1"))),
        (&anon, None),
        (&reader, Some(("bob", "pw2"))),
    ] {
        srv.write("a.txt", b"a");
        let mut req = srv
            .client
            .request(copy_method(), srv.at("/dav/a.txt"))
            .header("Destination", "/dav/b.txt");
        if let Some((u, p)) = who {
            req = req.basic_auth(u, Some(p));
        }
        let res = req.send().await.unwrap();
        assert_eq!(res.status(), StatusCode::METHOD_NOT_ALLOWED);
        assert!(!exists(srv, "b.txt"));
    }
}
