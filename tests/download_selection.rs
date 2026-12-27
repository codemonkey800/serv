//! Downloading some of a folder's entries: `GET /__serv/download?name=…` and the form `POST`.

mod common;

use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::time::Duration;

use common::{TestServer, assert_refused, snapshot, spawn};
use futures_util::StreamExt;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use reqwest::{Method, RequestBuilder, Response, StatusCode};
use serde_json::Value;
use serv::access::FileRule;

const FORM: &str = "application/x-www-form-urlencoded";
const FORMATS: [&str; 3] = ["zip", "tar", "tar.gz"];
const ROUTE: &str = "/__serv/download";

/// What an archive holds: entry name to bytes. Folders end with `/` and are empty.
type Entries = BTreeMap<String, Vec<u8>>;

fn enc(v: &str) -> String {
    utf8_percent_encode(v, NON_ALPHANUMERIC).to_string()
}

/// `path=…&format=…&name=…`, every value encoded once.
fn params(path: &str, format: &str, names: &[&str]) -> String {
    let mut out = format!("path={}&format={format}", enc(path));
    for name in names {
        out.push_str("&name=");
        out.push_str(&enc(name));
    }
    out
}

fn get(s: &TestServer, params: &str) -> RequestBuilder {
    s.client.get(s.at(&format!("{ROUTE}?{params}")))
}

fn form(s: &TestServer, body: impl Into<reqwest::Body>) -> RequestBuilder {
    s.client
        .post(s.at(ROUTE))
        .header("content-type", FORM)
        .body(body)
}

fn post(s: &TestServer, params: &str) -> RequestBuilder {
    form(s, params.to_owned())
}

/// The same parameters by both methods.
fn both(s: &TestServer, params: &str) -> [(&'static str, RequestBuilder); 2] {
    [("GET", get(s, params)), ("POST", post(s, params))]
}

async fn send(req: RequestBuilder) -> Response {
    req.send().await.expect("send")
}

async fn assert_error(req: RequestBuilder, status: StatusCode, code: &str, what: &str) {
    let res = send(req).await;
    assert_eq!(res.status(), status, "{what}");
    let body: Value = res.json().await.expect("a JSON error");
    assert_eq!(body["error"], code, "{what}: {body}");
}

fn read_zip(bytes: &[u8]) -> Entries {
    let mut a = zip::ZipArchive::new(Cursor::new(bytes)).expect("valid zip");
    let mut out = BTreeMap::new();
    for i in 0..a.len() {
        let mut f = a.by_index(i).expect("entry");
        let mut buf = Vec::new();
        f.read_to_end(&mut buf).expect("read entry");
        let name = f.name().expect("utf-8 name").into_owned();
        assert!(out.insert(name, buf).is_none(), "an entry is in twice");
    }
    out
}

fn read_tar(bytes: &[u8]) -> Entries {
    let mut a = tar::Archive::new(Cursor::new(bytes));
    let mut out = BTreeMap::new();
    for e in a.entries().expect("valid tar") {
        let mut e = e.expect("entry");
        let name = e.path().expect("path").to_string_lossy().into_owned();
        let mut buf = Vec::new();
        e.read_to_end(&mut buf).expect("read entry");
        assert!(out.insert(name, buf).is_none(), "an entry is in twice");
    }
    out
}

fn read_archive(format: &str, bytes: &[u8]) -> Entries {
    match format {
        "zip" => read_zip(bytes),
        "tar" => read_tar(bytes),
        _ => {
            let mut tar = Vec::new();
            flate2::read::GzDecoder::new(bytes)
                .read_to_end(&mut tar)
                .expect("valid gzip");
            read_tar(&tar)
        }
    }
}

/// Everything a client can tell from an answer: status, headers without the date, and the
/// entries of the archive.
async fn answer(req: RequestBuilder, format: &str) -> (u16, Vec<(String, String)>, Entries) {
    let res = send(req).await;
    let status = res.status().as_u16();
    let mut headers: Vec<(String, String)> = res
        .headers()
        .iter()
        .filter(|(k, _)| k.as_str() != "date")
        .map(|(k, v)| (k.to_string(), v.to_str().expect("header").to_owned()))
        .collect();
    headers.sort();
    assert_eq!(status, 200);
    let body = res.bytes().await.expect("body");
    (status, headers, read_archive(format, &body))
}

/// The entry names of a successful zip.
async fn zip_names(req: RequestBuilder) -> Vec<String> {
    let res = send(req).await;
    assert_eq!(res.status(), 200);
    read_zip(&res.bytes().await.expect("body"))
        .into_keys()
        .collect()
}

fn project(s: &TestServer) {
    s.write("proj/a.txt", b"alpha");
    s.write("proj/b.txt", b"bravo");
    s.write("proj/c.txt", b"charlie");
    s.write("proj/sub/d.txt", b"delta");
    s.write("proj/sub/deep/e.txt", b"echo");
    s.write("proj/other/f.txt", b"foxtrot");
}

#[tokio::test]
async fn a_selection_round_trips_in_every_format() {
    let s = spawn(|_| {}).await;
    project(&s);
    let want: [(&str, &[u8]); 6] = [
        ("a.txt", b"alpha"),
        ("b.txt", b"bravo"),
        ("sub/", b""),
        ("sub/d.txt", b"delta"),
        ("sub/deep/", b""),
        ("sub/deep/e.txt", b"echo"),
    ];
    for format in FORMATS {
        let mut expected: Entries = want
            .iter()
            .map(|(name, bytes)| {
                // Zip is flat; a tar is under the folder's name.
                let top = if format == "zip" { "" } else { "proj/" };
                (format!("{top}{name}"), bytes.to_vec())
            })
            .collect();
        if format != "zip" {
            expected.insert("proj/".into(), Vec::new());
        }
        let selected = params("/proj/", format, &["b.txt", "sub", "a.txt"]);
        let whole = params("/proj/", format, &[]);
        let (_, folder_headers, _) = answer(get(&s, &whole), format).await;
        for (method, req) in both(&s, &selected) {
            let req = req.header("accept-encoding", "gzip, br");
            let (_, headers, entries) = answer(req, format).await;
            assert_eq!(entries, expected, "{method} {format}");
            // The name, the type, `no-store` and no `Content-Encoding`: the folder's headers.
            assert_eq!(headers, folder_headers, "{method} {format}");
            assert!(headers.contains(&(
                "content-disposition".into(),
                format!("attachment; filename=\"proj.{format}\"")
            )));
        }
    }
}

#[tokio::test]
async fn both_methods_read_the_parameters_alike() {
    let s = spawn(|_| {}).await;
    project(&s);

    // A name sent twice counts once.
    let twice = params("/proj/", "zip", &["a.txt", "c.txt", "a.txt"]);
    for (method, req) in both(&s, &twice) {
        assert_eq!(zip_names(req).await, ["a.txt", "c.txt"], "{method}");
    }

    // No name is the whole folder.
    let whole = zip_names(get(&s, "path=/proj/")).await;
    assert_eq!(whole.len(), 9, "{whole:?}");
    assert_eq!(zip_names(post(&s, "path=/proj/")).await, whole);

    // A `POST` ignores its query string: path, names and format come from the body.
    let req = s
        .client
        .post(s.at(&format!("{ROUTE}?path=/proj/sub/&name=d.txt&format=tar")))
        .header("content-type", FORM)
        .body("path=/proj/&name=b.txt");
    let res = send(req).await;
    assert_eq!(res.headers()["content-type"], "application/zip");
    let entries = read_zip(&res.bytes().await.unwrap());
    assert_eq!(entries.keys().collect::<Vec<_>>(), ["b.txt"]);
    let req = s
        .client
        .post(s.at(&format!("{ROUTE}?path=/proj/")))
        .header("content-type", FORM)
        .body("name=b.txt");
    assert_error(req, StatusCode::BAD_REQUEST, "bad_request", "no path").await;
}

#[tokio::test]
async fn a_name_is_never_a_path() {
    let s = spawn(|_| {}).await;
    s.write("secret.txt", b"above the folder");
    s.write("sibling/secret2.txt", b"beside the folder");
    s.write("d/sub/inner.txt", b"inner");
    s.write("d/v.txt", b"v");
    let outside = snapshot(s.root_path());

    let bad = [
        "..%2Fsecret.txt",
        "../secret.txt",
        "%2e%2e%2Fsecret.txt",
        "sub%2Finner.txt",
        "sub/inner.txt",
        "sub/",
        "%2Fetc%2Fpasswd",
        "/etc/passwd",
        ".",
        "..",
        "%2E",
        "%2e%2e",
        "",
        "%00",
        "v.txt%00",
        "%",
        "%4",
        "%zz",
        "v.txt%2",
        "%ff",
        "%c3%28",
    ];
    for name in bad {
        for params in [
            format!("path=/d/&name={name}"),
            // One bad name refuses the whole request.
            format!("path=/d/&name=v.txt&name={name}"),
        ] {
            for (method, req) in both(&s, &params) {
                let what = format!("{method} {params}");
                assert_error(req, StatusCode::BAD_REQUEST, "bad_request", &what).await;
            }
        }
    }
    for (method, req) in both(&s, "path=/d/&name") {
        assert_error(req, StatusCode::BAD_REQUEST, "bad_request", method).await;
    }

    // Names that are fine, but of nothing in this folder. A backslash is an ordinary character.
    let elsewhere = params(
        "/d/",
        "zip",
        &[
            "secret.txt",
            "secret2.txt",
            "sibling",
            "inner.txt",
            "d",
            "..\\secret.txt",
            "sub\\inner.txt",
            "...",
        ],
    );
    for (method, req) in both(&s, &elsewhere) {
        assert_eq!(zip_names(req).await, [""; 0], "{method}");
    }
    assert_eq!(snapshot(s.root_path()), outside);
}

#[cfg(unix)]
#[tokio::test]
async fn a_backslash_matches_a_name_that_holds_one() {
    let s = spawn(|_| {}).await;
    s.write("d/a\\b.txt", b"one file");
    s.write("d/v.txt", b"v");
    for (method, req) in both(&s, &params("/d/", "zip", &["a\\b.txt"])) {
        assert_eq!(zip_names(req).await, ["a_b.txt"], "{method}");
    }
}

#[tokio::test]
async fn names_filter_the_top_level_only() {
    let s = spawn(|_| {}).await;
    s.write("d/a/one.txt", b"1");
    s.write("d/a/sub/two.txt", b"2");
    s.write("d/x/a/three.txt", b"3");
    for (method, req) in both(&s, &params("/d/", "zip", &["a"])) {
        assert_eq!(
            zip_names(req).await,
            ["a/", "a/one.txt", "a/sub/", "a/sub/two.txt"],
            "{method}"
        );
    }
}

#[tokio::test]
async fn a_hidden_name_answers_like_a_missing_one() {
    let dotfiles_off = spawn(|c| {
        c.dotfiles = false;
        c.hide = vec!["*.key".parse().unwrap()];
    })
    .await;
    let defaults = spawn(|_| {}).await;
    let reserved: &[&str] = &[".serv-trash", ".serv-upload-abc123.part"];
    let cases: [(&TestServer, &[&str]); 2] = [
        (&dotfiles_off, &[".env", ".git", "a.key"]),
        (&defaults, reserved),
    ];
    for (s, hidden) in cases {
        for file in [
            "d/keep.txt",
            "d/.env",
            "d/.git/config",
            "d/a.key",
            "d/.serv-trash/old.txt",
            "d/.serv-upload-abc123.part",
        ] {
            s.write(file, b"x");
        }
        for format in FORMATS {
            let missing = params("/d/", format, &["no-such-file"]);
            let kept = params("/d/", format, &["keep.txt", "no-such-file"]);
            for name in hidden {
                for (method, req) in both(s, &params("/d/", format, &[name])) {
                    let want = if method == "GET" {
                        answer(get(s, &missing), format).await
                    } else {
                        answer(post(s, &missing), format).await
                    };
                    assert_eq!(answer(req, format).await, want, "{method} {format} {name}");
                }
                assert_eq!(
                    answer(get(s, &params("/d/", format, &["keep.txt", name])), format).await,
                    answer(get(s, &kept), format).await,
                    "{format} {name}"
                );
            }
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn unreadable_entries_are_left_out() {
    use std::os::unix::fs::PermissionsExt;

    let s = spawn(|_| {}).await;
    s.write("d/ok.txt", b"ok");
    s.write("d/locked.txt", b"no");
    s.write("d/locked/inside.txt", b"no");
    let mode = |rel: &str, mode: u32| {
        std::fs::set_permissions(s.path(rel), std::fs::Permissions::from_mode(mode)).expect("chmod")
    };
    mode("d/locked.txt", 0);
    mode("d/locked", 0);
    // Root reads everything, so there is nothing to see.
    let as_root = std::fs::File::open(s.path("d/locked.txt")).is_ok();
    if !as_root {
        for format in FORMATS {
            let top = if format == "zip" { "" } else { "d/" };
            let selected = params("/d/", format, &["ok.txt", "locked.txt", "locked"]);
            for (method, req) in both(&s, &selected) {
                let (_, _, entries) = answer(req, format).await;
                let files: Vec<_> = entries.keys().filter(|n| !n.ends_with('/')).collect();
                assert_eq!(files, [&format!("{top}ok.txt")], "{method} {format}");
                // As in a folder download, the folder is there with nothing in it.
                assert!(entries.contains_key(&format!("{top}locked/")));
            }
            assert_eq!(
                answer(get(&s, &params("/d/", format, &["locked.txt"])), format).await,
                answer(get(&s, &params("/d/", format, &["gone.txt"])), format).await,
                "{format}"
            );
        }
    }
    mode("d/locked.txt", 0o644);
    mode("d/locked", 0o755);
}

#[tokio::test]
async fn a_selection_of_nothing_is_an_empty_archive() {
    let s = spawn(|_| {}).await;
    s.write("d/v.txt", b"v");
    s.mkdir("empty/d");
    for format in FORMATS {
        // A tar of an empty folder holds the folder itself, and so does this one.
        let want: Vec<&str> = if format == "zip" { vec![] } else { vec!["d/"] };
        for (method, req) in both(&s, &params("/d/", format, &["nope", "nope2"])) {
            let (_, _, entries) = answer(req, format).await;
            assert_eq!(
                entries.keys().collect::<Vec<_>>(),
                want,
                "{method} {format}"
            );
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn named_links_follow_the_folder_download() {
    use std::os::unix::fs::symlink;

    for follow in [false, true] {
        let s = spawn(move |c| c.follow_external_symlinks = follow).await;
        let outside = tempfile::tempdir().expect("outside");
        std::fs::write(outside.path().join("x.txt"), b"outside").unwrap();
        s.write("other/inside.txt", b"inside the root");
        s.write("d/ok.txt", b"ok");
        symlink(outside.path().join("x.txt"), s.path("d/out_file")).unwrap();
        symlink(outside.path(), s.path("d/out_dir")).unwrap();
        symlink(s.path("other"), s.path("d/in_dir")).unwrap();
        symlink(s.path("gone"), s.path("d/broken")).unwrap();

        let names = ["ok.txt", "out_file", "out_dir", "in_dir", "broken"];
        let mut want = vec!["in_dir/", "in_dir/inside.txt", "ok.txt"];
        if follow {
            want.extend(["out_dir/", "out_dir/x.txt", "out_file"]);
        }
        for (method, req) in both(&s, &params("/d/", "zip", &names)) {
            assert_eq!(zip_names(req).await, want, "{method} follow={follow}");
        }
    }
}

#[tokio::test]
async fn read_rules_hold_for_a_selection() {
    let s = spawn(|c| {
        std::fs::create_dir(c.root.join("private")).expect("a rule folder");
        c.auth = vec!["alice:pw".into(), "bob:pw".into()];
        c.file_access = vec![
            FileRule::new("/", &[("anyone", "read")]),
            FileRule::new("/private", &[("bob", "all")]),
        ];
    })
    .await;
    s.write("a.txt", b"a");
    s.write("private/s.txt", b"s");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(s.path("private/s.txt"), s.path("to_file")).unwrap();
        std::os::unix::fs::symlink(s.path("private"), s.path("to_dir")).unwrap();
    }

    // No `read` on the folder: the folder download's own refusal, by every form of the request.
    for (user, status) in [
        (None, StatusCode::UNAUTHORIZED),
        (Some("alice"), StatusCode::FORBIDDEN),
    ] {
        for path in ["/private/", "/private/missing/"] {
            let sign = |req: RequestBuilder| match user {
                Some(user) => req.basic_auth(user, Some("pw")),
                None => req,
            };
            let refusal = |res: Response| async move {
                let status = res.status();
                (status, res.json::<Value>().await.expect("json"))
            };
            let whole = refusal(send(sign(get(&s, &params(path, "zip", &[])))).await).await;
            assert_eq!(whole.0, status, "{user:?} {path}");
            for (method, req) in both(&s, &params(path, "zip", &["s.txt"])) {
                let got = refusal(send(sign(req)).await).await;
                assert_eq!(got, whole, "{method} {user:?} {path}");
            }
        }
    }

    let names = ["a.txt", "private", "to_file", "to_dir"];
    for (method, req) in both(&s, &params("/", "zip", &names)) {
        assert_eq!(zip_names(req).await, ["a.txt"], "{method} anonymous");
    }
    for (method, req) in both(&s, &params("/", "zip", &names)) {
        let got = zip_names(req.basic_auth("bob", Some("pw"))).await;
        let mut want = vec!["a.txt", "private/", "private/s.txt"];
        if cfg!(unix) {
            want.extend(["to_dir/", "to_dir/s.txt", "to_file"]);
        }
        assert_eq!(got, want, "{method} bob");
    }
}

#[tokio::test]
async fn a_closed_gate_holds_the_post() {
    let s = spawn(|c| {
        c.username = Some("alice".into());
        c.password = Some("pw".into());
    })
    .await;
    project(&s);
    let body = "path=/proj/&name=a.txt";
    let what = "no credentials";
    assert_error(
        post(&s, body),
        StatusCode::UNAUTHORIZED,
        "unauthorized",
        what,
    )
    .await;
    let wrong = post(&s, body).basic_auth("alice", Some("nope"));
    assert_error(wrong, StatusCode::UNAUTHORIZED, "unauthorized", "wrong").await;
    let good = post(&s, body).basic_auth("alice", Some("pw"));
    assert_eq!(zip_names(good).await, ["a.txt"]);
}

#[tokio::test]
async fn a_name_from_the_proxy_header_is_held_to_the_host_rule() {
    let s = spawn(|c| {
        c.auth_header = Some("X-Forwarded-User".into());
        c.trusted_proxy = vec!["127.0.0.1".parse().unwrap()];
        c.auth = vec!["bob".into()];
        c.cors = Some(Vec::new());
    })
    .await;
    project(&s);
    let body = "path=/proj/&name=a.txt";
    let named = post(&s, body).header("X-Forwarded-User", "bob");
    let res = send(named).await;
    assert_eq!(res.status(), 200);
    assert!(!res.headers().contains_key("access-control-allow-origin"));
    let rebound = post(&s, body)
        .header("X-Forwarded-User", "bob")
        .header("host", "evil.example");
    assert_error(rebound, StatusCode::FORBIDDEN, "host_not_allowed", "host").await;
}

#[tokio::test]
async fn another_origin_cannot_post() {
    let s = spawn(|_| {}).await;
    project(&s);
    let body = "path=/proj/&name=a.txt";
    let port = s.url.rsplit(':').next().unwrap().to_owned();
    let origins = [
        "http://evil.example".to_owned(),
        format!("http://evil.example:{port}"),
        "http://127.0.0.1:1".to_owned(),
        "null".to_owned(),
    ];
    for origin in &origins {
        let req = post(&s, body).header("origin", origin);
        assert_error(req, StatusCode::FORBIDDEN, "forbidden", origin).await;
    }
    for site in ["cross-site", "same-site", "nonsense"] {
        let req = post(&s, body).header("sec-fetch-site", site);
        assert_error(req, StatusCode::FORBIDDEN, "forbidden", site).await;
        // A matching `Origin` doesn't make up for it.
        let req = post(&s, body)
            .header("origin", &s.url)
            .header("sec-fetch-site", site);
        assert_error(req, StatusCode::FORBIDDEN, "forbidden", site).await;
    }

    // The UI's form, the address bar and curl. None of them sends `X-Serv-Write`.
    let ui = post(&s, body)
        .header("origin", &s.url)
        .header("sec-fetch-site", "same-origin")
        .header("sec-fetch-mode", "navigate");
    assert_eq!(zip_names(ui).await, ["a.txt"]);
    let typed = post(&s, body).header("sec-fetch-site", "none");
    assert_eq!(zip_names(typed).await, ["a.txt"]);
    assert_eq!(zip_names(post(&s, body)).await, ["a.txt"]);

    // The `GET` is as it was.
    let req = get(&s, body)
        .header("origin", "http://evil.example")
        .header("sec-fetch-site", "cross-site");
    assert_eq!(zip_names(req).await, ["a.txt"]);
}

#[tokio::test]
async fn cors_never_marks_a_post_readable() {
    let s = spawn(|c| c.cors = Some(vec!["X-Extra".into()])).await;
    project(&s);
    let body = "path=/proj/&name=a.txt";
    let evil = "http://evil.example";
    let bare = |res: &Response, what: &str| {
        assert!(
            !res.headers()
                .keys()
                .any(|k| k.as_str().starts_with("access-control-")),
            "{what}: {:?}",
            res.headers()
        );
    };

    let res = send(post(&s, body)).await;
    assert_eq!(res.status(), 200);
    bare(&res, "a POST");
    for (req, status) in [
        (post(&s, body).header("origin", evil), 403),
        (post(&s, "path=/proj/&name=.."), 400),
        (s.client.post(s.at(ROUTE)).body(body), 415),
    ] {
        let res = send(req).await;
        assert_eq!(res.status(), status);
        bare(&res, "a refused POST");
    }

    let preflight = |method: &str| {
        s.client
            .request(Method::OPTIONS, s.at(ROUTE))
            .header("origin", evil)
            .header("access-control-request-method", method)
            .header("access-control-request-headers", "x-extra")
    };
    let res = send(preflight("POST")).await;
    assert_eq!(res.status(), StatusCode::METHOD_NOT_ALLOWED);
    bare(&res, "a preflight for POST");

    let res = send(preflight("GET")).await;
    assert!(res.status().is_success());
    assert_eq!(res.headers()["access-control-allow-origin"], "*");
    let res = send(get(&s, body).header("origin", evil)).await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()["access-control-allow-origin"], "*");
}

#[tokio::test]
async fn a_post_changes_nothing_on_disk() {
    let s = spawn(|c| c.write = true).await;
    project(&s);
    let before = snapshot(s.root_path());
    for body in [
        "path=/proj/",
        "path=/proj/&name=a.txt&name=sub&format=tar.gz",
        "path=/proj/&name=..",
        "path=/proj/&name=new.txt",
        "path=/nope/",
        "path=/proj/a.txt",
    ] {
        let res = send(post(&s, body)).await;
        res.bytes().await.expect("body");
    }
    assert_eq!(snapshot(s.root_path()), before);
}

#[tokio::test]
async fn only_a_form_body_is_read() {
    let s = spawn(|_| {}).await;
    project(&s);
    let body = "path=/proj/&name=a.txt";
    for kind in [
        "text/plain",
        "multipart/form-data; boundary=x",
        "application/json",
        "application/x-www-form-urlencoded-not",
    ] {
        let req = s.client.post(s.at(ROUTE)).header("content-type", kind);
        let status = StatusCode::UNSUPPORTED_MEDIA_TYPE;
        assert_error(req.body(body), status, "unsupported", kind).await;
    }
    let req = s.client.post(s.at(ROUTE)).body(body);
    let status = StatusCode::UNSUPPORTED_MEDIA_TYPE;
    assert_error(req, status, "unsupported", "no type").await;

    for kind in [
        "application/x-www-form-urlencoded; charset=UTF-8",
        "Application/X-WWW-Form-URLEncoded",
    ] {
        let req = s.client.post(s.at(ROUTE)).header("content-type", kind);
        assert_eq!(zip_names(req.body(body)).await, ["a.txt"], "{kind}");
    }

    let res = send(post(&s, "path=/proj/&format=tar.gz&name=a.txt")).await;
    assert_eq!(res.headers()["content-type"], "application/gzip");
    for format in ["", "rar", "ZIP", "%ff"] {
        let req = post(&s, &format!("path=/proj/&format={format}"));
        assert_error(req, StatusCode::BAD_REQUEST, "bad_request", format).await;
    }
    let req = form(&s, b"path=/proj/&name=\xff".to_vec());
    assert_error(req, StatusCode::BAD_REQUEST, "bad_request", "not UTF-8").await;
    let req = post(&s, "");
    assert_error(req, StatusCode::BAD_REQUEST, "bad_request", "empty").await;
}

#[tokio::test]
async fn a_form_over_the_cap_is_refused() {
    const CAP: usize = 4 * 1024 * 1024;
    let s = spawn(|_| {}).await;
    project(&s);
    let padded = |len: usize| {
        let mut body = b"path=/proj/&name=a.txt&pad=".to_vec();
        body.resize(len, b'x');
        body
    };
    assert_eq!(zip_names(form(&s, padded(CAP))).await, ["a.txt"]);

    let too_large = StatusCode::PAYLOAD_TOO_LARGE;
    let sent = form(&s, padded(CAP + 1)).send().await;
    assert_refused(sent, too_large, "a declared length");
    // With no `Content-Length` the body is counted as it arrives.
    let chunks = [padded(CAP), vec![b'x']].map(Ok::<_, std::io::Error>);
    let body = reqwest::Body::wrap_stream(futures_util::stream::iter(chunks));
    assert_refused(form(&s, body).send().await, too_large, "chunked");
}

#[tokio::test]
async fn a_stalled_form_times_out() {
    let s = spawn(|c| c.conn_limits.body_idle_timeout = Duration::from_millis(300)).await;
    let sent = futures_util::stream::once(async { Ok::<_, std::io::Error>("path=/") })
        .chain(futures_util::stream::pending());
    let req = form(&s, reqwest::Body::wrap_stream(sent)).timeout(Duration::from_secs(5));
    assert_error(req, StatusCode::REQUEST_TIMEOUT, "timeout", "stalled").await;
}

#[tokio::test]
async fn more_names_than_a_folder_may_hold_is_refused() {
    let s = spawn(|c| c.conn_limits.max_dir_children = 3).await;
    s.write("d/a", b"a");
    s.write("d/b", b"b");
    for (method, req) in both(&s, "path=/d/&name=a&name=b&name=c&name=e") {
        assert_error(req, StatusCode::BAD_REQUEST, "bad_request", method).await;
    }
    // At the bound, and repeats of one name, are fine.
    let repeats = "path=/d/&name=a&name=a&name=a&name=a&name=a&name=b&name=c";
    for (method, req) in both(&s, repeats) {
        assert_eq!(zip_names(req).await, ["a", "b"], "{method}");
    }

    // The folder is still counted in full, whatever is picked from it.
    s.write("full/a", b"a");
    s.write("full/b", b"b");
    s.write("full/c", b"c");
    s.write("full/e", b"e");
    for (method, req) in both(&s, "path=/full/&name=a") {
        let status = StatusCode::INSUFFICIENT_STORAGE;
        assert_error(req, status, "too_many_entries", method).await;
    }
}

#[tokio::test]
async fn names_are_decoded_exactly_once() {
    let s = spawn(|_| {}).await;
    let files = [
        "a b.txt",
        "a+b.txt",
        "100%25.txt",
        "100%.txt",
        "café ☕.txt",
    ];
    for name in files {
        s.write(&format!("my dir+x/{name}"), name.as_bytes());
    }
    for name in files {
        for (method, req) in both(&s, &params("/my dir+x/", "zip", &[name])) {
            assert_eq!(zip_names(req).await, [name], "{method}");
        }
        let twice = enc(&enc(name));
        let body = format!("path={}&name={twice}", enc("/my dir+x/"));
        for (method, req) in both(&s, &body) {
            assert_eq!(zip_names(req).await, [""; 0], "{method} {twice}");
        }
    }
    // As a browser form writes it: a space is `+`, and a `+` is `%2B`.
    let body = "path=%2Fmy+dir%2Bx%2F&name=a+b.txt";
    for (method, req) in both(&s, body) {
        assert_eq!(zip_names(req).await, ["a b.txt"], "{method}");
    }
    let body = "path=%2Fmy+dir%2Bx%2F&name=a%2Bb.txt";
    for (method, req) in both(&s, body) {
        assert_eq!(zip_names(req).await, ["a+b.txt"], "{method}");
    }
}

#[tokio::test]
async fn the_rest_of_the_route_is_unchanged() {
    let s = spawn(|_| {}).await;
    project(&s);
    for (method, req) in both(&s, "path=/proj/a.txt&name=a.txt") {
        assert_error(req, StatusCode::BAD_REQUEST, "bad_request", method).await;
    }
    for (method, req) in both(&s, "path=/nope/&name=a.txt") {
        assert_error(req, StatusCode::NOT_FOUND, "not_found", method).await;
    }

    for query in ["path=/proj/", "path=/proj/&name=a.txt"] {
        let res = send(s.client.head(s.at(&format!("{ROUTE}?{query}")))).await;
        assert_eq!(res.status(), 200);
        assert_eq!(res.headers()["content-type"], "application/zip");
        assert!(res.bytes().await.unwrap().is_empty());
    }
    for method in [Method::PUT, Method::DELETE, Method::PATCH] {
        let req = s.client.request(method.clone(), s.at(ROUTE));
        let status = StatusCode::METHOD_NOT_ALLOWED;
        assert_error(req, status, "bad_request", method.as_str()).await;
    }
}

#[tokio::test]
async fn listings_off_hides_the_post_before_anything_is_read() {
    let s = spawn(|c| c.show_dir = false).await;
    project(&s);
    let requests = [
        post(&s, "path=/proj/&name=a.txt"),
        post(&s, "path=/proj/&name=..").header("origin", "http://evil.example"),
        s.client.post(s.at(ROUTE)).body("x"),
    ];
    for req in requests {
        assert_error(req, StatusCode::NOT_FOUND, "not_found", "-d false").await;
    }
}

#[tokio::test]
async fn a_post_takes_one_of_the_stream_slots() {
    let s = spawn(|_| {}).await;
    s.mkdir("proj");
    // Stored as it is in a zip, and larger than the stream and socket buffers.
    std::fs::File::create(s.path("proj/large.png"))
        .unwrap()
        .set_len(32 * 1024 * 1024)
        .unwrap();
    let body = "path=/proj/&name=large.png";
    let mut held = Vec::new();
    for _ in 0..16 {
        let res = send(post(&s, body)).await;
        assert_eq!(res.status(), 200);
        held.push(res);
    }
    let res = send(post(&s, body)).await;
    assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(res.headers()["retry-after"], "1");
    assert_eq!(res.json::<Value>().await.unwrap()["error"], "busy");
}
