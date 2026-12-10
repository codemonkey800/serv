//! Serving one file: `PATH` may be a regular file, and the flags that need a folder refuse it.

mod common;

use std::path::PathBuf;

use common::TestServer;
use reqwest::StatusCode;
use serv::config::Config;
use serv::prefix::PathPrefix;
use sha2::{Digest, Sha256};
use tempfile::TempDir;

/// A flag's name and what sets it on a `Config`.
type Case = (&'static str, fn(&mut Config));

/// A temp folder holding `report.pdf`, plus the path to that file.
fn file_root() -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("report.pdf");
    std::fs::write(&file, b"%PDF-1.4 fake").unwrap();
    (dir, file)
}

fn err_of(c: &Config) -> String {
    format!("{:#}", c.validate().expect_err("should be refused"))
}

#[test]
fn a_file_validates() {
    let (_d, file) = file_root();
    Config::for_root(&file).validate().unwrap();
}

#[test]
fn flags_about_folders_are_accepted_on_a_file() {
    let (_d, file) = file_root();
    let cases: [Case; 8] = [
        ("-i", |c| c.index = true),
        ("-d false", |c| c.show_dir = false),
        ("--no-dotfiles", |c| c.dotfiles = false),
        ("-g", |c| c.gzip = true),
        ("-b", |c| c.brotli = true),
        ("-e", |c| c.ext = "html".into()),
        ("--live-reload", |c| c.live_reload = true),
        ("-P", |c| c.proxy = Some("http://127.0.0.1:1".into())),
    ];
    for (flag, set) in cases {
        let mut c = Config::for_root(&file);
        set(&mut c);
        c.validate()
            .unwrap_or_else(|e| panic!("{flag} should validate on a file: {e:#}"));
    }
}

#[test]
fn flags_that_need_a_folder_are_refused_on_a_file() {
    let (_d, file) = file_root();
    let cases: [Case; 7] = [
        ("--write", |c| c.write = true),
        ("--allow-upload", |c| c.allow_upload = true),
        ("--allow-mkdir", |c| c.allow_mkdir = true),
        ("--allow-rename", |c| c.allow_rename = true),
        ("--allow-delete", |c| c.allow_delete = true),
        ("--webdav", |c| c.webdav = true),
        ("--spa", |c| c.spa = Some("index.html".into())),
    ];
    for (flag, set) in cases {
        let mut c = Config::for_root(&file);
        set(&mut c);
        let msg = err_of(&c);
        assert!(msg.contains(flag), "{flag}: {msg}");
        assert!(msg.contains(&file.display().to_string()), "{flag}: {msg}");
        assert!(msg.contains("file"), "{flag}: {msg}");
    }
}

#[test]
fn write_flags_are_all_named_together() {
    let (_d, file) = file_root();
    let mut c = Config::for_root(&file);
    c.allow_upload = true;
    c.allow_delete = true;
    let msg = err_of(&c);
    assert!(msg.contains("--allow-upload --allow-delete"), "{msg}");
}

#[test]
fn write_is_refused_before_webdav_and_webdav_before_spa() {
    let (_d, file) = file_root();
    let mut c = Config::for_root(&file);
    c.write = true;
    c.webdav = true;
    c.spa = Some("index.html".into());
    assert!(err_of(&c).contains("--write"));
    c.write = false;
    assert!(err_of(&c).contains("--webdav"));
    c.webdav = false;
    assert!(err_of(&c).contains("--spa"));
}

#[test]
fn a_flag_from_the_config_file_is_named_by_its_key() {
    let (_d, file) = file_root();
    let mut c = Config::for_root(&file);
    c.spa = Some("index.html".into());
    c.file_keys = vec!["spa"];
    c.config_file = Some(PathBuf::from("/etc/serv.toml"));
    let msg = err_of(&c);
    assert!(msg.contains("`spa` in serv.toml"), "{msg}");
}

#[test]
fn a_folder_still_accepts_every_flag() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = Config::for_root(dir.path());
    c.write = true;
    c.webdav = true;
    c.spa = Some("index.html".into());
    c.validate().unwrap();
}

#[test]
fn a_missing_path_does_not_exist() {
    let dir = tempfile::tempdir().unwrap();
    let c = Config::for_root(dir.path().join("nope.pdf"));
    assert!(err_of(&c).contains("does not exist"));
}

#[cfg(unix)]
#[test]
fn a_fifo_or_socket_is_neither_folder_nor_file() {
    let dir = tempfile::tempdir().unwrap();

    let fifo = dir.path().join("pipe");
    let made = std::process::Command::new("mkfifo").arg(&fifo).status();
    if matches!(made, Ok(s) if s.success()) {
        let msg = err_of(&Config::for_root(&fifo));
        assert!(msg.contains("not a folder or a regular file"), "{msg}");
    }

    let sock = dir.path().join("sock");
    let _listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
    let msg = err_of(&Config::for_root(&sock));
    assert!(msg.contains("not a folder or a regular file"), "{msg}");
}

// ---------------------------------------------------------------------------------------
// Serving the file at `/` and at its name
// ---------------------------------------------------------------------------------------

const BODY: &[u8] = b"the one file, 0123456789";
const DECOYS: [(&str, &[u8]); 7] = [
    ("secret.txt", b"decoy-secret-bytes"),
    ("sub/inner.txt", b"decoy-inner-bytes"),
    (".env", b"decoy-env-bytes"),
    ("404.html", b"decoy-404-page"),
    ("index.html", b"decoy-index-page"),
    ("{name}.gz", b"decoy-gz-bytes"),
    ("{name}.br", b"decoy-br-bytes"),
];

/// A server whose PATH is the file `name` (holding `BODY`) in a folder full of decoys.
async fn single(name: &str, f: impl FnOnce(&mut Config)) -> TestServer {
    let name = name.to_owned();
    common::spawn(move |c| {
        std::fs::write(c.root.join(&name), BODY).unwrap();
        for (rel, bytes) in DECOYS {
            let path = c.root.join(rel.replace("{name}", &name));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
        c.root = c.root.join(&name);
        f(c);
    })
    .await
}

fn header(res: &reqwest::Response, name: &str) -> Option<String> {
    res.headers()
        .get(name)
        .map(|v| v.to_str().unwrap().to_owned())
}

async fn body_of(res: reqwest::Response) -> Vec<u8> {
    res.bytes().await.unwrap().to_vec()
}

fn no_decoy(body: &[u8]) {
    let text = String::from_utf8_lossy(body);
    assert!(!text.contains("decoy-"), "a decoy leaked: {text}");
}

#[tokio::test]
async fn slash_and_name_serve_the_same_file() {
    let s = single("report.pdf", |_| {}).await;
    let a = s.get("/").await;
    let b = s.get("/report.pdf").await;
    assert_eq!(a.status(), StatusCode::OK);
    assert_eq!(b.status(), StatusCode::OK);
    for h in ["etag", "content-type", "content-length", "last-modified"] {
        assert_eq!(header(&a, h), header(&b, h), "{h}");
        assert!(header(&a, h).is_some(), "{h}");
    }
    assert_eq!(
        header(&a, "content-type").as_deref(),
        Some("application/pdf")
    );
    assert_eq!(body_of(a).await, BODY);
    assert_eq!(body_of(b).await, BODY);
}

#[tokio::test]
async fn head_range_and_conditional_requests_work() {
    let s = single("report.pdf", |_| {}).await;
    for path in ["/", "/report.pdf"] {
        let head = s.client.head(s.at(path)).send().await.unwrap();
        assert_eq!(head.status(), StatusCode::OK, "{path}");
        assert_eq!(
            header(&head, "content-length"),
            Some(BODY.len().to_string())
        );

        let res = s
            .client
            .get(s.at(path))
            .header("range", "bytes=4-6")
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::PARTIAL_CONTENT, "{path}");
        assert_eq!(body_of(res).await, &BODY[4..=6]);

        let etag = header(&s.get(path).await, "etag").unwrap();
        let res = s
            .client
            .get(s.at(path))
            .header("if-none-match", etag)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NOT_MODIFIED, "{path}");
    }
}

#[tokio::test]
async fn download_and_hash_work_on_both_urls() {
    let s = single("report.pdf", |_| {}).await;
    let sha = Sha256::digest(BODY)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    for path in ["/", "/report.pdf"] {
        let res = s.get(&format!("{path}?download")).await;
        assert_eq!(res.status(), StatusCode::OK, "{path}");
        let cd = header(&res, "content-disposition").unwrap();
        assert!(
            cd.starts_with("attachment; filename=\"report.pdf\""),
            "{cd}"
        );
        assert_eq!(body_of(res).await, BODY);

        let res = s.get(&format!("{path}?hash")).await;
        assert_eq!(res.status(), StatusCode::OK, "{path}");
        assert_eq!(res.text().await.unwrap(), sha, "{path}");
    }
}

#[tokio::test]
async fn only_the_nameless_url_sends_a_content_disposition() {
    let s = single("report.pdf", |_| {}).await;
    let at_root = s.get("/").await;
    assert_eq!(
        header(&at_root, "content-disposition").as_deref(),
        Some("inline; filename=\"report.pdf\"; filename*=UTF-8''report.pdf")
    );
    let at_name = s.get("/report.pdf").await;
    assert_eq!(header(&at_name, "content-disposition"), None);
    // The name spelled with an escape is still the named URL.
    let escaped = s.get("/%72eport.pdf").await;
    assert_eq!(escaped.status(), StatusCode::OK);
    assert_eq!(header(&escaped, "content-disposition"), None);
}

#[tokio::test]
async fn awkward_names_work_percent_encoded() {
    for (name, enc) in [
        ("my report.txt", "my%20report.txt"),
        ("a#b.txt", "a%23b.txt"),
        ("100%.txt", "100%25.txt"),
        ("café é.txt", "caf%C3%A9%20%C3%A9.txt"),
    ] {
        let s = single(name, |_| {}).await;
        let res = s.get(&format!("/{enc}")).await;
        assert_eq!(res.status(), StatusCode::OK, "{name}");
        assert_eq!(body_of(res).await, BODY, "{name}");
        let res = s.get("/").await;
        assert_eq!(res.status(), StatusCode::OK, "{name}");
        let cd = header(&res, "content-disposition").unwrap();
        assert!(cd.starts_with("inline; filename=\""), "{cd}");
        assert!(cd.contains("filename*=UTF-8''"), "{cd}");
    }
}

#[tokio::test]
async fn listing_flags_never_list_the_folder() {
    let s = single("report.txt", |_| {}).await;
    for q in ["raw", "simple", "browse", "hidden=1", "raw&hidden=1"] {
        let res = s.get(&format!("/?{q}")).await;
        assert_eq!(res.status(), StatusCode::OK, "{q}");
        assert_eq!(body_of(res).await, BODY, "{q}");
    }
    let res = s
        .client
        .get(s.at("/"))
        .header("accept", "application/json")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(body_of(res).await, BODY);
}

#[tokio::test]
async fn view_serves_the_shell_at_the_name_and_redirects_from_slash() {
    let s = single("report.pdf", |_| {}).await;
    let html = |path: &str| s.client.get(s.at(path)).header("accept", "text/html");

    let res = html("/report.pdf?view").send().await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert!(
        header(&res, "content-type")
            .unwrap()
            .starts_with("text/html")
    );
    let text = res.text().await.unwrap();
    assert!(
        text.contains("<div id=\"root\">") || text.contains("<html"),
        "{text}"
    );
    assert!(!text.contains(std::str::from_utf8(BODY).unwrap()));

    let res = html("/?view").send().await.unwrap();
    assert_eq!(res.status(), StatusCode::FOUND);
    assert_eq!(
        header(&res, "location").as_deref(),
        Some("/report.pdf?view")
    );

    let res = html("/?view&entry=a.txt").send().await.unwrap();
    assert_eq!(res.status(), StatusCode::FOUND);
    assert_eq!(
        header(&res, "location").as_deref(),
        Some("/report.pdf?view&entry=a.txt")
    );

    // Without `Accept: text/html` it is the raw file at both URLs.
    for path in ["/?view", "/report.pdf?view"] {
        let res = s.get(path).await;
        assert_eq!(res.status(), StatusCode::OK, "{path}");
        assert_eq!(body_of(res).await, BODY, "{path}");
    }
}

#[tokio::test]
async fn the_redirect_encodes_the_name() {
    let s = single("my report#1.txt", |_| {}).await;
    let res = s
        .client
        .get(s.at("/?view"))
        .header("accept", "text/html")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::FOUND);
    assert_eq!(
        header(&res, "location").as_deref(),
        Some("/my%20report%231.txt?view")
    );
}

#[tokio::test]
async fn nothing_else_in_the_folder_is_reachable() {
    for follow in [false, true] {
        let s = single("report.pdf", |c| {
            c.follow_external_symlinks = follow;
            c.gzip = true;
            c.brotli = true;
        })
        .await;
        let mut paths: Vec<String> = DECOYS
            .iter()
            .map(|(rel, _)| format!("/{}", rel.replace("{name}", "report.pdf")))
            .collect();
        paths.extend(
            [
                "/sub/",
                "/sub",
                "/report.pdf/",
                "/report.pdf/x",
                "/REPORT.PDF",
                "/nope",
                "//secret.txt",
            ]
            .map(String::from),
        );
        for p in paths {
            for q in ["", "?hash", "?view", "?download", "?raw", "?simple"] {
                let res = s.get(&format!("{p}{q}")).await;
                assert_eq!(
                    res.status(),
                    StatusCode::NOT_FOUND,
                    "{p}{q} (follow={follow})"
                );
                no_decoy(&body_of(res).await);
            }
        }
    }
}

#[tokio::test]
async fn the_404_page_is_the_built_in_one_not_the_folders() {
    let s = single("report.pdf", |_| {}).await;
    let res = s
        .client
        .get(s.at("/secret.txt"))
        .header("accept", "text/html")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    let body = body_of(res).await;
    no_decoy(&body);
    assert!(!String::from_utf8_lossy(&body).contains("decoy-404-page"));
}

#[tokio::test]
async fn precompressed_siblings_are_not_used() {
    for follow in [false, true] {
        let s = single("report.pdf", |c| {
            c.gzip = true;
            c.brotli = true;
            c.follow_external_symlinks = follow;
        })
        .await;
        for path in ["/", "/report.pdf"] {
            let res = s
                .client
                .get(s.at(path))
                .header("accept-encoding", "gzip, br")
                .send()
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::OK, "{path}");
            assert_eq!(header(&res, "content-encoding"), None, "{path}");
            assert_eq!(body_of(res).await, BODY, "{path}");
        }
    }
}

#[tokio::test]
async fn writing_methods_are_405() {
    let s = single("report.pdf", |_| {}).await;
    for method in [
        reqwest::Method::POST,
        reqwest::Method::PUT,
        reqwest::Method::DELETE,
    ] {
        let res = s
            .client
            .request(method.clone(), s.at("/"))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::METHOD_NOT_ALLOWED, "{method}");
        assert_eq!(header(&res, "allow").as_deref(), Some("GET, HEAD"));
    }
}

#[tokio::test]
async fn the_default_extension_still_works() {
    let s = single("page.html", |c| c.ext = "html".into()).await;
    for path in ["/page", "/page.html", "/"] {
        let res = s.get(path).await;
        assert_eq!(res.status(), StatusCode::OK, "{path}");
        assert_eq!(body_of(res).await, BODY, "{path}");
    }
    assert_eq!(s.get("/secret").await.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn it_works_under_a_path_prefix() {
    let s = single("report.pdf", |c| {
        c.path_prefix = PathPrefix::parse("/files").unwrap();
    })
    .await;
    for path in ["/files/", "/files/report.pdf"] {
        let res = s.get(path).await;
        assert_eq!(res.status(), StatusCode::OK, "{path}");
        assert_eq!(body_of(res).await, BODY, "{path}");
    }
    let res = s.get("/files").await;
    assert_eq!(res.status(), StatusCode::MOVED_PERMANENTLY);
    assert_eq!(header(&res, "location").as_deref(), Some("/files/"));

    let res = s
        .client
        .get(s.at("/files/?view"))
        .header("accept", "text/html")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::FOUND);
    assert_eq!(
        header(&res, "location").as_deref(),
        Some("/files/report.pdf?view")
    );

    for path in ["/", "/report.pdf", "/files/secret.txt"] {
        assert_eq!(s.get(path).await.status(), StatusCode::NOT_FOUND, "{path}");
    }
}

#[tokio::test]
async fn basic_auth_still_guards_the_file() {
    let s = single("report.pdf", |c| {
        c.username = Some("me".into());
        c.password = Some("pw".into());
    })
    .await;
    for path in ["/", "/report.pdf"] {
        let res = s.get(path).await;
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{path}");
        assert!(res.headers().contains_key("www-authenticate"));
        let res = s
            .client
            .get(s.at(path))
            .basic_auth("me", Some("pw"))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK, "{path}");
    }
}
