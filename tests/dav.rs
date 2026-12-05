//! `--webdav`: the read-only mount at `/dav/`: OPTIONS, GET, HEAD and 405 for the rest.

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
