//! Integration-test harness: a real server on 127.0.0.1:0 over a fresh temp root.
#![allow(dead_code)]

use std::path::Path;

use serv::config::Config;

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
    let listener = tokio::net::TcpListener::bind((config.address, 0))
        .await
        .expect("bind 127.0.0.1:0");
    let addr = listener.local_addr().expect("local addr");
    tokio::spawn(async move {
        if let Err(e) = serv::serve(listener, config).await {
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
