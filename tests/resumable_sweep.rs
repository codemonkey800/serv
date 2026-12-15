//! The sweeper deletes abandoned partial upload files once they are older than `--upload-expiry`.
//! It also deletes expired reserved folders on Unix. On other platforms those folders stay hidden.

mod common;

use std::fs::{self, File};
use std::path::Path;
use std::time::{Duration, SystemTime};

use common::{TestServer, spawn};

const PART: &str = ".serv-upload-0123456789abcdef0123456789abcdef.part";
/// The one-shot temp file an interrupted `PUT` leaves: 16 hex digits.
const ONE_SHOT: &str = ".serv-upload-0123456789abcdef.part";

fn age(path: &Path, by: Duration) {
    let file = File::options().write(true).open(path).expect("open");
    file.set_modified(SystemTime::now() - by)
        .expect("set mtime");
}

async fn gone(path: &Path) -> bool {
    for _ in 0..80 {
        if fs::symlink_metadata(path).is_err() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

/// Plants files with `plant` under the root before the server starts: `spawn` creates the root
/// itself, so the files go in through the config hook, which runs before `serve_all`.
async fn server(expiry: &str, upload: bool, plant: impl FnOnce(&Path)) -> TestServer {
    spawn(|c| {
        c.allow_upload = upload;
        c.upload_expiry = Some(expiry.to_owned());
        plant(&c.root);
    })
    .await
}

#[tokio::test]
async fn an_old_partial_goes_and_a_fresh_one_stays() {
    let t = server("1h", true, |root| {
        fs::write(root.join(PART), b"old").unwrap();
        age(&root.join(PART), Duration::from_secs(2 * 3600));
        fs::create_dir(root.join("sub")).unwrap();
        fs::write(root.join("sub").join(PART), b"fresh").unwrap();
    })
    .await;
    assert!(gone(&t.path(PART)).await, "an old partial must be removed");
    // Give a later tick the chance to wrongly remove the fresh one.
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(t.path(&format!("sub/{PART}")).exists());
}

#[tokio::test]
async fn a_fresh_partial_is_removed_once_it_passes_the_expiry() {
    let t = server("1s", true, |root| {
        fs::write(root.join(PART), b"soon").unwrap();
    })
    .await;
    assert!(
        gone(&t.path(PART)).await,
        "the partial must expire after 1s"
    );
}

#[tokio::test]
async fn a_one_shot_temp_file_is_removed_too() {
    let t = server("1h", true, |root| {
        fs::write(root.join(ONE_SHOT), b"left by a killed PUT").unwrap();
        age(&root.join(ONE_SHOT), Duration::from_secs(2 * 3600));
    })
    .await;
    assert!(gone(&t.path(ONE_SHOT)).await);
}

#[tokio::test]
async fn files_with_other_names_stay() {
    let t = server("1s", true, |root| {
        for name in [
            "old.txt",
            ".serv-upload-abc.txt",
            "serv-upload-abc.part",
            "x.part",
        ] {
            fs::write(root.join(name), b"keep").unwrap();
            age(&root.join(name), Duration::from_secs(48 * 3600));
        }
        fs::write(root.join(PART), b"old").unwrap();
        age(&root.join(PART), Duration::from_secs(48 * 3600));
    })
    .await;
    assert!(gone(&t.path(PART)).await);
    for name in [
        "old.txt",
        ".serv-upload-abc.txt",
        "serv-upload-abc.part",
        "x.part",
    ] {
        assert!(t.path(name).exists(), "{name} must stay");
    }
}

#[tokio::test]
async fn without_an_upload_permission_only_the_start_sweeps() {
    let t = server("1s", false, |root| {
        fs::write(root.join(PART), b"old").unwrap();
        age(&root.join(PART), Duration::from_secs(48 * 3600));
        // Fresh now, expired a second later: only a periodic sweep would take it.
        fs::create_dir(root.join("sub")).unwrap();
        fs::write(root.join("sub").join(PART), b"fresh").unwrap();
    })
    .await;
    assert!(
        gone(&t.path(PART)).await,
        "a leftover from an earlier run must go at start"
    );
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert!(t.path(&format!("sub/{PART}")).exists());
}

#[cfg(unix)]
#[tokio::test]
async fn a_symlink_named_like_a_partial_is_neither_followed_nor_touched() {
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("precious.txt");
    fs::write(&target, b"precious").unwrap();
    age(&target, Duration::from_secs(48 * 3600));
    let folder = outside.path().join("folder");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join(PART), b"outside partial").unwrap();
    age(&folder.join(PART), Duration::from_secs(48 * 3600));
    let (target2, folder2) = (target.clone(), folder.clone());
    let t = server("1s", true, move |root| {
        std::os::unix::fs::symlink(&target2, root.join(PART)).unwrap();
        // A link to a folder that holds a partial: the scan must not walk into it.
        std::os::unix::fs::symlink(&folder2, root.join("linked")).unwrap();
        // A dangling link with the partial name.
        std::os::unix::fs::symlink(root.join("nowhere"), root.join(ONE_SHOT)).unwrap();
    })
    .await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(fs::read(&target).unwrap(), b"precious");
    assert!(
        folder.join(PART).exists(),
        "the walk must not follow a folder link"
    );
    assert!(fs::symlink_metadata(t.path(PART)).unwrap().is_symlink());
    assert!(fs::symlink_metadata(t.path(ONE_SHOT)).unwrap().is_symlink());
}

#[tokio::test]
async fn a_stale_partial_folder_follows_platform_cleanup_policy() {
    const FOLDER: &str = ".serv-upload-x.part";
    let t = server("1s", true, |root| {
        let dir = root.join(FOLDER);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("old.txt"), b"old").unwrap();
        fs::write(root.join(PART), b"partial file").unwrap();
        fs::write(root.join("visible.txt"), b"visible").unwrap();
    })
    .await;
    assert!(gone(&t.path(PART)).await, "the sweeper must run");
    #[cfg(unix)]
    assert!(
        gone(&t.path(FOLDER)).await,
        "the stale partial folder must be removed"
    );
    #[cfg(not(unix))]
    {
        assert!(
            !gone(&t.path(FOLDER)).await,
            "the stale partial folder must stay on disk"
        );
        assert_eq!(fs::read(t.path(FOLDER).join("old.txt")).unwrap(), b"old");
    }

    let listing = t.get("/__serv/api/list?path=/&hidden=1").await;
    assert_eq!(listing.status(), reqwest::StatusCode::OK);
    let listing: serde_json::Value = listing.json().await.unwrap();
    let entries = listing["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "listed: {listing}");
    assert_eq!(entries[0]["name"], "visible.txt");
    assert_eq!(
        t.get(&format!("/{FOLDER}/old.txt")).await.status(),
        reqwest::StatusCode::NOT_FOUND
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_partial_folder_symlink_is_left_alone() {
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("keep.txt"), b"keep").unwrap();
    let t = server("1s", true, |root| {
        std::os::unix::fs::symlink(outside.path(), root.join(".serv-upload-x.part")).unwrap();
        fs::write(root.join(PART), b"old").unwrap();
    })
    .await;
    assert!(gone(&t.path(PART)).await);
    assert!(
        fs::symlink_metadata(t.path(".serv-upload-x.part"))
            .unwrap()
            .is_symlink()
    );
    assert!(outside.path().join("keep.txt").exists());
}
