//! A server over several roots, for the `multi_root*` tests: `common::spawn` with a top level.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use serv::config::Config;

/// A temp folder holding the folders `dirs`, and its canonical path.
pub fn tree(dirs: &[&str]) -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().expect("temp roots");
    let base = tmp.path().canonicalize().expect("canonical temp folder");
    for dir in dirs {
        std::fs::create_dir_all(base.join(dir)).expect("create folder");
    }
    (tmp, base)
}

/// A config serving the folders `roots` of `base`, each called by its own name.
pub fn config(base: &Path, roots: &[&str]) -> Config {
    let paths: Vec<PathBuf> = roots.iter().map(|r| base.join(r)).collect();
    let specs: Vec<(Option<&str>, &Path)> = paths.iter().map(|p| (None, p.as_path())).collect();
    Config::for_roots(&specs)
}

pub struct RootsServer {
    /// Base URL without a trailing slash.
    pub url: String,
    /// Canonical; holds the roots and whatever else a test puts beside them.
    pub base: PathBuf,
    pub cache: tempfile::TempDir,
    pub client: reqwest::Client,
    _tmp: tempfile::TempDir,
}

/// Serves `config` on 127.0.0.1:0 and returns the base URL. Called again with the same folders,
/// it stands for a restart.
pub async fn serve(config: Config) -> String {
    config.validate().expect("test config must validate");
    let scheme = config.scheme();
    let listeners = serv::server::bind(&config).await.expect("bind 127.0.0.1:0");
    let addr = listeners[0].local_addr().expect("local addr");
    tokio::spawn(async move {
        if let Err(e) = serv::serve_all(listeners, config).await {
            eprintln!("test server exited: {e:#}");
        }
    });
    format!("{scheme}://{addr}")
}

/// Makes the folders `roots` in a temp folder outside the repo and serves them on 127.0.0.1:0.
/// `f` gets that folder to add files to, and the config to change, before startup.
pub async fn spawn_roots(roots: &[&str], f: impl FnOnce(&Path, &mut Config)) -> RootsServer {
    let (tmp, base) = tree(roots);
    let cache = tempfile::tempdir().expect("temp cache");
    let mut config = config(&base, roots);
    config.cache_dir = cache.path().to_path_buf();
    f(&base, &mut config);
    let url = serve(config).await;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("reqwest client");
    RootsServer {
        url,
        base,
        cache,
        client,
        _tmp: tmp,
    }
}

impl RootsServer {
    /// The filesystem path of `rel`, which starts with a root's folder name.
    pub fn path(&self, rel: &str) -> PathBuf {
        self.base.join(rel.trim_start_matches('/'))
    }

    pub async fn get(&self, path: &str) -> reqwest::Response {
        let url = format!("{}{path}", self.url);
        self.client.get(url).send().await.expect("GET")
    }
}

/// What an archive in `format` holds: entry name to bytes. Folders end with `/` and are empty.
pub fn unpack(format: &str, bytes: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut put = |name: String, data: Vec<u8>| {
        assert!(out.insert(name, data).is_none(), "an entry is in twice");
    };
    if format == "zip" {
        let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).expect("valid zip");
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i).expect("entry");
            let mut data = Vec::new();
            entry.read_to_end(&mut data).expect("read entry");
            put(entry.name().expect("utf-8 name").into_owned(), data);
        }
        return out;
    }
    let mut plain = Vec::new();
    if format == "tar" {
        plain.extend_from_slice(bytes);
    } else {
        flate2::read::GzDecoder::new(bytes)
            .read_to_end(&mut plain)
            .expect("valid gzip");
    }
    let mut tar = tar::Archive::new(Cursor::new(plain));
    for entry in tar.entries().expect("valid tar") {
        let mut entry = entry.expect("entry");
        let name = entry.path().expect("path").to_string_lossy().into_owned();
        let mut data = Vec::new();
        entry.read_to_end(&mut data).expect("read entry");
        put(name, data);
    }
    out
}
