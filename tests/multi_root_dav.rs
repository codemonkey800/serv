//! WebDAV with several roots: `/dav/` is a read-only collection of the roots, and `/dav/<root>/`
//! is that root's mount.

mod multi_root_common;

use std::fs;
use std::path::Path;

use multi_root_common::{RootsServer, spawn_roots};
use reqwest::{Method, RequestBuilder, Response, StatusCode, header};
use serv::access::FileRule;
use serv::config::Config;

const LOCKINFO: &str = "<?xml version=\"1.0\" encoding=\"utf-8\"?><D:lockinfo xmlns:D=\"DAV:\">\
<D:lockscope><D:exclusive/></D:lockscope><D:locktype><D:write/></D:locktype></D:lockinfo>";

const PROPERTYUPDATE: &str = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
<D:propertyupdate xmlns:D=\"DAV:\" xmlns:Z=\"urn:x\"><D:set><D:prop><Z:a>1</Z:a></D:prop></D:set>\
</D:propertyupdate>";

/// One user with a password, who may do everything, and WebDAV.
fn writable(config: &mut Config) {
    config.auth = vec!["alice:pw".into()];
    config.write = true;
    config.webdav = true;
}

fn put(base: &Path, rel: &str, bytes: &str) {
    let path = base.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn read(base: &Path, rel: &str) -> String {
    fs::read_to_string(base.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

async fn spawn(roots: &[&str], files: &[(&str, &str)]) -> RootsServer {
    spawn_roots(roots, |base, c| {
        writable(c);
        for (rel, bytes) in files {
            put(base, rel, bytes);
        }
    })
    .await
}

/// A request as `alice` for `/dav{path}`.
fn request(server: &RootsServer, verb: &str, path: &str) -> RequestBuilder {
    let method = Method::from_bytes(verb.as_bytes()).unwrap();
    server
        .client
        .request(method, format!("{}/dav{path}", server.url))
        .basic_auth("alice", Some("pw"))
}

async fn send(request: RequestBuilder) -> Response {
    request.send().await.expect("request")
}

async fn status(server: &RootsServer, verb: &str, path: &str) -> StatusCode {
    send(request(server, verb, path)).await.status()
}

/// The 207 body of a `PROPFIND` of `/dav{path}`.
async fn propfind(server: &RootsServer, path: &str, depth: &str) -> String {
    let response = send(request(server, "PROPFIND", path).header("Depth", depth)).await;
    assert_eq!(response.status(), StatusCode::MULTI_STATUS, "{path}");
    response.text().await.expect("body")
}

/// What every `<D:{tag}>` of a multistatus holds, in order.
fn all<'a>(xml: &'a str, tag: &str) -> Vec<&'a str> {
    let (open, close) = (format!("<D:{tag}>"), format!("</D:{tag}>"));
    xml.split(&open)
        .skip(1)
        .map(|rest| rest.split_once(&close).expect("closing tag").0)
        .collect()
}

fn sorted(mut v: Vec<&str>) -> Vec<&str> {
    v.sort_unstable();
    v
}

/// The `<D:response>` of the resource at `href`.
fn entry<'a>(xml: &'a str, href: &str) -> &'a str {
    let wanted = format!("<D:href>{href}</D:href>");
    all(xml, "response")
        .into_iter()
        .find(|r| r.starts_with(&wanted))
        .unwrap_or_else(|| panic!("no {href} in {xml}"))
}

fn lockable(response: &str) -> bool {
    response.contains("<D:lockentry>")
}

/// Takes a lock on `/dav{path}` and returns the answer's status and token.
async fn lock(server: &RootsServer, path: &str, depth: &str) -> (StatusCode, String) {
    let response = send(
        request(server, "LOCK", path)
            .header("Depth", depth)
            .body(LOCKINFO),
    )
    .await;
    let status = response.status();
    let token = response
        .headers()
        .get("lock-token")
        .map(|v| v.to_str().unwrap().to_owned())
        .unwrap_or_default();
    (status, token)
}

#[tokio::test]
async fn propfind_on_the_mount_lists_the_roots() {
    let server = spawn(&["A", "My Docs"], &[("A/f.txt", "a")]).await;
    let body = propfind(&server, "/", "1").await;
    assert_eq!(
        sorted(all(&body, "href")),
        ["/dav/", "/dav/A/", "/dav/My%20Docs/"]
    );
    assert_eq!(sorted(all(&body, "displayname")), ["A", "My Docs", "serv"]);
    for href in ["/dav/", "/dav/A/", "/dav/My%20Docs/"] {
        let found = entry(&body, href);
        assert!(found.contains("<D:collection/>"), "{found}");
        // Nothing can be locked in the top level.
        assert!(!lockable(found), "{found}");
    }
    // Inside a root everything is as with one root, bar the lock on the root itself.
    let inside = propfind(&server, "/A/", "1").await;
    assert_eq!(sorted(all(&inside, "href")), ["/dav/A/", "/dav/A/f.txt"]);
    assert_eq!(sorted(all(&inside, "displayname")), ["A", "f.txt"]);
    assert!(!lockable(entry(&inside, "/dav/A/")), "{inside}");
    assert!(lockable(entry(&inside, "/dav/A/f.txt")), "{inside}");

    // The slash form of `/dav`, and a browser's `GET` goes to the UI.
    let response = send(
        server
            .client
            .request(
                Method::from_bytes(b"PROPFIND").unwrap(),
                format!("{}/dav", server.url),
            )
            .basic_auth("alice", Some("pw")),
    )
    .await;
    assert_eq!(response.status(), StatusCode::MULTI_STATUS);
    assert_eq!(response.headers()[header::CONTENT_LOCATION], "/dav/");
    for verb in ["GET", "HEAD"] {
        let response = send(request(&server, verb, "/")).await;
        assert_eq!(response.status(), StatusCode::FOUND, "{verb}");
        assert_eq!(response.headers()[header::LOCATION], "/", "{verb}");
        let response = send(request(&server, verb, "/My%20Docs/")).await;
        assert_eq!(response.headers()[header::LOCATION], "/My%20Docs/");
    }
}

#[tokio::test]
async fn propfind_depth_0_describes_the_top_collection() {
    let server = spawn(&["A", "B"], &[("A/f.txt", "a")]).await;
    #[cfg(unix)]
    for (root, secs) in [("A", 1_000_000_000), ("B", 1_500_000_000)] {
        let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs);
        let dir = fs::File::open(server.path(root)).unwrap();
        dir.set_modified(time).unwrap();
    }
    let body = propfind(&server, "/", "0").await;
    assert_eq!(all(&body, "href"), ["/dav/"]);
    assert_eq!(all(&body, "displayname"), ["serv"]);
    assert!(body.contains("<D:collection/>"), "{body}");
    // As new as the newest root.
    #[cfg(unix)]
    assert_eq!(
        all(&body, "getlastmodified"),
        ["Fri, 14 Jul 2017 02:40:00 GMT"]
    );
}

#[tokio::test]
async fn get_put_mkcol_delete_work_inside_a_root() {
    let server = spawn(&["A", "My Docs"], &[("A/f.txt", "a")]).await;
    let response = send(request(&server, "MKCOL", "/My%20Docs/new")).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(response.headers()[header::LOCATION], "/dav/My%20Docs/new/");

    let response = send(request(&server, "PUT", "/My%20Docs/new/g.txt").body("one")).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(
        response.headers()[header::LOCATION],
        "/dav/My%20Docs/new/g.txt"
    );
    let response = send(request(&server, "PUT", "/My%20Docs/new/g.txt").body("two")).await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(read(&server.base, "My Docs/new/g.txt"), "two");

    let response = send(request(&server, "GET", "/My%20Docs/new/g.txt")).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.text().await.unwrap(), "two");
    assert!(!server.path("A/new").exists());

    let response =
        send(request(&server, "PROPPATCH", "/My%20Docs/new/g.txt").body(PROPERTYUPDATE)).await;
    assert_eq!(response.status(), StatusCode::MULTI_STATUS);
    let body = response.text().await.unwrap();
    assert_eq!(all(&body, "href"), ["/dav/My%20Docs/new/g.txt"]);

    // Off Unix WebDAV can't delete a folder.
    let deleted = if cfg!(unix) {
        StatusCode::NO_CONTENT
    } else {
        StatusCode::CONFLICT
    };
    assert_eq!(status(&server, "DELETE", "/My%20Docs/new").await, deleted);
    assert_eq!(server.path("My Docs/new").exists(), !cfg!(unix));
    assert_eq!(read(&server.base, "A/f.txt"), "a");
}

#[tokio::test]
async fn move_and_copy_work_between_roots() {
    let server = spawn(&["A", "B"], &[("A/f.txt", "a"), ("A/d/g.txt", "g")]).await;
    let to = |verb: &str, from: &str, dest: &str| {
        request(&server, verb, from).header("Destination", format!("/dav{dest}"))
    };
    let response = send(to("MOVE", "/A/f.txt", "/B/moved.txt")).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(response.headers()[header::LOCATION], "/dav/B/moved.txt");
    assert!(!server.path("A/f.txt").exists());
    assert_eq!(read(&server.base, "B/moved.txt"), "a");

    let response = send(to("COPY", "/B/moved.txt", "/A/back.txt")).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(response.headers()[header::LOCATION], "/dav/A/back.txt");
    assert_eq!(read(&server.base, "A/back.txt"), "a");
    assert_eq!(read(&server.base, "B/moved.txt"), "a");

    // A whole root is a fine source.
    let response = send(to("COPY", "/A/", "/B/all-of-A")).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(response.headers()[header::LOCATION], "/dav/B/all-of-A/");
    assert_eq!(read(&server.base, "B/all-of-A/d/g.txt"), "g");
    assert_eq!(read(&server.base, "A/d/g.txt"), "g");
}

#[tokio::test]
async fn locks_in_two_roots_do_not_collide_on_the_same_inner_path() {
    let server = spawn(
        &["A", "B"],
        &[
            ("A/d/f.txt", "a"),
            ("B/d/f.txt", "b"),
            ("B/held/g.txt", "g"),
        ],
    )
    .await;
    let (status_a, token_a) = lock(&server, "/A/d/f.txt", "0").await;
    let (status_b, token_b) = lock(&server, "/B/d/f.txt", "0").await;
    assert_eq!((status_a, status_b), (StatusCode::OK, StatusCode::OK));
    let body = propfind(&server, "/B/d/f.txt", "0").await;
    assert!(
        body.contains("<D:href>/dav/B/d/f.txt</D:href></D:lockroot>"),
        "{body}"
    );

    for (path, other) in [("/A/d/f.txt", &token_b), ("/B/d/f.txt", &token_a)] {
        let response = send(request(&server, "PUT", path).body("new")).await;
        assert_eq!(response.status(), StatusCode::LOCKED, "{path}");
        // The other root's token proves nothing here.
        let condition = format!("({other})");
        let response = send(
            request(&server, "PUT", path)
                .header("If", condition)
                .body("new"),
        )
        .await;
        assert_eq!(response.status(), StatusCode::PRECONDITION_FAILED, "{path}");
        let response = send(request(&server, "UNLOCK", path).header("Lock-Token", other)).await;
        assert_eq!(response.status(), StatusCode::CONFLICT, "{path}");
    }
    let response = send(
        request(&server, "PUT", "/B/d/f.txt")
            .header("If", format!("({token_b})"))
            .body("new"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let response =
        send(request(&server, "UNLOCK", "/B/d/f.txt").header("Lock-Token", &token_b)).await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(read(&server.base, "A/d/f.txt"), "a");

    // A shallow folder lock in a later root guards its members, not their content.
    let (status, _) = lock(&server, "/B/held/", "0").await;
    assert_eq!(status, StatusCode::OK);
    let response = send(request(&server, "PUT", "/B/held/g.txt").body("new")).await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let response = send(request(&server, "PUT", "/B/held/new.txt").body("new")).await;
    assert_eq!(response.status(), StatusCode::LOCKED);

    // A lock on a missing name makes the file, in the root it names.
    let (status, _) = lock(&server, "/B/fresh.txt", "0").await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(read(&server.base, "B/fresh.txt"), "");
    assert!(!server.path("A/fresh.txt").exists());
}

#[tokio::test]
async fn options_on_the_mount_follows_the_rules() {
    let server = spawn_roots(&["A", "B"], |_, c| {
        c.auth = vec!["alice:pw".into()];
        c.webdav = true;
        c.file_access = vec![
            FileRule::new("/", &[("anyone", "read")]),
            FileRule::new("A", &[("alice", "all")]),
        ];
    })
    .await;
    let everything = "OPTIONS, GET, HEAD, PROPFIND, PUT, MKCOL, DELETE, MOVE, COPY, LOCK, UNLOCK, \
                      PROPPATCH";
    let elsewhere = "OPTIONS, GET, HEAD, PROPFIND, COPY";
    for (path, allow, class) in [
        ("/", elsewhere, "1"),
        ("/A/f.txt", everything, "1, 2"),
        ("/B/f.txt", elsewhere, "1"),
    ] {
        let response = send(request(&server, "OPTIONS", path)).await;
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        assert_eq!(response.headers()[header::ALLOW], allow, "{path}");
        assert_eq!(response.headers()["dav"], class, "{path}");
    }
}
