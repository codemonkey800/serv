//! `MOVE` under `/dav/`: what it renames, moves and replaces, what it refuses, and who may use
//! it. The write verbs are open only to a signed-in caller who holds a write operation
//! somewhere; for everyone else they are the 405 of a read-only mount.

mod common;

use std::path::Path;

use reqwest::{Method, StatusCode, header};
use serv::access::FileRule;

use common::{TestServer, spawn};

const READ_ONLY_ALLOW: &str = "OPTIONS, GET, HEAD, PROPFIND";

/// `MOVE from` as `user`, to `Destination: to`, with extra `headers`.
async fn mv_as(
    srv: &TestServer,
    (user, password): (&str, &str),
    from: &str,
    to: &str,
    headers: &[(&str, &str)],
) -> reqwest::Response {
    let mut req = srv
        .client
        .request(Method::from_bytes(b"MOVE").unwrap(), srv.at(from))
        .basic_auth(user, Some(password))
        .header("destination", to);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    req.send().await.expect("MOVE")
}

const ALICE: (&str, &str) = ("alice", "pw1");
const BOB: (&str, &str) = ("bob", "pw2");

async fn mv(srv: &TestServer, from: &str, to: &str) -> reqwest::Response {
    mv_as(srv, ALICE, from, to, &[]).await
}

async fn mv_with(
    srv: &TestServer,
    from: &str,
    to: &str,
    headers: &[(&str, &str)],
) -> reqwest::Response {
    mv_as(srv, ALICE, from, to, headers).await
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
async fn with_rules(bob_ops: &[&'static str], dirs: &[&str], extra: Vec<FileRule>) -> TestServer {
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
    })
    .await
}

fn exists(srv: &TestServer, rel: &str) -> bool {
    std::fs::symlink_metadata(srv.path(rel)).is_ok()
}

fn read(srv: &TestServer, rel: &str) -> String {
    std::fs::read_to_string(srv.path(rel)).unwrap()
}

/// Names under `dir`, sorted, for "nothing was left behind" checks.
fn names(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    out.sort();
    out
}

// ---- what it moves ----

#[tokio::test]
async fn move_renames_a_file_in_its_folder() {
    let srv = writable().await;
    srv.write("d/a.txt", b"hello");
    let res = mv(&srv, "/dav/d/a.txt", "/dav/d/b.txt").await;
    assert_eq!(res.status(), StatusCode::CREATED);
    assert_eq!(res.headers()[header::LOCATION], "/dav/d/b.txt");
    assert!(res.bytes().await.unwrap().is_empty());
    assert!(!exists(&srv, "d/a.txt"));
    assert_eq!(read(&srv, "d/b.txt"), "hello");
}

#[tokio::test]
async fn move_renames_in_the_root_and_percent_decodes_names() {
    let srv = writable().await;
    srv.write("a b.txt", b"x");
    let res = mv(&srv, "/dav/a%20b.txt", "/dav/c%20d%C3%A9.txt").await;
    assert_eq!(res.status(), StatusCode::CREATED);
    assert_eq!(res.headers()[header::LOCATION], "/dav/c%20d%C3%A9.txt");
    assert_eq!(read(&srv, "c dé.txt"), "x");
    assert_eq!(names(srv.root_path()), ["c dé.txt"]);
}

#[tokio::test]
async fn move_moves_a_file_to_another_folder() {
    let srv = writable().await;
    srv.write("a.txt", b"a");
    srv.mkdir("d");
    let res = mv(&srv, "/dav/a.txt", "/dav/d/a.txt").await;
    assert_eq!(res.status(), StatusCode::CREATED);
    assert_eq!(read(&srv, "d/a.txt"), "a");
    assert!(!exists(&srv, "a.txt"));
}

#[tokio::test]
async fn move_treats_a_destination_starting_with_slash_as_a_path() {
    let srv = writable().await;
    srv.write("source.txt", b"content");
    #[cfg(unix)]
    srv.mkdir("x:");

    let res = mv(&srv, "/dav/source.txt", "/dav/x://y.txt").await;
    if cfg!(windows) {
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
        assert!(exists(&srv, "source.txt"));
    } else {
        assert_eq!(res.status(), StatusCode::CREATED);
        assert_eq!(read(&srv, "x:/y.txt"), "content");
        assert!(!exists(&srv, "source.txt"));
    }
}

#[tokio::test]
async fn move_moves_and_renames_at_once() {
    let srv = writable().await;
    srv.write("a.txt", b"a");
    srv.mkdir("d/e");
    let res = mv(&srv, "/dav/a.txt", "/dav/d/e/z.md").await;
    assert_eq!(res.status(), StatusCode::CREATED);
    assert_eq!(read(&srv, "d/e/z.md"), "a");
    assert!(!exists(&srv, "a.txt"));
    // Back out to the root.
    let res = mv(&srv, "/dav/d/e/z.md", "/dav/y.md").await;
    assert_eq!(res.status(), StatusCode::CREATED);
    assert_eq!(read(&srv, "y.md"), "a");
}

#[tokio::test]
async fn move_takes_a_folder_with_its_children() {
    let srv = writable().await;
    srv.write("src/one.txt", b"1");
    srv.write("src/inner/two.txt", b"2");
    srv.mkdir("dst");
    let res = mv(&srv, "/dav/src/", "/dav/dst/moved/").await;
    assert_eq!(res.status(), StatusCode::CREATED);
    assert_eq!(res.headers()[header::LOCATION], "/dav/dst/moved/");
    assert!(!exists(&srv, "src"));
    assert_eq!(read(&srv, "dst/moved/one.txt"), "1");
    assert_eq!(read(&srv, "dst/moved/inner/two.txt"), "2");
    // A folder renames in place without a trailing slash on the source too.
    let res = mv(&srv, "/dav/dst/moved", "/dav/dst/again").await;
    assert_eq!(res.status(), StatusCode::CREATED);
    assert_eq!(read(&srv, "dst/again/inner/two.txt"), "2");
}

#[tokio::test]
async fn a_case_only_rename_works() {
    let srv = writable().await;
    srv.write("readme.md", b"r");
    let res = mv(&srv, "/dav/readme.md", "/dav/README.md").await;
    assert_eq!(res.status(), StatusCode::CREATED);
    assert_eq!(names(srv.root_path()), ["README.md"]);
}

#[cfg(unix)]
#[tokio::test]
async fn a_symlink_moves_as_the_link() {
    use std::os::unix::fs::symlink;
    let srv = writable().await;
    srv.write("real/in.txt", b"i");
    srv.mkdir("d");
    symlink("real", srv.path("alias")).unwrap();
    let res = mv(&srv, "/dav/alias", "/dav/d/alias2").await;
    assert_eq!(res.status(), StatusCode::CREATED);
    assert!(
        std::fs::symlink_metadata(srv.path("d/alias2"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(!exists(&srv, "alias"));
    assert_eq!(read(&srv, "real/in.txt"), "i");
}

// ---- Overwrite ----

#[tokio::test]
async fn overwrite_f_on_a_taken_name_is_412_and_touches_nothing() {
    let srv = writable().await;
    srv.write("a.txt", b"new");
    srv.write("b.txt", b"old");
    srv.write("dir/x.txt", b"x");
    for (from, to) in [
        ("/dav/a.txt", "/dav/b.txt"),
        ("/dav/a.txt", "/dav/dir"),
        ("/dav/dir/", "/dav/b.txt"),
    ] {
        let res = mv_with(&srv, from, to, &[("overwrite", "F")]).await;
        assert_eq!(res.status(), StatusCode::PRECONDITION_FAILED, "{from} {to}");
    }
    assert_eq!(read(&srv, "a.txt"), "new");
    assert_eq!(read(&srv, "b.txt"), "old");
    assert_eq!(read(&srv, "dir/x.txt"), "x");
    // A free name needs no `Overwrite`.
    let res = mv_with(&srv, "/dav/a.txt", "/dav/c.txt", &[("overwrite", "F")]).await;
    assert_eq!(res.status(), StatusCode::CREATED);
}

#[tokio::test]
async fn a_malformed_if_header_is_400_even_when_the_destination_exists() {
    let srv = writable().await;
    srv.write("a.txt", b"source");
    srv.write("b.txt", b"destination");

    for to in ["/dav/c.txt", "/dav/b.txt"] {
        let res = mv_with(&srv, "/dav/a.txt", to, &[("overwrite", "F"), ("if", "(")]).await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST, "{to}");
    }
    assert_eq!(read(&srv, "a.txt"), "source");
    assert_eq!(read(&srv, "b.txt"), "destination");
    assert!(!exists(&srv, "c.txt"));
}

#[tokio::test]
async fn overwrite_t_is_the_default_and_replaces_with_204() {
    let srv = writable().await;
    srv.write("a.txt", b"new");
    srv.write("b.txt", b"old");
    let res = mv(&srv, "/dav/a.txt", "/dav/b.txt").await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert!(res.headers().get(header::LOCATION).is_none());
    assert_eq!(read(&srv, "b.txt"), "new");
    assert!(!exists(&srv, "a.txt"));
    srv.write("c.txt", b"c");
    let res = mv_with(&srv, "/dav/c.txt", "/dav/b.txt", &[("overwrite", "T")]).await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert_eq!(read(&srv, "b.txt"), "c");
    // Nothing of the replaced file or the move is left in the folder.
    assert_eq!(names(srv.root_path()), ["b.txt"]);
}

#[tokio::test]
async fn overwrite_replaces_folders_and_across_kinds() {
    let srv = writable().await;
    srv.write("src/f.txt", b"f");
    srv.write("dst/old/deep/o.txt", b"o");
    // A folder over a non-empty folder.
    let res = mv(&srv, "/dav/src", "/dav/dst/old").await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert_eq!(read(&srv, "dst/old/f.txt"), "f");
    assert!(!exists(&srv, "dst/old/deep"));
    // A file over a folder, and a folder over a file.
    srv.write("file", b"F");
    let res = mv(&srv, "/dav/file", "/dav/dst/old").await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert_eq!(read(&srv, "dst/old"), "F");
    srv.write("dir/in.txt", b"i");
    let res = mv(&srv, "/dav/dir/", "/dav/dst/old").await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert_eq!(read(&srv, "dst/old/in.txt"), "i");
    #[cfg(unix)]
    assert_eq!(names(&srv.path("dst")), ["old"]);
    #[cfg(not(unix))]
    {
        let dst = srv.path("dst");
        let (asides, visible): (Vec<_>, Vec<_>) = names(&dst)
            .into_iter()
            .partition(|name| name.starts_with(".serv-upload-") && name.ends_with(".part"));
        assert_eq!(visible, ["old"]);
        assert_eq!(asides.len(), 2);
        for name in asides {
            assert!(dst.join(&name).is_dir(), "{name} should be a folder");
        }
    }
}

#[tokio::test]
async fn a_bad_overwrite_header_is_400() {
    let srv = writable().await;
    srv.write("a.txt", b"a");
    let res = mv_with(&srv, "/dav/a.txt", "/dav/b.txt", &[("overwrite", "maybe")]).await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert_eq!(names(srv.root_path()), ["a.txt"]);
}

// ---- what it refuses ----

#[tokio::test]
async fn a_missing_source_is_404() {
    let srv = writable().await;
    srv.mkdir("d");
    for from in ["/dav/nope.txt", "/dav/d/nope", "/dav/nodir/x"] {
        let res = mv(&srv, from, "/dav/d/x").await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "{from}");
    }
    assert_eq!(names(srv.root_path()), ["d"]);
}

#[tokio::test]
async fn a_missing_source_is_404_even_when_the_destination_folder_is_missing_too() {
    let srv = writable().await;
    srv.mkdir("d");
    for (from, to) in [
        ("/dav/nope.txt", "/dav/nodir/x"),
        ("/dav/d/nope", "/dav/x/y/z"),
        ("/dav/nodir/x", "/dav/nodir2/x"),
    ] {
        let res = mv(&srv, from, to).await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "{from} -> {to}");
    }
    assert_eq!(names(srv.root_path()), ["d"]);
}

#[tokio::test]
async fn a_missing_destination_folder_is_409() {
    let srv = writable().await;
    srv.write("a.txt", b"a");
    srv.write("f.txt", b"f");
    for to in ["/dav/nodir/a.txt", "/dav/f.txt/a.txt", "/dav/x/y/z"] {
        let res = mv(&srv, "/dav/a.txt", to).await;
        assert_eq!(res.status(), StatusCode::CONFLICT, "{to}");
    }
    assert_eq!(read(&srv, "a.txt"), "a");
    assert_eq!(names(srv.root_path()), ["a.txt", "f.txt"]);
}

#[tokio::test]
async fn a_folder_cannot_go_into_itself() {
    let srv = writable().await;
    srv.write("a/b/f.txt", b"f");
    for to in ["/dav/a/x", "/dav/a/b/x", "/dav/a/b/c"] {
        let res = mv(&srv, "/dav/a/", to).await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST, "{to}");
    }
    assert_eq!(read(&srv, "a/b/f.txt"), "f");
    // Nor can it replace the folder it sits in.
    let res = mv(&srv, "/dav/a/b/", "/dav/a").await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert_eq!(read(&srv, "a/b/f.txt"), "f");
}

#[tokio::test]
async fn the_source_as_the_destination_is_403() {
    let srv = writable().await;
    srv.write("a.txt", b"a");
    srv.mkdir("d");
    for (from, to) in [
        ("/dav/a.txt", "/dav/a.txt"),
        ("/dav/d", "/dav/d/"),
        ("/dav/d/", "/dav/d"),
    ] {
        let res = mv(&srv, from, to).await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "{from} {to}");
    }
    assert_eq!(read(&srv, "a.txt"), "a");
}

#[tokio::test]
async fn the_mount_root_is_neither_moved_nor_replaced() {
    let srv = writable().await;
    srv.write("a.txt", b"a");
    srv.mkdir("d");
    let res = mv(&srv, "/dav/", "/dav/d/x").await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    for to in ["/dav/", "/dav"] {
        let res = mv(&srv, "/dav/a.txt", to).await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "{to}");
    }
    assert_eq!(names(srv.root_path()), ["a.txt", "d"]);
}

#[tokio::test]
async fn depth_other_than_infinity_on_a_folder_is_400() {
    let srv = writable().await;
    srv.write("d/f.txt", b"f");
    srv.write("a.txt", b"a");
    for depth in ["0", "1"] {
        let res = mv_with(&srv, "/dav/d/", "/dav/e", &[("depth", depth)]).await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST, "Depth: {depth}");
        assert!(exists(&srv, "d/f.txt"));
    }
    let res = mv_with(&srv, "/dav/d/", "/dav/e", &[("depth", "infinity")]).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    // A file ignores it.
    let res = mv_with(&srv, "/dav/a.txt", "/dav/b.txt", &[("depth", "0")]).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    let res = mv_with(&srv, "/dav/b.txt", "/dav/c.txt", &[("depth", "bogus")]).await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn reserved_hidden_and_probe_destination_names_are_403() {
    let srv = spawn(|c| {
        c.webdav = true;
        c.write = true;
        c.auth = vec!["alice:pw1".into()];
        c.dotfiles = false;
        c.hide = vec!["*.log".parse().unwrap()];
    })
    .await;
    srv.write("a.txt", b"a");
    srv.mkdir("ok");
    for to in [
        "/dav/__serv",
        "/dav/__serv/x",
        "/dav/dav",
        "/dav/dav/x",
        "/dav/ok/.serv-upload-1.part",
        "/dav/.secret",
        "/dav/ok/.secret",
        "/dav/x.log",
        "/dav/.DS_Store",
        "/dav/ok/._thing",
    ] {
        let res = mv(&srv, "/dav/a.txt", to).await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "{to}");
    }
    assert_eq!(read(&srv, "a.txt"), "a");
    assert_eq!(names(srv.root_path()), ["a.txt", "ok"]);
    assert_eq!(names(&srv.path("ok")), Vec::<String>::new());
}

#[tokio::test]
async fn hidden_and_probe_sources_are_404() {
    let srv = spawn(|c| {
        c.webdav = true;
        c.write = true;
        c.auth = vec!["alice:pw1".into()];
        c.dotfiles = false;
    })
    .await;
    srv.write(".secret", b"s");
    srv.write(".DS_Store", b"d");
    srv.write("._thing", b"t");
    for from in ["/dav/.secret", "/dav/.DS_Store", "/dav/._thing"] {
        let res = mv(&srv, from, "/dav/x").await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "{from}");
    }
    assert!(!exists(&srv, "x"));
    assert_eq!(read(&srv, ".secret"), "s");
}

#[cfg(unix)]
#[tokio::test]
async fn a_relative_link_is_not_moved_to_where_it_would_leave_the_root() {
    use std::os::unix::fs::symlink;
    let srv = writable().await;
    srv.mkdir("a/b");
    srv.mkdir("c");
    // `up` reaches the root from `a/b`, but would reach past it from `/`.
    symlink("..", srv.path("a/b/up")).unwrap();
    let res = mv(&srv, "/dav/a/b/up", "/dav/up").await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert!(exists(&srv, "a/b/up"));
    assert!(!exists(&srv, "up"));
}

// ---- Destination ----

#[tokio::test]
async fn destination_may_be_a_full_url_or_a_path() {
    let srv = writable().await;
    srv.write("a.txt", b"a");
    let url = format!("{}/dav/b.txt", srv.url);
    let res = mv(&srv, "/dav/a.txt", &url).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    assert_eq!(res.headers()[header::LOCATION], "/dav/b.txt");
    let res = mv(&srv, "/dav/b.txt", "/dav/c%20d.txt").await;
    assert_eq!(res.status(), StatusCode::CREATED);
    assert_eq!(read(&srv, "c d.txt"), "a");
    // A query or fragment isn't part of the name.
    let res = mv(&srv, "/dav/c%20d.txt", "/dav/e.txt?x=1").await;
    assert_eq!(res.status(), StatusCode::CREATED);
    assert_eq!(names(srv.root_path()), ["e.txt"]);
}

#[tokio::test]
async fn destination_that_is_not_ours_is_502_and_a_missing_one_400() {
    let srv = writable().await;
    srv.write("a.txt", b"a");
    for to in [
        "http://other.example/dav/b.txt",
        "http://127.0.0.1:1/dav/b.txt",
        "/b.txt",
        "/files/b.txt",
        "/__serv/b.txt",
    ] {
        let res = mv(&srv, "/dav/a.txt", to).await;
        assert_eq!(res.status(), StatusCode::BAD_GATEWAY, "{to}");
    }
    let res = srv
        .client
        .request(Method::from_bytes(b"MOVE").unwrap(), srv.at("/dav/a.txt"))
        .basic_auth("alice", Some("pw1"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert_eq!(names(srv.root_path()), ["a.txt"]);
}

#[tokio::test]
async fn move_works_under_a_path_prefix() {
    let prefix = serv::prefix::PathPrefix::parse("/files").unwrap();
    let srv = spawn(|c| {
        c.webdav = true;
        c.write = true;
        c.auth = vec!["alice:pw1".into()];
        c.path_prefix = prefix;
    })
    .await;
    srv.write("a.txt", b"a");
    srv.mkdir("d");
    let res = mv(&srv, "/files/dav/a.txt", "/files/dav/d/b.txt").await;
    assert_eq!(res.status(), StatusCode::CREATED);
    assert_eq!(res.headers()[header::LOCATION], "/files/dav/d/b.txt");
    assert_eq!(read(&srv, "d/b.txt"), "a");
    // A full URL carries the prefix too; one outside it is not ours.
    let url = format!("{}/files/dav/c.txt", srv.url);
    let res = mv(&srv, "/files/dav/d/b.txt", &url).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    let res = mv(&srv, "/files/dav/c.txt", "/dav/c2.txt").await;
    assert_eq!(res.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(read(&srv, "c.txt"), "a");
}

// ---- permissions ----

#[tokio::test]
async fn move_with_rename_alone_stays_within_one_rule() {
    // bob may rename under /open and /also, and only read under /shut.
    let srv = with_rules(
        &["upload"],
        &["open", "also", "shut"],
        vec![
            FileRule::new("/open", &[("anyone", "read"), ("bob", "rename")]),
            FileRule::new("/also", &[("anyone", "read"), ("bob", "rename")]),
            FileRule::new("/shut", &[("anyone", "read")]),
        ],
    )
    .await;
    srv.write("open/a.txt", b"a");
    srv.write("shut/s.txt", b"s");
    // A rename within one rule works, even though a move to a different rule is refused.
    let res = mv_as(&srv, BOB, "/dav/open/a.txt", "/dav/open/b.txt", &[]).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    let res = mv_as(&srv, BOB, "/dav/open/b.txt", "/dav/also/b.txt", &[]).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert!(!exists(&srv, "also/b.txt"));
    // Read alone also can't move across a rule boundary or rename in place.
    let res = mv_as(&srv, BOB, "/dav/shut/s.txt", "/dav/open/s.txt", &[]).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let res = mv_as(&srv, BOB, "/dav/open/b.txt", "/dav/shut/b.txt", &[]).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let res = mv_as(&srv, BOB, "/dav/shut/s.txt", "/dav/shut/t.txt", &[]).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert_eq!(read(&srv, "open/b.txt"), "a");
    assert_eq!(read(&srv, "shut/s.txt"), "s");
    assert!(!exists(&srv, "open/s.txt"));
    assert!(!exists(&srv, "shut/b.txt"));
    assert!(!exists(&srv, "shut/t.txt"));
}

#[tokio::test]
async fn move_without_rename_anywhere_is_refused_by_the_guard() {
    // bob may upload but not rename.
    let srv = with_rules(&["upload", "delete"], &[], vec![]).await;
    srv.write("a.txt", b"a");
    let res = mv_as(&srv, BOB, "/dav/a.txt", "/dav/b.txt", &[]).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert_eq!(names(srv.root_path()), ["a.txt"]);
}

#[tokio::test]
async fn replacing_needs_delete_at_the_destination() {
    let srv = with_rules(&["rename"], &[], vec![]).await;
    srv.write("a.txt", b"new");
    srv.write("b.txt", b"old");
    let res = mv_as(&srv, BOB, "/dav/a.txt", "/dav/b.txt", &[]).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert_eq!(read(&srv, "a.txt"), "new");
    assert_eq!(read(&srv, "b.txt"), "old");
    // A free name needs only `rename`, and `Overwrite: F` never looks at `delete`.
    let res = mv_as(&srv, BOB, "/dav/a.txt", "/dav/c.txt", &[]).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    let res = mv_as(&srv, BOB, "/dav/c.txt", "/dav/b.txt", &[("overwrite", "F")]).await;
    assert_eq!(res.status(), StatusCode::PRECONDITION_FAILED);
    assert_eq!(names(srv.root_path()), ["b.txt", "c.txt"]);
}

#[tokio::test]
async fn replacing_is_checked_per_folder() {
    // bob holds delete only under /open.
    let srv = with_rules(
        &["rename"],
        &["open", "shut"],
        vec![
            FileRule::new(
                "/open",
                &[("anyone", "read"), ("bob", "rename"), ("bob", "delete")],
            ),
            FileRule::new("/shut", &[("anyone", "read"), ("bob", "rename")]),
        ],
    )
    .await;
    srv.write("open/a.txt", b"a");
    srv.write("open/b.txt", b"b");
    srv.write("shut/c.txt", b"c");
    let res = mv_as(&srv, BOB, "/dav/open/a.txt", "/dav/open/b.txt", &[]).await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    srv.write("open/d.txt", b"d");
    let res = mv_as(&srv, BOB, "/dav/open/d.txt", "/dav/shut/c.txt", &[]).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert_eq!(read(&srv, "shut/c.txt"), "c");
    assert_eq!(read(&srv, "open/d.txt"), "d");
}

#[tokio::test]
async fn a_folder_with_its_own_rule_stays_put() {
    let srv = with_rules(
        &["rename"],
        &["pinned", "plain"],
        vec![FileRule::new(
            "/pinned",
            &[("anyone", "read"), ("alice", "all")],
        )],
    )
    .await;
    srv.write("pinned/f.txt", b"f");
    let res = mv(&srv, "/dav/pinned/", "/dav/moved").await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    // Nor can it be replaced by a move.
    let res = mv(&srv, "/dav/plain/", "/dav/pinned").await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert_eq!(read(&srv, "pinned/f.txt"), "f");
    assert!(exists(&srv, "plain"));
}

// ---- the door ----

#[tokio::test]
async fn move_is_405_when_the_door_is_closed() {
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
    let reader = with_rules(&["read"], &[], vec![]).await;

    for (srv, who) in [(&off, ALICE), (&anon, ("", "")), (&reader, BOB)] {
        srv.write("a.txt", b"a");
        for from in ["/dav/a.txt", "/dav/missing"] {
            let mut req = srv
                .client
                .request(Method::from_bytes(b"MOVE").unwrap(), srv.at(from))
                .header("destination", "/dav/b.txt");
            if !who.0.is_empty() {
                req = req.basic_auth(who.0, Some(who.1));
            }
            let res = req.send().await.unwrap();
            assert_eq!(res.status(), StatusCode::METHOD_NOT_ALLOWED, "{from}");
            assert_eq!(res.headers()[header::ALLOW], READ_ONLY_ALLOW, "{from}");
        }
        assert_eq!(names(srv.root_path()), ["a.txt"]);
    }
}

#[tokio::test]
async fn an_anonymous_caller_is_challenged_once_a_user_is_defined() {
    let srv = writable().await;
    srv.write("a.txt", b"a");
    let res = srv
        .client
        .request(Method::from_bytes(b"MOVE").unwrap(), srv.at("/dav/a.txt"))
        .header("destination", "/dav/b.txt")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(names(srv.root_path()), ["a.txt"]);
}

#[tokio::test]
async fn a_cross_site_request_is_refused() {
    let srv = writable().await;
    srv.write("a.txt", b"a");
    for h in [
        ("sec-fetch-site", "cross-site"),
        ("origin", "http://evil.example"),
    ] {
        let res = mv_with(&srv, "/dav/a.txt", "/dav/b.txt", &[h]).await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "{h:?}");
    }
    assert_eq!(names(srv.root_path()), ["a.txt"]);
}

#[tokio::test]
async fn a_malformed_if_header_is_400_and_an_unmet_one_412() {
    let srv = writable().await;
    srv.write("a.txt", b"a");
    let res = mv_with(&srv, "/dav/a.txt", "/dav/b.txt", &[("if", "nonsense")]).await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    let res = mv_with(
        &srv,
        "/dav/a.txt",
        "/dav/b.txt",
        &[("if", "(<urn:uuid:no-such-lock>)")],
    )
    .await;
    assert_eq!(res.status(), StatusCode::PRECONDITION_FAILED);
    assert_eq!(names(srv.root_path()), ["a.txt"]);
}

/// Sends `MOVE` with an absolute-form request target and no `Host` header, the shape HTTP/2's
/// `:authority` takes once it reaches the handlers. Returns the status code.
async fn move_without_host(srv: &TestServer, from: &str, destination: &str) -> u16 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let authority = srv.url.trim_start_matches("http://");
    let request = format!(
        "MOVE http://{authority}{from} HTTP/1.1\r\nauthorization: Basic YWxpY2U6cHcx\r\n\
         destination: {destination}\r\nconnection: close\r\n\r\n"
    );
    let mut stream = tokio::net::TcpStream::connect(authority).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut reply = String::new();
    stream.read_to_string(&mut reply).await.unwrap();
    reply
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or_else(|| panic!("no status line in {reply:?}"))
}

#[tokio::test]
async fn a_full_url_destination_works_with_no_host_header() {
    let srv = writable().await;
    srv.write("a.txt", b"a");
    let to = format!("{}/dav/b.txt", srv.url);
    assert_eq!(move_without_host(&srv, "/dav/a.txt", &to).await, 201);
    assert_eq!(read(&srv, "b.txt"), "a");
    // Another host is still not ours.
    let other = "http://other.example/dav/c.txt";
    assert_eq!(move_without_host(&srv, "/dav/b.txt", other).await, 502);
    assert_eq!(names(srv.root_path()), ["b.txt"]);
}
