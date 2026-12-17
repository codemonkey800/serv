//! `--webdav`: the mount at `/dav/` for a reader: OPTIONS, PROPFIND, GET, HEAD and 405 for the
//! rest. (Callers who may write are covered by the `dav_*` files.)

mod common;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::extract::{Request, State};
use axum::http::StatusCode as AxStatus;
use reqwest::Method;
use reqwest::StatusCode;
use reqwest::header;

use common::{TestServer, spawn};

const ALLOW: &str = "OPTIONS, GET, HEAD, PROPFIND";

fn method(name: &str) -> Method {
    Method::from_bytes(name.as_bytes()).unwrap()
}

async fn send(srv: &TestServer, m: &str, path: &str) -> reqwest::Response {
    srv.client
        .request(method(m), srv.at(path))
        .send()
        .await
        .expect(m)
}

/// Every file under `dir` with its bytes, for before/after comparisons.
fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            let rel = p.strip_prefix(base).unwrap().to_string_lossy().into_owned();
            if p.is_dir() {
                out.insert(format!("{rel}/"), Vec::new());
                walk(base, &p, out);
            } else {
                out.insert(rel, std::fs::read(&p).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

fn assert_dav_options(res: &reqwest::Response, what: &str) {
    assert_eq!(res.status(), StatusCode::OK, "{what}");
    let h = res.headers();
    assert_eq!(h["dav"], "1", "{what}");
    assert_eq!(h[header::ALLOW], ALLOW, "{what}");
    assert_eq!(h["ms-author-via"], "DAV", "{what}");
}

// ---- flag off ----

#[tokio::test]
async fn flag_off_dav_is_an_ordinary_path() {
    let srv = spawn(|_| {}).await;
    srv.write("dav/a.txt", b"inside dav");
    srv.write("a.txt", b"at root");
    let res = srv.get("/dav/a.txt").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.bytes().await.unwrap().as_ref(), b"inside dav");

    let res = send(&srv, "PROPFIND", "/dav/a.txt").await;
    assert_eq!(res.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(res.headers()[header::ALLOW], "GET, HEAD");

    let res = send(&srv, "OPTIONS", "/dav/").await;
    assert!(res.headers().get("dav").is_none());
}

// ---- flag on ----

#[tokio::test]
async fn flag_on_dav_is_the_root() {
    let srv = spawn(|c| c.webdav = true).await;
    srv.write("a.txt", b"at root");
    srv.write("dav/a.txt", b"inside dav");
    let res = srv.get("/dav/a.txt").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.bytes().await.unwrap().as_ref(), b"at root");
}

// ---- OPTIONS ----

#[tokio::test]
async fn options_answers_for_any_path() {
    let srv = spawn(|c| c.webdav = true).await;
    srv.write("sub/deep/a.txt", b"x");
    for path in ["/dav", "/dav/", "/dav/sub/deep/a.txt", "/dav/missing/nope"] {
        let res = send(&srv, "OPTIONS", path).await;
        assert_dav_options(&res, path);
        assert!(res.bytes().await.unwrap().is_empty(), "{path}");
    }
}

#[tokio::test]
async fn options_survives_cors() {
    let srv = spawn(|c| {
        c.webdav = true;
        c.cors = Some(vec![]);
    })
    .await;
    for path in ["/dav", "/dav/", "/dav/a/b"] {
        let res = srv
            .client
            .request(Method::OPTIONS, srv.at(path))
            .header(header::ORIGIN, "http://example.com")
            .header(header::ACCESS_CONTROL_REQUEST_METHOD, "GET")
            .send()
            .await
            .unwrap();
        assert_dav_options(&res, path);
        let cors: Vec<_> = res
            .headers()
            .keys()
            .filter(|k| k.as_str().starts_with("access-control-"))
            .collect();
        assert!(cors.is_empty(), "{path}: {cors:?}");
    }
    // Outside /dav the CORS layer still answers preflights.
    let res = srv
        .client
        .request(Method::OPTIONS, srv.at("/a.txt"))
        .header(header::ORIGIN, "http://example.com")
        .header(header::ACCESS_CONTROL_REQUEST_METHOD, "GET")
        .send()
        .await
        .unwrap();
    assert!(
        res.headers()
            .contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN)
    );
}

// ---- GET and HEAD ----

#[tokio::test]
async fn get_head_range_and_etag() {
    let srv = spawn(|c| c.webdav = true).await;
    srv.write("a.txt", b"hello");
    let res = srv.get("/dav/a.txt").await;
    assert_eq!(res.status(), StatusCode::OK);
    let etag = res.headers()[header::ETAG].to_str().unwrap().to_owned();
    assert_eq!(res.bytes().await.unwrap().as_ref(), b"hello");

    let res = srv
        .client
        .get(srv.at("/dav/a.txt"))
        .header(header::RANGE, "bytes=1-3")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(res.headers()[header::CONTENT_RANGE], "bytes 1-3/5");
    assert_eq!(res.bytes().await.unwrap().as_ref(), b"ell");

    let res = srv
        .client
        .get(srv.at("/dav/a.txt"))
        .header(header::IF_NONE_MATCH, &etag)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NOT_MODIFIED);

    let res = send(&srv, "HEAD", "/dav/a.txt").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()[header::CONTENT_LENGTH], "5");
    assert!(res.bytes().await.unwrap().is_empty());
}

#[tokio::test]
async fn get_stays_raw() {
    let html = b"<html><body>hi</body></html>";
    let srv = spawn(|c| {
        c.webdav = true;
        c.live_reload = true;
        c.gzip = true;
    })
    .await;
    srv.write("a.html", html);
    srv.write("a.txt", b"plain text");
    srv.write("a.txt.gz", b"not really gzip");

    let res = srv.get("/dav/a.html").await;
    assert_eq!(res.bytes().await.unwrap().as_ref(), html);

    let res = srv
        .client
        .get(srv.at("/dav/a.txt"))
        .header(header::ACCEPT_ENCODING, "gzip")
        .send()
        .await
        .unwrap();
    assert!(res.headers().get(header::CONTENT_ENCODING).is_none());
    assert_eq!(res.bytes().await.unwrap().as_ref(), b"plain text");

    let res = srv
        .client
        .get(srv.at("/dav/a.html?view"))
        .header(header::ACCEPT, "text/html")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.bytes().await.unwrap().as_ref(), html);
}

#[tokio::test]
async fn get_on_a_folder_redirects_to_the_ui() {
    let srv = spawn(|c| c.webdav = true).await;
    srv.mkdir("sub");
    srv.mkdir("my dir/in ner");
    for (m, path, loc) in [
        ("GET", "/dav/sub/", "/sub/"),
        ("GET", "/dav/sub", "/sub/"),
        ("GET", "/dav/", "/"),
        ("GET", "/dav", "/"),
        ("HEAD", "/dav/sub/", "/sub/"),
        ("HEAD", "/dav/", "/"),
        ("GET", "/dav/sub/?view&x=1", "/sub/"),
        ("GET", "/dav/my%20dir/", "/my%20dir/"),
        ("HEAD", "/dav/my%20dir", "/my%20dir/"),
        ("GET", "/dav/my%20dir/in%20ner/", "/my%20dir/in%20ner/"),
    ] {
        let res = send(&srv, m, path).await;
        assert_eq!(res.status(), StatusCode::FOUND, "{m} {path}");
        assert_eq!(res.headers()[header::LOCATION], loc, "{m} {path}");
        assert!(res.bytes().await.unwrap().is_empty(), "{m} {path}");
    }
}

// ---- no fallback ----

async fn upstream() -> (String, Arc<AtomicUsize>) {
    async fn hit(State(hits): State<Arc<AtomicUsize>>, _req: Request) -> (AxStatus, &'static str) {
        hits.fetch_add(1, Ordering::SeqCst);
        (AxStatus::OK, "from upstream")
    }
    let hits = Arc::new(AtomicUsize::new(0));
    let app = Router::new().fallback(hit).with_state(hits.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), hits)
}

#[tokio::test]
async fn missing_dav_path_never_falls_back() {
    let (url, hits) = upstream().await;
    let srv = spawn(|c| {
        c.webdav = true;
        c.spa = Some("app.html".into());
        c.proxy = Some(url);
    })
    .await;
    srv.write("app.html", b"<p>spa shell</p>");
    srv.write("404.html", b"<p>custom 404</p>");
    for path in ["/dav/missing", "/dav/missing.txt", "/dav/a/b/c"] {
        let res = srv
            .client
            .get(srv.at(path))
            .header(header::ACCEPT, "text/html")
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "{path}");
        let body = res.text().await.unwrap();
        assert!(!body.contains("spa shell"), "{path}: {body}");
        assert!(!body.contains("custom 404"), "{path}: {body}");
        assert!(!body.contains("upstream"), "{path}: {body}");
    }
    assert_eq!(hits.load(Ordering::SeqCst), 0, "the proxy must not be hit");
}

// ---- write verbs ----

#[tokio::test]
async fn write_verbs_are_405() {
    for write in [false, true] {
        let srv = spawn(|c| {
            c.webdav = true;
            c.write = write;
        })
        .await;
        srv.write("a.txt", b"keep me");
        srv.write("sub/b.txt", b"and me");
        let before = snapshot(srv.root_path());
        for m in [
            "PUT",
            "MKCOL",
            "MOVE",
            "COPY",
            "DELETE",
            "PROPPATCH",
            "LOCK",
            "UNLOCK",
            "POST",
            "PATCH",
        ] {
            for path in ["/dav/a.txt", "/dav/missing", "/dav/"] {
                let res = srv
                    .client
                    .request(method(m), srv.at(path))
                    .header("destination", srv.at("/dav/moved.txt"))
                    .body("payload")
                    .send()
                    .await
                    .unwrap();
                let what = format!("write={write} {m} {path}");
                assert_eq!(res.status(), StatusCode::METHOD_NOT_ALLOWED, "{what}");
                assert_eq!(res.headers()[header::ALLOW], ALLOW, "{what}");
                let body: serde_json::Value = res.json().await.unwrap();
                assert_eq!(body["error"], "bad_request", "{what}");
                assert_eq!(body["message"], "method not allowed", "{what}");
            }
        }
        assert_eq!(snapshot(srv.root_path()), before, "write={write}");
    }
}

/// A `PUT` under `/dav/` writes only for a signed-in caller who may write: with write mode off,
/// or for anonymous (even on loopback with `--write`), it is the 405 of a read-only mount and
/// the disk is unchanged. The plain path takes the raw upload as before.
#[tokio::test]
async fn a_dav_put_writes_only_for_a_signed_in_writer() {
    let paths = [
        "/dav/a.txt",
        "/dav/missing.txt",
        "/dav/sub/new.txt",
        "/dav/",
    ];
    // Write mode off: a signed-in caller gets the 405.
    let srv = spawn(|c| {
        c.webdav = true;
        c.auth = vec!["alice:pw1".into()];
    })
    .await;
    srv.write("a.txt", b"keep me");
    srv.write("sub/b.txt", b"and me");
    let before = snapshot(srv.root_path());
    for path in paths {
        let res = srv
            .client
            .put(srv.at(path))
            .basic_auth("alice", Some("pw1"))
            .body("payload")
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::METHOD_NOT_ALLOWED, "{path}");
        assert_eq!(res.headers()[header::ALLOW], ALLOW, "{path}");
    }
    assert_eq!(snapshot(srv.root_path()), before);

    // `--write` with no user: anonymous never writes over DAV.
    let srv = spawn(|c| {
        c.webdav = true;
        c.write = true;
    })
    .await;
    srv.write("a.txt", b"keep me");
    let before = snapshot(srv.root_path());
    for path in paths {
        let res = srv
            .client
            .put(srv.at(path))
            .body("payload")
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::METHOD_NOT_ALLOWED, "{path}");
        assert_eq!(res.headers()[header::ALLOW], ALLOW, "{path}");
    }
    assert_eq!(snapshot(srv.root_path()), before);

    // A signed-in writer: the same PUT now saves.
    let srv = spawn(|c| {
        c.webdav = true;
        c.write = true;
        c.auth = vec!["alice:pw1".into()];
    })
    .await;
    srv.write("a.txt", b"old");
    srv.write("sub/b.txt", b"and me");
    for (path, status) in [
        ("/dav/a.txt", StatusCode::NO_CONTENT),
        ("/dav/sub/new.txt", StatusCode::CREATED),
    ] {
        let res = srv
            .client
            .put(srv.at(path))
            .basic_auth("alice", Some("pw1"))
            .body("payload")
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), status, "{path}");
    }
    assert_eq!(std::fs::read(srv.path("a.txt")).unwrap(), b"payload");
    assert_eq!(std::fs::read(srv.path("sub/new.txt")).unwrap(), b"payload");

    let res = srv
        .client
        .put(srv.at("/new.txt"))
        .basic_auth("alice", Some("pw1"))
        .body("payload")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::CREATED);
}

/// Without `--webdav`, `/dav` is an ordinary folder name and takes a raw `PUT` like any other.
#[tokio::test]
async fn without_the_mount_a_raw_put_under_dav_is_an_ordinary_upload() {
    let srv = spawn(|c| {
        c.write = true;
        c.auth = vec!["alice:pw1".into()];
    })
    .await;
    let res = srv
        .client
        .put(srv.at("/dav/a.txt"))
        .basic_auth("alice", Some("pw1"))
        .body("payload")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::CREATED);
    assert_eq!(res.headers()[header::LOCATION], "/dav/a.txt");
    assert_eq!(std::fs::read(srv.path("dav/a.txt")).unwrap(), b"payload");
}

// ---- hidden files ----

#[tokio::test]
async fn dotfiles_off_hides_dotfiles() {
    let srv = spawn(|c| {
        c.webdav = true;
        c.dotfiles = false;
    })
    .await;
    srv.write(".env", b"SECRET=1");
    let res = srv.get("/dav/.env").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn hidden_names_are_404() {
    let srv = spawn(|c| {
        c.webdav = true;
        c.hide = vec!["*.log".parse().unwrap(), "node_modules".parse().unwrap()];
    })
    .await;
    srv.write("a.log", b"SECRET=1");
    srv.write("node_modules/x.js", b"SECRET=2");
    srv.write("a.txt", b"real");
    for path in ["/dav/a.log", "/dav/node_modules/x.js", "/dav/node_modules/"] {
        let res = send(&srv, "GET", path).await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "GET {path}");
        assert!(!res.text().await.unwrap().contains("SECRET"), "GET {path}");
        let res = propfind_raw(&srv, path, Some("0"), "").await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "PROPFIND {path}");
    }
    assert_eq!(srv.get("/dav/a.txt").await.status(), StatusCode::OK);
}

#[tokio::test]
async fn propfind_depth_one_leaves_out_hidden_names() {
    let srv = spawn(|c| {
        c.webdav = true;
        c.hide = vec!["*.log".parse().unwrap(), "node_modules".parse().unwrap()];
    })
    .await;
    srv.write("a.log", b"x");
    srv.write("node_modules/pkg/index.js", b"x");
    srv.write("docs/deep/b.LOG", b"x");
    srv.write("docs/deep/c.txt", b"x");
    srv.write("visible.txt", b"x");
    let root = propfind(&srv, "/dav/", Some("1"), "").await;
    assert_eq!(
        sorted(hrefs(&root)),
        ["/dav/", "/dav/docs/", "/dav/visible.txt"]
    );
    let deep = propfind(&srv, "/dav/docs/deep/", Some("1"), "").await;
    assert_eq!(
        sorted(hrefs(&deep)),
        ["/dav/docs/deep/", "/dav/docs/deep/c.txt"]
    );
}

#[tokio::test]
async fn probe_names_are_404() {
    let srv = spawn(|c| c.webdav = true).await;
    srv.write(".DS_Store", b"junk");
    srv.write("._a.txt", b"fork");
    srv.write("a.txt", b"real");
    srv.write(".Trashes/x.txt", b"trash");
    srv.write(".metadata_never_index", b"");
    srv.write("sub/.fseventsd/y.txt", b"events");
    srv.write(".env", b"visible when dotfiles are on");
    for path in [
        "/dav/.DS_Store",
        "/dav/._a.txt",
        "/dav/.Trashes/x.txt",
        "/dav/.metadata_never_index",
        "/dav/sub/.fseventsd/y.txt",
        "/dav/%2EDS_Store",
        "/dav/.Spotlight-V100",
    ] {
        for m in ["GET", "HEAD"] {
            let res = send(&srv, m, path).await;
            assert_eq!(res.status(), StatusCode::NOT_FOUND, "{m} {path}");
            assert!(res.bytes().await.unwrap().is_empty(), "{m} {path}");
        }
    }
    assert_eq!(srv.get("/dav/a.txt").await.status(), StatusCode::OK);
    assert_eq!(srv.get("/dav/.env").await.status(), StatusCode::OK);
    // OPTIONS skips the filter.
    assert_dav_options(&send(&srv, "OPTIONS", "/dav/.DS_Store").await, "options");
    // So do the 405 verbs.
    let res = send(&srv, "PUT", "/dav/.DS_Store").await;
    assert_eq!(res.status(), StatusCode::METHOD_NOT_ALLOWED);
}

// ---- symlinks ----

#[cfg(unix)]
#[tokio::test]
async fn symlinks_follow_the_root_rules() {
    use std::os::unix::fs::symlink;

    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.txt"), b"outside").unwrap();
    for follow in [false, true] {
        let srv = spawn(|c| {
            c.webdav = true;
            c.follow_external_symlinks = follow;
        })
        .await;
        srv.write("real.txt", b"inside");
        symlink(srv.path("real.txt"), srv.path("in.txt")).unwrap();
        symlink(outside.path().join("secret.txt"), srv.path("out.txt")).unwrap();
        symlink(srv.path("nowhere"), srv.path("broken.txt")).unwrap();

        let res = srv.get("/dav/in.txt").await;
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.bytes().await.unwrap().as_ref(), b"inside");

        let res = srv.get("/dav/out.txt").await;
        if follow {
            assert_eq!(res.status(), StatusCode::OK);
            assert_eq!(res.bytes().await.unwrap().as_ref(), b"outside");
        } else {
            assert_eq!(res.status(), StatusCode::FORBIDDEN);
        }

        let res = srv.get("/dav/broken.txt").await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
    }
}

// ---- auth ----

#[tokio::test]
async fn auth_applies_to_dav() {
    let srv = spawn(|c| {
        c.webdav = true;
        c.username = Some("u".into());
        c.password = Some("p".into());
    })
    .await;
    srv.write("a.txt", b"secret");
    for (m, path) in [("OPTIONS", "/dav/"), ("GET", "/dav/a.txt")] {
        let res = send(&srv, m, path).await;
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{m}");
        assert_eq!(
            res.headers()[header::WWW_AUTHENTICATE],
            "Basic realm=\"serv\"",
            "{m}"
        );
        let res = srv
            .client
            .request(method(m), srv.at(path))
            .basic_auth("u", Some("p"))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK, "{m}");
    }
}

// ---- PROPFIND ----

const DAV: &str = "DAV:";
const XML_TYPE: &str = "application/xml; charset=utf-8";
const ALLPROP: &str =
    r#"<?xml version="1.0"?><D:propfind xmlns:D="DAV:"><D:allprop/></D:propfind>"#;
const PROPNAME: &str =
    r#"<?xml version="1.0"?><D:propfind xmlns:D="DAV:"><D:propname/></D:propfind>"#;

/// A property element from a multistatus.
#[derive(Debug)]
struct Prop {
    ns: String,
    local: String,
    text: String,
    children: usize,
}

/// One `<D:response>`: the 200 and 404 propstats, flattened.
#[derive(Debug)]
struct Entry {
    href: String,
    found: Vec<Prop>,
    missing: Vec<Prop>,
}

impl Entry {
    fn dav(&self, local: &str) -> Option<&Prop> {
        self.found.iter().find(|p| p.ns == DAV && p.local == local)
    }

    fn is_missing(&self, ns: &str, local: &str) -> bool {
        self.missing.iter().any(|p| p.ns == ns && p.local == local)
    }

    fn found_names(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .found
            .iter()
            .map(|p| format!("{{{}}}{}", p.ns, p.local))
            .collect();
        v.sort();
        v
    }
}

fn parse_multistatus(xml: &str) -> Vec<Entry> {
    let doc = roxmltree::Document::parse(xml).expect("a well-formed multistatus");
    let root = doc.root_element();
    assert!(root.has_tag_name((DAV, "multistatus")), "root element");
    let mut out = Vec::new();
    for resp in root.children().filter(|n| n.is_element()) {
        assert!(resp.has_tag_name((DAV, "response")), "{resp:?}");
        let mut entry = Entry {
            href: String::new(),
            found: Vec::new(),
            missing: Vec::new(),
        };
        for n in resp.children().filter(|n| n.is_element()) {
            if n.has_tag_name((DAV, "href")) {
                entry.href = n.text().unwrap_or_default().to_owned();
                continue;
            }
            assert!(n.has_tag_name((DAV, "propstat")), "{n:?}");
            let status = n
                .children()
                .find(|c| c.has_tag_name((DAV, "status")))
                .and_then(|c| c.text())
                .expect("status");
            let props = n
                .children()
                .find(|c| c.has_tag_name((DAV, "prop")))
                .expect("prop")
                .children()
                .filter(|c| c.is_element())
                .map(|c| Prop {
                    ns: c.tag_name().namespace().unwrap_or_default().to_owned(),
                    local: c.tag_name().name().to_owned(),
                    text: c.text().unwrap_or_default().to_owned(),
                    children: c.children().filter(|x| x.is_element()).count(),
                });
            match status {
                "HTTP/1.1 200 OK" => entry.found.extend(props),
                "HTTP/1.1 404 Not Found" => entry.missing.extend(props),
                other => panic!("unexpected status {other}"),
            }
        }
        out.push(entry);
    }
    out
}

async fn propfind_raw(
    srv: &TestServer,
    path: &str,
    depth: Option<&str>,
    body: &str,
) -> reqwest::Response {
    let mut req = srv
        .client
        .request(method("PROPFIND"), srv.at(path))
        .body(body.to_owned());
    if let Some(d) = depth {
        req = req.header("Depth", d);
    }
    req.send().await.expect("PROPFIND")
}

/// A 207 parsed into its responses.
async fn propfind(srv: &TestServer, path: &str, depth: Option<&str>, body: &str) -> Vec<Entry> {
    let res = propfind_raw(srv, path, depth, body).await;
    assert_eq!(res.status().as_u16(), 207, "PROPFIND {path}");
    assert_eq!(res.headers()[header::CONTENT_TYPE], XML_TYPE, "{path}");
    parse_multistatus(&res.text().await.unwrap())
}

fn hrefs(entries: &[Entry]) -> Vec<&str> {
    entries.iter().map(|e| e.href.as_str()).collect()
}

fn sorted(mut v: Vec<&str>) -> Vec<&str> {
    v.sort_unstable();
    v
}

fn dav_server() -> impl std::future::Future<Output = TestServer> {
    spawn(|c| c.webdav = true)
}

#[tokio::test]
async fn propfind_slash_forms() {
    let srv = dav_server().await;
    srv.write("sub/a.txt", b"x");
    for (path, href, location) in [
        ("/dav", "/dav/", Some("/dav/")),
        ("/dav/", "/dav/", None),
        ("/dav//", "/dav/", None),
        ("/dav/sub", "/dav/sub/", Some("/dav/sub/")),
        ("/dav/sub/", "/dav/sub/", None),
    ] {
        let res = propfind_raw(&srv, path, Some("0"), "").await;
        assert_eq!(res.status().as_u16(), 207, "{path}");
        assert_eq!(
            res.headers()
                .get(header::CONTENT_LOCATION)
                .map(|v| v.to_str().unwrap()),
            location,
            "{path}"
        );
        let entries = parse_multistatus(&res.text().await.unwrap());
        assert_eq!(hrefs(&entries), [href], "{path}");
    }
    // A file has no slash form.
    let res = propfind_raw(&srv, "/dav/sub/a.txt", Some("0"), "").await;
    assert!(res.headers().get(header::CONTENT_LOCATION).is_none());
}

#[tokio::test]
async fn propfind_folder_depth_zero() {
    let srv = dav_server().await;
    srv.write("sub/a.txt", b"x");
    let res = propfind_raw(&srv, "/dav/", Some("0"), ALLPROP).await;
    assert_eq!(res.status().as_u16(), 207);
    assert_eq!(res.headers()[header::CACHE_CONTROL], "no-cache");
    assert_eq!(res.headers()[header::CONTENT_TYPE], XML_TYPE);
    let entries = parse_multistatus(&res.text().await.unwrap());
    assert_eq!(entries.len(), 1);
    let e = &entries[0];
    let rt = e.dav("resourcetype").expect("resourcetype");
    assert_eq!(rt.children, 1, "a collection");
    assert!(e.dav("getcontentlength").is_none());
    assert!(e.dav("getetag").is_none());
    assert!(e.dav("getlastmodified").is_some());
    assert!(e.dav("creationdate").is_some());
    let root_name = srv.root_path().file_name().unwrap().to_string_lossy();
    assert_eq!(e.dav("displayname").unwrap().text, root_name);

    let entries = propfind(&srv, "/dav/sub", Some("0"), ALLPROP).await;
    assert_eq!(entries[0].dav("displayname").unwrap().text, "sub");
}

#[tokio::test]
async fn propfind_file_matches_get() {
    let srv = dav_server().await;
    srv.write("notes.txt", b"hello world");
    srv.write("pic.png", b"not really a png");
    for path in ["/dav/notes.txt", "/dav/pic.png"] {
        let entries = propfind(&srv, path, Some("0"), ALLPROP).await;
        assert_eq!(entries.len(), 1);
        let e = &entries[0];
        assert_eq!(e.href, path);
        assert_eq!(e.dav("resourcetype").unwrap().children, 0);
        let get = srv.get(path).await;
        let h = get.headers();
        assert_eq!(
            e.dav("getcontentlength").unwrap().text,
            h[header::CONTENT_LENGTH].to_str().unwrap()
        );
        assert_eq!(
            e.dav("getcontenttype").unwrap().text,
            h[header::CONTENT_TYPE].to_str().unwrap()
        );
        assert_eq!(
            e.dav("getetag").unwrap().text,
            h[header::ETAG].to_str().unwrap()
        );
        assert_eq!(
            e.dav("getlastmodified").unwrap().text,
            h[header::LAST_MODIFIED].to_str().unwrap()
        );
        let name = path.rsplit('/').next().unwrap();
        assert_eq!(e.dav("displayname").unwrap().text, name);
    }
}

#[tokio::test]
async fn propfind_file_uses_mimetypes_overrides() {
    let dir = tempfile::tempdir().unwrap();
    let types = dir.path().join("types");
    std::fs::write(&types, "application/x-zzz zzz\ntext/x-note txt\n").unwrap();
    let srv = spawn(|c| {
        c.webdav = true;
        c.mimetypes = Some(types.clone());
    })
    .await;
    srv.write("a.zzz", b"1");
    srv.write("b.txt", b"2");
    srv.write("c.html", b"3");
    let list = propfind(&srv, "/dav/", Some("1"), ALLPROP).await;
    for name in ["a.zzz", "b.txt", "c.html"] {
        let path = format!("/dav/{name}");
        let get = srv.get(&path).await;
        let want = get.headers()[header::CONTENT_TYPE].to_str().unwrap();
        let direct = propfind(&srv, &path, Some("0"), ALLPROP).await;
        assert_eq!(
            direct[0].dav("getcontenttype").unwrap().text,
            want,
            "{name}"
        );
        let child = list.iter().find(|e| e.href == path).unwrap();
        assert_eq!(child.dav("getcontenttype").unwrap().text, want, "{name}");
    }
    let a = list.iter().find(|e| e.href == "/dav/a.zzz").unwrap();
    assert_eq!(a.dav("getcontenttype").unwrap().text, "application/x-zzz");
}

#[tokio::test]
async fn propfind_depth_zero_and_one() {
    let srv = dav_server().await;
    srv.write("a.txt", b"a");
    srv.write("b.txt", b"b");
    srv.write("sub/c.txt", b"c");
    srv.write("sub/deeper/d.txt", b"d");

    let one = propfind(&srv, "/dav/", Some("1"), "").await;
    assert_eq!(one[0].href, "/dav/", "self first");
    assert_eq!(
        sorted(hrefs(&one)),
        ["/dav/", "/dav/a.txt", "/dav/b.txt", "/dav/sub/"]
    );
    let zero = propfind(&srv, "/dav/", Some("0"), "").await;
    assert_eq!(hrefs(&zero), ["/dav/"]);

    let missing = propfind(&srv, "/dav/", None, "").await;
    assert_eq!(sorted(hrefs(&missing)), sorted(hrefs(&one)));

    let sub = propfind(&srv, "/dav/sub/", Some("1"), "").await;
    assert_eq!(
        sorted(hrefs(&sub)),
        ["/dav/sub/", "/dav/sub/c.txt", "/dav/sub/deeper/"]
    );

    // Depth 1 on a file is Depth 0.
    let file = propfind(&srv, "/dav/a.txt", Some("1"), "").await;
    assert_eq!(hrefs(&file), ["/dav/a.txt"]);
    let file0 = propfind(&srv, "/dav/a.txt", Some("0"), "").await;
    assert_eq!(file[0].found_names(), file0[0].found_names());
}

#[tokio::test]
async fn propfind_depth_header_rules() {
    let srv = dav_server().await;
    srv.write("a.txt", b"a");
    for d in ["infinity", "Infinity", "INFINITY"] {
        let res = propfind_raw(&srv, "/dav/", Some(d), ALLPROP).await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "{d}");
        assert_eq!(res.headers()[header::CONTENT_TYPE], XML_TYPE, "{d}");
        assert_eq!(
            res.text().await.unwrap(),
            r#"<?xml version="1.0" encoding="utf-8"?><D:error xmlns:D="DAV:"><D:propfind-finite-depth/></D:error>"#
        );
    }
    for d in ["2", "", "01", "-1", "one", "1,0"] {
        let res = propfind_raw(&srv, "/dav/", Some(d), ALLPROP).await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST, "{d:?}");
    }
    // The depth is judged before the body and the path.
    let res = propfind_raw(&srv, "/dav/missing", Some("infinity"), "<bad").await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let res = propfind_raw(&srv, "/dav/missing", Some("2"), "<bad").await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn propfind_body_modes() {
    let srv = dav_server().await;
    srv.write("a.txt", b"abc");
    for path in ["/dav/a.txt", "/dav/"] {
        let empty = propfind(&srv, path, Some("0"), "").await;
        let all = propfind(&srv, path, Some("0"), ALLPROP).await;
        assert_eq!(empty[0].found_names(), all[0].found_names(), "{path}");
        assert!(!all[0].found.is_empty(), "{path}");

        let names = propfind(&srv, path, Some("0"), PROPNAME).await;
        assert_eq!(names[0].found_names(), all[0].found_names(), "{path}");
        for p in &names[0].found {
            assert_eq!((p.text.as_str(), p.children), ("", 0), "{} {path}", p.local);
        }
    }

    let subset =
        r#"<D:propfind xmlns:D="DAV:"><D:prop><D:getetag/><D:displayname/></D:prop></D:propfind>"#;
    let got = propfind(&srv, "/dav/a.txt", Some("0"), subset).await;
    assert_eq!(got[0].found_names(), ["{DAV:}displayname", "{DAV:}getetag"]);
    assert!(got[0].missing.is_empty());
    assert_eq!(got[0].dav("displayname").unwrap().text, "a.txt");
}

#[tokio::test]
async fn propfind_unknown_properties_are_404() {
    let srv = dav_server().await;
    srv.write("a.txt", b"abc");
    srv.mkdir("sub");
    let body = r#"<D:propfind xmlns:D="DAV:" xmlns:X="http://example.com/ns">
        <D:prop><D:getetag/><D:quota-used-bytes/><X:color/><D:getcontentlength/></D:prop>
    </D:propfind>"#;
    let file = propfind(&srv, "/dav/a.txt", Some("0"), body).await;
    let e = &file[0];
    assert_eq!(e.found_names(), ["{DAV:}getcontentlength", "{DAV:}getetag"]);
    assert!(e.is_missing(DAV, "quota-used-bytes"));
    assert!(e.is_missing("http://example.com/ns", "color"));
    assert!(!e.is_missing(DAV, "color"), "namespace is kept");

    // A folder has no length, so asking for it is a miss.
    let dir = propfind(&srv, "/dav/sub/", Some("0"), body).await;
    let e = &dir[0];
    assert_eq!(e.found_names(), Vec::<String>::new());
    assert!(e.is_missing(DAV, "getcontentlength"));
    assert!(e.is_missing(DAV, "getetag"));
    assert!(e.is_missing("http://example.com/ns", "color"));
}

#[tokio::test]
async fn propfind_lock_properties_are_empty() {
    let srv = dav_server().await;
    srv.write("a.txt", b"abc");
    let body = r#"<D:propfind xmlns:D="DAV:"><D:prop><D:supportedlock/><D:lockdiscovery/></D:prop></D:propfind>"#;
    for path in ["/dav/a.txt", "/dav/"] {
        let got = propfind(&srv, path, Some("0"), body).await;
        assert!(got[0].missing.is_empty(), "{path}");
        for name in ["supportedlock", "lockdiscovery"] {
            let p = got[0].dav(name).unwrap_or_else(|| panic!("{name} {path}"));
            assert_eq!((p.text.as_str(), p.children), ("", 0), "{name} {path}");
        }
    }
}

/// Alice may do everything, bob only read.
async fn lock_server() -> TestServer {
    spawn(|c| {
        c.webdav = true;
        c.auth = vec!["alice:pw-alice".into(), "bob:pw-bob".into()];
        c.file_access = vec![serv::access::FileRule::new(
            "/",
            &[("anyone", "read"), ("alice", "all")],
        )];
    })
    .await
}

async fn propfind_as(
    srv: &TestServer,
    user: &str,
    path: &str,
    depth: &str,
) -> (String, Vec<Entry>) {
    let body = r#"<D:propfind xmlns:D="DAV:"><D:prop><D:supportedlock/><D:lockdiscovery/></D:prop></D:propfind>"#;
    let res = srv
        .client
        .request(method("PROPFIND"), srv.at(path))
        .basic_auth(user, Some(format!("pw-{user}")))
        .header("Depth", depth)
        .body(body)
        .send()
        .await
        .expect("PROPFIND");
    assert_eq!(res.status().as_u16(), 207, "{user} {path}");
    let text = res.text().await.unwrap();
    let entries = parse_multistatus(&text);
    (text, entries)
}

/// `(supportedlock entries, lockdiscovery entries)` of the response for `href`.
fn lock_counts(entries: &[Entry], href: &str) -> (usize, usize) {
    let e = entries
        .iter()
        .find(|e| e.href == href)
        .unwrap_or_else(|| panic!("{href} in {entries:?}"));
    (
        e.dav("supportedlock").expect("supportedlock").children,
        e.dav("lockdiscovery").expect("lockdiscovery").children,
    )
}

async fn take_lock(srv: &TestServer, path: &str, depth: &str) -> String {
    let body = r#"<D:lockinfo xmlns:D="DAV:"><D:lockscope><D:exclusive/></D:lockscope><D:locktype><D:write/></D:locktype></D:lockinfo>"#;
    let res = srv
        .client
        .request(method("LOCK"), srv.at(path))
        .basic_auth("alice", Some("pw-alice"))
        .header("Depth", depth)
        .body(body)
        .send()
        .await
        .expect("LOCK");
    assert!(res.status().is_success(), "LOCK {path}: {}", res.status());
    let token = res.headers()["lock-token"].to_str().unwrap();
    token.trim_matches(['<', '>']).to_owned()
}

#[tokio::test]
async fn propfind_lock_properties_for_a_writer_and_a_reader() {
    let srv = lock_server().await;
    srv.write("dir/a.txt", b"a");
    srv.write("dir/b.txt", b"b");
    srv.write("deep/x.txt", b"x");
    srv.write("shallow/y.txt", b"y");
    srv.write("top.txt", b"t");

    // Nothing is locked yet: the writer is told about the lock type, the reader isn't.
    let (_, e) = propfind_as(&srv, "alice", "/dav/top.txt", "0").await;
    assert_eq!(lock_counts(&e, "/dav/top.txt"), (1, 0));
    let (_, e) = propfind_as(&srv, "bob", "/dav/top.txt", "0").await;
    assert_eq!(lock_counts(&e, "/dav/top.txt"), (0, 0));

    let own = take_lock(&srv, "/dav/dir/a.txt", "0").await;
    let deep = take_lock(&srv, "/dav/deep/", "infinity").await;
    let shallow = take_lock(&srv, "/dav/shallow/", "0").await;

    // The file's own lock, at Depth 0 and as a child at Depth 1; its sibling has none.
    let (body, e) = propfind_as(&srv, "alice", "/dav/dir/a.txt", "0").await;
    assert_eq!(lock_counts(&e, "/dav/dir/a.txt"), (1, 1));
    assert!(body.contains(&own), "{body}");
    assert!(
        body.contains("<D:exclusive/>") && body.contains("<D:write/>"),
        "{body}"
    );
    let (_, e) = propfind_as(&srv, "alice", "/dav/dir/", "1").await;
    assert_eq!(lock_counts(&e, "/dav/dir/"), (1, 0));
    assert_eq!(lock_counts(&e, "/dav/dir/a.txt"), (1, 1));
    assert_eq!(lock_counts(&e, "/dav/dir/b.txt"), (1, 0));

    // A Depth: infinity lock is inherited by everything below it.
    let (body, e) = propfind_as(&srv, "alice", "/dav/deep/x.txt", "0").await;
    assert_eq!(lock_counts(&e, "/dav/deep/x.txt"), (1, 1));
    assert!(body.contains(&deep), "{body}");
    let (_, e) = propfind_as(&srv, "alice", "/dav/deep/", "1").await;
    assert_eq!(lock_counts(&e, "/dav/deep/"), (1, 1));
    assert_eq!(lock_counts(&e, "/dav/deep/x.txt"), (1, 1));

    // A Depth: 0 lock on a folder covers the folder only.
    let (body, e) = propfind_as(&srv, "alice", "/dav/shallow/", "1").await;
    assert_eq!(lock_counts(&e, "/dav/shallow/"), (1, 1));
    assert_eq!(lock_counts(&e, "/dav/shallow/y.txt"), (1, 0));
    assert!(body.contains(&shallow), "{body}");
    let (_, e) = propfind_as(&srv, "alice", "/dav/shallow/y.txt", "0").await;
    assert_eq!(lock_counts(&e, "/dav/shallow/y.txt"), (1, 0));

    // The mount root lists the folders' locks only on the folders.
    let (_, e) = propfind_as(&srv, "alice", "/dav/", "1").await;
    assert_eq!(lock_counts(&e, "/dav/"), (1, 0));
    assert_eq!(lock_counts(&e, "/dav/deep/"), (1, 1));
    assert_eq!(lock_counts(&e, "/dav/dir/"), (1, 0));

    // The reader still can't lock anything, and sees what is held.
    let (_, e) = propfind_as(&srv, "bob", "/dav/deep/", "1").await;
    assert_eq!(lock_counts(&e, "/dav/deep/"), (0, 1));
    assert_eq!(lock_counts(&e, "/dav/deep/x.txt"), (0, 1));
    let (_, e) = propfind_as(&srv, "bob", "/dav/dir/", "1").await;
    assert_eq!(lock_counts(&e, "/dav/dir/b.txt"), (0, 0));
}

#[tokio::test]
async fn propfind_supportedlock_follows_the_folder_a_caller_can_write_in() {
    let srv = spawn(|c| {
        std::fs::create_dir_all(c.root.join("drop")).unwrap();
        c.webdav = true;
        c.auth = vec!["bob:pw-bob".into()];
        c.file_access = vec![
            serv::access::FileRule::new("/", &[("anyone", "read")]),
            serv::access::FileRule::new("/drop", &[("anyone", "read"), ("bob", "upload")]),
        ];
    })
    .await;
    srv.write("drop/a.txt", b"a");
    srv.write("other.txt", b"o");
    let (_, e) = propfind_as(&srv, "bob", "/dav/", "1").await;
    assert_eq!(lock_counts(&e, "/dav/"), (0, 0));
    assert_eq!(lock_counts(&e, "/dav/other.txt"), (0, 0));
    // The folder itself is lockable through its own rule, and so is what is in it.
    assert_eq!(lock_counts(&e, "/dav/drop/"), (1, 0));
    let (_, e) = propfind_as(&srv, "bob", "/dav/drop/", "1").await;
    assert_eq!(lock_counts(&e, "/dav/drop/"), (1, 0));
    assert_eq!(lock_counts(&e, "/dav/drop/a.txt"), (1, 0));
}

#[tokio::test]
async fn propfind_supportedlock_of_a_folder_needs_a_write_op_in_it() {
    let srv = spawn(|c| {
        std::fs::create_dir_all(c.root.join("drop/ro")).unwrap();
        c.webdav = true;
        c.auth = vec!["bob:pw-bob".into()];
        c.file_access = vec![
            serv::access::FileRule::new("/", &[("anyone", "read")]),
            serv::access::FileRule::new("/drop", &[("anyone", "read"), ("bob", "upload")]),
            serv::access::FileRule::new("/drop/ro", &[("anyone", "read")]),
        ];
    })
    .await;
    srv.write("drop/ro/a.txt", b"a");
    // `LOCK` of a folder takes Depth: infinity unless told otherwise, which `ro` refuses bob:
    // he holds nothing there, only in the folder above.
    let (_, e) = propfind_as(&srv, "bob", "/dav/drop/", "1").await;
    assert_eq!(lock_counts(&e, "/dav/drop/ro/"), (0, 0));
    let (_, e) = propfind_as(&srv, "bob", "/dav/drop/ro/", "1").await;
    assert_eq!(lock_counts(&e, "/dav/drop/ro/"), (0, 0));
    assert_eq!(lock_counts(&e, "/dav/drop/ro/a.txt"), (0, 0));
}

#[tokio::test]
async fn propfind_bad_bodies() {
    let srv = dav_server().await;
    srv.write("a.txt", b"abc");
    let doctype = r#"<?xml version="1.0"?><!DOCTYPE x [<!ENTITY a "b">]><D:propfind xmlns:D="DAV:"><D:allprop/></D:propfind>"#;
    for (what, body) in [
        ("malformed", "<D:propfind xmlns:D=\"DAV:\"><D:allprop>"),
        ("not xml", "hello"),
        ("doctype", doctype),
    ] {
        let res = propfind_raw(&srv, "/dav/a.txt", Some("0"), body).await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST, "{what}");
    }

    // Exactly the cap is fine; one byte more is 413, declared or not.
    let at_cap = " ".repeat(64 * 1024);
    let res = propfind_raw(&srv, "/dav/a.txt", Some("0"), &at_cap).await;
    assert_eq!(res.status().as_u16(), 207);
    let over = " ".repeat(64 * 1024 + 1);
    let sent = srv
        .client
        .request(method("PROPFIND"), srv.at("/dav/a.txt"))
        .header("Depth", "0")
        .body(over)
        .send()
        .await;
    common::assert_refused(sent, StatusCode::PAYLOAD_TOO_LARGE, "declared");

    let chunks = futures_util::stream::iter(
        (0..65).map(|_| Ok::<_, std::io::Error>(bytes::Bytes::from(vec![b' '; 1024]))),
    );
    let res = srv
        .client
        .request(method("PROPFIND"), srv.at("/dav/a.txt"))
        .header("Depth", "0")
        .body(reqwest::Body::wrap_stream(chunks))
        .send()
        .await;
    common::assert_refused(res, StatusCode::PAYLOAD_TOO_LARGE, "chunked");
}

#[tokio::test]
async fn propfind_caps_property_names() {
    let srv = dav_server().await;
    srv.write("a.txt", b"abc");
    for (count, status) in [
        (10, StatusCode::MULTI_STATUS),
        (1_000, StatusCode::BAD_REQUEST),
    ] {
        let names: String = (0..count).map(|i| format!("<p{i}/>")).collect();
        let body = format!("<propfind xmlns=\"DAV:\"><prop>{names}</prop></propfind>");
        let res = propfind_raw(&srv, "/dav/a.txt", Some("0"), &body).await;
        assert_eq!(res.status(), status, "{count} property names");
        if status == StatusCode::BAD_REQUEST {
            let error: serde_json::Value = res.json().await.unwrap();
            assert_eq!(error["message"], "too many property names (maximum 256)");
        }
    }
}

#[tokio::test]
async fn propfind_conditional_headers_are_ignored() {
    let srv = dav_server().await;
    srv.write("a.txt", b"abc");
    let etag = srv.get("/dav/a.txt").await.headers()[header::ETAG].clone();
    let res = srv
        .client
        .request(method("PROPFIND"), srv.at("/dav/a.txt"))
        .header("Depth", "0")
        .header(header::IF_NONE_MATCH, etag)
        .header(header::IF_MODIFIED_SINCE, "Fri, 01 Jan 2100 00:00:00 GMT")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 207);
}

#[tokio::test]
async fn propfind_missing_and_bad_paths() {
    let srv = dav_server().await;
    let res = propfind_raw(&srv, "/dav/nope", Some("0"), "").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    let res = propfind_raw(&srv, "/dav/a%00b", Some("0"), "").await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    srv.write("a.txt", b"abc");
    // A trailing slash on a file is a miss, as it is for GET.
    let res = propfind_raw(&srv, "/dav/a.txt/", Some("0"), "").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
}

/// Every name here must survive an href, a GET and a well-formed XML document.
async fn check_names(names: &[&str]) {
    let srv = dav_server().await;
    for name in names {
        srv.write(&format!("{name}.txt"), name.as_bytes());
        srv.mkdir(name);
        srv.write(&format!("{name}/inner.txt"), b"inner");
    }
    let list = propfind(&srv, "/dav/", Some("1"), ALLPROP).await;
    assert_eq!(list.len(), 1 + names.len() * 2);
    let decoded = |href: &str| {
        percent_encoding::percent_decode_str(href)
            .decode_utf8()
            .unwrap()
            .into_owned()
    };
    for name in names {
        let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_.~%/".contains(&b);
        let ctl = name.chars().any(char::is_control);

        let file = list
            .iter()
            .find(|e| decoded(&e.href) == format!("/dav/{name}.txt"))
            .unwrap_or_else(|| panic!("file {name:?} in {:?}", hrefs(&list)));
        assert!(file.href.bytes().all(plain), "{}", file.href);
        if !ctl {
            assert_eq!(file.dav("displayname").unwrap().text, format!("{name}.txt"));
        }
        let get = srv.get(&file.href).await;
        assert_eq!(get.status(), StatusCode::OK, "{name:?}");
        assert_eq!(get.bytes().await.unwrap().as_ref(), name.as_bytes());

        let dir = list
            .iter()
            .find(|e| decoded(&e.href) == format!("/dav/{name}/"))
            .unwrap_or_else(|| panic!("folder {name:?} in {:?}", hrefs(&list)));
        assert!(dir.href.bytes().all(plain), "{}", dir.href);
        assert!(dir.href.ends_with('/'));
        if !ctl {
            assert_eq!(dir.dav("displayname").unwrap().text, *name);
        }
        let inside = propfind(&srv, &dir.href, Some("1"), ALLPROP).await;
        assert_eq!(inside.len(), 2, "{name:?}");
        assert_eq!(inside[0].href, dir.href);
        assert_eq!(inside[1].href, format!("{}inner.txt", dir.href));
        let get = srv.get(&inside[1].href).await;
        assert_eq!(get.bytes().await.unwrap().as_ref(), b"inner");
    }
}

#[tokio::test]
async fn propfind_encodes_hrefs() {
    check_names(&[
        "with space",
        "hash#tag",
        "100%",
        "%41",
        "a&b",
        "it's",
        "1+1",
        "ünïcödé",
        "日本語",
        "party 🎉",
    ])
    .await;
}

#[cfg(unix)]
#[tokio::test]
async fn propfind_encodes_awkward_unix_names() {
    check_names(&["a<b", "what?", "say \"hi\"", "ctl\u{1}x", "tab\tname"]).await;
}

#[tokio::test]
async fn propfind_hidden_files() {
    let srv = dav_server().await;
    srv.write(".env", b"SECRET=1");
    srv.write(".hidden/x.txt", b"x");
    srv.write("a.txt", b"a");
    let list = propfind(&srv, "/dav/", Some("1"), "").await;
    assert_eq!(
        sorted(hrefs(&list)),
        ["/dav/", "/dav/.env", "/dav/.hidden/", "/dav/a.txt"]
    );

    let srv = spawn(|c| {
        c.webdav = true;
        c.dotfiles = false;
    })
    .await;
    srv.write(".env", b"SECRET=1");
    srv.write(".hidden/x.txt", b"x");
    srv.write("a.txt", b"a");
    let list = propfind(&srv, "/dav/", Some("1"), "").await;
    assert_eq!(sorted(hrefs(&list)), ["/dav/", "/dav/a.txt"]);
    for path in ["/dav/.env", "/dav/.hidden/", "/dav/.hidden/x.txt"] {
        let res = propfind_raw(&srv, path, Some("0"), "").await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "{path}");
    }
}

#[tokio::test]
async fn propfind_probe_names_are_404_and_unlisted() {
    let srv = dav_server().await;
    srv.write(".DS_Store", b"junk");
    srv.write("._a.txt", b"fork");
    srv.write("a.txt", b"real");
    srv.write(".Trashes/x.txt", b"trash");
    srv.write(".metadata_never_index", b"");
    srv.write(".Spotlight-V100/y", b"s");
    srv.write("sub/.fseventsd/y.txt", b"events");
    srv.write("sub/.localized", b"l");
    srv.write(".env", b"visible when dotfiles are on");

    for path in ["/dav/", "/dav/sub/"] {
        let list = propfind(&srv, path, Some("1"), "").await;
        for e in &list {
            let name = e.href.trim_end_matches('/').rsplit('/').next().unwrap();
            assert!(!super_probe(name), "{} is listed", e.href);
        }
    }
    let root = propfind(&srv, "/dav/", Some("1"), "").await;
    assert_eq!(
        sorted(hrefs(&root)),
        ["/dav/", "/dav/.env", "/dav/a.txt", "/dav/sub/"]
    );
    let sub = propfind(&srv, "/dav/sub/", Some("1"), "").await;
    assert_eq!(hrefs(&sub), ["/dav/sub/"]);

    for path in [
        "/dav/.DS_Store",
        "/dav/%2EDS_Store",
        "/dav/._a.txt",
        "/dav/.Trashes/",
        "/dav/.Trashes/x.txt",
        "/dav/.metadata_never_index",
        "/dav/.Spotlight-V100",
        "/dav/sub/.fseventsd/y.txt",
        "/dav/sub/.localized",
    ] {
        for depth in ["0", "1"] {
            let res = propfind_raw(&srv, path, Some(depth), "").await;
            assert_eq!(res.status(), StatusCode::NOT_FOUND, "{path}");
            assert!(res.bytes().await.unwrap().is_empty(), "{path}");
        }
    }
}

fn super_probe(name: &str) -> bool {
    serv::dav::is_probe_name(name)
}

#[cfg(unix)]
#[tokio::test]
async fn propfind_symlinks_follow_the_root_rules() {
    use std::os::unix::fs::symlink;

    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.txt"), b"outside").unwrap();
    std::fs::create_dir(outside.path().join("ext")).unwrap();
    std::fs::write(outside.path().join("ext/inner.txt"), b"ext").unwrap();
    for follow in [false, true] {
        let srv = spawn(|c| {
            c.webdav = true;
            c.follow_external_symlinks = follow;
        })
        .await;
        srv.write("real.txt", b"inside");
        srv.write("sub/inner.txt", b"i");
        symlink(srv.path("real.txt"), srv.path("in.txt")).unwrap();
        symlink(srv.path("sub"), srv.path("link")).unwrap();
        symlink(outside.path().join("secret.txt"), srv.path("out.txt")).unwrap();
        symlink(outside.path().join("ext"), srv.path("extdir")).unwrap();
        symlink(srv.path("nowhere"), srv.path("broken.txt")).unwrap();

        let list = propfind(&srv, "/dav/", Some("1"), "").await;
        let mut want = vec![
            "/dav/",
            "/dav/in.txt",
            "/dav/link/",
            "/dav/real.txt",
            "/dav/sub/",
        ];
        if follow {
            want.extend(["/dav/out.txt", "/dav/extdir/"]);
        }
        want.sort_unstable();
        assert_eq!(sorted(hrefs(&list)), want, "follow={follow}");

        let one = propfind(&srv, "/dav/in.txt", Some("0"), "").await;
        assert_eq!(one[0].dav("displayname").unwrap().text, "in.txt");
        assert_eq!(one[0].dav("getcontentlength").unwrap().text, "6");

        let res = propfind_raw(&srv, "/dav/out.txt", Some("0"), "").await;
        if follow {
            assert_eq!(res.status().as_u16(), 207);
        } else {
            assert_eq!(res.status(), StatusCode::FORBIDDEN);
        }
        let res = propfind_raw(&srv, "/dav/extdir/", Some("1"), "").await;
        if follow {
            assert_eq!(res.status().as_u16(), 207);
        } else {
            assert_eq!(res.status(), StatusCode::FORBIDDEN);
        }
        let res = propfind_raw(&srv, "/dav/broken.txt", Some("0"), "").await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND);

        // Through a symlinked folder, hrefs stay under the path that was asked for.
        for path in ["/dav/link/", "/dav/link"] {
            let list = propfind(&srv, path, Some("1"), "").await;
            assert_eq!(
                hrefs(&list),
                ["/dav/link/", "/dav/link/inner.txt"],
                "{path}"
            );
        }
        let res = propfind_raw(&srv, "/dav/link", Some("0"), "").await;
        assert_eq!(res.headers()[header::CONTENT_LOCATION], "/dav/link/");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn propfind_unreadable_folder_is_403() {
    use std::os::unix::fs::PermissionsExt;

    let srv = dav_server().await;
    srv.write("locked/a.txt", b"a");
    let locked = srv.path("locked");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let readable = std::fs::read_dir(&locked).is_ok(); // running as root
    let res = propfind_raw(&srv, "/dav/locked/", Some("1"), "").await;
    let depth0 = propfind_raw(&srv, "/dav/locked/", Some("0"), "").await;
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    if readable {
        return;
    }
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert_eq!(depth0.status().as_u16(), 207, "Depth 0 never opens it");
}

#[tokio::test]
async fn propfind_needs_auth() {
    let srv = spawn(|c| {
        c.webdav = true;
        c.username = Some("u".into());
        c.password = Some("p".into());
    })
    .await;
    srv.write("a.txt", b"secret");
    let res = propfind_raw(&srv, "/dav/", Some("1"), "").await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        res.headers()[header::WWW_AUTHENTICATE],
        "Basic realm=\"serv\""
    );
    let res = srv
        .client
        .request(method("PROPFIND"), srv.at("/dav/"))
        .header("Depth", "1")
        .basic_auth("u", Some("p"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 207);
    assert_eq!(parse_multistatus(&res.text().await.unwrap()).len(), 2);
}

#[tokio::test]
async fn propfind_compresses_large_listings() {
    let srv = dav_server().await;
    for i in 0..60 {
        srv.write(&format!("file-with-a-longish-name-{i:03}.txt"), b"x");
    }
    let res = srv
        .client
        .request(method("PROPFIND"), srv.at("/dav/"))
        .header("Depth", "1")
        .header(header::ACCEPT_ENCODING, "gzip")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 207);
    assert_eq!(res.headers()[header::CONTENT_ENCODING], "gzip");
    // Without the header it is plain and well-formed.
    let entries = propfind(&srv, "/dav/", Some("1"), "").await;
    assert_eq!(entries.len(), 61);
}

#[tokio::test]
async fn propfind_streams_large_folders() {
    let srv = dav_server().await;
    for i in 0..5000 {
        std::fs::write(srv.path(&format!("file-{i:05}.txt")), b"x").unwrap();
    }
    let res = propfind_raw(&srv, "/dav/", Some("1"), "").await;
    assert_eq!(res.status().as_u16(), 207);
    assert!(res.headers().get(header::CONTENT_LENGTH).is_none());
    let text = res.text().await.unwrap();
    assert!(text.len() > 1_000_000, "{} bytes", text.len());
    let entries = parse_multistatus(&text);
    assert_eq!(entries.len(), 5001);
    assert_eq!(entries[0].href, "/dav/");
    let mut seen: Vec<&str> = hrefs(&entries);
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(seen.len(), 5001, "each child once");
}

#[tokio::test]
async fn propfind_sends_nosniff() {
    let srv = dav_server().await;
    srv.mkdir("sub");
    srv.write("sub/a.txt", b"a");
    for (path, depth) in [
        ("/dav/sub/", Some("0")),
        ("/dav/sub/", Some("1")),
        ("/dav/sub/a.txt", Some("0")),
    ] {
        let res = propfind_raw(&srv, path, depth, ALLPROP).await;
        assert_eq!(res.status().as_u16(), 207, "{path} {depth:?}");
        assert_eq!(
            res.headers()[header::X_CONTENT_TYPE_OPTIONS],
            "nosniff",
            "{path} {depth:?}"
        );
    }
    let res = propfind_raw(&srv, "/dav/sub/", Some("infinity"), ALLPROP).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert_eq!(res.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
}

// ---- path prefix ----

async fn prefixed_dav_server() -> TestServer {
    let prefix = serv::prefix::PathPrefix::parse("/files").unwrap();
    spawn(move |c| {
        c.webdav = true;
        c.path_prefix = prefix;
    })
    .await
}

#[tokio::test]
async fn prefix_propfind_hrefs_carry_the_prefix() {
    let srv = prefixed_dav_server().await;
    srv.write("a/b.txt", b"x");
    srv.write("my dir/c.txt", b"y");

    let entries = propfind(&srv, "/files/dav/", Some("1"), "").await;
    assert_eq!(
        sorted(hrefs(&entries)),
        ["/files/dav/", "/files/dav/a/", "/files/dav/my%20dir/"]
    );

    let entries = propfind(&srv, "/files/dav/a/", Some("1"), "").await;
    assert_eq!(
        sorted(hrefs(&entries)),
        ["/files/dav/a/", "/files/dav/a/b.txt"]
    );
}

#[tokio::test]
async fn prefix_propfind_folder_without_slash_has_content_location() {
    let srv = prefixed_dav_server().await;
    srv.write("a/b.txt", b"x");
    for (path, href, location) in [
        ("/files/dav", "/files/dav/", Some("/files/dav/")),
        ("/files/dav/a", "/files/dav/a/", Some("/files/dav/a/")),
        ("/files/dav/a/", "/files/dav/a/", None),
    ] {
        let res = propfind_raw(&srv, path, Some("0"), "").await;
        assert_eq!(res.status().as_u16(), 207, "{path}");
        assert_eq!(
            res.headers()
                .get(header::CONTENT_LOCATION)
                .map(|v| v.to_str().unwrap()),
            location,
            "{path}"
        );
        let entries = parse_multistatus(&res.text().await.unwrap());
        assert_eq!(hrefs(&entries), [href], "{path}");
    }
}

#[tokio::test]
async fn prefix_get_on_a_folder_redirects_into_the_prefix() {
    let srv = prefixed_dav_server().await;
    srv.mkdir("a");
    srv.mkdir("my dir");
    for (path, loc) in [
        ("/files/dav/a/", "/files/a/"),
        ("/files/dav/a", "/files/a/"),
        ("/files/dav/", "/files/"),
        ("/files/dav", "/files/"),
        ("/files/dav/my%20dir/", "/files/my%20dir/"),
    ] {
        let res = send(&srv, "GET", path).await;
        assert_eq!(res.status(), StatusCode::FOUND, "{path}");
        assert_eq!(res.headers()[header::LOCATION], loc, "{path}");
    }
}

#[tokio::test]
async fn prefix_options_and_outside_paths() {
    let srv = prefixed_dav_server().await;
    srv.write("a.txt", b"x");
    let res = send(&srv, "OPTIONS", "/files/dav/").await;
    assert_dav_options(&res, "OPTIONS /files/dav/");

    for (m, path) in [
        ("OPTIONS", "/dav/"),
        ("PROPFIND", "/dav/"),
        ("GET", "/dav/a.txt"),
    ] {
        let res = send(&srv, m, path).await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "{m} {path}");
    }
}

// ---------- the per-folder entry bound ----------

async fn bounded_dav_server() -> TestServer {
    spawn(|c| {
        c.webdav = true;
        c.conn_limits.max_dir_children = 3;
    })
    .await
}

#[tokio::test]
async fn propfind_depth_one_over_the_bound_is_507() {
    let srv = bounded_dav_server().await;
    for f in ["a", "b", "c", "d"] {
        srv.write(&format!("big/{f}"), b"x");
    }
    let res = propfind_raw(&srv, "/dav/big/", Some("1"), "").await;
    assert_eq!(res.status().as_u16(), 507);
    let body: serde_json::Value = res.json().await.unwrap();
    assert_eq!(body["error"], "too_many_entries");
    assert_eq!(body["message"], "the folder has more than 3 entries");

    // Depth 0 never reads the children.
    let zero = propfind(&srv, "/dav/big/", Some("0"), "").await;
    assert_eq!(hrefs(&zero), ["/dav/big/"]);
}

#[tokio::test]
async fn propfind_depth_one_at_the_bound_lists_everything() {
    let srv = bounded_dav_server().await;
    for f in ["a", "b", "c"] {
        srv.write(&format!("big/{f}"), b"x");
    }
    let one = propfind(&srv, "/dav/big/", Some("1"), "").await;
    assert_eq!(
        sorted(hrefs(&one)),
        ["/dav/big/", "/dav/big/a", "/dav/big/b", "/dav/big/c"]
    );
}
