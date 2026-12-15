//! Zip browsing (`zip/list`, `zip/entry`) and streamed folder downloads.

mod common;

use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};
use std::time::Duration;

use common::{TestServer, spawn};
use futures_util::StreamExt;
use serde_json::Value;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

/// Builds a zip in memory from `(name, bytes)` pairs; names ending in `/` are folders.
fn make_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut w = ZipWriter::new(Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for (name, bytes) in entries {
        if name.ends_with('/') {
            w.add_directory(*name, opts).expect("add dir");
        } else {
            w.start_file(*name, opts).expect("start file");
            w.write_all(bytes).expect("write entry");
        }
    }
    w.finish().expect("finish zip").into_inner()
}

async fn json(s: &TestServer, path: &str) -> (u16, Value) {
    let res = s.get(path).await;
    let status = res.status().as_u16();
    (status, res.json().await.expect("json body"))
}

fn names(v: &Value) -> Vec<(String, bool, String)> {
    v["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .map(|e| {
            (
                e["name"].as_str().unwrap_or_default().to_owned(),
                e["isDir"].as_bool().unwrap_or_default(),
                e["entry"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect()
}

fn sample() -> Vec<u8> {
    make_zip(&[
        ("readme.md", b"# hi\n"),
        ("docs/", b""),
        ("docs/guide.txt", b"guide body"),
        ("docs/img/logo.png", b"not really a png"),
        // `src/` and `src/deep/` have no entries of their own.
        ("src/deep/main.rs", b"fn main() {}\n"),
        ("file10.txt", b"10"),
        ("file2.txt", b"2"),
    ])
}

#[tokio::test]
async fn lists_root_and_nested_prefixes() {
    let s = spawn(|_| {}).await;
    s.write("a/sample.zip", &sample());

    let (status, v) = json(&s, "/__serv/api/zip/list?path=/a/sample.zip").await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["prefix"], "");
    assert_eq!(
        names(&v),
        vec![
            ("docs".into(), true, "docs/".into()),
            ("src".into(), true, "src/".into()),
            ("file2.txt".into(), false, "file2.txt".into()),
            ("file10.txt".into(), false, "file10.txt".into()),
            ("readme.md".into(), false, "readme.md".into()),
        ]
    );
    let readme = &v["entries"][4];
    assert_eq!(readme["kind"], "markdown");
    assert_eq!(readme["size"], 5);
    assert!(readme["compressedSize"].is_u64());
    assert!(readme["mtime"].as_i64().unwrap_or(0) > 0, "{readme}");
    assert_eq!(v["entries"][0]["kind"], "directory");

    let (_, v) = json(&s, "/__serv/api/zip/list?path=/a/sample.zip&prefix=docs/").await;
    assert_eq!(v["prefix"], "docs/");
    assert_eq!(
        names(&v),
        vec![
            ("img".into(), true, "docs/img/".into()),
            ("guide.txt".into(), false, "docs/guide.txt".into()),
        ]
    );
    assert_eq!(v["entries"][1]["kind"], "text");

    // Synthesized folders all the way down, with or without slashes on the prefix.
    let (_, v) = json(&s, "/__serv/api/zip/list?path=/a/sample.zip&prefix=%2Fsrc").await;
    assert_eq!(v["prefix"], "src/");
    assert_eq!(names(&v), vec![("deep".into(), true, "src/deep/".into())]);
    assert_eq!(v["entries"][0]["mtime"], Value::Null);
    let (_, v) = json(
        &s,
        "/__serv/api/zip/list?path=/a/sample.zip&prefix=src/deep/",
    )
    .await;
    assert_eq!(
        names(&v),
        vec![("main.rs".into(), false, "src/deep/main.rs".into())]
    );
    assert_eq!(v["entries"][0]["kind"], "code");

    let (status, v) = json(&s, "/__serv/api/zip/list?path=/a/sample.zip&prefix=nope/").await;
    assert_eq!((status, v["error"].as_str()), (404, Some("not_found")));
}

#[tokio::test]
async fn entry_bytes_mime_and_headers() {
    let s = spawn(|_| {}).await;
    s.write("sample.zip", &sample());

    let res = s
        .get("/__serv/zip/entry?path=/sample.zip&entry=docs/guide.txt")
        .await;
    assert_eq!(res.status(), 200);
    let h = res.headers().clone();
    assert_eq!(h["content-type"], "text/plain; charset=utf-8");
    assert_eq!(h["content-length"], "10");
    assert_eq!(h["accept-ranges"], "none");
    assert_eq!(res.bytes().await.expect("body").as_ref(), b"guide body");

    let res = s
        .get("/__serv/zip/entry?path=/sample.zip&entry=docs%2Fimg%2Flogo.png")
        .await;
    assert_eq!(res.headers()["content-type"], "image/png");
    assert_eq!(
        res.bytes().await.expect("body").as_ref(),
        b"not really a png"
    );

    // A large entry streams through the channel intact.
    let big: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
    s.write("big.zip", &make_zip(&[("big.bin", &big)]));
    let res = s.get("/__serv/zip/entry?path=/big.zip&entry=big.bin").await;
    assert_eq!(res.headers()["content-length"], big.len().to_string());
    assert!(res.bytes().await.expect("body") == big);

    for (q, status, code) in [
        ("path=/sample.zip&entry=missing.txt", 404, "not_found"),
        ("path=/sample.zip&entry=docs/", 404, "not_found"),
        ("path=/sample.zip&entry=docs", 404, "not_found"),
        ("path=/sample.zip", 400, "bad_request"),
        ("entry=readme.md", 400, "bad_request"),
        ("path=/missing.zip&entry=readme.md", 404, "not_found"),
    ] {
        let (st, v) = json(&s, &format!("/__serv/zip/entry?{q}")).await;
        assert_eq!((st, v["error"].as_str()), (status, Some(code)), "{q}");
    }
}

#[tokio::test]
async fn unsupported_compression_is_listed_but_refused() {
    let s = spawn(|_| {}).await;
    let mut w = ZipWriter::new(Cursor::new(Vec::new()));
    w.start_file(
        "note.txt",
        SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
    )
    .expect("start stored file");
    w.write_all(b"stored body").expect("write entry");
    let mut zip = w.finish().expect("finish zip").into_inner();
    s.write("stored.zip", &zip);

    let res = s
        .get("/__serv/zip/entry?path=/stored.zip&entry=note.txt")
        .await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.bytes().await.expect("body").as_ref(), b"stored body");

    // Set the compression method to bzip2 in both ZIP headers.
    let central = zip
        .windows(4)
        .position(|bytes| bytes == b"PK\x01\x02")
        .expect("central directory header");
    let bzip2 = 12u16.to_le_bytes();
    zip[8..10].copy_from_slice(&bzip2);
    zip[central + 10..central + 12].copy_from_slice(&bzip2);
    s.write("unsupported.zip", &zip);

    let (status, v) = json(&s, "/__serv/api/zip/list?path=/unsupported.zip").await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(
        names(&v),
        vec![("note.txt".into(), false, "note.txt".into())]
    );

    let res = s
        .get("/__serv/zip/entry?path=/unsupported.zip&entry=note.txt")
        .await;
    assert_eq!(res.status(), 415);
    let v: Value = res.json().await.expect("json body");
    assert_eq!(v["error"], "unsupported");
}

#[tokio::test]
async fn encrypted_entry_is_unsupported() {
    let s = spawn(|_| {}).await;
    let mut w = ZipWriter::new(Cursor::new(Vec::new()));
    w.start_file(
        "secret.txt",
        SimpleFileOptions::default().with_aes_encryption(zip::AesMode::Aes256, "pw"),
    )
    .expect("start encrypted file");
    w.write_all(b"top secret").expect("write");
    w.start_file("open.txt", SimpleFileOptions::default())
        .expect("start file");
    w.write_all(b"public").expect("write");
    s.write("enc.zip", &w.finish().expect("finish").into_inner());

    let (status, v) = json(&s, "/__serv/api/zip/list?path=/enc.zip").await;
    assert_eq!(status, 200);
    assert_eq!(names(&v).len(), 2);

    let (status, v) = json(&s, "/__serv/zip/entry?path=/enc.zip&entry=secret.txt").await;
    assert_eq!((status, v["error"].as_str()), (415, Some("unsupported")));
    let res = s
        .get("/__serv/zip/entry?path=/enc.zip&entry=open.txt")
        .await;
    assert_eq!(res.bytes().await.expect("body").as_ref(), b"public");
}

#[tokio::test]
async fn refuses_archive_with_too_many_name_segments() {
    let s = spawn(|_| {}).await;
    let name = vec!["a"; 100].join("/");
    s.write("deep.zip", &make_zip(&[(&name, b"")]));

    let (status, v) = tokio::time::timeout(
        Duration::from_secs(5),
        json(&s, "/__serv/api/zip/list?path=/deep.zip"),
    )
    .await
    .expect("archive listing response");
    assert_eq!((status, v["error"].as_str()), (415, Some("unsupported")));
}

#[tokio::test]
async fn refuses_oversized_zip64_entry_count_before_reading_entries() {
    let s = spawn(|_| {}).await;
    let mut zip = make_zip(&[("note.txt", b"note")]);
    let mut end = zip.split_off(zip.len() - 22);
    assert_eq!(&end[..4], b"PK\x05\x06");

    // Use the small archive's existing directory, with a ZIP64 footer declaring
    // a count that cannot fit in the classic ZIP footer.
    let count = serv::archive::MAX_ENTRIES as u64 + 1;
    let offset = zip.len() as u64;
    zip.extend_from_slice(b"PK\x06\x06");
    zip.extend_from_slice(&44u64.to_le_bytes());
    zip.extend_from_slice(&[45, 0, 45, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    zip.extend_from_slice(&count.to_le_bytes());
    zip.extend_from_slice(&count.to_le_bytes());
    for &field in end[12..20].as_chunks::<4>().0 {
        zip.extend_from_slice(&u64::from(u32::from_le_bytes(field)).to_le_bytes());
    }
    zip.extend_from_slice(b"PK\x06\x07");
    zip.extend_from_slice(&0u32.to_le_bytes());
    zip.extend_from_slice(&offset.to_le_bytes());
    zip.extend_from_slice(&1u32.to_le_bytes());
    end[8..12].fill(0xff);
    zip.extend_from_slice(&end);
    s.write("count.zip", &zip);

    let (status, v) = json(&s, "/__serv/api/zip/list?path=/count.zip").await;
    assert_eq!((status, v["error"].as_str()), (415, Some("unsupported")));
    assert_eq!(
        v["message"],
        format!(
            "the archive has more than {} entries",
            serv::archive::MAX_ENTRIES
        )
    );
}

#[tokio::test]
async fn non_zip_folder_and_huge_archives() {
    let s = spawn(|_| {}).await;
    s.write("fake.zip", b"definitely not a zip file");
    s.mkdir("dir");
    let (status, v) = json(&s, "/__serv/api/zip/list?path=/fake.zip").await;
    assert_eq!((status, v["error"].as_str()), (415, Some("unsupported")));
    let (status, v) = json(&s, "/__serv/api/zip/list?path=/dir/").await;
    assert_eq!((status, v["error"].as_str()), (400, Some("bad_request")));

    let mut w = ZipWriter::new(Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    for i in 0..=serv::archive::MAX_ENTRIES {
        w.start_file(format!("{i}"), opts).expect("start file");
    }
    s.write("huge.zip", &w.finish().expect("finish").into_inner());
    let (status, v) = json(&s, "/__serv/api/zip/list?path=/huge.zip").await;
    assert_eq!((status, v["error"].as_str()), (415, Some("unsupported")));
    let (status, _) = json(&s, "/__serv/zip/entry?path=/huge.zip&entry=1").await;
    assert_eq!(status, 415);
}

#[tokio::test]
async fn zip_slip_names_are_listed_sanitized_and_fetched_only_by_exact_name() {
    let s = spawn(|_| {}).await;
    // Something on disk the traversal names would point at.
    s.write("target.txt", b"ON DISK");
    s.write(
        "zips/slip.zip",
        &make_zip(&[
            ("../../target.txt", b"from archive 1"),
            ("/abs/target.txt", b"from archive 2"),
            ("win\\dir\\file.txt", b"from archive 3"),
        ]),
    );
    let (status, v) = json(&s, "/__serv/api/zip/list?path=/zips/slip.zip").await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(
        names(&v),
        vec![
            ("abs".into(), true, "abs/".into()),
            ("win".into(), true, "win/".into()),
            ("target.txt".into(), false, "../../target.txt".into()),
        ]
    );
    let (_, v) = json(&s, "/__serv/api/zip/list?path=/zips/slip.zip&prefix=abs/").await;
    assert_eq!(
        names(&v),
        vec![("target.txt".into(), false, "/abs/target.txt".into())]
    );
    let (_, v) = json(
        &s,
        "/__serv/api/zip/list?path=/zips/slip.zip&prefix=win/dir/",
    )
    .await;
    assert_eq!(
        names(&v),
        vec![("file.txt".into(), false, "win\\dir\\file.txt".into())]
    );

    // Exact original names read from the archive, never from disk.
    for (entry, body) in [
        ("..%2F..%2Ftarget.txt", "from archive 1"),
        ("%2Fabs%2Ftarget.txt", "from archive 2"),
        ("win%5Cdir%5Cfile.txt", "from archive 3"),
    ] {
        let res = s
            .get(&format!(
                "/__serv/zip/entry?path=/zips/slip.zip&entry={entry}"
            ))
            .await;
        assert_eq!(res.status(), 200, "{entry}");
        assert_eq!(res.text().await.expect("body"), body);
    }
    // Sanitized display names and other traversal spellings don't reach anything.
    for entry in [
        "target.txt",
        "abs/target.txt",
        "win/dir/file.txt",
        "../target.txt",
        "..%2F..%2F..%2Ftarget.txt",
    ] {
        let (status, _) = json(
            &s,
            &format!("/__serv/zip/entry?path=/zips/slip.zip&entry={entry}"),
        )
        .await;
        assert_eq!(status, 404, "{entry}");
    }
    // Nothing was extracted.
    let mut on_disk: Vec<_> = walkdir::WalkDir::new(s.root_path())
        .into_iter()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    on_disk.sort();
    assert_eq!(on_disk, ["slip.zip", "target.txt"]);
}

#[tokio::test]
async fn traversal_on_path_params() {
    let s = spawn(|_| {}).await;
    s.write("sample.zip", &sample());
    for path in [
        "/../sample.zip",
        "..%2Fsample.zip",
        "%2e%2e/%2e%2e/etc/passwd",
    ] {
        for route in [
            "/__serv/api/zip/list?path=",
            "/__serv/zip/entry?entry=readme.md&path=",
            "/__serv/download?path=",
        ] {
            let (status, v) = json(&s, &format!("{route}{path}")).await;
            assert_eq!(
                (status, v["error"].as_str()),
                (400, Some("bad_request")),
                "{route}{path}"
            );
        }
    }
    // `entry` traversal only ever names archive members.
    let (status, _) = json(
        &s,
        "/__serv/zip/entry?path=/sample.zip&entry=..%2F..%2F..%2Fetc%2Fpasswd",
    )
    .await;
    assert_eq!(status, 404);
    // `prefix` traversal is sanitized into the archive tree.
    let (status, v) = json(&s, "/__serv/api/zip/list?path=/sample.zip&prefix=..%2Fdocs").await;
    assert_eq!((status, v["prefix"].as_str()), (200, Some("docs/")));
}

/// Reads a downloaded zip into `{name: bytes}` and `{name: compression}`.
fn unzip(
    bytes: &[u8],
) -> (
    BTreeMap<String, Vec<u8>>,
    BTreeMap<String, CompressionMethod>,
) {
    let mut a = ZipArchive::new(Cursor::new(bytes)).expect("valid zip");
    let (mut files, mut methods) = (BTreeMap::new(), BTreeMap::new());
    for i in 0..a.len() {
        let mut f = a.by_index(i).expect("entry");
        let mut buf = Vec::new();
        f.read_to_end(&mut buf).expect("read entry");
        let name = f.name().expect("utf-8 name").into_owned();
        methods.insert(name.clone(), f.compression());
        files.insert(name, buf);
    }
    (files, methods)
}

#[tokio::test]
async fn folder_download_round_trips() {
    let s = spawn(|c| c.dotfiles = false).await;
    let random: Vec<u8> = (0..200_000u64)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect();
    s.write("proj/a.txt", &b"hello ".repeat(1000));
    s.write("proj/sub/b.bin", &random);
    s.write("proj/sub/deep/c.png", b"png-ish");
    s.write("proj/.secret", b"hidden");
    s.write("proj/.git/config", b"hidden too");
    s.mkdir("proj/empty");
    s.write("other/inside.txt", b"inside the root");
    let outside = tempfile::tempdir().expect("outside dir");
    std::fs::write(outside.path().join("x.txt"), b"outside").expect("write outside");

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(outside.path(), s.path("proj/out_dir")).expect("symlink");
        symlink(outside.path().join("x.txt"), s.path("proj/out_file.txt")).expect("symlink");
        symlink(s.path("other/inside.txt"), s.path("proj/in_link.txt")).expect("symlink");
    }

    let res = s.get("/__serv/download?path=/proj/").await;
    assert_eq!(res.status(), 200);
    let h = res.headers().clone();
    assert_eq!(h["content-type"], "application/zip");
    assert_eq!(
        h["content-disposition"],
        "attachment; filename=\"proj.zip\""
    );
    assert!(h.get("content-length").is_none(), "{h:?}");
    let body = res.bytes().await.expect("body");

    let (files, methods) = unzip(&body);
    let mut want: Vec<&str> = vec![
        "a.txt",
        "empty/",
        "sub/",
        "sub/b.bin",
        "sub/deep/",
        "sub/deep/c.png",
    ];
    if cfg!(unix) {
        want.push("in_link.txt");
    }
    want.sort();
    assert_eq!(files.keys().map(String::as_str).collect::<Vec<_>>(), want);
    assert_eq!(files["a.txt"], b"hello ".repeat(1000));
    assert_eq!(files["sub/b.bin"], random);
    assert_eq!(files["sub/deep/c.png"], b"png-ish");
    if cfg!(unix) {
        assert_eq!(files["in_link.txt"], b"inside the root");
    }
    assert_eq!(methods["a.txt"], CompressionMethod::Deflated);
    assert_eq!(methods["sub/deep/c.png"], CompressionMethod::Stored);

    // The root downloads as `<rootName>.zip`, and file paths are refused.
    let res = s.get("/__serv/download?path=/").await;
    let root_name = s
        .root_path()
        .canonicalize()
        .expect("canon")
        .file_name()
        .expect("name")
        .to_string_lossy()
        .into_owned();
    assert_eq!(
        res.headers()["content-disposition"],
        format!("attachment; filename=\"{root_name}.zip\"")
    );
    let (files, _) = unzip(&res.bytes().await.expect("body"));
    assert!(files.contains_key("proj/sub/b.bin"));
    assert!(files.contains_key("other/inside.txt"));
    assert!(
        !files
            .keys()
            .any(|k| k.contains(".secret") || k.contains(".git"))
    );

    let (status, v) = json(&s, "/__serv/download?path=/proj/a.txt").await;
    assert_eq!((status, v["error"].as_str()), (400, Some("bad_request")));
    let (status, _) = json(&s, "/__serv/download?path=/nope/").await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn dotfiles_are_included_when_allowed() {
    let s = spawn(|_| {}).await;
    s.write("d/.env", b"X=1");
    s.write("d/v.txt", b"v");
    let res = s.get("/__serv/download?path=/d").await;
    let (files, _) = unzip(&res.bytes().await.expect("body"));
    assert_eq!(files.keys().collect::<Vec<_>>(), [".env", "v.txt"]);
}

#[tokio::test]
async fn hidden_names_are_left_out_of_a_zip() {
    let s = spawn(|c| {
        c.hide = vec!["*.log".parse().unwrap(), "node_modules".parse().unwrap()];
    })
    .await;
    s.write("d/a.log", b"x");
    s.write("d/node_modules/pkg/index.js", b"x");
    s.write("d/sub/deep/b.LOG", b"x");
    s.write("d/sub/deep/c.txt", b"x");
    s.write("d/.env", b"x");
    s.write("d/v.txt", b"v");
    let res = s.get("/__serv/download?path=/d").await;
    assert_eq!(res.status(), 200);
    let (files, _) = unzip(&res.bytes().await.expect("body"));
    let got: Vec<&str> = files
        .keys()
        .map(String::as_str)
        .filter(|n| !n.ends_with('/'))
        .collect();
    assert_eq!(got, [".env", "sub/deep/c.txt", "v.txt"]);
    assert!(
        files.keys().all(|n| !n.contains("node_modules")),
        "{files:?}"
    );
}

#[tokio::test]
async fn aborting_a_large_download_leaves_the_server_healthy() {
    let s = spawn(|_| {}).await;
    // Stored (an mp4 name), so the stream is as large as the files.
    let chunk = vec![7u8; 8 * 1024 * 1024];
    for i in 0..8 {
        s.write(&format!("big/clip{i}.mp4"), &chunk);
    }
    for _ in 0..3 {
        let res = s.get("/__serv/download?path=/big/").await;
        assert_eq!(res.status(), 200);
        let mut stream = res.bytes_stream();
        let mut got = 0usize;
        while got < 512 * 1024 {
            got += stream
                .next()
                .await
                .expect("some bytes")
                .expect("chunk")
                .len();
        }
        drop(stream);
    }
    tokio::time::sleep(Duration::from_millis(200)).await;

    // The server still answers, and a full download still completes.
    let res = s.get("/__serv/download?path=/big/").await;
    let (files, _) = unzip(&res.bytes().await.expect("body"));
    assert_eq!(files.len(), 8);
    assert!(files.values().all(|v| v.len() == chunk.len()));
    let (status, _) = json(&s, "/__serv/api/zip/list?path=/missing.zip").await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn cache_reparses_when_the_archive_changes() {
    let s = spawn(|_| {}).await;
    s.write("c.zip", &make_zip(&[("one.txt", b"1")]));
    let (_, v) = json(&s, "/__serv/api/zip/list?path=/c.zip").await;
    assert_eq!(names(&v).len(), 1);
    s.write("c.zip", &make_zip(&[("one.txt", b"1"), ("two.txt", b"22")]));
    let (_, v) = json(&s, "/__serv/api/zip/list?path=/c.zip").await;
    assert_eq!(names(&v).len(), 2);
    let res = s.get("/__serv/zip/entry?path=/c.zip&entry=two.txt").await;
    assert_eq!(res.text().await.expect("body"), "22");
}

#[tokio::test]
async fn form_encoded_plus_is_a_space_in_path_prefix_and_entry() {
    let s = spawn(|_| {}).await;
    s.write(
        "My Photos.zip",
        &make_zip(&[("my docs/a b.txt", b"spaced"), ("c+d.txt", b"plussed")]),
    );
    s.write("My Folder/inside.txt", b"inside");

    let (status, v) = json(&s, "/__serv/api/zip/list?path=%2FMy+Photos.zip").await;
    assert_eq!(status, 200, "{v}");
    let (status, v) = json(
        &s,
        "/__serv/api/zip/list?path=%2FMy+Photos.zip&prefix=my+docs%2F",
    )
    .await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(
        names(&v),
        vec![("a b.txt".into(), false, "my docs/a b.txt".into())]
    );

    for (entry, body) in [("my+docs%2Fa+b.txt", "spaced"), ("c%2Bd.txt", "plussed")] {
        let res = s
            .get(&format!(
                "/__serv/zip/entry?path=%2FMy+Photos.zip&entry={entry}"
            ))
            .await;
        assert_eq!(res.status(), 200, "{entry}");
        assert_eq!(res.text().await.unwrap(), body);
    }

    let res = s.get("/__serv/download?path=%2FMy+Folder").await;
    assert_eq!(res.status(), 200);
}

#[tokio::test]
async fn show_dir_false_hides_folder_download() {
    let s = spawn(|c| c.show_dir = false).await;
    s.write("private/secret.txt", b"shh");
    for q in ["?path=/private/", "?path=/", "", "?path=/nope/"] {
        let (status, body) = json(&s, &format!("/__serv/download{q}")).await;
        assert_eq!(status, 404, "{q}");
        assert_eq!(body["error"], "not_found", "{q}");
    }
}

#[tokio::test]
async fn show_dir_false_keeps_archive_listing() {
    let s = spawn(|c| c.show_dir = false).await;
    s.write("a.zip", &sample());
    let (status, _) = json(&s, "/__serv/api/zip/list?path=/a.zip").await;
    assert_eq!(status, 200);
}

#[tokio::test]
async fn folder_download_answers_200_by_default() {
    let s = spawn(|_| {}).await;
    s.write("private/secret.txt", b"shh");
    let r = s.get("/__serv/download?path=/private/").await;
    assert_eq!(r.status(), 200);
    let (files, _) = unzip(&r.bytes().await.expect("bytes"));
    assert!(files.contains_key("private/secret.txt") || files.contains_key("secret.txt"));
}

#[cfg(unix)]
#[tokio::test]
async fn zip_download_sanitizes_entry_names() {
    let s = spawn(|_| {}).await;
    s.write("proj/a\\b/c\u{0085}.txt", b"hello");

    let res = s.get("/__serv/download?path=/proj").await;
    assert_eq!(res.status(), 200);
    let (files, _) = unzip(&res.bytes().await.expect("body"));
    assert_eq!(
        files.keys().map(String::as_str).collect::<Vec<_>>(),
        ["a_b/", "a_b/c_.txt"]
    );
    assert_eq!(files["a_b/c_.txt"], b"hello");
}

#[tokio::test]
async fn archive_streams_share_a_concurrency_limit() {
    let s = spawn(|_| {}).await;
    const LARGE: usize = 32 * 1024 * 1024;
    s.mkdir("proj");
    // PNG entries are stored in folder ZIPs. These bodies exceed the stream and socket buffers.
    std::fs::File::create(s.path("proj/large.png"))
        .unwrap()
        .set_len(LARGE as u64)
        .unwrap();
    s.write("sample.zip", &make_zip(&[("large.txt", &vec![0; LARGE])]));

    let routes = [
        "/__serv/zip/entry?path=/sample.zip&entry=large.txt",
        "/__serv/download?path=/proj",
        "/__serv/download?path=/proj&format=tar",
    ];
    let mut held = Vec::new();
    for route in routes.into_iter().cycle().take(16) {
        let res = s.get(route).await;
        assert_eq!(res.status(), 200);
        held.push(res);
    }
    for route in routes {
        let res = s.get(route).await;
        assert_eq!(res.status(), 503, "{route}");
        assert_eq!(res.headers()["retry-after"], "1");
        assert_eq!(res.json::<Value>().await.unwrap()["error"], "busy");
    }

    // Drop a ZIP folder response while its writer is waiting for the client.
    drop(held.remove(1));
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let res = s.get(routes[0]).await;
            if res.status() == 200 {
                break;
            }
            assert_eq!(res.status(), 503);
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("disconnected stream frees its slot");
}
