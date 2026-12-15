//! Shared state handed to every handler.

use std::fs;
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use tokio::sync::Semaphore;

use crate::access::{Access, Users};
use crate::archive::ZipCache;
use crate::config::Config;
use crate::dav::locks::Locks;
use crate::files::hash::Hashes;
use crate::layers::headers::ResponseHeaders;
use crate::layers::log::AccessLog;
use crate::livereload::Reload;
use crate::media::Media;
use crate::names::NameFilter;
use crate::safe_path::{self, ResolveOpts, Root};
use crate::search::Search;
use crate::thumbs::Thumbs;
use crate::write::{Partials, TargetLocks};

/// Maximum simultaneous ZIP entry and folder download streams per server.
const MAX_STREAMS: usize = 16;

/// Maximum dangling symlink hops followed while locating a configured cache directory.
const MAX_CACHE_SYMLINKS: usize = 40;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    /// The canonical root: the served folder, or the one served file.
    pub root: Arc<Root>,
    /// Names and reserved paths that are never listed or served.
    pub names: Arc<NameFilter>,
    /// The `--header` values, added to every response.
    pub headers: Arc<ResponseHeaders>,
    /// The request log, or `None` when it is off or silenced.
    pub log: Option<Arc<AccessLog>>,
    /// The first IP address the server is bound to (the real port when `-p 0`). `None` when it
    /// listens only on Unix sockets.
    pub local_addr: Option<SocketAddr>,
    pub ffmpeg: Option<PathBuf>,
    pub ffprobe: Option<PathBuf>,
    pub media: Media,
    pub thumbs: Arc<Thumbs>,
    pub search: Arc<Search>,
    pub zip: Arc<ZipCache>,
    pub(crate) archive_streams: Arc<Semaphore>,
    pub hashes: Arc<Hashes>,
    pub reload: Arc<Reload>,
    /// Every login. Empty when no user is defined.
    pub users: Arc<Users>,
    /// Who may do what, built from the write flags.
    pub access: Arc<Access>,
    /// The partial files of resumable uploads, and their write locks.
    pub partials: Arc<Partials>,
    /// Per-target locks shared by all upload and edit routes.
    pub target_locks: Arc<TargetLocks>,
    /// The WebDAV write locks, in memory.
    pub locks: Arc<Locks>,
}

impl AppState {
    pub fn new(mut config: Config, local_addr: impl Into<Option<SocketAddr>>) -> Result<AppState> {
        let root = Root::new(&config.root)
            .with_context(|| format!("cannot open {}", config.root.display()))?;
        let users = Arc::new(config.users()?);
        let access = Arc::new(config.access()?);
        let mut names = config.names()?;
        if root.file.is_none() {
            match cache_location(&config.cache_dir) {
                Ok(cache) => {
                    if let Some(real) = root.rel_of(&cache) {
                        names.hide_cache(real.to_path_buf());
                    }
                    // Keep using the resolved location if the configured link changes later.
                    config.cache_dir = cache;
                }
                Err(error) if config.thumbs => {
                    tracing::warn!(path = %config.cache_dir.display(), %error, "cannot locate thumbnail cache, disabling thumbnails");
                    config.thumbs = false;
                }
                Err(_) => {}
            }
        }
        let thumbs = Arc::new(Thumbs::new(&config));
        // The thumbnail subdirectory can itself be a symlink into the served tree.
        if root.file.is_none()
            && let Ok(cache) = std::path::absolute(thumbs.dir())
            && let Ok(real) = safe_path::real_of_new(&root, &cache)
            && !names.hides_real(&real)
        {
            names.hide_cache(real);
        }
        if names.has_hidden_cache() {
            tracing::info!("thumbnail cache is inside the served folder and is hidden");
        }
        let names = Arc::new(names);
        let headers = Arc::new(config.headers()?);
        let log = AccessLog::new(&config)?.map(Arc::new);
        Ok(AppState {
            users,
            access,
            root: Arc::new(root),
            names: names.clone(),
            headers,
            log,
            local_addr: local_addr.into(),
            ffmpeg: which::which("ffmpeg").ok(),
            ffprobe: which::which("ffprobe").ok(),
            media: Media::default(),
            thumbs,
            search: Arc::new(Search::new(&config, names.clone())),
            zip: Arc::new(ZipCache::new(&config)),
            archive_streams: Arc::new(Semaphore::new(MAX_STREAMS)),
            hashes: Arc::new(Hashes::new()),
            reload: Arc::new(Reload::new(&config, names.clone())),
            partials: Arc::new(Partials::new(config.conn_limits.max_partial_slots)),
            target_locks: Arc::default(),
            locks: Arc::new(Locks::new()),
            config: Arc::new(config),
        })
    }

    /// Whether folder listings, search, sizes and folder downloads are on: `-d` is not `false`
    /// and the root is a folder, not one file.
    pub fn listings_on(&self) -> bool {
        self.config.show_dir && self.root.file.is_none()
    }

    /// Path-resolution options for reads.
    pub fn resolve_opts(&self) -> ResolveOpts {
        ResolveOpts {
            names: self.names.clone(),
            follow_external_symlinks: self.config.follow_external_symlinks,
        }
    }
}

/// Resolves a configured cache path without creating its missing directories. An existing
/// symlink with a missing target still supplies a destination that can be reserved at startup.
fn cache_location(path: &Path) -> io::Result<PathBuf> {
    let mut path = std::path::absolute(path)?;
    let mut missing = Vec::new();
    let mut links = 0;
    loop {
        match fs::canonicalize(&path) {
            Ok(mut real) => {
                real.extend(missing.into_iter().rev());
                return Ok(real);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                match fs::symlink_metadata(&path) {
                    Ok(_) => {
                        if links == MAX_CACHE_SYMLINKS {
                            return Err(io::Error::other("too many symlinks in cache path"));
                        }
                        let target = fs::read_link(&path)?;
                        path.pop();
                        path.push(target);
                        links += 1;
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {
                        let name = path.file_name().ok_or(error)?;
                        missing.push(name.to_os_string());
                        path.pop();
                    }
                    Err(error) => return Err(error),
                }
            }
            Err(error) => return Err(error),
        }
    }
}
