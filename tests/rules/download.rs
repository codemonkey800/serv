//! Folder downloads (`download`): zip, tar and tar.gz leave out what the caller can't read.

use std::collections::BTreeSet;
use std::io::{Cursor, Read};

use super::{ALICE, BOB, get_as, standard};
use crate::common::TestServer;

type Who = Option<(&'static str, &'static str)>;

/// The entry names of a download of `folder` in `format`, with the archive's own top folder
/// (tar) and trailing `/` removed, so the three formats compare alike.
async fn entries(srv: &TestServer, folder: &str, format: &str, who: Who) -> BTreeSet<String> {
    let path = format!("/__serv/download?path={folder}&format={format}");
    let res = get_as(srv, &path, who).await;
    assert_eq!(res.status(), 200, "{format} of {folder}");
    let bytes = res.bytes().await.expect("body").to_vec();
    let names: Vec<String> = match format {
        "zip" => {
            let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).expect("a zip");
            (0..zip.len())
                .map(|i| {
                    zip.by_index(i)
                        .expect("entry")
                        .name()
                        .expect("name")
                        .to_string()
                })
                .collect()
        }
        _ => {
            let tar = if format == "tar.gz" {
                let mut out = Vec::new();
                flate2::read::GzDecoder::new(&bytes[..])
                    .read_to_end(&mut out)
                    .expect("gzip");
                out
            } else {
                bytes
            };
            tar::Archive::new(Cursor::new(tar))
                .entries()
                .expect("a tar")
                .map(|e| {
                    let e = e.expect("entry");
                    let name = e.path().expect("path").to_string_lossy().into_owned();
                    // Drop the top folder every tar entry sits under.
                    name.split_once('/')
                        .map_or(String::new(), |(_, r)| r.to_owned())
                })
                .collect()
        }
    };
    names
        .into_iter()
        .map(|n| n.trim_end_matches('/').to_owned())
        .filter(|n| !n.is_empty())
        .collect()
}

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|n| (*n).to_owned()).collect()
}

const FORMATS: [&str; 3] = ["zip", "tar", "tar.gz"];

#[cfg(unix)]
#[tokio::test]
async fn sanitized_archive_collisions_fail_the_download() {
    let srv = standard(|_| {}).await;
    srv.write("pub/files/a_b.txt", b"first");
    srv.write(r"pub/files/a\b.txt", b"second");
    srv.mkdir(r"pub/mixed/a\b");
    srv.write("pub/mixed/a_b", b"file");

    let mut completed = Vec::new();
    for folder in ["/pub/files/", "/pub/mixed/"] {
        for format in FORMATS {
            let url = format!("/__serv/download?path={folder}&format={format}");
            // A stream error can close the connection before headers reach the client.
            if let Ok(res) = srv.client.get(srv.at(&url)).send().await {
                assert_eq!(res.status(), 200, "{format} of {folder}");
                if res.bytes().await.is_ok() {
                    completed.push((folder, format));
                }
            }
        }
    }
    assert!(
        completed.is_empty(),
        "colliding downloads completed: {completed:?}"
    );

    std::fs::remove_file(srv.path("pub/files/a_b.txt")).unwrap();
    std::fs::remove_file(srv.path("pub/mixed/a_b")).unwrap();
    srv.write("pub/mixed/a_b.txt", b"same name in another folder");
    for format in FORMATS {
        assert_eq!(
            entries(&srv, "/pub/", format, None).await,
            set(&[
                "files",
                "files/a_b.txt",
                "mixed",
                "mixed/a_b",
                "mixed/a_b.txt",
                "p.txt"
            ]),
            "{format}"
        );
    }
}

#[tokio::test]
async fn anonymous_gets_only_what_it_can_read() {
    let srv = standard(|_| {}).await;
    for format in FORMATS {
        assert_eq!(
            entries(&srv, "/", format, None).await,
            set(&["a.txt", "pub", "pub/p.txt", "people"]),
            "{format}"
        );
    }
}

#[tokio::test]
async fn bob_gets_his_folder_but_not_private() {
    let srv = standard(|_| {}).await;
    for format in FORMATS {
        assert_eq!(
            entries(&srv, "/", format, Some(BOB)).await,
            set(&[
                "a.txt",
                "pub",
                "pub/p.txt",
                "people",
                "people/bob",
                "people/bob/b.txt"
            ]),
            "{format}"
        );
    }
}

#[tokio::test]
async fn alice_gets_everything() {
    let srv = standard(|_| {}).await;
    for format in FORMATS {
        assert_eq!(
            entries(&srv, "/", format, Some(ALICE)).await,
            set(&[
                "a.txt",
                "pub",
                "pub/p.txt",
                "private",
                "private/s.txt",
                "people",
                "people/bob",
                "people/bob/b.txt",
                "drop",
                "drop/d.txt"
            ]),
            "{format}"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_followed_link_is_judged_at_its_real_location() {
    let srv = standard(|_| {}).await;
    std::os::unix::fs::symlink("../people", srv.path("pub/link")).expect("link");
    for format in FORMATS {
        // `link/` is readable (`/people`), `link/bob/` is not (`/people/bob`).
        assert_eq!(
            entries(&srv, "/pub/", format, None).await,
            set(&["p.txt", "link"]),
            "{format}"
        );
        assert_eq!(
            entries(&srv, "/pub/", format, Some(BOB)).await,
            set(&["p.txt", "link", "link/bob", "link/bob/b.txt"]),
            "{format}"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_to_a_file_in_a_private_folder_is_left_out() {
    let srv = standard(|_| {}).await;
    std::os::unix::fs::symlink("../private/s.txt", srv.path("pub/s")).expect("link");
    for format in FORMATS {
        assert_eq!(
            entries(&srv, "/pub/", format, None).await,
            set(&["p.txt"]),
            "{format}"
        );
        assert_eq!(
            entries(&srv, "/pub/", format, Some(ALICE)).await,
            set(&["p.txt", "s"]),
            "{format}"
        );
    }
}

#[tokio::test]
async fn a_folder_the_caller_cannot_read_is_refused() {
    let srv = standard(|_| {}).await;
    let url = "/__serv/download?path=/private/";
    assert_eq!(get_as(&srv, url, None).await.status(), 401);
    assert_eq!(get_as(&srv, url, Some(BOB)).await.status(), 403);
}
