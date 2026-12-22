//! `--trash-expiry`: a background task removes the items of `.serv-trash` once the time in their
//! name is that old, and nothing else.
#![cfg(unix)]

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use common::{TestServer, spawn};
use reqwest::StatusCode;
use serde_json::json;
use serv::config::Config;
use time::OffsetDateTime;
use time::macros::format_description;

const HOUR: Duration = Duration::from_secs(3600);

/// The path of an item folder deleted `age` ago, below the root.
fn item(age: Duration) -> String {
    let format = format_description!("[year][month][day]T[hour][minute][second]Z");
    let made = OffsetDateTime::from(SystemTime::now() - age);
    let stamp = made.format(format).expect("format");
    format!(".serv-trash/{stamp}-0123456789abcdef")
}

/// Puts `docs/a.txt` into the item folder `item` of `root`.
fn plant(root: &Path, item: &str) {
    let docs = root.join(item).join("docs");
    fs::create_dir_all(&docs).unwrap();
    fs::write(docs.join("a.txt"), b"trashed").unwrap();
}

/// A server that has answered once, so it is up: `spawn` returns before it is. `f` runs before
/// that, so it can plant files under the root.
async fn server(f: impl FnOnce(&mut Config)) -> TestServer {
    let t = spawn(f).await;
    t.get("/__serv/api/info").await;
    t
}

async fn gone(path: &Path) -> bool {
    for _ in 0..200 {
        if fs::symlink_metadata(path).is_err() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

/// What the trash of `t` holds.
fn items(t: &TestServer) -> Vec<PathBuf> {
    fs::read_dir(t.path(".serv-trash"))
        .expect("the trash folder")
        .map(|e| e.unwrap().path())
        .collect()
}

#[tokio::test]
async fn an_expired_item_goes_at_startup_and_a_fresh_one_stays() {
    let (old, fresh) = (item(2 * HOUR), item(Duration::ZERO));
    let t = server(|c| {
        c.write = true;
        c.trash = true;
        c.trash_expiry = Some("1h".to_owned());
        plant(&c.root, &old);
        plant(&c.root, &fresh);
    })
    .await;
    assert!(gone(&t.path(&old)).await, "an expired item must be removed");
    assert!(t.path(&format!("{fresh}/docs/a.txt")).is_file());
}

#[tokio::test]
async fn a_deleted_file_is_removed_once_it_passes_the_expiry() {
    // The time in an item's name is cut to the second, so up to a second of the retention is
    // gone when it is made: 3s leaves the item there for at least 2s.
    let t = server(|c| {
        c.write = true;
        c.trash = true;
        c.trash_expiry = Some("3s".to_owned());
    })
    .await;
    t.write("a.txt", b"soon gone");

    let r = t
        .client
        .post(t.at("/__serv/api/fs/delete"))
        .header("X-Serv-Write", "1")
        .json(&json!({ "path": "/a.txt", "recursive": false }))
        .send()
        .await
        .expect("POST delete");
    assert_eq!(r.status(), StatusCode::OK);

    let found = items(&t);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].join("a.txt").is_file());
    assert!(gone(&found[0]).await, "the item must expire after 3s");
    assert!(t.path(".serv-trash").is_dir());
}

#[tokio::test]
async fn the_purge_runs_with_no_write_allowed() {
    let old = item(2 * HOUR);
    let t = server(|c| {
        c.trash = true;
        c.trash_expiry = Some("1h".to_owned());
        plant(&c.root, &old);
    })
    .await;
    assert!(gone(&t.path(&old)).await);
}

#[tokio::test]
async fn without_trash_an_old_item_stays_and_is_hidden() {
    let old = item(1000 * 24 * HOUR);
    let t = server(|c| {
        c.write = true;
        plant(&c.root, &old);
    })
    .await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(t.path(&format!("{old}/docs/a.txt")).is_file());
    let r = t.get(&format!("/{old}/docs/a.txt")).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn what_serv_did_not_put_there_survives_the_purge() {
    let old = item(2 * HOUR);
    let t = server(|c| {
        c.trash = true;
        c.trash_expiry = Some("1s".to_owned());
        plant(&c.root, &old);
        fs::write(c.root.join(".serv-trash/keep.txt"), b"keep").unwrap();
    })
    .await;
    assert!(gone(&t.path(&old)).await);
    // Give later ticks the chance to wrongly remove it.
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(fs::read(t.path(".serv-trash/keep.txt")).unwrap(), b"keep");
}
