//! Integration-test harness: a real server on 127.0.0.1:0 over a fresh temp root.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serv::config::Config;

/// Checks the answer to a request whose body the server refuses without reading it all: the
/// status when it arrives, or a send error. A server that replies early and closes while the
/// client is still writing makes Windows abort the send (os error 10053) before the reply is
/// read, and Linux and macOS may do the same on a reset, so an error here is not a failure.
/// What the refusal left behind is the caller's to check.
pub fn assert_refused(
    sent: Result<reqwest::Response, reqwest::Error>,
    want: reqwest::StatusCode,
    what: &str,
) {
    if let Ok(r) = sent {
        assert_eq!(r.status(), want, "{what}");
    }
}

/// Every file and folder under `dir`, `dir` included, with a file's bytes and the time of the
/// last change. Equal before and after a request shows that it created and changed nothing.
pub fn snapshot(dir: &Path) -> BTreeMap<PathBuf, (Option<Vec<u8>>, SystemTime)> {
    let mut out = BTreeMap::new();
    let mut paths = vec![dir.to_path_buf()];
    while let Some(path) = paths.pop() {
        let meta = std::fs::symlink_metadata(&path).expect("stat");
        let bytes = if meta.is_dir() {
            let entries = std::fs::read_dir(&path).expect("read folder");
            paths.extend(entries.map(|e| e.expect("entry").path()));
            None
        } else {
            Some(std::fs::read(&path).expect("read file"))
        };
        out.insert(path, (bytes, meta.modified().expect("mtime")));
    }
    out
}

pub struct TestServer {
    /// Base URL without a trailing slash, like `http://127.0.0.1:54321`.
    pub url: String,
    pub root: tempfile::TempDir,
    pub cache: tempfile::TempDir,
    pub client: reqwest::Client,
}

/// Spawns a server on 127.0.0.1:0 with `Config::for_root(<temp root>)`, a temp `cache_dir`,
/// and whatever `f` changes.
pub async fn spawn(f: impl FnOnce(&mut Config)) -> TestServer {
    let root = tempfile::tempdir().expect("temp root");
    let cache = tempfile::tempdir().expect("temp cache");
    let mut config = Config::for_root(root.path());
    config.cache_dir = cache.path().to_path_buf();
    f(&mut config);
    config.validate().expect("test config must validate");
    let scheme = config.scheme();
    let listeners = serv::server::bind(&config).await.expect("bind 127.0.0.1:0");
    let addr = listeners[0].local_addr().expect("local addr");
    tokio::spawn(async move {
        if let Err(e) = serv::serve_all(listeners, config).await {
            eprintln!("test server exited: {e:#}");
        }
    });
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("reqwest client");
    TestServer {
        url: format!("{scheme}://{addr}"),
        root,
        cache,
        client,
    }
}

impl TestServer {
    /// Writes `bytes` to `rel` under the root, creating parent folders.
    pub fn write(&self, rel: &str, bytes: &[u8]) {
        let path = self.path(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent");
        }
        std::fs::write(path, bytes).expect("write test file");
    }

    /// Creates the folder `rel` under the root, with parents.
    pub fn mkdir(&self, rel: &str) {
        std::fs::create_dir_all(self.path(rel)).expect("mkdir");
    }

    /// The filesystem path of `rel` under the root.
    pub fn path(&self, rel: &str) -> std::path::PathBuf {
        self.root.path().join(rel.trim_start_matches('/'))
    }

    /// `url` + `path`; `path` should start with `/`.
    pub fn at(&self, path: &str) -> String {
        format!("{}{path}", self.url)
    }

    pub async fn get(&self, path: &str) -> reqwest::Response {
        self.client.get(self.at(path)).send().await.expect("GET")
    }

    pub fn root_path(&self) -> &Path {
        self.root.path()
    }
}
