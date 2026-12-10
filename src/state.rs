//! Shared state handed to every handler.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result};

use crate::access::{Access, Users};
use crate::archive::ZipCache;
use crate::config::Config;
use crate::files::hash::Hashes;
use crate::livereload::Reload;
use crate::safe_path::Root;
use crate::search::Search;
use crate::thumbs::Thumbs;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    /// The canonical root folder.
    pub root: Arc<Root>,
    /// The first IP address the server is bound to (the real port when `-p 0`). `None` when it
    /// listens only on Unix sockets.
    pub local_addr: Option<SocketAddr>,
    pub ffmpeg: Option<PathBuf>,
    pub ffprobe: Option<PathBuf>,
    pub thumbs: Arc<Thumbs>,
    pub search: Arc<Search>,
    pub zip: Arc<ZipCache>,
    pub hashes: Arc<Hashes>,
    pub reload: Arc<Reload>,
    /// Every login. Empty when no user is defined.
    pub users: Arc<Users>,
    /// Who may do what, built from the write flags.
    pub access: Arc<Access>,
}

impl AppState {
    pub fn new(config: Config, local_addr: impl Into<Option<SocketAddr>>) -> Result<AppState> {
        let canon = std::fs::canonicalize(&config.root)
            .with_context(|| format!("cannot open root folder {}", config.root.display()))?;
        let users = Arc::new(config.users()?);
        let access = Arc::new(config.access());
        Ok(AppState {
            users,
            access,
            root: Arc::new(Root { canon }),
            local_addr: local_addr.into(),
            ffmpeg: which::which("ffmpeg").ok(),
            ffprobe: which::which("ffprobe").ok(),
            thumbs: Arc::new(Thumbs::new(&config)),
            search: Arc::new(Search::new(&config)),
            zip: Arc::new(ZipCache::new(&config)),
            hashes: Arc::new(Hashes::new()),
            reload: Arc::new(Reload::new(&config)),
            config: Arc::new(config),
        })
    }
}
