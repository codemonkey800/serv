//! `MKCOL` and `DELETE` under `/dav/`: what they create and remove, what they refuse, and who
//! may use them. The write verbs are open only to a signed-in caller who holds a write
//! operation somewhere; for everyone else they are the 405 of a read-only mount.

mod common;

use std::path::Path;

use reqwest::{Method, StatusCode, header};
use serv::access::FileRule;

use common::{TestServer, spawn};

const READ_ONLY_ALLOW: &str = "OPTIONS, GET, HEAD, PROPFIND";

fn method(name: &str) -> Method {
    Method::from_bytes(name.as_bytes()).unwrap()
}

/// `verb path` as alice, with extra `headers`.
async fn as_alice(
    srv: &TestServer,
    verb: &str,
    path: &str,
    headers: &[(&str, &str)],
) -> reqwest::Response {
    as_user(srv, "alice", "pw1", verb, path, headers).await
}

async fn as_user(
    srv: &TestServer,
    user: &str,
    password: &str,
    verb: &str,
    path: &str,
    headers: &[(&str, &str)],
) -> reqwest::Response {
    let mut req = srv
        .client
        .request(method(verb), srv.at(path))
        .basic_auth(user, Some(password));
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    req.send().await.expect(verb)
}

/// A `--webdav --write` server where alice holds every operation.
async fn writable() -> TestServer {
    spawn(|c| {
        c.webdav = true;
        c.write = true;
        c.auth = vec!["alice:pw1".into()];
    })
    .await
}

/// A `--webdav` server with a per-folder rule table: anyone reads, alice holds everything and
/// bob holds `bob_ops` only. `dirs` exist before the rules are checked.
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

fn exists(srv: &TestServer, rel: &str) -> bool {
    std::fs::symlink_metadata(srv.path(rel)).is_ok()
}

/// Names under `dir`, sorted, for "nothing was created" checks.
fn names(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    out.sort();
    out
}

async fn error_code(res: reqwest::Response) -> String {
    let body: serde_json::Value = res.json().await.expect("a JSON error");
    body["error"].as_str().unwrap_or_default().to_owned()
}

// ---- MKCOL ----

#[tokio::test]
async fn mkcol_creates_a_folder_with_a_location() {
    let srv = writable().await;
    let res = as_alice(&srv, "MKCOL", "/dav/new", &[]).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    assert_eq!(res.headers()[header::LOCATION], "/dav/new/");
    assert!(srv.path("new").is_dir());
    // A trailing slash is the folder's own URL.
    let res = as_alice(&srv, "MKCOL", "/dav/other/", &[]).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    assert!(srv.path("other").is_dir());
    // It lists, and takes children.
    let res = as_alice(&srv, "MKCOL", "/dav/new/inner", &[]).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    assert_eq!(res.headers()[header::LOCATION], "/dav/new/inner/");
    assert!(srv.path("new/inner").is_dir());
}

#[tokio::test]
async fn mkcol_percent_encodes_the_location() {
    let srv = writable().await;
    let res = as_alice(&srv, "MKCOL", "/dav/my%20docs", &[]).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    assert_eq!(res.headers()[header::LOCATION], "/dav/my%20docs/");
    assert!(srv.path("my docs").is_dir());
}

#[tokio::test]
async fn mkcol_on_an_existing_name_is_405() {
    let srv = writable().await;
    srv.write("f.txt", b"keep");
    srv.mkdir("d");
    for path in ["/dav/f.txt", "/dav/d", "/dav/d/", "/dav/", "/dav"] {
        let res = as_alice(&srv, "MKCOL", path, &[]).await;
        assert_eq!(res.status(), StatusCode::METHOD_NOT_ALLOWED, "{path}");
    }
    assert_eq!(std::fs::read(srv.path("f.txt")).unwrap(), b"keep");
}

#[tokio::test]
async fn mkcol_with_a_missing_parent_is_409_and_creates_nothing() {
    let srv = writable().await;
    srv.write("f.txt", b"x");
    for path in ["/dav/a/b", "/dav/a/b/c/", "/dav/f.txt/sub"] {
        let res = as_alice(&srv, "MKCOL", path, &[]).await;
        assert_eq!(res.status(), StatusCode::CONFLICT, "{path}");
    }
    assert_eq!(names(srv.root_path()), ["f.txt"]);
}

#[tokio::test]
async fn mkcol_with_a_body_is_415() {
    let srv = writable().await;
    let res = srv
        .client
        .request(method("MKCOL"), srv.at("/dav/new"))
        .basic_auth("alice", Some("pw1"))
        .body("<mkcol/>")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert!(!exists(&srv, "new"));

    // A chunked body counts too.
    let chunks = futures_util::stream::iter([Ok::<_, std::io::Error>(b"<mkcol/>".to_vec())]);
    let res = srv
        .client
        .request(method("MKCOL"), srv.at("/dav/new"))
        .basic_auth("alice", Some("pw1"))
        .body(reqwest::Body::wrap_stream(chunks))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert!(!exists(&srv, "new"));

    // An empty body is no body.
    let res = srv
        .client
        .request(method("MKCOL"), srv.at("/dav/new"))
        .basic_auth("alice", Some("pw1"))
        .body("")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::CREATED);
}

#[tokio::test]
async fn mkcol_refuses_reserved_hidden_and_probe_names() {
    let srv = spawn(|c| {
        c.webdav = true;
        c.write = true;
        c.auth = vec!["alice:pw1".into()];
        c.dotfiles = false;
        c.hide = vec!["*.log".parse().unwrap()];
    })
    .await;
    srv.mkdir("dav");
    srv.mkdir("ok");
    let before = names(srv.root_path());
    for path in [
        "/dav/__serv",
        "/dav/dav",
        "/dav/dav/x",
        "/dav/ok/.serv-upload-1.part",
        "/dav/.secret",
        "/dav/ok/.secret",
        "/dav/x.log",
        "/dav/.DS_Store",
        "/dav/ok/._thing",
    ] {
        let res = as_alice(&srv, "MKCOL", path, &[]).await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "{path}");
    }
    assert_eq!(names(srv.root_path()), before);
    assert_eq!(names(&srv.path("ok")), Vec::<String>::new());
    assert_eq!(names(&srv.path("dav")), Vec::<String>::new());
}

#[tokio::test]
async fn mkcol_needs_mkdir_in_that_folder() {
    // bob may upload but not make folders anywhere: the guard refuses.
    let srv = with_rules(&["upload"], &[], vec![], |_| {}).await;
    let res = as_user(&srv, "bob", "pw2", "MKCOL", "/dav/new", &[]).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert!(!exists(&srv, "new"));
    // alice, who holds mkdir, may.
    let res = as_alice(&srv, "MKCOL", "/dav/new", &[]).await;
    assert_eq!(res.status(), StatusCode::CREATED);
}

#[tokio::test]
async fn mkcol_is_checked_per_folder() {
    // bob holds mkdir only under /open.
    let srv = with_rules(
        &["upload"],
        &["open", "shut"],
        vec![
            FileRule::new("/open", &[("anyone", "read"), ("bob", "mkdir")]),
            FileRule::new("/shut", &[("anyone", "read"), ("bob", "upload")]),
        ],
        |_| {},
    )
    .await;
    let res = as_user(&srv, "bob", "pw2", "MKCOL", "/dav/open/new", &[]).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    let res = as_user(&srv, "bob", "pw2", "MKCOL", "/dav/shut/new", &[]).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert!(!exists(&srv, "shut/new"));
}

// ---- DELETE ----

#[tokio::test]
async fn delete_removes_a_file() {
    let srv = writable().await;
    srv.write("a.txt", b"a");
    srv.write("b.txt", b"b");
    let res = as_alice(&srv, "DELETE", "/dav/a.txt", &[]).await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert!(res.bytes().await.unwrap().is_empty());
    assert!(!exists(&srv, "a.txt"));
    assert!(exists(&srv, "b.txt"));
    // A file ignores `Depth`.
    for depth in ["0", "1", "infinity"] {
        srv.write("c.txt", b"c");
        let res = as_alice(&srv, "DELETE", "/dav/c.txt", &[("depth", depth)]).await;
        assert_eq!(res.status(), StatusCode::NO_CONTENT, "Depth: {depth}");
        assert!(!exists(&srv, "c.txt"));
    }
}

#[tokio::test]
async fn delete_of_an_empty_folder_obeys_platform_support() {
    let srv = writable().await;
    srv.mkdir("empty");
    srv.mkdir("empty2");
    for (path, name) in [("/dav/empty", "empty"), ("/dav/empty2/", "empty2")] {
        let res = as_alice(&srv, "DELETE", path, &[]).await;
        if cfg!(unix) {
            assert_eq!(res.status(), StatusCode::NO_CONTENT);
            assert!(!exists(&srv, name));
        } else {
            assert_eq!(res.status(), StatusCode::CONFLICT);
            assert!(exists(&srv, name));
        }
    }
}

#[tokio::test]
async fn delete_refuses_a_folder_tree_with_hidden_children() {
    let srv = spawn(|c| {
        c.webdav = true;
        c.write = true;
        c.auth = vec!["alice:pw1".into()];
        c.dotfiles = false;
        c.hide = vec!["*.log".parse().unwrap()];
    })
    .await;
    srv.write("tree/a.txt", b"a");
    srv.write("tree/sub/deep/b.txt", b"b");
    srv.write("tree/.secret", b"hidden by dotfile rule");
    srv.write("tree/sub/x.log", b"hidden by --hide");
    srv.write("keep/k.txt", b"k");
    let res = as_alice(&srv, "DELETE", "/dav/tree/", &[("depth", "infinity")]).await;
    assert_eq!(res.status(), StatusCode::CONFLICT);
    for path in [
        "tree/a.txt",
        "tree/sub/deep/b.txt",
        "tree/.secret",
        "tree/sub/x.log",
    ] {
        assert!(exists(&srv, path), "{path}");
    }
    std::fs::remove_file(srv.path("tree/.secret")).unwrap();
    let res = as_alice(&srv, "DELETE", "/dav/tree/", &[("depth", "infinity")]).await;
    assert_eq!(res.status(), StatusCode::CONFLICT);
    assert!(exists(&srv, "tree/sub/x.log"));
    std::fs::remove_file(srv.path("tree/sub/x.log")).unwrap();
    let res = as_alice(&srv, "DELETE", "/dav/tree/", &[("depth", "infinity")]).await;
    if !cfg!(unix) {
        assert_eq!(res.status(), StatusCode::CONFLICT);
        assert!(exists(&srv, "tree/a.txt"));
        assert!(exists(&srv, "tree/sub/deep/b.txt"));
        assert!(exists(&srv, "keep/k.txt"));
        return;
    }
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert!(!exists(&srv, "tree"));
    assert!(exists(&srv, "keep/k.txt"));
    let res = srv
        .client
        .get(srv.at("/dav/tree/a.txt"))
        .basic_auth("alice", Some("pw1"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
}

#[cfg(unix)]
#[tokio::test]
async fn delete_of_a_symlink_removes_only_the_link() {
    use std::os::unix::fs::symlink;
    let srv = writable().await;
    srv.write("target/t.txt", b"t");
    srv.write("file.txt", b"f");
    symlink(srv.path("target"), srv.path("dirlink")).unwrap();
    symlink(srv.path("file.txt"), srv.path("filelink")).unwrap();
    let res = as_alice(&srv, "DELETE", "/dav/dirlink", &[]).await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert!(!exists(&srv, "dirlink"));
    assert_eq!(std::fs::read(srv.path("target/t.txt")).unwrap(), b"t");
    let res = as_alice(&srv, "DELETE", "/dav/filelink", &[]).await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert!(!exists(&srv, "filelink"));
    assert_eq!(std::fs::read(srv.path("file.txt")).unwrap(), b"f");
}

#[cfg(unix)]
#[tokio::test]
async fn delete_of_a_folder_removes_links_inside_without_following_them() {
    use std::os::unix::fs::symlink;
    let srv = writable().await;
    srv.write("outside/o.txt", b"o");
    srv.write("tree/a.txt", b"a");
    symlink(srv.path("outside"), srv.path("tree/link")).unwrap();
    let res = as_alice(&srv, "DELETE", "/dav/tree", &[]).await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert!(!exists(&srv, "tree"));
    assert_eq!(std::fs::read(srv.path("outside/o.txt")).unwrap(), b"o");
}

#[tokio::test]
async fn delete_of_a_missing_path_is_404() {
    let srv = writable().await;
    srv.write("a.txt", b"a");
    for path in [
        "/dav/missing",
        "/dav/missing/",
        "/dav/a.txt/x",
        "/dav/no/such/file",
    ] {
        let res = as_alice(&srv, "DELETE", path, &[]).await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "{path}");
    }
    assert_eq!(names(srv.root_path()), ["a.txt"]);
}

#[tokio::test]
async fn delete_of_the_mount_root_is_400() {
    let srv = writable().await;
    srv.write("a.txt", b"a");
    for path in ["/dav/", "/dav"] {
        let res = as_alice(&srv, "DELETE", path, &[]).await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST, "{path}");
    }
    assert_eq!(names(srv.root_path()), ["a.txt"]);
}

#[tokio::test]
async fn delete_of_a_folder_needs_depth_infinity() {
    let srv = writable().await;
    srv.write("tree/a.txt", b"a");
    for depth in ["0", "1"] {
        for path in ["/dav/tree", "/dav/tree/"] {
            let res = as_alice(&srv, "DELETE", path, &[("depth", depth)]).await;
            assert_eq!(
                res.status(),
                StatusCode::BAD_REQUEST,
                "{path} Depth: {depth}"
            );
        }
    }
    assert!(exists(&srv, "tree/a.txt"));
    // A malformed value is a 400 too, whatever the target.
    let res = as_alice(&srv, "DELETE", "/dav/tree", &[("depth", "2")]).await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert!(exists(&srv, "tree/a.txt"));
    let res = as_alice(&srv, "DELETE", "/dav/tree", &[("depth", "infinity")]).await;
    if cfg!(unix) {
        assert_eq!(res.status(), StatusCode::NO_CONTENT);
        assert!(!exists(&srv, "tree"));
    } else {
        assert_eq!(res.status(), StatusCode::CONFLICT);
        assert!(exists(&srv, "tree/a.txt"));
    }
}

#[tokio::test]
async fn delete_of_a_pinned_folder_is_403() {
    // /pinned has a rule of its own, so it can't be removed from its parent's rule.
    let srv = with_rules(
        &["all"],
        &["pinned"],
        vec![FileRule::new(
            "/pinned",
            &[("anyone", "read"), ("alice", "all")],
        )],
        |_| {},
    )
    .await;
    srv.write("pinned/p.txt", b"p");
    let res = as_alice(&srv, "DELETE", "/dav/pinned", &[]).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert!(exists(&srv, "pinned/p.txt"));
    // What is inside it is not pinned.
    let res = as_alice(&srv, "DELETE", "/dav/pinned/p.txt", &[]).await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn delete_of_a_hidden_name_is_404_and_a_probe_name_is_404() {
    let srv = spawn(|c| {
        c.webdav = true;
        c.write = true;
        c.auth = vec!["alice:pw1".into()];
        c.dotfiles = false;
        c.hide = vec!["*.log".parse().unwrap()];
    })
    .await;
    srv.write(".secret", b"s");
    srv.write("x.log", b"l");
    srv.write(".DS_Store", b"d");
    srv.write("ok/._thing", b"t");
    for path in [
        "/dav/.secret",
        "/dav/x.log",
        "/dav/.DS_Store",
        "/dav/ok/._thing",
    ] {
        let res = as_alice(&srv, "DELETE", path, &[]).await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "{path}");
    }
    for rel in [".secret", "x.log", ".DS_Store", "ok/._thing"] {
        assert!(exists(&srv, rel), "{rel}");
    }
}

#[tokio::test]
async fn delete_needs_delete_in_that_folder() {
    // bob may create folders and upload but never delete.
    let srv = with_rules(&["upload", "mkdir"], &[], vec![], |_| {}).await;
    srv.write("a.txt", b"a");
    srv.write("d/b.txt", b"b");
    for path in ["/dav/a.txt", "/dav/d", "/dav/d/b.txt"] {
        let res = as_user(&srv, "bob", "pw2", "DELETE", path, &[]).await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "{path}");
    }
    assert!(exists(&srv, "a.txt"));
    assert!(exists(&srv, "d/b.txt"));
    let res = as_alice(&srv, "DELETE", "/dav/a.txt", &[]).await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn delete_is_checked_per_folder() {
    // bob holds delete only under /open.
    let srv = with_rules(
        &["upload"],
        &["open", "shut"],
        vec![
            FileRule::new("/open", &[("anyone", "read"), ("bob", "delete")]),
            FileRule::new("/shut", &[("anyone", "read"), ("bob", "upload")]),
        ],
        |_| {},
    )
    .await;
    srv.write("open/a.txt", b"a");
    srv.write("shut/b.txt", b"b");
    let res = as_user(&srv, "bob", "pw2", "DELETE", "/dav/open/a.txt", &[]).await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let res = as_user(&srv, "bob", "pw2", "DELETE", "/dav/shut/b.txt", &[]).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert!(exists(&srv, "shut/b.txt"));
}

// ---- the door ----

#[tokio::test]
async fn both_verbs_are_405_when_the_door_is_closed() {
    // Write switch off.
    let off = spawn(|c| {
        c.webdav = true;
        c.auth = vec!["alice:pw1".into()];
    })
    .await;
    off.write("a.txt", b"a");
    // Write on, but nobody signed in, no user defined: anonymous never writes over DAV.
    let anon = spawn(|c| {
        c.webdav = true;
        c.write = true;
    })
    .await;
    anon.write("a.txt", b"a");
    // Rules where bob may only read.
    let reader = with_rules(&["read"], &[], vec![], |_| {}).await;
    reader.write("a.txt", b"a");

    for (srv, who) in [
        (&off, ("alice", "pw1")),
        (&anon, ("", "")),
        (&reader, ("bob", "pw2")),
    ] {
        for (verb, path) in [
            ("MKCOL", "/dav/new"),
            ("DELETE", "/dav/a.txt"),
            ("DELETE", "/dav/missing"),
        ] {
            let mut req = srv.client.request(method(verb), srv.at(path));
            if !who.0.is_empty() {
                req = req.basic_auth(who.0, Some(who.1));
            }
            let res = req.send().await.unwrap();
            assert_eq!(
                res.status(),
                StatusCode::METHOD_NOT_ALLOWED,
                "{verb} {path}"
            );
            assert_eq!(
                res.headers()[header::ALLOW],
                READ_ONLY_ALLOW,
                "{verb} {path}"
            );
        }
        assert_eq!(names(srv.root_path()), ["a.txt"]);
    }
}

#[tokio::test]
async fn an_anonymous_caller_is_challenged_once_a_user_is_defined() {
    let srv = writable().await;
    srv.write("a.txt", b"a");
    for (verb, path) in [("MKCOL", "/dav/new"), ("DELETE", "/dav/a.txt")] {
        let res = srv
            .client
            .request(method(verb), srv.at(path))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{verb}");
    }
    assert_eq!(names(srv.root_path()), ["a.txt"]);
}

#[tokio::test]
async fn a_cross_site_request_is_refused() {
    let srv = writable().await;
    srv.write("a.txt", b"a");
    for (verb, path) in [("MKCOL", "/dav/new"), ("DELETE", "/dav/a.txt")] {
        let res = as_alice(&srv, verb, path, &[("sec-fetch-site", "cross-site")]).await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "{verb}");
        let res = as_alice(&srv, verb, path, &[("origin", "http://evil.example")]).await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "{verb}");
    }
    assert_eq!(names(srv.root_path()), ["a.txt"]);
}

#[tokio::test]
async fn the_verbs_work_under_a_path_prefix() {
    let prefix = serv::prefix::PathPrefix::parse("/files").unwrap();
    let srv = spawn(|c| {
        c.webdav = true;
        c.write = true;
        c.auth = vec!["alice:pw1".into()];
        c.path_prefix = prefix;
    })
    .await;
    srv.write("a.txt", b"a");
    let res = as_alice(&srv, "MKCOL", "/files/dav/new", &[]).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    assert_eq!(res.headers()[header::LOCATION], "/files/dav/new/");
    assert!(srv.path("new").is_dir());
    let res = as_alice(&srv, "DELETE", "/files/dav/a.txt", &[]).await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert!(!exists(&srv, "a.txt"));
}

// ---- locks ----

#[tokio::test]
async fn a_malformed_if_header_is_400() {
    let srv = writable().await;
    srv.write("a.txt", b"a");
    let res = as_alice(&srv, "DELETE", "/dav/a.txt", &[("if", "nonsense")]).await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert!(exists(&srv, "a.txt"));
    // An `If` whose condition can't hold is a 412 and nothing happens.
    let res = as_alice(
        &srv,
        "MKCOL",
        "/dav/new",
        &[("if", "(<urn:uuid:no-such-lock>)")],
    )
    .await;
    assert_eq!(res.status(), StatusCode::PRECONDITION_FAILED);
    assert!(!exists(&srv, "new"));
    assert_eq!(error_code(res).await, "conflict");
}
