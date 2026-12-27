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
    let cases: [Case; 8] = [
        ("--write", |c| c.write = true),
        ("--allow-upload", |c| c.allow_upload = true),
        ("--allow-mkdir", |c| c.allow_mkdir = true),
        ("--allow-rename", |c| c.allow_rename = true),
        ("--allow-delete", |c| c.allow_delete = true),
        ("--allow-edit", |c| c.allow_edit = true),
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
fn a_file_hidden_by_no_dotfiles_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(".env");
    std::fs::write(&file, "x").unwrap();
    let mut c = Config::for_root(&file);
    Config::for_root(&file).validate().unwrap();
    c.dotfiles = false;
    let msg = err_of(&c);
    assert!(msg.contains("--no-dotfiles"), "{msg}");
    assert!(msg.contains(".env"), "{msg}");
}

#[test]
fn a_file_hidden_by_hide_is_refused() {
    let (_d, file) = file_root();
    let mut c = Config::for_root(&file);
    c.hide = vec!["*.PDF".parse().unwrap()];
    let msg = err_of(&c);
    assert!(msg.contains("--hide"), "{msg}");
    assert!(msg.contains("report.pdf"), "{msg}");
    // A pattern that doesn't match the file is fine: there is nothing else to hide.
    c.hide = vec!["*.key".parse().unwrap()];
    c.validate().unwrap();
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
fn write_flags_with_a_folder_are_refused_on_a_file() {
    use serv::access::Op;
    let (_d, file) = file_root();
    for (op, flag) in [
        (Op::Upload, "--allow-upload=inbox"),
        (Op::Mkdir, "--allow-mkdir=inbox"),
        (Op::Rename, "--allow-rename=inbox"),
        (Op::Delete, "--allow-delete=inbox"),
        (Op::Edit, "--allow-edit=inbox"),
    ] {
        let mut c = Config::for_root(&file);
        c.allow_dirs = vec![(op, "inbox".into())];
        let msg = err_of(&c);
        assert!(msg.contains(flag), "{flag}: {msg}");
        assert!(
            msg.contains("there is no folder to write to"),
            "{flag}: {msg}"
        );
    }
    let mut c = Config::for_root(&file);
    c.allow_upload = true;
    c.allow_dirs = vec![(Op::Delete, ".".into())];
    let msg = err_of(&c);
    assert!(msg.contains("--allow-upload --allow-delete=."), "{msg}");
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
async fn the_download_form_is_not_found() {
    let s = single("report.pdf", |_| {}).await;
    for body in [
        "path=/",
        "path=/&name=report.pdf",
        "path=/decoy-sub/&format=tar",
        "path=/&name=..",
    ] {
        for kind in ["application/x-www-form-urlencoded", "text/plain"] {
            let res = s
                .client
                .post(s.at("/__serv/download"))
                .header("content-type", kind)
                .body(body)
                .send()
                .await
                .expect("POST");
            assert_eq!(res.status(), StatusCode::NOT_FOUND, "{kind} {body}");
            no_decoy(&body_of(res).await);
        }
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

// ---------------------------------------------------------------------------------------
// Every internal route stays inside the one file
// ---------------------------------------------------------------------------------------

/// One kind of served file, the decoys beside it, and what its own routes must answer.
struct Scene {
    /// Name of the served file, which is `files[0]`.
    target: &'static str,
    /// Every file in the folder as `(relative path, bytes)`; the target comes first.
    files: Vec<(&'static str, Vec<u8>)>,
    /// Routes (with `{n}` standing for the served name) that answer 200 for the file.
    own: Vec<&'static str>,
}

fn png() -> Vec<u8> {
    let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(64, 48, |x, y| {
        image::Rgb([x as u8, y as u8, 128])
    }));
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

fn zip_of(marker: &str) -> Vec<u8> {
    use std::io::Write;
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default();
    w.start_file("x.txt", opts).unwrap();
    w.write_all(marker.as_bytes()).unwrap();
    w.finish().unwrap().into_inner()
}

const SRT: &[u8] = b"1\n00:00:01,000 --> 00:00:02,000\nhello\n";

/// Folders and files that are never the served one, in every scene.
fn common_decoys() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("decoy-secret.txt", b"decoy-secret-bytes".to_vec()),
        ("decoy-sub/inner.txt", b"decoy-inner-bytes".to_vec()),
        (".decoy-hidden", b"decoy-hidden-bytes".to_vec()),
        ("decoy-pic.png", png()),
        ("decoy-other.zip", zip_of("decoy-zip-bytes")),
        ("decoy-other.srt", SRT.to_vec()),
        (
            "decoy-other.vtt",
            b"WEBVTT\n\n00:01.000 --> 00:02.000\ndecoy\n".to_vec(),
        ),
    ]
}

fn scenes() -> Vec<Scene> {
    let mut scenes = Vec::new();
    let mut add = |target: &'static str,
                   bytes: Vec<u8>,
                   extra: &[(&'static str, Vec<u8>)],
                   own: &[&'static str]| {
        let mut files = vec![(target, bytes)];
        files.extend(extra.iter().cloned());
        files.extend(common_decoys());
        scenes.push(Scene {
            target,
            files,
            own: own.to_vec(),
        });
    };
    add(
        "note.txt",
        b"the one file".to_vec(),
        &[],
        &[
            "/{n}",
            "/",
            "/{n}?hash",
            "/__serv/api/meta?path=/{n}",
            "/__serv/api/meta?path=",
            "/__serv/api/meta?path=/",
            "/__serv/api/subtitles?path=/{n}",
            "/__serv/api/subtitles?path=",
        ],
    );
    add(
        "photo.png",
        png(),
        &[],
        &[
            "/__serv/thumb?size=256&path=/{n}",
            "/__serv/thumb?size=256&path=",
            "/__serv/thumb?size=256&path=/",
            "/__serv/api/meta?path=/{n}",
            "/{n}?hash",
        ],
    );
    add(
        "movie.mp4",
        b"not really a video".to_vec(),
        // Sidecars that `subtitles` would list for a video in a folder.
        &[
            ("movie.srt", SRT.to_vec()),
            (
                "movie.en.vtt",
                b"WEBVTT\n\n00:01.000 --> 00:02.000\ndecoy-sidecar\n".to_vec(),
            ),
        ],
        &[
            "/{n}",
            "/__serv/api/subtitles?path=/{n}",
            "/__serv/api/subtitles?path=",
        ],
    );
    add(
        "movie.srt",
        SRT.to_vec(),
        &[(
            "movie.en.vtt",
            b"WEBVTT\n\n00:01.000 --> 00:02.000\ndecoy-sidecar\n".to_vec(),
        )],
        &[
            "/__serv/vtt?path=/{n}",
            "/__serv/vtt?path=",
            "/__serv/vtt?path=/",
        ],
    );
    add(
        "archive.zip",
        zip_of("the-one-entry"),
        &[],
        &[
            "/__serv/api/zip/list?path=/{n}",
            "/__serv/api/zip/list?path=",
            "/__serv/zip/entry?entry=x.txt&path=/{n}",
            "/__serv/zip/entry?entry=x.txt&path=",
            "/{n}?hash",
        ],
    );
    scenes
}

/// Routes that must answer 404 for the single-file server, however they are asked.
fn blocked(target: &str, decoys: &[&str]) -> Vec<String> {
    let mut urls: Vec<String> = [
        "/__serv/api/list",
        "/__serv/api/list?path=/",
        "/__serv/api/list?path=/decoy-sub/",
        "/__serv/api/list?path=/decoy-sub",
        "/__serv/api/list?path=/&hidden=1",
        "/__serv/api/list?path=/{n}",
        "/__serv/api/search?q=decoy",
        "/__serv/api/search?q=secret&hidden=1",
        "/__serv/api/search?q={n}",
        "/__serv/api/search?q=",
        "/__serv/api/size",
        "/__serv/api/size?path=/",
        "/__serv/api/size?path=/decoy-sub/",
        "/__serv/download",
        "/__serv/download?format=zip",
        "/__serv/download?format=tar",
        "/__serv/download?format=tar.gz",
        "/__serv/download?path=/decoy-sub/&format=zip",
        "/__serv/download?path=/{n}&format=zip",
        // Traversal through a query value is a bad request or a miss, never the folder.
        "/__serv/api/meta?path=/../decoy-secret.txt",
        "/__serv/api/meta?path=/{n}/../decoy-secret.txt",
        "/__serv/api/meta?path=%2e%2e/decoy-secret.txt",
        "/__serv/api/meta?path=%2F%2e%2e%2Fdecoy-secret.txt",
        "/__serv/api/subtitles?path=/{n}/../decoy-secret.txt",
        "/__serv/thumb?size=64&path=/../decoy-pic.png",
        "/__serv/thumb?size=64&path=%2e%2e/decoy-pic.png",
        "/__serv/vtt?path=/../decoy-other.srt",
        "/__serv/api/zip/list?path=/../decoy-other.zip",
        "/__serv/zip/entry?entry=x.txt&path=/{n}/../decoy-other.zip",
        // The file as a folder.
        "/{n}/",
        "/{n}/decoy-secret.txt",
        "/__serv/api/zip/list?path=/{n}/",
        "/__serv/api/meta?path=/{n}/",
    ]
    .iter()
    .map(|u| u.replace("{n}", target))
    .collect();
    for d in decoys {
        let path = format!("/{d}");
        urls.extend([
            path.clone(),
            format!("{path}?hash"),
            format!("{path}?view"),
            format!("{path}?download"),
            format!("/__serv/api/meta?path={path}"),
            format!("/__serv/api/subtitles?path={path}"),
            format!("/__serv/thumb?size=64&path={path}"),
            format!("/__serv/vtt?path={path}"),
            format!("/__serv/api/zip/list?path={path}"),
            format!("/__serv/zip/entry?entry=x.txt&path={path}"),
        ]);
    }
    urls
}

/// Every file and folder under `dir` with its bytes, for a before/after comparison.
fn snapshot(dir: &std::path::Path) -> Vec<(String, Option<Vec<u8>>)> {
    fn walk(
        dir: &std::path::Path,
        base: &std::path::Path,
        out: &mut Vec<(String, Option<Vec<u8>>)>,
    ) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            let rel = p.strip_prefix(base).unwrap().display().to_string();
            if e.file_type().unwrap().is_dir() {
                out.push((rel, None));
                walk(&p, base, out);
            } else {
                out.push((rel, Some(std::fs::read(&p).unwrap_or_default())));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

/// Fails if `body` holds a decoy's bytes and, for a 200, a decoy's name. A miss may echo the
/// path that was asked for (the built-in 404 page does), so names are only checked on a hit.
fn assert_clean(label: &str, status: StatusCode, body: &[u8], decoy_names: &[&str]) {
    let text = String::from_utf8_lossy(body);
    for marker in ["-bytes", "decoy-sidecar"] {
        assert!(!text.contains(marker), "{label}: a decoy leaked: {text}");
    }
    if status == StatusCode::OK {
        for name in decoy_names {
            let leaf = name.rsplit('/').next().unwrap();
            assert!(
                !text.contains(leaf),
                "{label}: decoy name {leaf} leaked: {text}"
            );
        }
    }
}

async fn run_scene(scene: &Scene, follow: bool, prefix: &str) {
    let tag = format!("{} follow={follow} prefix={prefix:?}", scene.target);
    let files = scene.files.clone();
    let target = scene.target;
    let prefix_owned = prefix.to_owned();
    let s = common::spawn(move |c| {
        for (rel, bytes) in &files {
            let path = c.root.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
        // A symlink to a sibling, which `--follow-external-symlinks` must not make reachable.
        #[cfg(unix)]
        std::os::unix::fs::symlink("decoy-secret.txt", c.root.join("decoy-link")).unwrap();
        c.root = c.root.join(target);
        c.follow_external_symlinks = follow;
        c.gzip = true;
        c.brotli = true;
        if !prefix_owned.is_empty() {
            c.path_prefix = PathPrefix::parse(&prefix_owned).unwrap();
        }
    })
    .await;
    let folder = s.root_path().to_path_buf();
    let before = snapshot(&folder);

    let mut decoys: Vec<&str> = scene
        .files
        .iter()
        .skip(1)
        .map(|(rel, _)| *rel)
        .filter(|rel| *rel != target)
        .collect();
    decoys.extend(["decoy-sub", "decoy-sub/", "decoy-link"]);
    // The leaf names that must never show up in a body; `decoy-sub` also stands for its folder.
    let names: Vec<&str> = scene
        .files
        .iter()
        .skip(1)
        .map(|(rel, _)| *rel)
        .chain(["decoy-sub", "decoy-link"])
        .collect();

    // The file's own routes answer, and say nothing about the decoys.
    for route in &scene.own {
        let url = format!("{prefix}{}", route.replace("{n}", target));
        let res = s.get(&url).await;
        assert_eq!(res.status(), StatusCode::OK, "{tag}: {url}");
        assert_clean(
            &format!("{tag}: {url}"),
            StatusCode::OK,
            &body_of(res).await,
            &names,
        );
    }
    // Sidecars are other files: the subtitle list is empty even for a video that has some.
    if scene.own.iter().any(|r| r.contains("subtitles")) {
        let url = format!("{prefix}/__serv/api/subtitles?path=/{target}");
        let v: serde_json::Value = s.get(&url).await.json().await.unwrap();
        assert_eq!(v, serde_json::json!({ "tracks": [] }), "{tag}");
    }

    // Everything else is a miss (or a bad request for traversal), never a 200.
    for route in blocked(target, &decoys) {
        let url = format!("{prefix}{route}");
        let res = s.get(&url).await;
        let status = res.status();
        assert!(
            status == StatusCode::NOT_FOUND || status == StatusCode::BAD_REQUEST,
            "{tag}: {url} answered {status}"
        );
        assert_clean(
            &format!("{tag}: {url}"),
            status,
            &body_of(res).await,
            &names,
        );
    }

    // The write API: every operation is refused and the folder is untouched.
    let w = |m: reqwest::Method, path: &str| {
        s.client
            .request(m, s.at(&format!("{prefix}{path}")))
            .header("X-Serv-Write", "1")
    };
    let attempts = [
        w(
            reqwest::Method::PUT,
            "/__serv/api/fs/upload?path=/&name=evil.txt",
        )
        .body("x"),
        w(
            reqwest::Method::PUT,
            "/__serv/api/fs/upload?path=/&name=decoy-secret.txt&overwrite=1",
        )
        .body("x"),
        w(reqwest::Method::POST, "/__serv/api/fs/mkdir")
            .json(&serde_json::json!({ "path": "/", "name": "evil" })),
        w(reqwest::Method::POST, "/__serv/api/fs/rename")
            .json(&serde_json::json!({ "path": "/decoy-secret.txt", "newName": "evil.txt" })),
        w(reqwest::Method::POST, "/__serv/api/fs/rename")
            .json(&serde_json::json!({ "path": format!("/{target}"), "newName": "evil.txt" })),
        w(reqwest::Method::POST, "/__serv/api/fs/delete")
            .json(&serde_json::json!({ "path": "/decoy-secret.txt" })),
        w(reqwest::Method::POST, "/__serv/api/fs/delete")
            .json(&serde_json::json!({ "path": format!("/{target}") })),
        w(reqwest::Method::POST, "/__serv/api/fs/delete")
            .json(&serde_json::json!({ "path": "/decoy-sub/", "recursive": true })),
        w(reqwest::Method::POST, "/__serv/api/fs/move")
            .json(&serde_json::json!({ "path": format!("/{target}"), "dest": "/decoy-sub/" })),
        w(reqwest::Method::POST, "/__serv/api/fs/move")
            .json(&serde_json::json!({ "path": "/decoy-secret.txt", "dest": "/" })),
        w(reqwest::Method::POST, "/__serv/api/fs/copy")
            .json(&serde_json::json!({ "path": format!("/{target}"), "dest": "/decoy-sub/" })),
        w(reqwest::Method::POST, "/__serv/api/fs/copy").json(&serde_json::json!({
            "path": "/decoy-secret.txt", "dest": "/", "onConflict": "rename",
        })),
    ];
    for (i, req) in attempts.into_iter().enumerate() {
        let res = req.send().await.unwrap();
        assert_eq!(
            res.status(),
            StatusCode::FORBIDDEN,
            "{tag}: write attempt {i}"
        );
        let v: serde_json::Value = res.json().await.unwrap();
        assert_eq!(v["error"], "write_disabled", "{tag}: write attempt {i}");
    }
    assert_eq!(snapshot(&folder), before, "{tag}: the folder changed");

    // WebDAV is not mounted: `/dav` is an ordinary path, so it is a miss and never a 207.
    for (method, path) in [
        ("PROPFIND", "/dav/"),
        ("PROPFIND", "/dav"),
        ("OPTIONS", "/dav/"),
        ("GET", "/dav/decoy-secret.txt"),
        ("GET", "/dav/"),
    ] {
        let res = s
            .client
            .request(method.parse().unwrap(), s.at(&format!("{prefix}{path}")))
            .header("Depth", "1")
            .send()
            .await
            .unwrap();
        let status = res.status();
        assert!(
            status == StatusCode::NOT_FOUND || status == StatusCode::METHOD_NOT_ALLOWED,
            "{tag}: {method} {path} answered {status}"
        );
        assert!(!res.headers().contains_key("dav"), "{tag}: {method} {path}");
        assert_clean(
            &format!("{tag}: {method} {path}"),
            status,
            &body_of(res).await,
            &names,
        );
    }
}

#[tokio::test]
async fn every_internal_route_stays_inside_the_one_file() {
    for scene in scenes() {
        for follow in [false, true] {
            run_scene(&scene, follow, "").await;
        }
    }
}

#[tokio::test]
async fn the_internal_routes_stay_inside_the_file_under_a_path_prefix() {
    for scene in scenes() {
        for follow in [false, true] {
            run_scene(&scene, follow, "/files").await;
        }
    }
}

// ---------------------------------------------------------------------------------------
// Telling the UI: `info.file`, `info.rootName` and the shell's meta tag
// ---------------------------------------------------------------------------------------

const SINGLE_META: &str = "name=\"serv-single-file\"";

async fn info_of(s: &TestServer, prefix: &str) -> serde_json::Value {
    s.get(&format!("{prefix}/__serv/api/info"))
        .await
        .json()
        .await
        .unwrap()
}

async fn shell_at(s: &TestServer, path: &str) -> String {
    let res = s
        .client
        .get(s.at(path))
        .header("accept", "text/html")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK, "{path}");
    String::from_utf8(body_of(res).await).unwrap()
}

#[tokio::test]
async fn info_describes_the_file() {
    let s = single("report.pdf", |_| {}).await;
    let v = info_of(&s, "").await;
    assert_eq!(v["rootName"], "report.pdf");
    let f = &v["file"];
    assert_eq!(f["name"], "report.pdf");
    assert_eq!(f["path"], "/report.pdf");
    assert_eq!(f["isDir"], false);
    assert_eq!(f["isSymlink"], false);
    assert_eq!(f["size"], BODY.len());
    assert_eq!(f["kind"], "pdf");
    assert_eq!(f["mime"], "application/pdf");
    assert!(f["mtime"].as_u64().unwrap() > 0);
    assert!(f.get("linkTarget").is_none_or(|t| t.is_null()));
}

#[tokio::test]
async fn info_applies_the_mimetypes_overrides() {
    let types = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(types.path(), "application/x-report pdf\n").unwrap();
    let path = types.path().to_path_buf();
    let s = single("report.pdf", move |c| c.mimetypes = Some(path)).await;
    assert_eq!(
        info_of(&s, "").await["file"]["mime"],
        "application/x-report"
    );
}

#[tokio::test]
async fn info_file_is_null_for_a_folder() {
    let s = common::spawn(|_| {}).await;
    s.write("a.txt", b"a");
    let v = info_of(&s, "").await;
    assert!(v["file"].is_null(), "{v}");
    assert!(v.as_object().unwrap().contains_key("file"));
    assert_eq!(
        v["rootName"],
        s.root_path().file_name().unwrap().to_str().unwrap()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_symlink_root_reports_the_links_name() {
    let s = common::spawn(|c| {
        let target = c.root.join("target-report.pdf");
        std::fs::write(&target, BODY).unwrap();
        let link = c.root.join("link.pdf");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        c.root = link;
    })
    .await;
    let v = info_of(&s, "").await;
    assert_eq!(v["rootName"], "link.pdf");
    assert_eq!(v["file"]["name"], "link.pdf");
    assert_eq!(v["file"]["path"], "/link.pdf");
    assert_eq!(v["file"]["size"], BODY.len());
    assert_eq!(v["file"]["isSymlink"], false);
}

#[tokio::test]
async fn the_shell_carries_one_single_file_tag() {
    let s = single("report.pdf", |_| {}).await;
    let html = shell_at(&s, "/report.pdf?view").await;
    assert_eq!(html.matches(SINGLE_META).count(), 1, "{html}");
    assert!(html.contains("<meta name=\"serv-single-file\" content=\"1\" />"));
    // Next to the prefix tag, and before the first script, so it is read before the app runs.
    let tag = html.find(SINGLE_META).unwrap();
    assert!(html.find("serv-path-prefix").unwrap() < tag);
    if let Some(script) = html.find("<script") {
        assert!(tag < script);
    }
}

#[tokio::test]
async fn the_shell_carries_the_tag_under_a_path_prefix() {
    let s = single("report.pdf", |c| {
        c.path_prefix = PathPrefix::parse("/files").unwrap();
    })
    .await;
    let html = shell_at(&s, "/files/report.pdf?view").await;
    assert_eq!(html.matches(SINGLE_META).count(), 1, "{html}");
    assert!(html.contains("name=\"serv-path-prefix\" content=\"/files\""));
    let v = info_of(&s, "/files").await;
    assert_eq!(v["file"]["path"], "/report.pdf");
}

#[tokio::test]
async fn a_folder_shell_has_no_single_file_tag() {
    let s = common::spawn(|_| {}).await;
    s.write("a.txt", b"a");
    let html = shell_at(&s, "/?browse").await;
    assert!(!html.contains("serv-single-file"), "{html}");
    assert!(html.contains("serv-path-prefix"));
}

mod banner {
    use std::net::Ipv4Addr;
    use std::path::Path;

    use serv::banner::{Urls, render};

    use super::*;

    fn urls() -> Urls {
        Urls {
            local: vec!["http://127.0.0.1:8080".into()],
            lan: vec!["http://10.0.0.2:8080".into()],
        }
    }

    fn cfg(root: &Path) -> Config {
        let mut c = Config::for_root(root);
        c.address = vec![Ipv4Addr::UNSPECIFIED.into()];
        c
    }

    #[test]
    fn a_file_shows_file_and_viewer_lines() {
        let (_d, file) = file_root();
        let out = render(&cfg(&file), &file, &urls(), false);
        assert!(
            out.contains(&format!("  File:     {}\n", file.display())),
            "{out}"
        );
        assert!(!out.contains("Root:"), "{out}");
        assert!(
            out.contains("  Viewer:   http://10.0.0.2:8080/report.pdf?view\n"),
            "{out}"
        );
        // The root URLs still point at the file itself.
        assert!(out.contains("  Local:    http://127.0.0.1:8080\n"), "{out}");
        assert!(out.contains("  Network:  http://10.0.0.2:8080\n"), "{out}");
    }

    #[test]
    fn the_viewer_url_carries_the_prefix_and_encodes_the_name() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("my report #1.pdf");
        std::fs::write(&file, b"x").unwrap();
        let mut c = cfg(&file);
        c.path_prefix = PathPrefix::parse("/files").unwrap();
        let out = render(&c, &file, &urls(), false);
        assert!(
            out.contains("  Viewer:   http://10.0.0.2:8080/files/my%20report%20%231.pdf?view\n"),
            "{out}"
        );
        assert!(
            out.contains("  Network:  http://10.0.0.2:8080/files/\n"),
            "{out}"
        );
    }

    #[test]
    fn the_viewer_url_falls_back_to_the_local_url() {
        let (_d, file) = file_root();
        let u = Urls {
            local: vec!["http://127.0.0.1:8080".into()],
            lan: vec![],
        };
        let out = render(&cfg(&file), &file, &u, false);
        assert!(
            out.contains("  Viewer:   http://127.0.0.1:8080/report.pdf?view\n"),
            "{out}"
        );
    }

    #[test]
    fn a_file_on_a_unix_socket_shows_file_and_socket_lines() {
        let (_d, file) = file_root();
        let mut c = cfg(&file);
        c.address = vec![serv::bind::BindAddr::Unix(PathBuf::from("/tmp/serv.sock"))];
        let u = Urls {
            local: vec![],
            lan: vec![],
        };
        let out = render(&c, &file, &u, false);
        assert!(
            out.contains(&format!("  File:     {}\n", file.display())),
            "{out}"
        );
        assert!(out.contains("  Socket:   /tmp/serv.sock\n"), "{out}");
        // No URL to build a viewer link from.
        assert!(!out.contains("Viewer:"), "{out}");
    }

    #[test]
    fn a_folder_still_shows_root_and_no_viewer() {
        let dir = tempfile::tempdir().unwrap();
        let out = render(&cfg(dir.path()), dir.path(), &urls(), false);
        assert!(
            out.contains(&format!("  Root:     {}\n", dir.path().display())),
            "{out}"
        );
        assert!(!out.contains("File:"), "{out}");
        assert!(!out.contains("Viewer:"), "{out}");
    }
}

// ---------------------------------------------------------------------------------------
// A symlink swapped in after startup
// ---------------------------------------------------------------------------------------

/// Replaces the served file with a symlink to `target`, then asks every route that could
/// read it. None may return the target's bytes.
#[cfg(unix)]
async fn swapped_for(target: &std::path::Path, marker: &str) {
    let s = single("report.pdf", |_| {}).await;
    // The server starts on the first await: serve once so the root is fixed before the swap.
    assert_eq!(s.get("/").await.status(), StatusCode::OK);
    let file = s.root_path().join("report.pdf");
    std::fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink(target, &file).unwrap();

    for path in [
        "/",
        "/report.pdf",
        "/?download",
        "/report.pdf?download",
        "/?hash",
        "/report.pdf?hash",
        "/__serv/api/meta?path=/report.pdf",
        "/__serv/api/meta?path=",
        "/__serv/api/meta?path=/",
        "/__serv/api/info",
    ] {
        let res = s.get(path).await;
        let status = res.status();
        let body = String::from_utf8_lossy(&body_of(res).await).into_owned();
        assert!(!body.contains(marker), "{path} leaked {marker}: {body}");
        if path == "/__serv/api/info" {
            assert_eq!(status, StatusCode::OK, "{path}");
            let v: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert!(v["file"].is_null(), "{path}: {body}");
        } else if !path.contains("hash") {
            assert!(
                status == StatusCode::NOT_FOUND || status == StatusCode::FORBIDDEN,
                "{path}: {status}"
            );
        } else {
            assert!(!status.is_success(), "{path}: {status}");
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_symlink_to_an_outside_file_swapped_in_later_is_not_served() {
    let outside = tempfile::tempdir().unwrap();
    let secret = outside.path().join("id_rsa");
    std::fs::write(&secret, b"secret-outside-key").unwrap();
    swapped_for(&secret, "secret-outside-key").await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_symlink_to_a_sibling_swapped_in_later_is_not_served() {
    // `single` plants `decoy-sibling` bytes next to the file; point at one of them.
    let (rel, bytes) = DECOYS
        .iter()
        .find(|(rel, _)| !rel.contains('/') && !rel.contains("{name}"))
        .expect("a plain sibling decoy");
    let s = single("report.pdf", |_| {}).await;
    assert_eq!(s.get("/").await.status(), StatusCode::OK);
    let sibling = s.root_path().join(rel);
    let file = s.root_path().join("report.pdf");
    std::fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink(&sibling, &file).unwrap();
    let marker = String::from_utf8_lossy(bytes).into_owned();
    for path in [
        "/",
        "/report.pdf",
        "/?hash",
        "/?download",
        "/__serv/api/meta?path=",
    ] {
        let res = s.get(path).await;
        let body = String::from_utf8_lossy(&body_of(res).await).into_owned();
        assert!(!body.contains(&marker), "{path} leaked {marker}: {body}");
    }
    let v = info_of(&s, "").await;
    assert!(v["file"].is_null(), "{v}");
}
