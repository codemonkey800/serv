//! `--path-prefix`: everything is served under the prefix, the rest is 404.

mod common;

use base64::Engine;
use reqwest::StatusCode;
use serde_json::Value;
use serv::prefix::PathPrefix;

use common::TestServer;

async fn spawn_with(prefix: &str, f: impl FnOnce(&mut serv::config::Config)) -> TestServer {
    let prefix = PathPrefix::parse(prefix).unwrap();
    common::spawn(move |c| {
        c.path_prefix = prefix;
        f(c);
    })
    .await
}

async fn get_json(s: &TestServer, path: &str) -> reqwest::Response {
    s.client
        .get(s.at(path))
        .header("accept", "application/json")
        .send()
        .await
        .unwrap()
}

/// The checks every prefix shape has to pass.
async fn serves_under(prefix: &str) {
    let s = spawn_with(prefix, |_| {}).await;
    s.write("a.txt", b"hello");
    s.mkdir("sub");
    s.write("sub/b.txt", b"bee");
    let p = PathPrefix::parse(prefix).unwrap();
    let p = p.as_str();

    let res = s.get(&format!("{p}/a.txt")).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await.unwrap(), "hello");

    let res = s.get(&format!("{p}/__serv/api/info")).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert!(
        res.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("application/json")
    );

    let res = s.get(&format!("{p}/__serv/api/list?path=/")).await;
    assert_eq!(res.status(), StatusCode::OK);
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["path"], "/");
    let paths: Vec<&str> = body["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["path"].as_str().unwrap())
        .collect();
    assert!(paths.contains(&"/a.txt"), "{paths:?}");
    assert!(paths.contains(&"/sub/"), "{paths:?}");
    assert!(paths.iter().all(|p| p.starts_with('/')), "{paths:?}");

    let res = s.get(&format!("{p}/sub/b.txt")).await;
    assert_eq!(res.text().await.unwrap(), "bee");

    for outside in ["/", "/a.txt", "/__serv/api/info"] {
        assert_eq!(
            s.get(outside).await.status(),
            StatusCode::NOT_FOUND,
            "{outside}"
        );
    }
}

#[tokio::test]
async fn serves_files_and_the_api_under_the_prefix() {
    let s = spawn_with("/files", |_| {}).await;
    s.write("a.txt", b"hello");

    let res = s.get("/files/a.txt").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await.unwrap(), "hello");

    let res = s.get("/files/__serv/api/info").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert!(
        res.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("application/json")
    );
    let _: Value = res.json().await.unwrap();

    let res = s.get("/files/__serv/api/list?path=/").await;
    assert_eq!(res.status(), StatusCode::OK);
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["path"], "/");
    let entries = body["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["path"], "/a.txt");
}

#[tokio::test]
async fn the_bare_prefix_redirects_to_the_slash() {
    let s = spawn_with("/files", |_| {}).await;
    for (from, to) in [("/files", "/files/"), ("/files?browse", "/files/?browse")] {
        let res = s.get(from).await;
        assert_eq!(res.status(), StatusCode::MOVED_PERMANENTLY, "{from}");
        assert_eq!(res.headers()["location"], to, "{from}");
    }
    let res = s.get("/files/").await;
    assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
async fn outside_the_prefix_is_404_without_naming_it() {
    let s = spawn_with("/files", |_| {}).await;
    s.write("a.txt", b"hello");

    for path in [
        "/",
        "/a.txt",
        "/filesx/a.txt",
        "/__serv/api/info",
        "/FILES/a.txt",
    ] {
        let res = get_json(&s, path).await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "{path}");
        let body = res.text().await.unwrap();
        assert!(body.contains("not_found"), "{path}: {body}");
        assert!(!body.contains("files"), "{path}: {body}");

        let res = s
            .client
            .get(s.at(path))
            .header("accept", "text/html")
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "{path}");
        let html = res.text().await.unwrap();
        assert!(html.contains("404"), "{path}: {html}");
        assert!(!html.contains("files"), "{path}: {html}");
        assert!(!html.contains("href="), "no link home: {path}: {html}");
    }
}

#[tokio::test]
async fn outside_the_prefix_ignores_spa_and_404_html() {
    let s = spawn_with("/files", |c| c.spa = Some("index.html".into())).await;
    s.write("index.html", b"<h1>SPA-MARKER</h1>");
    s.write("404.html", b"<h1>CUSTOM-MARKER</h1>");

    let res = s
        .client
        .get(s.at("/nope"))
        .header("accept", "text/html")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    let html = res.text().await.unwrap();
    assert!(
        !html.contains("SPA-MARKER") && !html.contains("CUSTOM-MARKER"),
        "{html}"
    );
}

#[tokio::test]
async fn auth_is_not_asked_outside_the_prefix() {
    let s = spawn_with("/files", |c| {
        c.username = Some("alice".into());
        c.password = Some("s3cret".into());
    })
    .await;
    s.write("a.txt", b"hello");

    for path in ["/", "/a.txt", "/files"] {
        let res = s.get(path).await;
        assert!(
            res.headers().get("www-authenticate").is_none(),
            "{path} asked for credentials"
        );
    }
    assert_eq!(s.get("/a.txt").await.status(), StatusCode::NOT_FOUND);

    let res = s.get("/files/a.txt").await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert!(res.headers().get("www-authenticate").is_some());

    let token = base64::engine::general_purpose::STANDARD.encode("alice:s3cret");
    let res = s
        .client
        .get(s.at("/files/a.txt"))
        .header("authorization", format!("Basic {token}"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
async fn every_auth_user_signs_in_under_the_prefix() {
    let s = spawn_with("/files", |c| {
        c.auth = vec!["alice:pw1".into(), "bob:pw2".into()];
    })
    .await;
    s.write("a.txt", b"hello");

    assert!(
        s.get("/a.txt")
            .await
            .headers()
            .get("www-authenticate")
            .is_none()
    );
    assert_eq!(
        s.get("/files/a.txt").await.status(),
        StatusCode::UNAUTHORIZED
    );
    for login in ["alice:pw1", "bob:pw2"] {
        let token = base64::engine::general_purpose::STANDARD.encode(login);
        let res = s
            .client
            .get(s.at("/files/a.txt"))
            .header("authorization", format!("Basic {token}"))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK, "{login}");
    }
}

#[tokio::test]
async fn hash_and_tar_downloads_work_under_the_prefix() {
    let s = spawn_with("/files", |_| {}).await;
    s.write("sub/a.txt", b"hello");

    let res = s.get("/files/sub/a.txt?hash").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        res.text().await.unwrap().trim(),
        "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
    );
    assert_eq!(
        s.get("/sub/a.txt?hash").await.status(),
        StatusCode::NOT_FOUND
    );

    let res = s.get("/files/__serv/download?path=/sub/&format=tar").await;
    assert_eq!(res.status(), StatusCode::OK);
    let body = res.bytes().await.unwrap();
    assert!(body.windows(5).any(|w| w == b"hello"), "tar holds the file");
    let res = s
        .get("/files/__serv/download?path=/sub/&format=tar.gz")
        .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(&res.bytes().await.unwrap()[..2], &[0x1f, 0x8b]);
}

#[tokio::test]
async fn a_download_form_posts_under_the_prefix() {
    let s = spawn_with("/files", |c| c.cors = Some(Vec::new())).await;
    s.write("sub/a.txt", b"hello");
    s.write("sub/b.txt", b"other");
    let post = |path: &str| {
        s.client
            .post(s.at(path))
            .header("content-type", "application/x-www-form-urlencoded")
            .header("origin", &s.url)
            .body("path=/sub/&format=tar&name=a.txt")
    };

    let res = post("/files/__serv/download").send().await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    // The CORS layer steps aside here too: it sees the path without the prefix.
    assert!(!res.headers().contains_key("access-control-allow-origin"));
    let body = res.bytes().await.unwrap();
    assert!(body.windows(5).any(|w| w == b"hello"), "tar holds the file");
    assert!(!body.windows(5).any(|w| w == b"other"), "only that file");

    let res = post("/__serv/download").send().await.unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn write_routes_work_under_the_prefix() {
    let s = spawn_with("/files", |c| c.write = true).await;
    let res = s
        .client
        .post(s.at("/files/__serv/api/fs/mkdir"))
        .header("x-serv-write", "1")
        .json(&serde_json::json!({ "path": "/", "name": "made" }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        res.status(),
        StatusCode::OK,
        "{}",
        res.text().await.unwrap()
    );
    assert!(s.path("made").is_dir());
}

#[tokio::test]
async fn anonymous_writes_on_a_listed_host_work_under_the_prefix() {
    let s = spawn_with("/files", |c| {
        c.write = true;
        c.allowed_hosts = Some(vec!["files.example".into()]);
    })
    .await;
    let mkdir = |path: &str, host: &str, name: &str| {
        s.client
            .post(s.at(path))
            .header("host", host)
            .header("x-serv-write", "1")
            .json(&serde_json::json!({ "path": "/", "name": name }))
            .send()
    };

    let res = mkdir("/files/__serv/api/fs/mkdir", "files.example", "made")
        .await
        .unwrap();
    assert_eq!(
        res.status(),
        StatusCode::OK,
        "{}",
        res.text().await.unwrap()
    );
    assert!(s.path("made").is_dir());

    let res = mkdir("/files/__serv/api/fs/mkdir", "evil.example", "evil")
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["error"], "host_not_allowed");
    assert!(!s.path("evil").exists());

    // The host layer is outside the prefix: a bad host is refused before the path is looked at.
    let res = mkdir("/__serv/api/fs/mkdir", "evil.example", "outside")
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["error"], "host_not_allowed");

    let res = mkdir("/__serv/api/fs/mkdir", "files.example", "outside")
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert!(!s.path("outside").exists());
}

/// A raw `PUT` (`curl -T`) lives under the prefix like every other route: outside it the answer
/// is the usual 404 before any login is looked at, and `Location` carries the prefix.
#[tokio::test]
async fn a_raw_put_works_under_the_prefix_and_404s_without_it() {
    for prefix in ["/files", "/a/b"] {
        let s = spawn_with(prefix, |c| {
            c.auth = vec!["alice:s3cret".into()];
            c.write = true;
        })
        .await;
        s.write("old.txt", b"old");
        let put = |path: String, login: bool| {
            let mut req = s.client.put(s.at(&path)).body("hello");
            if login {
                req = req.basic_auth("alice", Some("s3cret"));
            }
            req.send()
        };

        for outside in [
            "/new.txt".to_string(),
            "/old.txt".to_string(),
            format!("{prefix}x/new.txt"),
            "/sub/new.txt".to_string(),
        ] {
            for login in [false, true] {
                let res = put(outside.clone(), login).await.unwrap();
                assert_eq!(res.status(), StatusCode::NOT_FOUND, "{outside} {login}");
                assert!(res.headers().get("www-authenticate").is_none());
            }
        }
        assert!(!s.path("new.txt").exists());
        assert!(!s.path("sub").exists());
        assert_eq!(std::fs::read(s.path("old.txt")).unwrap(), b"old");

        // Inside the prefix the login is asked for as usual.
        let res = put(format!("{prefix}/new.txt"), false).await.unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{prefix}");
        assert!(!s.path("new.txt").exists());

        let res = put(format!("{prefix}/new.txt"), true).await.unwrap();
        assert_eq!(res.status(), StatusCode::CREATED, "{prefix}");
        assert_eq!(
            res.headers()["location"].to_str().unwrap(),
            format!("{prefix}/new.txt")
        );
        assert_eq!(std::fs::read(s.path("new.txt")).unwrap(), b"hello");

        let res = put(format!("{prefix}/old.txt"), true).await.unwrap();
        assert_eq!(res.status(), StatusCode::NO_CONTENT, "{prefix}");
        assert_eq!(std::fs::read(s.path("old.txt")).unwrap(), b"hello");

        // A new folder and an encoded name: `Location` is encoded and carries the prefix.
        let res = put(format!("{prefix}/new%20dir/caf%C3%A9.txt"), true)
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::CREATED, "{prefix}");
        assert_eq!(
            res.headers()["location"].to_str().unwrap(),
            format!("{prefix}/new%20dir/caf%C3%A9.txt")
        );
        assert!(s.path("new dir/café.txt").is_file());

        // The prefix's own internal routes are not uploads.
        let res = put(format!("{prefix}/__serv/x.txt"), true).await.unwrap();
        assert!(
            res.status() == StatusCode::NOT_FOUND || res.status() == StatusCode::METHOD_NOT_ALLOWED,
            "{prefix}: {}",
            res.status()
        );
        assert!(!s.path("__serv").exists());
    }
}

#[tokio::test]
async fn a_nested_prefix_works_the_same_way() {
    serves_under("/a/b").await;

    let s = spawn_with("a/b/", |_| {}).await;
    s.write("a.txt", b"hello");
    let res = s.get("/a/b").await;
    assert_eq!(res.status(), StatusCode::MOVED_PERMANENTLY);
    assert_eq!(res.headers()["location"], "/a/b/");
    for outside in ["/a", "/a/", "/a/bx/a.txt", "/b/a.txt"] {
        assert_eq!(
            s.get(outside).await.status(),
            StatusCode::NOT_FOUND,
            "{outside}"
        );
    }
}

#[tokio::test]
async fn no_prefix_behaves_as_before() {
    let s = common::spawn(|_| {}).await;
    s.write("a.txt", b"hello");
    assert_eq!(s.get("/a.txt").await.status(), StatusCode::OK);
    assert_eq!(s.get("/files/a.txt").await.status(), StatusCode::NOT_FOUND);
}

// ---------------------------------------------------------------------------------------
// Every route family under one prefix
// ---------------------------------------------------------------------------------------

const P: &str = "/files";

fn png() -> Vec<u8> {
    let img = image::RgbImage::from_pixel(4, 4, image::Rgb([200, 30, 30]));
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .expect("encode png");
    out
}

fn zip() -> Vec<u8> {
    use std::io::Write;
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default();
    w.start_file("x.txt", opts).unwrap();
    w.write_all(b"in the zip").unwrap();
    w.finish().unwrap().into_inner()
}

/// One server with every optional route family on and basic auth off.
async fn everything() -> TestServer {
    let s = spawn_with(P, |c| {
        c.webdav = true;
        c.live_reload = true;
        c.write = true;
    })
    .await;
    s.write("a.txt", b"hello");
    s.write("sub/b.txt", b"bee");
    s.write("pic.png", &png());
    s.write("arch.zip", &zip());
    s.write("video.mp4", b"not really a video");
    s.write("video.en.srt", b"1\n00:00:00,000 --> 00:00:01,000\nhi\n");
    s.write("page.html", b"<html><body><h1>x</h1></body></html>");
    s
}

struct Case {
    method: &'static str,
    path: &'static str,
    headers: &'static [(&'static str, &'static str)],
    body: Option<&'static str>,
    status: u16,
}

const fn case(method: &'static str, path: &'static str, status: u16) -> Case {
    Case {
        method,
        path,
        headers: &[],
        body: None,
        status,
    }
}

const WRITE: &[(&str, &str)] = &[("x-serv-write", "1"), ("content-type", "application/json")];

/// Sends `c` with `prefix` in front of its path. The response is dropped after its headers,
/// so streams such as the live-reload events do not hang the test.
async fn send(s: &TestServer, prefix: &str, c: &Case) -> reqwest::Response {
    let method = reqwest::Method::from_bytes(c.method.as_bytes()).unwrap();
    let mut req = s
        .client
        .request(method, s.at(&format!("{prefix}{}", c.path)));
    for (k, v) in c.headers {
        req = req.header(*k, *v);
    }
    if let Some(body) = c.body {
        req = req.body(body);
    }
    req.send().await.unwrap()
}

/// Modelled on the route list in `tests/security.rs`. The write routes run in order, each
/// on what the one before it made.
fn routes() -> Vec<Case> {
    vec![
        // Raw files, `?view`, `?download` and folders.
        case("GET", "/a.txt", 200),
        case("HEAD", "/a.txt", 200),
        case("GET", "/a.txt?view", 200),
        case("GET", "/a.txt?download", 200),
        case("GET", "/a.txt?hash", 200),
        case("GET", "/page.html", 200),
        case("GET", "/", 200),
        case("GET", "/sub/", 200),
        case("GET", "/sub", 301),
        case("GET", "/nope.txt", 404),
        // The read API.
        case("GET", "/__serv/api/info", 200),
        case("GET", "/__serv/api/list?path=/", 200),
        case("GET", "/__serv/api/search?q=hello", 200),
        case("GET", "/__serv/api/size?path=/", 200),
        case("GET", "/__serv/api/meta?path=/pic.png", 200),
        case("GET", "/__serv/api/subtitles?path=/video.mp4", 200),
        case("GET", "/__serv/api/zip/list?path=/arch.zip", 200),
        case("GET", "/__serv/zip/entry?path=/arch.zip&entry=x.txt", 200),
        case("GET", "/__serv/thumb?path=/pic.png&size=128", 200),
        case("GET", "/__serv/vtt?path=/video.en.srt", 200),
        case("GET", "/__serv/download?path=/sub/", 200),
        case("GET", "/__serv/download?path=/sub/&format=tar", 200),
        case("GET", "/__serv/download?path=/sub/&format=tar.gz", 200),
        case("GET", "/__serv/nope", 404),
        // Live reload and the UI assets.
        case("GET", "/__serv/livereload", 200),
        case("GET", "/__serv/livereload.js", 200),
        case("GET", "/__serv/assets/index.html", 200),
        // Write mode.
        Case {
            method: "POST",
            path: "/__serv/api/fs/mkdir",
            headers: WRITE,
            body: Some(r#"{"path":"/","name":"made"}"#),
            status: 200,
        },
        Case {
            method: "PUT",
            path: "/__serv/api/fs/upload?path=/made/&name=up.txt",
            headers: &[("x-serv-write", "1")],
            body: Some("uploaded"),
            status: 200,
        },
        Case {
            method: "POST",
            path: "/__serv/api/fs/rename",
            headers: WRITE,
            body: Some(r#"{"path":"/made/up.txt","newName":"renamed.txt"}"#),
            status: 200,
        },
        Case {
            method: "POST",
            path: "/__serv/api/fs/move",
            headers: WRITE,
            body: Some(r#"{"path":"/made/renamed.txt","dest":"/sub/"}"#),
            status: 200,
        },
        Case {
            method: "POST",
            path: "/__serv/api/fs/copy",
            headers: WRITE,
            body: Some(r#"{"path":"/sub/renamed.txt","dest":"/made/"}"#),
            status: 200,
        },
        Case {
            method: "POST",
            path: "/__serv/api/fs/delete",
            headers: WRITE,
            body: Some(r#"{"path":"/sub/renamed.txt"}"#),
            status: 200,
        },
        // WebDAV.
        case("OPTIONS", "/dav/", 200),
        Case {
            method: "PROPFIND",
            path: "/dav/",
            headers: &[("depth", "1")],
            body: None,
            status: 207,
        },
        case("GET", "/dav/a.txt", 200),
        case("GET", "/dav/sub/", 302),
    ]
}

#[tokio::test]
async fn every_route_family_answers_under_the_prefix_and_404s_without_it() {
    let s = everything().await;

    // Without the prefix first: nothing may answer, and the write routes must change nothing.
    for c in routes() {
        let res = send(&s, "", &c).await;
        assert_eq!(
            res.status(),
            StatusCode::NOT_FOUND,
            "{} {} without the prefix",
            c.method,
            c.path
        );
    }
    assert!(
        !s.path("made").exists(),
        "a write route ran without the prefix"
    );

    for c in routes() {
        let res = send(&s, P, &c).await;
        assert_eq!(
            res.status().as_u16(),
            c.status,
            "{} {P}{}",
            c.method,
            c.path
        );
    }
    assert!(s.path("made").is_dir());
    // The copy of the moved file, which the delete after it left alone.
    assert!(s.path("made/renamed.txt").is_file());
    assert!(!s.path("sub/renamed.txt").exists());

    // The entry a copy answers with has a root-relative path, as a listing does.
    let res = s
        .client
        .post(s.at(&format!("{P}/__serv/api/fs/copy")))
        .header("x-serv-write", "1")
        .body(r#"{"path":"/a.txt","dest":"/made/"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let v: Value = res.json().await.unwrap();
    assert_eq!(v["entry"]["path"], "/made/a.txt");
}

#[tokio::test]
async fn a_redirect_an_api_call_and_the_shell_all_name_the_prefix() {
    let s = everything().await;

    // 1. A redirect's `Location`, from the file server and from WebDAV.
    for (path, status, location) in [
        ("/files/sub?x=1", 301, "/files/sub/?x=1"),
        ("/files", 301, "/files/"),
        ("/files/dav/sub/", 302, "/files/sub/"),
        ("/files/dav/", 302, "/files/"),
    ] {
        let res = s.get(path).await;
        assert_eq!(res.status().as_u16(), status, "{path}");
        assert_eq!(res.headers()["location"], location, "{path}");
    }

    // 2. An API call: entry paths stay root-relative, URLs the browser follows carry the
    //    prefix.
    let res = s.get("/files/__serv/api/list?path=/").await;
    assert_eq!(res.status(), StatusCode::OK);
    let body: Value = res.json().await.unwrap();
    let paths: Vec<&str> = body["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["path"].as_str().unwrap())
        .collect();
    assert!(
        paths.contains(&"/a.txt") && paths.contains(&"/sub/"),
        "{paths:?}"
    );

    let res = s.get("/files/__serv/api/subtitles?path=/video.mp4").await;
    let body: Value = res.json().await.unwrap();
    let tracks = body["tracks"].as_array().expect("tracks");
    assert_eq!(tracks.len(), 1, "{body}");
    assert_eq!(tracks[0]["path"], "/video.en.srt");
    assert_eq!(tracks[0]["src"], "/files/__serv/vtt?path=/video.en.srt");

    // 3. The shell's asset URLs, and the meta tag the UI reads the prefix from.
    let res = s.get("/files/sub/?browse").await;
    assert_eq!(res.status(), StatusCode::OK);
    let html = res.text().await.unwrap();
    assert!(
        html.contains("<meta name=\"serv-path-prefix\" content=\"/files\""),
        "{html}"
    );
    let urls: Vec<String> = ["src=\"", "href=\""]
        .iter()
        .flat_map(|attr| html.split(attr).skip(1))
        .map(|part| part.split('"').next().unwrap_or("").to_string())
        // The `<noscript>` link is relative, so it keeps the prefix without naming it.
        .filter(|url| url != "?raw")
        .collect();
    for url in &urls {
        assert!(url.starts_with("/files/__serv/assets/"), "{url} in {html}");
        assert_eq!(s.get(url).await.status(), StatusCode::OK, "GET {url}");
        assert_eq!(
            s.get(url.strip_prefix("/files").unwrap()).await.status(),
            404
        );
    }

    // The injected live-reload tag and the WebDAV hrefs carry it too.
    let html = s.get("/files/page.html").await.text().await.unwrap();
    assert!(
        html.contains(r#"<script src="/files/__serv/livereload.js"></script>"#),
        "{html}"
    );
    let res = s
        .client
        .request(
            reqwest::Method::from_bytes(b"PROPFIND").unwrap(),
            s.at("/files/dav/"),
        )
        .header("depth", "1")
        .send()
        .await
        .unwrap();
    let xml = res.text().await.unwrap();
    for href in ["/files/dav/", "/files/dav/a.txt", "/files/dav/sub/"] {
        assert!(xml.contains(&format!(">{href}</")), "{href} in {xml}");
    }
    assert!(!xml.contains(">/dav/"), "{xml}");
}

#[tokio::test]
async fn head_on_a_streamed_route_has_no_content_length_with_or_without_a_prefix() {
    let head = |s: &TestServer, path: String| {
        let req = s.client.head(s.at(&path));
        async move { req.send().await.unwrap() }
    };
    let plain = common::spawn(|_| {}).await;
    plain.mkdir("sub");
    plain.write("sub/a.txt", b"hello");
    let res = head(&plain, "/__serv/download?path=/sub/".into()).await;
    assert_eq!(res.status(), StatusCode::OK);
    let baseline = res.headers().get("content-length").cloned();
    assert!(baseline.is_none(), "no-prefix baseline: {baseline:?}");

    let s = spawn_with("/files", |_| {}).await;
    s.mkdir("sub");
    s.write("sub/a.txt", b"hello");
    let res = head(&s, "/files/__serv/download?path=/sub/".into()).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert!(
        res.headers().get("content-length").is_none(),
        "{:?}",
        res.headers()
    );

    // A sized body still reports its length.
    let res = head(&s, "/files/sub/a.txt".into()).await;
    assert_eq!(res.headers()["content-length"], "5");
}

#[tokio::test]
async fn a_request_target_without_a_leading_slash_is_a_404_not_a_panic() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    // Without a prefix `*` reaches the 404 page; with one it is outside the prefix.
    let s = common::spawn(|_| {}).await;
    let addr = s.url.trim_start_matches("http://").to_owned();
    let mut conn = tokio::net::TcpStream::connect(addr).await.unwrap();
    conn.write_all(b"GET * HTTP/1.1\r\nHost: x\r\nAccept: text/html\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut out = String::new();
    conn.read_to_string(&mut out).await.unwrap();
    assert!(out.starts_with("HTTP/1.1 "), "{out}");
    assert!(out.starts_with("HTTP/1.1 404"), "{out}");
}
