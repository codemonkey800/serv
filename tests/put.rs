//! Raw `PUT` on a file's own path (`curl -T`): the second door into the upload code. It needs a
//! login, so every server here has one user.

mod common;

use common::{TestServer, spawn};
use reqwest::{Method, StatusCode};
use serde_json::Value;
use serv::access::Op;

const USER: &str = "me";
const PASS: &str = "pw-me";

/// One user and `--write`, then whatever `f` changes.
async fn server(f: impl FnOnce(&mut serv::config::Config)) -> TestServer {
    spawn(|c| {
        c.auth = vec![format!("{USER}:{PASS}")];
        c.write = true;
        f(c);
    })
    .await
}

fn put(t: &TestServer, path: &str) -> reqwest::RequestBuilder {
    t.client
        .put(t.at(path))
        .basic_auth(USER, Some(PASS))
        .body("hello")
}

async fn error_of(r: reqwest::Response) -> (String, String) {
    let v: Value = r.json().await.expect("error JSON");
    (
        v["error"].as_str().expect("error code").to_string(),
        v["message"].as_str().expect("message").to_string(),
    )
}

fn header(r: &reqwest::Response, name: &str) -> String {
    r.headers()
        .get(name)
        .unwrap_or_else(|| panic!("no {name} header"))
        .to_str()
        .unwrap()
        .to_string()
}

/// Every file under `dir` whose name looks like an upload part file.
fn part_files(dir: &std::path::Path) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in rd.flatten() {
        let p = e.path();
        if e.file_name().to_string_lossy().contains(".serv-upload-") {
            out.push(p.display().to_string());
        }
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            out.extend(part_files(&p));
        }
    }
    out
}

fn names_in(t: &TestServer) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(t.root_path())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[tokio::test]
async fn a_new_file_is_201_with_location_etag_and_the_entry() {
    let t = server(|_| {}).await;
    t.mkdir("inbox");
    let r = put(&t, "/inbox/notes.txt").send().await.unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    assert_eq!(header(&r, "location"), "/inbox/notes.txt");
    let etag = header(&r, "etag");
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["name"], "notes.txt");
    assert_eq!(v["path"], "/inbox/notes.txt");
    assert_eq!(v["size"], 5);
    assert_eq!(v["isDir"], false);
    assert_eq!(std::fs::read(t.path("inbox/notes.txt")).unwrap(), b"hello");
    assert!(part_files(t.root_path()).is_empty());

    let g = t
        .client
        .get(t.at("/inbox/notes.txt"))
        .basic_auth(USER, Some(PASS))
        .send()
        .await
        .unwrap();
    assert_eq!(header(&g, "etag"), etag, "the PUT's ETag is what GET sends");
}

#[tokio::test]
async fn a_user_from_the_auth_file_can_put_like_an_auth_user() {
    let t = spawn(|c| {
        c.auth_file = Some(serv::access::AuthFile::parse(
            std::path::Path::new("users.txt"),
            "filed:pw-filed\n",
        ));
        c.write = true;
    })
    .await;
    let r = t
        .client
        .put(t.at("/notes.txt"))
        .basic_auth("filed", Some("pw-filed"))
        .body("hello")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    assert_eq!(std::fs::read(t.path("notes.txt")).unwrap(), b"hello");
    let r = t
        .client
        .put(t.at("/notes.txt"))
        .basic_auth("filed", Some("wrong"))
        .body("bye")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn no_write_header_is_needed_and_sending_one_changes_nothing() {
    let t = server(|_| {}).await;
    let r = put(&t, "/a.txt").send().await.unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    let r = put(&t, "/b.txt")
        .header("X-Serv-Write", "1")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    let r = put(&t, "/c.txt")
        .header("X-Serv-Write", "0")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
}

#[tokio::test]
async fn an_existing_file_is_replaced_with_204() {
    let t = server(|_| {}).await;
    t.write("a.txt", b"old");
    let before = t
        .client
        .get(t.at("/a.txt"))
        .basic_auth(USER, Some(PASS))
        .send()
        .await
        .unwrap();
    let old_etag = header(&before, "etag");
    let r = put(&t, "/a.txt").body("brand new").send().await.unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let new_etag = header(&r, "etag");
    assert_ne!(new_etag, old_etag);
    assert!(r.bytes().await.unwrap().is_empty());
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"brand new");
}

#[tokio::test]
async fn upload_without_delete_cannot_replace() {
    let t = spawn(|c| {
        c.auth = vec![format!("{USER}:{PASS}")];
        c.allow_upload = true;
    })
    .await;
    t.write("a.txt", b"old");
    let r = put(&t, "/a.txt").send().await.unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(error_of(r).await.0, "conflict");
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"old");
    let r = put(&t, "/new.txt").send().await.unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
}

#[tokio::test]
async fn on_conflict_rename_fail_and_bogus() {
    let t = server(|_| {}).await;
    t.write("a.txt", b"old");
    let r = put(&t, "/a.txt?onConflict=rename").send().await.unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    assert_eq!(header(&r, "location"), "/a%20(1).txt");
    assert_eq!(std::fs::read(t.path("a (1).txt")).unwrap(), b"hello");
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"old");

    let r = put(&t, "/a.txt?onConflict=fail").send().await.unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"old");

    let r = put(&t, "/z.txt?onConflict=bogus").send().await.unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert!(!t.path("z.txt").exists());
}

#[tokio::test]
async fn missing_parent_folders_need_mkdir() {
    let t = server(|_| {}).await;
    let r = put(&t, "/a/b/c.txt").send().await.unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    assert_eq!(std::fs::read(t.path("a/b/c.txt")).unwrap(), b"hello");

    let t = spawn(|c| {
        c.auth = vec![format!("{USER}:{PASS}")];
        c.allow_upload = true;
    })
    .await;
    let r = put(&t, "/a/b/c.txt").send().await.unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_of(r).await.0, "forbidden");
    assert!(!t.path("a").exists());
}

#[tokio::test]
async fn upload_into_one_folder_only() {
    let t = spawn(|c| {
        c.auth = vec![format!("{USER}:{PASS}")];
        std::fs::create_dir(c.root.join("inbox")).unwrap();
        c.allow_dirs.push((Op::Upload, "inbox".into()));
    })
    .await;
    let r = put(&t, "/inbox/a.txt").send().await.unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    let r = put(&t, "/a.txt").send().await.unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let (code, message) = error_of(r).await;
    assert_eq!(code, "forbidden");
    assert_eq!(message, "upload is not allowed in /");
    assert!(!t.path("a.txt").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn upload_mode_is_applied() {
    use std::os::unix::fs::PermissionsExt;
    let mode = serv::write::UploadMode::parse("640").unwrap();
    let t = server(move |c| c.upload_mode = Some(mode)).await;
    let r = put(&t, "/m.txt").send().await.unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    let got = std::fs::metadata(t.path("m.txt"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(got & 0o777, 0o640);
}

#[tokio::test]
async fn max_upload_is_413_from_the_length_and_from_a_stream() {
    let t = server(|c| c.max_upload = Some("1K".into())).await;
    let r = put(&t, "/big.bin")
        .body(vec![7u8; 4096])
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(error_of(r).await.0, "too_large");

    let chunks: Vec<Result<Vec<u8>, std::io::Error>> = (0..8).map(|_| Ok(vec![7u8; 512])).collect();
    let r = put(&t, "/big2.bin")
        .body(reqwest::Body::wrap_stream(futures_util::stream::iter(
            chunks,
        )))
        .send()
        .await;
    if let Ok(r) = r {
        assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);
    }
    for _ in 0..50 {
        if part_files(t.root_path()).is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(part_files(t.root_path()).is_empty());
    assert!(names_in(&t).is_empty());
}

#[tokio::test]
async fn hidden_names_are_refused() {
    let t = server(|c| {
        c.dotfiles = false;
        c.hide = vec!["*.secret".parse().unwrap()];
    })
    .await;
    for path in ["/.env", "/a.secret", "/.git/config"] {
        let r = put(&t, path).send().await.unwrap();
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{path}");
        assert_eq!(error_of(r).await.0, "forbidden", "{path}");
    }
    assert!(names_in(&t).is_empty());
}

#[tokio::test]
async fn a_folder_at_the_name_is_409_and_a_folder_url_is_400() {
    let t = server(|_| {}).await;
    t.mkdir("dir");
    let r = put(&t, "/dir").send().await.unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert!(t.path("dir").is_dir());
    // `..` is not here: the HTTP client collapses it before sending. `asked_file` has its own
    // test, and the security suite sends raw targets.
    for path in ["/", "/dir/", "/%00", "/%ff"] {
        let r = put(&t, path).send().await.unwrap();
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{path}");
    }
    assert_eq!(names_in(&t), ["dir"]);
}

#[tokio::test]
async fn an_encoded_name_round_trips() {
    let t = server(|_| {}).await;
    let r = put(&t, "/caf%C3%A9%20menu%23.txt").send().await.unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    assert_eq!(header(&r, "location"), "/caf%C3%A9%20menu%23.txt");
    assert!(t.path("café menu#.txt").exists());
    let g = t
        .client
        .get(t.at(&header(&r, "location")))
        .basic_auth(USER, Some(PASS))
        .send()
        .await
        .unwrap();
    assert_eq!(g.text().await.unwrap(), "hello");
}

#[tokio::test]
async fn content_range_is_refused() {
    let t = server(|_| {}).await;
    t.write("a.txt", b"old");
    let r = put(&t, "/a.txt")
        .header("Content-Range", "bytes 0-4/10")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(error_of(r).await.0, "bad_request");
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"old");
}

// ---- when the door is off ----

fn assert_405_get_head(r: &reqwest::Response) {
    assert_eq!(r.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(header(r, "allow"), "GET, HEAD");
}

#[tokio::test]
async fn off_without_a_user() {
    let t = spawn(|c| c.write = true).await;
    let r = t.client.put(t.at("/a.txt")).body("x").send().await.unwrap();
    assert_405_get_head(&r);
    assert!(names_in(&t).is_empty());
}

#[tokio::test]
async fn off_without_a_write_switch() {
    let t = spawn(|c| c.auth = vec![format!("{USER}:{PASS}")]).await;
    let r = put(&t, "/a.txt").send().await.unwrap();
    assert_405_get_head(&r);
    assert!(names_in(&t).is_empty());
}

/// Only an `upload` grant turns the door on: `--allow-mkdir` alone would make every `PUT` a 403,
/// so the answer stays the old 405 and `Allow` doesn't promise a `PUT`.
#[tokio::test]
async fn off_when_no_rule_can_grant_upload() {
    for f in [
        (|c: &mut serv::config::Config| c.allow_mkdir = true) as fn(&mut _),
        |c| c.allow_rename = true,
        |c| c.allow_delete = true,
    ] {
        let t = spawn(|c| {
            c.auth = vec![format!("{USER}:{PASS}")];
            f(c);
        })
        .await;
        let r = put(&t, "/a.txt").send().await.unwrap();
        assert_405_get_head(&r);
        let r = t
            .client
            .post(t.at("/a.txt"))
            .basic_auth(USER, Some(PASS))
            .send()
            .await
            .unwrap();
        assert_405_get_head(&r);
        assert!(names_in(&t).is_empty());
    }
    // `--allow-upload` alone is enough.
    let t = spawn(|c| {
        c.auth = vec![format!("{USER}:{PASS}")];
        c.allow_upload = true;
    })
    .await;
    let r = put(&t, "/a.txt").send().await.unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
}

// ---- refusals ----

#[tokio::test]
async fn credentials_are_required() {
    let t = server(|_| {}).await;
    let r = t.client.put(t.at("/a.txt")).body("x").send().await.unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    assert!(r.headers().contains_key("www-authenticate"));
    let r = t
        .client
        .put(t.at("/a.txt"))
        .basic_auth(USER, Some("wrong"))
        .body("x")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    assert!(names_in(&t).is_empty());
}

#[tokio::test]
async fn a_cross_origin_request_is_refused() {
    let t = server(|_| {}).await;
    for (name, value) in [
        ("Origin", "http://evil.example"),
        ("Origin", "null"),
        ("Sec-Fetch-Site", "cross-site"),
        ("Sec-Fetch-Site", "same-site"),
    ] {
        let r = put(&t, "/a.txt").header(name, value).send().await.unwrap();
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{name}: {value}");
        assert_eq!(error_of(r).await.0, "write_disabled", "{name}: {value}");
    }
    assert!(names_in(&t).is_empty());

    let r = put(&t, "/a.txt")
        .header("Origin", t.url.clone())
        .header("Sec-Fetch-Site", "same-origin")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
}

#[tokio::test]
async fn other_methods_say_what_the_path_accepts() {
    let t = server(|_| {}).await;
    t.write("a.txt", b"x");
    for m in [Method::POST, Method::DELETE] {
        let r = t
            .client
            .request(m.clone(), t.at("/a.txt"))
            .basic_auth(USER, Some(PASS))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::METHOD_NOT_ALLOWED, "{m}");
        assert_eq!(header(&r, "allow"), "GET, HEAD, PUT, PATCH", "{m}");
    }
    assert!(t.path("a.txt").exists());
}

#[tokio::test]
async fn the_api_prefix_is_never_an_upload() {
    let t = server(|_| {}).await;
    let r = put(&t, "/__serv/x.txt").send().await.unwrap();
    assert!(!r.status().is_success());
    assert!(!t.path("__serv").exists());
    assert!(names_in(&t).is_empty());
}

// ---- preconditions ----

const PAST: &str = "Sun, 06 Nov 1994 08:49:37 GMT";
const FUTURE: &str = "Fri, 31 Dec 2100 23:59:59 GMT";

/// The `ETag` a `GET` of `path` sends.
async fn etag_of(t: &TestServer, path: &str) -> String {
    let r = t
        .client
        .get(t.at(path))
        .basic_auth(USER, Some(PASS))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    header(&r, "etag")
}

fn assert_precondition_failed(code_and_message: (String, String)) {
    assert_eq!(code_and_message.0, "conflict");
    assert!(
        code_and_message.1.contains("precondition"),
        "{}",
        code_and_message.1
    );
}

#[tokio::test]
async fn if_none_match_star_creates_but_never_replaces() {
    let t = server(|_| {}).await;
    let r = put(&t, "/a.txt")
        .header("If-None-Match", "*")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"hello");

    let r = put(&t, "/a.txt")
        .header("If-None-Match", "*")
        .body("clobbered")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::PRECONDITION_FAILED);
    assert_precondition_failed(error_of(r).await);
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"hello");
    assert!(part_files(t.root_path()).is_empty());
}

#[tokio::test]
async fn if_none_match_star_also_protects_a_name_with_onconflict_rename() {
    let t = server(|_| {}).await;
    t.write("a.txt", b"mine");
    let r = put(&t, "/a.txt?onConflict=rename")
        .header("If-None-Match", "*")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::PRECONDITION_FAILED);
    assert_eq!(names_in(&t), ["a.txt"]);
}

#[tokio::test]
async fn if_none_match_with_the_current_tag_fails_and_another_tag_passes() {
    let t = server(|_| {}).await;
    t.write("a.txt", b"old");
    let tag = etag_of(&t, "/a.txt").await;
    let r = put(&t, "/a.txt")
        .header("If-None-Match", &tag)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::PRECONDITION_FAILED);
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"old");
    let r = put(&t, "/a.txt")
        .header("If-None-Match", "\"some-other-tag\"")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn if_match_with_the_get_etag_replaces_and_the_new_etag_works_next() {
    let t = server(|_| {}).await;
    t.write("a.txt", b"v1");
    let tag = etag_of(&t, "/a.txt").await;

    let r = put(&t, "/a.txt")
        .header("If-Match", &tag)
        .body("version two")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let next = header(&r, "etag");
    assert_ne!(next, tag);
    assert_eq!(next, etag_of(&t, "/a.txt").await);

    // The tag the PUT returned is good for the next save.
    let r = put(&t, "/a.txt")
        .header("If-Match", &next)
        .body("version three")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"version three");

    // The first tag is stale now: a lost update is refused and nothing changes.
    let r = put(&t, "/a.txt")
        .header("If-Match", &tag)
        .body("lost update")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::PRECONDITION_FAILED);
    assert_precondition_failed(error_of(r).await);
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"version three");
    assert!(part_files(t.root_path()).is_empty());
}

/// With `--gzip`, a `GET` that accepts gzip gets `a.txt.gz`'s tag, and that tag names `a.txt`
/// for a conditional save. A bogus tag is still a 412.
#[tokio::test]
async fn if_match_accepts_the_tag_of_a_precompressed_sibling_get_sent() {
    let t = server(|c| c.gzip = true).await;
    t.write("a.txt", b"v1");
    t.write("a.txt.gz", b"not really gzip");
    let plain = etag_of(&t, "/a.txt").await;
    let r = t
        .client
        .get(t.at("/a.txt"))
        .basic_auth(USER, Some(PASS))
        .header("Accept-Encoding", "gzip")
        .send()
        .await
        .unwrap();
    assert_eq!(header(&r, "content-encoding"), "gzip");
    let tag = header(&r, "etag");
    assert_ne!(tag, plain, "the sibling has a tag of its own");

    let r = put(&t, "/a.txt")
        .header("If-Match", "\"bogus\"")
        .body("lost")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::PRECONDITION_FAILED);
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"v1");

    let r = put(&t, "/a.txt")
        .header("If-Match", &tag)
        .body("v2")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"v2");

    // The file's own tag still works, and a weak copy of the sibling's tag does not.
    let own = etag_of(&t, "/a.txt").await;
    let r = put(&t, "/a.txt")
        .header("If-Match", format!("W/{tag}"))
        .body("v3")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::PRECONDITION_FAILED);
    let r = put(&t, "/a.txt")
        .header("If-Match", &own)
        .body("v3")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);

    // If-None-Match compares weakly: the sibling's tag, weak or strong, means "unchanged".
    let r = put(&t, "/a.txt")
        .header("If-None-Match", format!("W/{tag}"))
        .body("v4")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::PRECONDITION_FAILED);
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"v3");
}

#[tokio::test]
async fn if_match_takes_a_list_star_and_refuses_a_weak_tag() {
    let t = server(|_| {}).await;
    t.write("a.txt", b"v1");
    let tag = etag_of(&t, "/a.txt").await;
    let weak = format!("W/{tag}");
    let r = put(&t, "/a.txt")
        .header("If-Match", &weak)
        .send()
        .await
        .unwrap();
    assert_eq!(
        r.status(),
        StatusCode::PRECONDITION_FAILED,
        "strong compare"
    );
    let list = format!("\"a\", {tag}");
    let r = put(&t, "/a.txt")
        .header("If-Match", &list)
        .body("v2")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let r = put(&t, "/a.txt")
        .header("If-Match", "*")
        .body("v3")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"v3");
}

#[tokio::test]
async fn if_match_on_a_missing_file_is_412_and_creates_nothing() {
    let t = server(|_| {}).await;
    for v in ["*", "\"anything\""] {
        let r = put(&t, "/new.txt")
            .header("If-Match", v)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::PRECONDITION_FAILED, "{v}");
    }
    assert!(names_in(&t).is_empty());
}

#[tokio::test]
async fn if_unmodified_since() {
    let t = server(|_| {}).await;
    t.write("a.txt", b"old");
    let r = put(&t, "/a.txt")
        .header("If-Unmodified-Since", PAST)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::PRECONDITION_FAILED);
    assert_precondition_failed(error_of(r).await);
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"old");

    // An unparsable date is ignored.
    let r = put(&t, "/a.txt")
        .header("If-Unmodified-Since", "yesterday-ish")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);

    let r = put(&t, "/a.txt")
        .header("If-Unmodified-Since", FUTURE)
        .body("newer")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"newer");

    // No file, no modification date: the header is ignored and the file is created.
    let r = put(&t, "/b.txt")
        .header("If-Unmodified-Since", PAST)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
}

/// A 409 that would be a 409 anyway stays a 409 (RFC 9110 section 13.2.1): the conflict checks
/// come before the preconditions.
#[tokio::test]
async fn a_conflict_is_still_409_with_a_precondition() {
    let t = spawn(|c| {
        c.auth = vec![format!("{USER}:{PASS}")];
        c.allow_upload = true;
    })
    .await;
    t.write("a.txt", b"mine");
    let r = put(&t, "/a.txt")
        .header("If-None-Match", "*")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"mine");

    t.mkdir("d");
    let r = put(&t, "/d")
        .header("If-None-Match", "*")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
}

/// A refused precondition comes before the body is read: no `100 Continue`, no part file, no
/// folders created for it.
#[tokio::test]
async fn a_412_comes_without_100_continue_and_leaves_nothing() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let t = server(|_| {}).await;
    t.write("a.txt", b"mine");
    let addr = t.url.trim_start_matches("http://").to_string();
    let cases = [
        ("/a.txt", "If-None-Match: *"),
        ("/a.txt", "If-Match: \"stale\""),
        ("/new/dir/b.txt", "If-Match: *"),
        (
            "/a.txt",
            "If-Unmodified-Since: Sun, 06 Nov 1994 08:49:37 GMT",
        ),
    ];
    for (target, cond) in cases {
        let mut sock = tokio::net::TcpStream::connect(&addr).await.unwrap();
        let head = format!(
            "PUT {target} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\
             Authorization: Basic bWU6cHctbWU=\r\n{cond}\r\n\
             Expect: 100-continue\r\nContent-Length: 5\r\n\r\n"
        );
        // The head only: the body is never sent.
        sock.write_all(head.as_bytes()).await.unwrap();
        let mut got = Vec::new();
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            sock.read_to_end(&mut got),
        )
        .await
        .expect("the server answers without waiting for the body")
        .unwrap();
        let got = String::from_utf8_lossy(&got);
        assert!(got.starts_with("HTTP/1.1 412"), "{cond}: {got}");
        assert!(!got.contains("100 Continue"), "{cond}: {got}");
    }
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"mine");
    assert_eq!(names_in(&t), ["a.txt"]);
    assert!(part_files(t.root_path()).is_empty());
}

/// Of two uploads of one free name, both told `If-None-Match: *`, exactly one is created.
#[tokio::test]
async fn concurrent_if_none_match_star_one_creates_and_one_is_412() {
    type Chunk = Result<Vec<u8>, std::io::Error>;
    let t = server(|_| {}).await;
    let (tx1, rx1) = tokio::sync::mpsc::channel::<Chunk>(4);
    let (tx2, rx2) = tokio::sync::mpsc::channel::<Chunk>(4);
    let send = |rx: tokio::sync::mpsc::Receiver<Chunk>| {
        let mut rx = rx;
        let stream = futures_util::stream::poll_fn(move |cx| rx.poll_recv(cx));
        put(&t, "/same.txt")
            .header("If-None-Match", "*")
            .body(reqwest::Body::wrap_stream(stream))
            .send()
    };
    let f1 = tokio::spawn(send(rx1));
    let f2 = tokio::spawn(send(rx2));
    tx1.send(Ok(b"one-".to_vec())).await.unwrap();
    tx2.send(Ok(b"two-".to_vec())).await.unwrap();
    // Both passed the check on a free name and are mid-stream before either finishes.
    for _ in 0..200 {
        if part_files(t.root_path()).len() == 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(part_files(t.root_path()).len(), 2);
    tx1.send(Ok(b"first".to_vec())).await.unwrap();
    tx2.send(Ok(b"second".to_vec())).await.unwrap();
    drop(tx1);
    drop(tx2);
    let r1 = f1.await.unwrap().unwrap();
    let r2 = f2.await.unwrap().unwrap();
    let mut statuses = [r1.status(), r2.status()];
    statuses.sort();
    assert_eq!(
        statuses,
        [StatusCode::CREATED, StatusCode::PRECONDITION_FAILED]
    );
    let body = std::fs::read(t.path("same.txt")).unwrap();
    assert!(body == b"one-first" || body == b"two-second", "{body:?}");
    for _ in 0..100 {
        if part_files(t.root_path()).is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(part_files(t.root_path()).is_empty());
}
