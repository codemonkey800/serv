//! `PUT /__serv/api/fs/edit`: saving a text file with the `edit` operation alone, the narrower
//! rules it holds (UTF-8, 1 MiB, one name, a plain text file to replace), `If-Match`, and the
//! guards every write route shares.

mod common;

use common::{TestServer, spawn};
use reqwest::StatusCode;
use serde_json::Value;

const MIB: usize = 1024 * 1024;

/// `--allow-edit` only, then whatever `f` changes.
async fn server(f: impl FnOnce(&mut serv::config::Config)) -> TestServer {
    spawn(|c| {
        c.allow_edit = true;
        f(c);
    })
    .await
}

/// `PUT /__serv/api/fs/edit?<query>` with the write header and `body`.
fn edit(t: &TestServer, query: &str, body: impl Into<reqwest::Body>) -> reqwest::RequestBuilder {
    t.client
        .put(t.at(&format!("/__serv/api/fs/edit?{query}")))
        .header("X-Serv-Write", "1")
        .header("Content-Type", "text/plain;charset=utf-8")
        .body(body)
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

async fn get_etag(t: &TestServer, path: &str) -> String {
    header(&t.get(path).await, "etag")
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

fn no_part_files(t: &TestServer) {
    assert!(part_files(t.root_path()).is_empty(), "a part file is left");
}

#[tokio::test]
async fn edit_alone_creates_a_file() {
    let t = server(|_| {}).await;
    t.mkdir("notes");
    let r = edit(&t, "path=/notes&name=a.txt", "hello")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let etag = header(&r, "etag");
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["name"], "a.txt");
    assert_eq!(v["path"], "/notes/a.txt");
    assert_eq!(v["size"], 5);
    assert_eq!(std::fs::read(t.path("notes/a.txt")).unwrap(), b"hello");
    assert_eq!(get_etag(&t, "/notes/a.txt").await, etag);
    no_part_files(&t);
}

#[tokio::test]
async fn an_empty_body_makes_an_empty_file() {
    let t = server(|_| {}).await;
    let r = edit(&t, "path=/&name=empty.txt", "").send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(std::fs::read(t.path("empty.txt")).unwrap(), b"");
}

#[tokio::test]
async fn edit_alone_replaces_a_file_without_delete() {
    let t = server(|_| {}).await;
    t.write("a.txt", b"old");
    let r = edit(&t, "path=/&name=a.txt&onConflict=overwrite", "new")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"new");
    no_part_files(&t);
}

#[tokio::test]
async fn edit_refuses_a_binary_replacement_during_the_body() {
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt as _;

    let root = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let mut config = serv::config::Config::for_root(root.path());
    config.cache_dir = cache.path().to_path_buf();
    config.allow_edit = true;
    let app = serv::app(serv::state::AppState::new(config, None).unwrap());
    let target = root.path().join("a.txt");
    std::fs::write(&target, b"old text").unwrap();
    let (send, mut recv) = tokio::sync::mpsc::channel(1);
    let (reading, started) = tokio::sync::oneshot::channel();
    let mut reading = Some(reading);
    let body = Body::from_stream(futures_util::stream::poll_fn(move |cx| {
        if let Some(reading) = reading.take() {
            reading.send(()).unwrap();
        }
        recv.poll_recv(cx)
    }));
    let request = Request::put("/__serv/api/fs/edit?path=/&name=a.txt&onConflict=overwrite")
        .header("Host", "localhost")
        .header("X-Serv-Write", "1")
        .header("Content-Type", "text/plain;charset=utf-8")
        .body(body)
        .unwrap();
    send.send(Ok::<_, std::io::Error>(bytes::Bytes::from_static(
        b"first ",
    )))
    .await
    .unwrap();
    let response = tokio::spawn(app.oneshot(request));
    tokio::time::timeout(std::time::Duration::from_secs(5), started)
        .await
        .expect("the edit started reading the body")
        .unwrap();

    std::fs::remove_file(&target).unwrap();
    let binary = b"\xff\xfe\x00";
    std::fs::write(&target, binary).unwrap();
    send.send(Ok(bytes::Bytes::from_static(b"last")))
        .await
        .unwrap();
    drop(send);

    let response = response.await.unwrap().unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(std::fs::read(&target).unwrap(), binary);
    assert!(part_files(root.path()).is_empty());
}

#[tokio::test]
async fn if_match_with_the_get_tag_replaces_and_the_new_tag_works_next() {
    let t = server(|_| {}).await;
    t.write("a.txt", b"one");
    let tag = get_etag(&t, "/a.txt").await;
    let r = edit(&t, "path=/&name=a.txt&onConflict=overwrite", "second")
        .header("If-Match", &tag)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let next = header(&r, "etag");
    assert_ne!(next, tag);
    assert_eq!(get_etag(&t, "/a.txt").await, next);

    let r = edit(&t, "path=/&name=a.txt&onConflict=overwrite", "third!")
        .header("If-Match", &next)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"third!");
    no_part_files(&t);
}

#[tokio::test]
async fn a_stale_tag_is_412_and_the_file_is_unchanged() {
    let t = server(|_| {}).await;
    t.write("a.txt", b"one");
    let tag = get_etag(&t, "/a.txt").await;
    t.write("a.txt", b"changed elsewhere");
    let r = edit(&t, "path=/&name=a.txt&onConflict=overwrite", "mine")
        .header("If-Match", &tag)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::PRECONDITION_FAILED);
    assert_eq!(error_of(r).await.0, "conflict");
    assert_eq!(
        std::fs::read(t.path("a.txt")).unwrap(),
        b"changed elsewhere"
    );
    no_part_files(&t);

    // A forced save: overwrite with no If-Match replaces.
    let r = edit(&t, "path=/&name=a.txt&onConflict=overwrite", "mine")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"mine");
}

#[tokio::test]
async fn if_match_on_a_deleted_file_is_412() {
    let t = server(|_| {}).await;
    let r = edit(&t, "path=/&name=gone.txt&onConflict=overwrite", "x")
        .header("If-Match", "\"abc\"")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::PRECONDITION_FAILED);
    assert!(!t.path("gone.txt").exists());
}

#[tokio::test]
async fn a_taken_name_is_409_with_fail_and_by_default() {
    let t = server(|_| {}).await;
    t.write("a.txt", b"old");
    for query in ["path=/&name=a.txt", "path=/&name=a.txt&onConflict=fail"] {
        let r = edit(&t, query, "new").send().await.unwrap();
        assert_eq!(r.status(), StatusCode::CONFLICT, "{query}");
        assert_eq!(error_of(r).await.0, "conflict");
    }
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"old");
    t.mkdir("dir");
    for on_conflict in ["fail", "overwrite"] {
        let r = edit(
            &t,
            &format!("path=/&name=dir&onConflict={on_conflict}"),
            "x",
        )
        .send()
        .await
        .unwrap();
        assert_eq!(r.status(), StatusCode::CONFLICT, "{on_conflict}");
    }
    assert!(t.path("dir").is_dir());
    no_part_files(&t);
}

#[tokio::test]
async fn bad_requests() {
    let t = server(|_| {}).await;
    t.write("a.txt", b"old");
    for query in [
        "path=/&onConflict=fail",
        "path=/&name=a/b.txt",
        "path=/&name=..%2Fa.txt",
        "path=/&name=..",
        "path=/&name=a.txt&onConflict=rename",
        "path=/&name=a.txt&onConflict=bogus",
        "path=/&name=%FF",
    ] {
        let r = edit(&t, query, "x").send().await.unwrap();
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{query}");
        assert_eq!(error_of(r).await.0, "bad_request", "{query}");
    }
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"old");
    assert_eq!(std::fs::read_dir(t.root_path()).unwrap().count(), 1);
}

#[tokio::test]
async fn a_body_that_is_not_utf8_is_400() {
    let t = server(|_| {}).await;
    let r = edit(&t, "path=/&name=a.txt", vec![0x66u8, 0xff, 0xfe])
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(error_of(r).await.0, "bad_request");
    assert!(!t.path("a.txt").exists());
    no_part_files(&t);
}

#[tokio::test]
async fn a_body_over_1_mib_is_413_from_the_length_and_from_a_stream() {
    let t = server(|_| {}).await;
    // The server may answer 413 and close before the whole body is sent, which some platforms
    // (Windows) report to the client as a send error. Either outcome is a refusal.
    let r = edit(&t, "path=/&name=big.txt", vec![b'a'; MIB + 1])
        .send()
        .await;
    if let Ok(r) = r {
        assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(error_of(r).await.0, "too_large");
    }

    let chunks: Vec<Result<Vec<u8>, std::io::Error>> =
        (0..9).map(|_| Ok(vec![b'a'; MIB / 8])).collect();
    let r = edit(
        &t,
        "path=/&name=big2.txt",
        reqwest::Body::wrap_stream(futures_util::stream::iter(chunks)),
    )
    .send()
    .await;
    if let Ok(r) = r {
        assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);
    }
    assert!(!t.path("big.txt").exists());
    assert!(!t.path("big2.txt").exists());
    no_part_files(&t);

    // Exactly 1 MiB is fine.
    let r = edit(&t, "path=/&name=ok.txt", vec![b'a'; MIB])
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(
        std::fs::metadata(t.path("ok.txt")).unwrap().len(),
        MIB as u64
    );
}

#[tokio::test]
async fn max_upload_below_1_mib_is_the_cap() {
    let t = server(|c| c.max_upload = Some("1K".into())).await;
    let r = edit(&t, "path=/&name=a.txt", vec![b'a'; 2048])
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(error_of(r).await.0, "too_large");
    assert!(!t.path("a.txt").exists());
    let r = edit(&t, "path=/&name=a.txt", vec![b'a'; 1024])
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    no_part_files(&t);
}

#[tokio::test]
async fn info_max_edit_is_1_mib_or_a_smaller_max_upload() {
    let t = server(|_| {}).await;
    let v: Value = t.get("/__serv/api/info").await.json().await.unwrap();
    assert_eq!(v["maxEdit"], 1_048_576);
    assert_eq!(v["can"], serde_json::json!(["read", "edit"]));

    let t = server(|c| c.max_upload = Some("1K".into())).await;
    let v: Value = t.get("/__serv/api/info").await.json().await.unwrap();
    assert_eq!(v["maxEdit"], 1024);

    let t = server(|c| c.max_upload = Some("5M".into())).await;
    let v: Value = t.get("/__serv/api/info").await.json().await.unwrap();
    assert_eq!(v["maxEdit"], 1_048_576);
}

#[cfg(unix)]
#[tokio::test]
async fn an_existing_symlink_is_409_and_untouched() {
    let t = server(|_| {}).await;
    t.write("real.txt", b"real");
    std::os::unix::fs::symlink("real.txt", t.path("link.txt")).unwrap();
    std::os::unix::fs::symlink("nowhere", t.path("broken.txt")).unwrap();
    let r = edit(&t, "path=/&name=link.txt&onConflict=overwrite", "x")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    let (code, message) = error_of(r).await;
    assert_eq!(code, "conflict");
    assert!(message.contains("symlink"), "{message}");
    assert!(
        std::fs::symlink_metadata(t.path("link.txt"))
            .unwrap()
            .is_symlink()
    );
    // A broken link is refused too (the path check never resolves it), and left as it was.
    let r = edit(&t, "path=/&name=broken.txt&onConflict=overwrite", "x")
        .send()
        .await
        .unwrap();
    assert!(r.status().is_client_error(), "{}", r.status());
    assert!(
        std::fs::symlink_metadata(t.path("broken.txt"))
            .unwrap()
            .is_symlink()
    );
    assert_eq!(std::fs::read(t.path("real.txt")).unwrap(), b"real");
    no_part_files(&t);
}

#[tokio::test]
async fn an_existing_big_or_binary_file_is_409_and_untouched() {
    let t = server(|_| {}).await;
    t.write("big.txt", &vec![b'a'; MIB + 1]);
    t.write("bin.dat", &[0x89, 0x50, 0xff, 0xfe, 0x00]);
    for (name, word) in [("big.txt", "1 MiB"), ("bin.dat", "UTF-8")] {
        let r = edit(&t, &format!("path=/&name={name}&onConflict=overwrite"), "x")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::CONFLICT, "{name}");
        let (code, message) = error_of(r).await;
        assert_eq!(code, "conflict");
        assert!(message.contains(word), "{message}");
    }
    assert_eq!(
        std::fs::metadata(t.path("big.txt")).unwrap().len(),
        MIB as u64 + 1
    );
    assert_eq!(
        std::fs::read(t.path("bin.dat")).unwrap(),
        [0x89, 0x50, 0xff, 0xfe, 0x00]
    );
    no_part_files(&t);
}

#[tokio::test]
async fn a_file_with_a_precompressed_sibling_is_409_under_gzip_only() {
    let t = server(|c| c.gzip = true).await;
    t.write("a.txt", b"v1");
    t.write("a.txt.gz", b"not really gzip");
    let r = edit(&t, "path=/&name=a.txt&onConflict=overwrite", "v2")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(error_of(r).await.0, "conflict");
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"v1");
    no_part_files(&t);

    // Without --gzip the sibling is just another file.
    let t = server(|_| {}).await;
    t.write("a.txt", b"v1");
    t.write("a.txt.gz", b"not really gzip");
    let r = edit(&t, "path=/&name=a.txt&onConflict=overwrite", "v2")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
}

#[cfg(unix)]
#[tokio::test]
async fn a_replaced_file_keeps_its_mode_and_a_new_one_takes_upload_mode() {
    use std::os::unix::fs::PermissionsExt;
    let mode = serv::write::UploadMode::parse("640").unwrap();
    let t = server(move |c| c.upload_mode = Some(mode)).await;
    t.write("run.sh", b"#!/bin/sh\n");
    std::fs::set_permissions(t.path("run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let r = edit(
        &t,
        "path=/&name=run.sh&onConflict=overwrite",
        "#!/bin/sh\necho\n",
    )
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let got = |name: &str| {
        std::fs::metadata(t.path(name))
            .unwrap()
            .permissions()
            .mode()
            & 0o7777
    };
    assert_eq!(got("run.sh"), 0o755);

    let r = edit(&t, "path=/&name=new.txt", "x").send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(got("new.txt"), 0o640);
    no_part_files(&t);
}

#[cfg(unix)]
#[tokio::test]
async fn a_replaced_file_does_not_carry_setuid_bits() {
    use std::os::unix::fs::PermissionsExt;
    let t = server(|_| {}).await;
    t.write("a.sh", b"x");
    std::fs::set_permissions(t.path("a.sh"), std::fs::Permissions::from_mode(0o4750)).unwrap();
    let r = edit(&t, "path=/&name=a.sh&onConflict=overwrite", "y")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let mode = std::fs::metadata(t.path("a.sh"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o7777, 0o750);
}

#[tokio::test]
async fn the_write_guards_apply() {
    let t = server(|_| {}).await;
    let r = t
        .client
        .put(t.at("/__serv/api/fs/edit?path=/&name=a.txt"))
        .body("x")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_of(r).await.0, "write_disabled");

    let r = edit(&t, "path=/&name=a.txt", "x")
        .header("Origin", "http://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_of(r).await.0, "write_disabled");
    assert!(!t.path("a.txt").exists());
}

#[tokio::test]
async fn without_edit_it_is_403_naming_the_flag() {
    // No write mode at all.
    let t = spawn(|_| {}).await;
    let r = edit(&t, "path=/&name=a.txt", "x").send().await.unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_of(r).await.0, "write_disabled");

    // Every other write operation, but not edit.
    let t = spawn(|c| {
        c.allow_upload = true;
        c.allow_delete = true;
    })
    .await;
    t.write("a.txt", b"old");
    let r = edit(&t, "path=/&name=a.txt&onConflict=overwrite", "x")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let (code, message) = error_of(r).await;
    assert_eq!(code, "forbidden");
    assert!(message.contains("--allow-edit"), "{message}");
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"old");
    no_part_files(&t);
}

#[tokio::test]
async fn write_mode_includes_edit() {
    let t = spawn(|c| c.write = true).await;
    let r = edit(&t, "path=/&name=a.txt", "x").send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
}

#[tokio::test]
async fn allow_edit_for_one_folder() {
    let t = spawn(|c| {
        std::fs::create_dir(c.root.join("notes")).unwrap();
        c.allow_dirs = vec![(serv::access::Op::Edit, "notes".into())];
    })
    .await;
    let r = edit(&t, "path=/notes&name=a.txt", "x")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert!(t.path("notes/a.txt").exists());

    let r = edit(&t, "path=/&name=a.txt", "x").send().await.unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_of(r).await.0, "forbidden");
    assert!(!t.path("a.txt").exists());
    no_part_files(&t);
}

#[tokio::test]
async fn reserved_and_hidden_names_are_refused() {
    let t = server(|c| c.dotfiles = false).await;
    let r = edit(&t, "path=/__serv&name=a.txt", "x")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = edit(&t, "path=/&name=.env", "x").send().await.unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert!(!t.path(".env").exists());
}

#[tokio::test]
async fn a_partial_upload_name_is_refused_even_with_dotfiles() {
    // `.serv-upload-*.part` is where resumable uploads keep their partials: an edit can neither
    // create one nor replace one, even when dotfiles are shown.
    let t = server(|c| c.dotfiles = true).await;
    let partial = ".serv-upload-0123456789abcdef0123456789abcdef.part";
    t.write(partial, b"held bytes");
    for q in [
        format!("path=/&name={partial}&onConflict=overwrite"),
        format!("path=/&name={partial}"),
        "path=/&name=.serv-upload-new.part".to_string(),
    ] {
        let r = edit(&t, &q, "x").send().await.unwrap();
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{q}");
        let (code, message) = error_of(r).await;
        assert_eq!(code, "forbidden", "{q}");
        assert!(message.contains("reserved"), "{q}: {message}");
    }
    assert_eq!(std::fs::read(t.path(partial)).unwrap(), b"held bytes");
    assert!(!t.path(".serv-upload-new.part").exists());
}

#[tokio::test]
async fn a_missing_folder_is_404() {
    let t = server(|_| {}).await;
    let r = edit(&t, "path=/nope&name=a.txt", "x").send().await.unwrap();
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

/// A body that sends one chunk and then never finishes. A route that reads it before it has
/// checked the request would hang on it.
fn stalled_body() -> reqwest::Body {
    use futures_util::StreamExt as _;
    let chunks = futures_util::stream::iter([Ok::<_, std::io::Error>(vec![b'a'; 16])])
        .chain(futures_util::stream::pending());
    reqwest::Body::wrap_stream(chunks)
}

#[tokio::test]
async fn refusals_come_before_the_body_is_read() {
    use std::time::Duration;
    let t = spawn(|c| {
        std::fs::create_dir(c.root.join("notes")).unwrap();
        c.allow_dirs = vec![(serv::access::Op::Edit, "notes".into())];
    })
    .await;
    t.write("notes/a.txt", b"one");
    let tag = get_etag(&t, "/notes/a.txt").await;
    t.write("notes/a.txt", b"changed elsewhere");
    let send = |query: &'static str, tag: Option<String>| {
        let mut r = edit(&t, query, stalled_body());
        if let Some(tag) = tag {
            r = r.header("If-Match", tag);
        }
        async move { tokio::time::timeout(Duration::from_secs(5), r.send()).await }
    };

    // 403: no `edit` in this folder.
    let r = send("path=/&name=a.txt", None)
        .await
        .expect("answered without the body")
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    // 412: a stale If-Match.
    let r = send("path=/notes&name=a.txt&onConflict=overwrite", Some(tag))
        .await
        .expect("answered without the body")
        .unwrap();
    assert_eq!(r.status(), StatusCode::PRECONDITION_FAILED);
    // 409: the name is taken and the default is to fail.
    let r = send("path=/notes&name=a.txt", None)
        .await
        .expect("answered without the body")
        .unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(
        std::fs::read(t.path("notes/a.txt")).unwrap(),
        b"changed elsewhere"
    );
    no_part_files(&t);
}
