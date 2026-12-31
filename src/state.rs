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
use crate::layers::auth_header::AuthHeader;
use crate::layers::headers::ResponseHeaders;
use crate::layers::log::AccessLog;
use crate::livereload::Reload;
use crate::media::Media;
use crate::names::{self, NameFilter};
use crate::roots::{Mount, Roots};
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
    /// Everything served: one root, or several folders under a virtual top level.
    pub roots: Arc<Roots>,
    /// The first of `roots`: the served folder, or the one served file, when there is one root.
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
    /// The header a trusted proxy names the caller in, or `None` without `--auth-header`.
    pub auth_header: Option<Arc<AuthHeader>>,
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
        let roots = config.roots()?;
        let root = roots.mounts()[0].root.clone();
        // With a top level a reservation is kept under its root's name.
        let name_of = |mount: &Mount| roots.has_top().then(|| mount.name.clone());
        let users = Arc::new(config.users()?);
        let access = Arc::new(config.access()?);
        let auth_header = config.auth_header()?.map(Arc::new);
        let mut names = config.names()?;
        if roots.file().is_none() {
            match cache_location(&config.cache_dir) {
                Ok(cache) => {
                    for mount in roots.mounts() {
                        let canon = &mount.root.canon;
                        if let Some(real) = mount.root.rel_of(&cache) {
                            let case_modes = cache_case_modes(canon, real);
                            let name = name_of(mount);
                            names.hide_cache(
                                real.to_path_buf(),
                                name.as_deref(),
                                canon,
                                case_modes,
                            );
                        }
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
        if roots.file().is_none()
            && let Ok(cache) = std::path::absolute(thumbs.dir())
        {
            for mount in roots.mounts() {
                let canon = &mount.root.canon;
                if let Ok(real) = safe_path::real_of_new(&mount.root, &cache)
                    && !names.hides_path(canon, &canon.join(&real))
                {
                    let case_modes = cache_case_modes(canon, &real);
                    names.hide_cache(real, name_of(mount).as_deref(), canon, case_modes);
                }
            }
        }
        if names.has_hidden_cache() {
            tracing::info!("thumbnail cache is inside the served folder and is hidden");
        }
        // Made before the reservation below, so a new trash is hidden from the first request.
        #[cfg(unix)]
        if roots.file().is_none() && config.trash {
            for mount in roots.mounts() {
                let canon = &mount.root.canon;
                crate::write::trash::ensure(canon).with_context(|| {
                    format!("cannot prepare the trash folder of {}", canon.display())
                })?;
            }
        }
        // An existing trash is hidden by its path as well as its name, with or without any
        // flag. This comes after the message above, which is about the cache alone.
        if roots.file().is_none() {
            for mount in roots.mounts() {
                let canon = &mount.root.canon;
                if fs::symlink_metadata(canon.join(names::TRASH_DIR)).is_ok_and(|m| m.is_dir()) {
                    names.hide_trash(name_of(mount).as_deref(), canon);
                }
            }
        }
        let names = Arc::new(names);
        let roots = Arc::new(roots);
        let headers = Arc::new(config.headers()?);
        let log = AccessLog::new(&config)?.map(Arc::new);
        Ok(AppState {
            users,
            auth_header,
            access,
            root: Arc::new(root),
            roots: roots.clone(),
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
            reload: Arc::new(Reload::new(&config, &roots, names.clone())),
            partials: Arc::new(Partials::new(config.conn_limits.max_partial_slots)),
            target_locks: Arc::default(),
            locks: Arc::new(Locks::new()),
            config: Arc::new(config),
        })
    }

    /// Whether folder listings, search, sizes and folder downloads are on: `-d` is not `false`
    /// and the root is a folder, not one file.
    pub fn listings_on(&self) -> bool {
        self.config.show_dir && self.roots.file().is_none()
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
                // A trailing separator makes symlink_metadata follow the final symlink.
                #[cfg(unix)]
                if let Some(name) = path.file_name() {
                    path = path.with_file_name(name);
                }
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

/// Record the lookup mode of each enclosing directory. Missing directories inherit the
/// lookup mode of the deepest existing directory.
fn cache_case_modes(root: &Path, real: &Path) -> Vec<bool> {
    let mut parent = root.to_path_buf();
    let mut case_insensitive = false;
    real.components()
        .map(|component| {
            let child = parent.join(component);
            if parent.is_dir() {
                case_insensitive = alternate_case_resolves(&child)
                    .unwrap_or_else(|| directory_is_case_insensitive(&parent));
            }
            parent = child;
            case_insensitive
        })
        .collect()
}

/// Probe lookup inside an existing directory without creating the cache.
fn directory_is_case_insensitive(parent: &Path) -> bool {
    for entry in fs::read_dir(parent).into_iter().flatten().flatten() {
        if let Some(insensitive) = alternate_case_resolves(&entry.path()) {
            return insensitive;
        }
    }
    // An empty parent can have different lookup rules from its own parent. Probe inside it
    // when writable and fall back to its own spelling for read-only directories.
    let probe = parent.join(format!(".serv-case-probe-{:032x}", rand::random::<u128>()));
    if let Ok(file) = fs::File::create_new(&probe) {
        drop(file);
        let insensitive = alternate_case_resolves(&probe);
        if let Err(error) = fs::remove_file(&probe) {
            tracing::warn!(path = %probe.display(), %error, "cannot remove cache case probe");
        }
        if let Some(insensitive) = insensitive {
            return insensitive;
        }
    }
    parent
        .ancestors()
        .find_map(alternate_case_resolves)
        .unwrap_or(cfg!(windows))
}

fn alternate_case_resolves(path: &Path) -> Option<bool> {
    let name = path.file_name()?;
    let mut alternate = name.to_os_string();
    alternate.make_ascii_uppercase();
    if alternate == name {
        alternate.make_ascii_lowercase();
    }
    if alternate == name {
        return None;
    }
    let original = fs::symlink_metadata(path).ok()?;
    if original.is_symlink() {
        return None;
    }
    let alternate = path.with_file_name(alternate);
    match fs::symlink_metadata(&alternate) {
        Ok(other) => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if original.dev() == other.dev() && original.ino() == other.ino() {
                    return Some(true);
                }
            }
            #[cfg(not(unix))]
            {
                if other.is_symlink() {
                    return Some(false);
                }
                if fs::canonicalize(path).ok()? == fs::canonicalize(&alternate).ok()? {
                    return Some(true);
                }
            }
            // Some virtual filesystems assign different identities to alternate spellings.
            // A successful lookup without its own directory entry is still an alias.
            let alternate_name = alternate.file_name()?;
            let entries = fs::read_dir(path.parent()?).ok()?;
            for entry in entries {
                if entry.ok()?.file_name() == alternate_name {
                    return Some(false);
                }
            }
            Some(true)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Some(false),
        Err(_) => None,
    }
}
