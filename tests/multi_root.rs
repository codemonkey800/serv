//! A server over several folders under one top level.

mod common;
mod multi_root_common;

use multi_root_common::{config, spawn_roots, tree};
use reqwest::StatusCode;
use serde_json::{Value, json};
use serv::safe_path::PathError;
use serv::state::AppState;

async fn json_of(response: reqwest::Response) -> Value {
    assert_eq!(response.status(), StatusCode::OK);
    response.json().await.expect("JSON")
}

#[tokio::test]
async fn info_says_multi_root_and_calls_the_top_serv() {
    let server = spawn_roots(&["A", "B"], |_, c| c.write = true).await;
    let info = json_of(server.get("/__serv/api/info").await).await;
    assert_eq!(info["multiRoot"], true);
    assert_eq!(info["rootName"], "serv");
    assert_eq!(info["file"], Value::Null);
    // The top level is read-only whatever the flags; the roots can be written.
    assert_eq!(info["can"], json!(["read"]));
    assert_eq!(info["writable"], true);
}

#[tokio::test]
async fn info_has_no_multi_root_key_for_one_path() {
    let server = common::spawn(|c| c.write = true).await;
    let info = json_of(server.get("/__serv/api/info").await).await;
    let info = info.as_object().expect("an object");
    assert!(!info.contains_key("multiRoot"), "{info:?}");
    let folder = server.root_path().canonicalize().unwrap();
    let folder = folder.file_name().unwrap().to_str().unwrap();
    assert_eq!(info["rootName"], folder);
    assert_eq!(info["can"].as_array().unwrap().len(), 6);
}

#[tokio::test]
async fn the_cache_is_hidden_only_in_the_root_that_holds_it() {
    let (_tmp, base) = tree(&["A/cache", "B/cache"]);
    let mut config = config(&base, &["A", "B"]);
    config.cache_dir = base.join("B/cache");
    let state = AppState::new(config, None).unwrap();
    let opts = state.resolve_opts();
    state.roots.resolve("/A/cache", &opts).unwrap();
    for hidden in ["/B/cache", "/B/cache/thumbs"] {
        let found = state.roots.resolve(hidden, &opts);
        assert_eq!(found.unwrap_err(), PathError::NotFound, "{hidden}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn trash_makes_a_trash_folder_in_every_root() {
    let server = spawn_roots(&["A", "B"], |_, c| {
        c.write = true;
        c.trash = true;
    })
    .await;
    // An answered request means the startup work is done.
    server.get("/__serv/api/info").await;
    for root in ["A", "B"] {
        assert!(server.path(root).join(".serv-trash").is_dir(), "{root}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn startup_fails_when_one_roots_trash_cannot_be_made() {
    let (_tmp, base) = tree(&["A", "B"]);
    let cache = tempfile::tempdir().unwrap();
    std::fs::write(base.join("B/.serv-trash"), b"mine").unwrap();
    let mut config = config(&base, &["A", "B"]);
    config.cache_dir = cache.path().to_path_buf();
    config.write = true;
    config.trash = true;
    let error = AppState::new(config, None).err().expect("startup passed");
    let message = format!("{error:#}");
    let root = base.join("B").display().to_string();
    assert!(
        message.contains(&format!("cannot prepare the trash folder of {root}")),
        "{message}"
    );
    assert_eq!(std::fs::read(base.join("B/.serv-trash")).unwrap(), b"mine");
}
