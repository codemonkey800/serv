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
use crate::safe_path::ResolveOpts;
use crate::search::Search;
use crate::thumbs::{Thumbs, cache_location};
use crate::write::{Partials, TargetLocks};

/// Maximum simultaneous ZIP entry and folder download streams per server.
const MAX_STREAMS: usize = 16;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    /// Everything served: one root, or several folders under a virtual top level.
    pub roots: Arc<Roots>,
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
        // With a top level a reservation is kept under its root's name.
        let name_of = |mount: &Mount| roots.has_top().then(|| mount.name.clone());
        let users = Arc::new(config.users()?);
        let access = Arc::new(config.access()?);
        let auth_header = config.auth_header()?.map(Arc::new);
        let mut names = config.names()?;
        let cache = cache_location(&config.cache_dir);
        if let Ok(cache) = &cache {
            if roots.file().is_none() {
                for mount in roots.mounts() {
                    let canon = &mount.root.canon;
                    if let Some(real) = cache_relative_to(canon, cache) {
                        let case_modes = cache_case_modes(canon, &real);
                        let name = name_of(mount);
                        names.hide_cache(real, name.as_deref(), canon, case_modes);
                    }
                }
            }
            // Use the same location for reservations and cache I/O.
            config.cache_dir.clone_from(cache);
        }
        let thumbs = Arc::new(Thumbs::with_cache_base(&config, cache));
        config.thumbs = thumbs.enabled();
        // The thumbnail subdirectory can itself be a symlink into the served tree.
        if roots.file().is_none()
            && let Ok(cache) = cache_location(thumbs.dir())
        {
            for mount in roots.mounts() {
                let canon = &mount.root.canon;
                if let Some(real) = cache_relative_to(canon, &cache)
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

/// Canonicalization can retain different spellings for the same directory. Check the
/// existing ancestors by identity when the spelling differs, including for a future cache.
fn cache_relative_to(root: &Path, cache: &Path) -> Option<PathBuf> {
    if let Ok(rel) = cache.strip_prefix(root) {
        return Some(rel.to_path_buf());
    }
    let same_dir = directory_identity(root).ok()?;
    let ancestor = cache
        .ancestors()
        .find(|path| directory_identity(path).is_ok_and(|id| id == same_dir))?;
    cache.strip_prefix(ancestor).ok().map(Path::to_path_buf)
}

#[cfg(unix)]
fn directory_identity(path: &Path) -> io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;

    let meta = fs::metadata(path)?;
    if !meta.is_dir() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    Ok((meta.dev(), meta.ino()))
}

#[cfg(windows)]
fn directory_identity(path: &Path) -> io::Result<same_file::Handle> {
    if !fs::metadata(path)?.is_dir() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    same_file::Handle::from_path(path)
}

#[cfg(not(any(unix, windows)))]
fn directory_identity(_: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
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

#[cfg(all(test, unix))]
mod cache_tests {
    use super::*;

    #[test]
    fn an_equivalent_existing_ancestor_supplies_the_missing_cache_path() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Share");
        let alias = tmp.path().join("alternate");
        fs::create_dir(&root).unwrap();
        std::os::unix::fs::symlink(&root, &alias).unwrap();
        // Exercise the identity fallback even where canonicalize removes every alias.
        let cache = alias.join("missing/thumbs");
        assert_eq!(
            cache_relative_to(&root, &cache),
            Some("missing/thumbs".into())
        );
        fs::create_dir_all(&cache).unwrap();
        assert_eq!(
            cache_relative_to(&root, &cache),
            Some("missing/thumbs".into())
        );
        let other = tmp.path().join("share2");
        fs::create_dir(&other).unwrap();
        assert_eq!(
            cache_relative_to(&root, &other.join("missing/thumbs")),
            None
        );
    }
}
