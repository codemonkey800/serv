//! What serv serves: one root, as `serv PATH` always has, or several folders under a virtual
//! top level (`/`), each reached as `/<name>/…`.
//!
//! With several roots a root-relative path is *virtual* (`Videos/a/b`, a "vrel"): rules, lock
//! keys and reservations speak it, and [`Roots::rel_of`] and [`Roots::fs_path`] convert it from
//! and to the filesystem. With one root it is the plain root-relative path, and every method here
//! is the [`safe_path`] function of the same name.
//!
//! Confinement is per root: a request names one root and can't leave it, so a link into another
//! root is an external link like any other.
//!
//! Everything is synchronous; async callers wrap these calls in `spawn_blocking`.

use std::borrow::Cow;
use std::ffi::OsStr;
use std::fs::{self, Metadata};
use std::io;
use std::path::{Component, Path, PathBuf};

use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use unicode_normalization::UnicodeNormalization;

use crate::access::ReadFilter;
use crate::names::{Excluded, NameFilter};
use crate::safe_path::{self, PathError, ResolveOpts, Resolved, Root, RuleFolderError};

/// What the virtual top level is called wherever it needs a name (`info.rootName`).
pub const TOP_NAME: &str = "serv";

/// One served folder under the top level.
#[derive(Debug, Clone)]
pub struct Mount {
    /// The URL segment. Empty for the single root, which adds no segment.
    pub name: String,
    /// Canonical; `root.file` is always `None` under a top level.
    pub root: Root,
}

/// Everything serv serves.
#[derive(Debug, Clone)]
pub struct Roots {
    /// In command-line order; exactly one without a top level.
    mounts: Vec<Mount>,
    top: bool,
}

/// One root as the operator gave it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spec {
    /// `None`: the root is called by its path's last component.
    pub name: Option<String>,
    pub path: PathBuf,
}

/// The optional routes that take a name a root then can't have.
#[derive(Debug, Clone, Copy, Default)]
pub struct Reserved {
    pub webdav: bool,
    pub robots: bool,
}

const RENAME: &str = "as NAME=PATH (or with `name` in the config file)";

/// Why the PATHs can't be served.
#[derive(Debug, thiserror::Error)]
pub enum RootError {
    #[error(
        "{arg} is both a path and NAME=PATH for the path {path}: write {as_path} to serve {arg}, \
         or {as_name} to serve {path} as {name:?}"
    )]
    Ambiguous {
        arg: String,
        name: String,
        path: String,
        as_path: String,
        as_name: String,
    },
    #[error(
        "{0} has no path after `=`: write NAME=PATH, or ./{0} for a file or folder of that name"
    )]
    EmptyPath(String),
    #[error("{path} does not exist{hint}")]
    Missing { path: String, hint: String },
    #[error("{0} is not a folder or a regular file")]
    NotServable(String),
    #[error("cannot open {path}: {error}")]
    Io { path: String, error: io::Error },
    #[error(
        "{0} is a file, and several or named PATHs must all be folders: serve the file alone \
         and without a name, or serve its folder"
    )]
    File(String),
    #[error("{0} has no last component to be called by: name it, {RENAME}")]
    NeedsName(String),
    #[error(
        "{name:?} can't name the folder {path}: a name is UTF-8, 1 to 255 bytes, not `.` or \
         `..`, with no `/`, `\\` or control character (nor `:` on Windows). Name it, {RENAME}"
    )]
    BadName { name: String, path: String },
    #[error(
        "{name:?} can't name the folder {path}: serv answers /{name} itself{with}. Give the \
         folder another name, {RENAME}"
    )]
    Reserved {
        name: String,
        path: String,
        with: &'static str,
    },
    #[error(
        "{name:?} can't name the folder {path}: {why}, so nothing could reach it. Give the \
         folder another name, {RENAME}"
    )]
    Filtered {
        name: String,
        path: String,
        why: &'static str,
    },
    #[error(
        "{first} and {second} would be served as {first_name:?} and {second_name:?}, which \
         clients can't tell apart. Give one of them another name, {RENAME}"
    )]
    Clash {
        first: String,
        second: String,
        first_name: String,
        second_name: String,
    },
    #[error("{first} and {second} are the same folder: give it once")]
    SameFolder { first: String, second: String },
    #[error(
        "{inner} is inside {outer}: its files would have two URLs with two sets of rules. Serve \
         {outer} alone, or folders that don't hold one another"
    )]
    Nested { inner: String, outer: String },
}

/// Reads one PATH from the command line or `SERV_PATH`: `PATH` or `NAME=PATH`.
///
/// An existing path stays a path, unless it also reads as `NAME=PATH` with an existing `PATH`,
/// which is refused. Otherwise the text before the first `=` is the name, when it can be one.
pub fn read_arg(arg: &Path) -> Result<Spec, RootError> {
    read_arg_with(arg, Path::exists)
}

fn read_arg_with(arg: &Path, exists: impl Fn(&Path) -> bool) -> Result<Spec, RootError> {
    let plain = || Spec {
        name: None,
        path: arg.to_path_buf(),
    };
    let Some((name, path)) = split_name(arg) else {
        return Ok(plain());
    };
    let empty = path.as_os_str().is_empty();
    if exists(arg) {
        if !empty && exists(path) {
            let as_name = if path.is_absolute() {
                "run serv from another folder".to_string()
            } else {
                format!("{name}=./{}", path.display())
            };
            return Err(RootError::Ambiguous {
                arg: shown(arg),
                name: name.to_string(),
                path: shown(path),
                // A name holds no separator, so `arg` is relative.
                as_path: format!("./{}", arg.display()),
                as_name,
            });
        }
        return Ok(plain());
    }
    if empty {
        return Err(RootError::EmptyPath(shown(arg)));
    }
    Ok(Spec {
        name: Some(name.to_string()),
        path: path.to_path_buf(),
    })
}

/// `arg` split at its first `=`, when the text before it can be a name.
fn split_name(arg: &Path) -> Option<(&str, &Path)> {
    let bytes = arg.as_os_str().as_encoded_bytes();
    let at = bytes.iter().position(|&b| b == b'=')?;
    let name = std::str::from_utf8(&bytes[..at]).ok()?;
    check_name(name).ok()?;
    // SAFETY: the bytes come from an `OsStr` and are split right after an ASCII `=`, which
    // `from_encoded_bytes_unchecked` allows.
    let path = unsafe { OsStr::from_encoded_bytes_unchecked(&bytes[at + 1..]) };
    Some((name, Path::new(path)))
}

/// What a root given without a name is called: the last component of the path as given (so a
/// symlink is served under the link's name), else of the canonical path. `None` for `/`.
pub fn default_name<'a>(given: &'a Path, canon: &'a Path) -> Option<&'a OsStr> {
    given.file_name().or_else(|| canon.file_name())
}

/// Whether `name` can be a root's URL segment: the rules of every name a client supplies.
pub fn check_name(name: &str) -> Result<(), PathError> {
    safe_path::validate_name(name)?;
    if cfg!(windows) && name.contains(':') {
        return Err(PathError::BadRequest);
    }
    Ok(())
}

/// Two names with the same key can't both be served: they differ only by case or by Unicode
/// normalization, which WebDAV clients and macOS and Windows filesystems fold together.
pub fn clash_key(name: &str) -> String {
    let composed: String = name.nfc().collect();
    composed.to_lowercase().nfc().collect()
}

fn shown(path: &Path) -> String {
    path.display().to_string()
}

fn open(path: &Path) -> Result<Root, RootError> {
    Root::new(path).map_err(|error| RootError::Io {
        path: shown(path),
        error,
    })
}

/// A path that can't be served at all, in the words single-root mode has always used.
fn check_exists(spec: &Spec) -> Result<(), RootError> {
    let path = &spec.path;
    if path.is_dir() || path.is_file() {
        return Ok(());
    }
    if path.exists() {
        return Err(RootError::NotServable(shown(path)));
    }
    let mut hint = String::new();
    if let Some(name) = &spec.name {
        hint = format!(" (the PATH named {name:?})");
        if path.as_os_str().as_encoded_bytes().starts_with(b"~") {
            hint.push_str(": serv does not expand `~` after `=`, so write $HOME instead");
        }
    }
    Err(RootError::Missing {
        path: shown(path),
        hint,
    })
}

fn mount_of(spec: &Spec, root: Root) -> Result<Mount, RootError> {
    let name = match &spec.name {
        Some(name) => name.clone(),
        None => {
            let name = default_name(&spec.path, &root.canon)
                .ok_or_else(|| RootError::NeedsName(shown(&spec.path)))?;
            name.to_str()
                .ok_or_else(|| RootError::BadName {
                    name: name.to_string_lossy().into_owned(),
                    path: shown(&spec.path),
                })?
                .to_string()
        }
    };
    if check_name(&name).is_err() {
        return Err(RootError::BadName {
            name,
            path: shown(&spec.path),
        });
    }
    Ok(Mount { name, root })
}

/// Refuses a name serv answers itself, or one the name filter makes a 404.
fn check_reachable(
    name: &str,
    path: &Path,
    names: &NameFilter,
    reserved: Reserved,
) -> Result<(), RootError> {
    let routes = [
        ("__serv", true, ""),
        ("dav", reserved.webdav, " with --webdav"),
        ("robots.txt", reserved.robots, " with --robots"),
    ];
    if let Some((_, _, with)) = routes
        .into_iter()
        .find(|(route, on, _)| *on && name.eq_ignore_ascii_case(route))
    {
        return Err(RootError::Reserved {
            name: name.to_string(),
            path: shown(path),
            with,
        });
    }
    let why = match names.why(name) {
        None => return Ok(()),
        Some(Excluded::Reserved) => "serv reserves that name for itself",
        Some(Excluded::Dotfile) => "--no-dotfiles hides it",
        Some(Excluded::Hidden) => "a --hide pattern matches it",
    };
    Err(RootError::Filtered {
        name: name.to_string(),
        path: shown(path),
        why,
    })
}

/// Whether two canonical paths are one folder, however they are spelled or mounted.
fn same_folder(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(a), Ok(b)) = (std::fs::metadata(a), std::fs::metadata(b)) {
            return a.dev() == b.dev() && a.ino() == b.ino();
        }
    }
    false
}

/// Whether the canonical path `inner` is somewhere below the folder `outer`.
fn is_below(inner: &Path, outer: &Path) -> bool {
    inner.ancestors().skip(1).any(|a| same_folder(a, outer))
}

/// `rel`, a path inside the mount, as a vrel.
fn under(mount: &Mount, rel: &Path) -> PathBuf {
    let mut vrel = PathBuf::from(&mount.name);
    // Pushing an empty path would leave a trailing separator.
    if !rel.as_os_str().is_empty() {
        vrel.push(rel);
    }
    vrel
}

impl Roots {
    /// One root served at `/`: a folder, or one file.
    pub fn single(root: Root) -> Roots {
        Roots {
            mounts: vec![Mount {
                name: String::new(),
                root,
            }],
            top: false,
        }
    }

    /// Several (or named) folders under a top level. The caller has validated them, as
    /// [`Roots::build`] does.
    pub fn with_top(mounts: Vec<Mount>) -> Roots {
        Roots { mounts, top: true }
    }

    /// Canonicalizes and validates the PATHs. One unnamed PATH is served as it is; more, or a
    /// name, make a top level.
    pub fn build(
        specs: &[Spec],
        names: &NameFilter,
        reserved: Reserved,
    ) -> Result<Roots, RootError> {
        for spec in specs {
            check_exists(spec)?;
        }
        if let [only] = specs
            && only.name.is_none()
        {
            return Ok(Roots::single(open(&only.path)?));
        }
        let mut roots = Vec::with_capacity(specs.len());
        for spec in specs {
            let root = open(&spec.path)?;
            if root.file.is_some() {
                return Err(RootError::File(shown(&spec.path)));
            }
            roots.push(root);
        }
        let mounts = specs
            .iter()
            .zip(roots)
            .map(|(spec, root)| mount_of(spec, root))
            .collect::<Result<Vec<_>, _>>()?;
        for (spec, mount) in specs.iter().zip(&mounts) {
            check_reachable(&mount.name, &spec.path, names, reserved)?;
        }
        // Every pair, the earlier PATH first.
        let pairs = || (1..mounts.len()).flat_map(|b| (0..b).map(move |a| (a, b)));
        for (a, b) in pairs() {
            if clash_key(&mounts[a].name) == clash_key(&mounts[b].name) {
                return Err(RootError::Clash {
                    first: shown(&specs[a].path),
                    second: shown(&specs[b].path),
                    first_name: mounts[a].name.clone(),
                    second_name: mounts[b].name.clone(),
                });
            }
        }
        for (a, b) in pairs() {
            let (first, second) = (&mounts[a].root.canon, &mounts[b].root.canon);
            if same_folder(first, second) {
                return Err(RootError::SameFolder {
                    first: shown(&specs[a].path),
                    second: shown(&specs[b].path),
                });
            }
            for (inner, outer) in [(a, b), (b, a)] {
                if is_below(&mounts[inner].root.canon, &mounts[outer].root.canon) {
                    return Err(RootError::Nested {
                        inner: shown(&specs[inner].path),
                        outer: shown(&specs[outer].path),
                    });
                }
            }
        }
        Ok(Roots::with_top(mounts))
    }

    /// The root served at `/`; `None` with a top level.
    fn one(&self) -> Option<&Root> {
        match self.mounts.as_slice() {
            [only] if !self.top => Some(&only.root),
            _ => None,
        }
    }

    /// The roots a walk of the top level covers, each with its folder's metadata: those
    /// `filter` lets the caller read that are neither reserved nor, since startup, gone or
    /// swapped for a link (themselves or a folder above them). Blocking.
    pub fn readable_mounts<'a>(
        &'a self,
        names: &'a NameFilter,
        filter: &'a ReadFilter,
    ) -> impl Iterator<Item = (&'a Mount, Metadata)> {
        self.mounts.iter().filter_map(move |mount| {
            let vrel = Path::new(&mount.name);
            let canon = &mount.root.canon;
            if names.hides_real(vrel)
                || !filter.allows_path(vrel)
                || fs::canonicalize(canon).ok()? != *canon
            {
                return None;
            }
            let meta = fs::metadata(canon).ok()?;
            meta.is_dir().then_some((mount, meta))
        })
    }

    /// Whether `/` is the virtual top level.
    pub fn has_top(&self) -> bool {
        self.top
    }

    /// The name the single served file answers to; `None` when folders are served.
    pub fn file(&self) -> Option<&str> {
        self.one()?.file.as_deref()
    }

    /// Every root, in the order given.
    pub fn mounts(&self) -> &[Mount] {
        &self.mounts
    }

    /// The root called exactly `name`.
    pub fn mount(&self, name: &str) -> Option<&Mount> {
        self.mounts.iter().find(|m| m.name == name)
    }

    /// Whether a percent-encoded URL path names the virtual top level.
    pub fn is_top(&self, url_path: &str) -> bool {
        self.top
            && safe_path::segments(url_path, &NameFilter::default())
                .is_ok_and(|(segs, _)| segs.is_empty())
    }

    /// [`safe_path::resolve`]. With a top level the first segment names the root, the rest is
    /// confined to it, and `rel` comes back virtual. The top level itself is `NotFound`: there
    /// is no path to open, so callers that answer for it ask [`Roots::is_top`] first.
    pub fn resolve(&self, url_path: &str, opts: &ResolveOpts) -> Result<Resolved, PathError> {
        if let Some(root) = self.one() {
            return safe_path::resolve(root, url_path, opts);
        }
        let (segs, trailing_slash) = safe_path::segments(url_path, &opts.names)?;
        let (first, rest) = segs.split_first().ok_or(PathError::NotFound)?;
        let mount = self.mount(first).ok_or(PathError::NotFound)?;
        // The reservations are kept by vrel. The asked place first, so a reserved one is a miss
        // whatever is there.
        if opts.names.hides_real(&segs.iter().collect::<PathBuf>()) {
            return Err(PathError::NotFound);
        }
        let mut found = safe_path::resolve_segments(&mount.root, rest, trailing_slash, opts)
            .map_err(|e| match e {
                PathError::NotFound
                    if !opts.follow_external_symlinks && self.enters_another(mount, rest) =>
                {
                    PathError::Forbidden
                }
                e => e,
            })?;
        // A followed link may land in another root, whose reservations apply there.
        if self.hides(&opts.names, &found.fs_path) {
            return Err(PathError::NotFound);
        }
        found.rel = format!("/{}{}", mount.name, found.rel);
        Ok(found)
    }

    /// Whether `segs` under `mount` go through a link into another root, however much of the
    /// rest is there. A missing name past such a link must be refused like an existing one, or
    /// the link would tell which names the other root holds.
    fn enters_another(&self, mount: &Mount, segs: &[String]) -> bool {
        let base = &mount.root.canon;
        let asked = segs.iter().fold(base.clone(), |path, seg| path.join(seg));
        asked
            .ancestors()
            .take_while(|path| path.starts_with(base))
            .find_map(|path| fs::canonicalize(path).ok())
            .is_some_and(|canon| !canon.starts_with(base) && self.contains(&canon))
    }

    /// The canonical path `canon` as a root-relative path (virtual with a top level), or `None`
    /// outside every root.
    pub fn rel_of<'a>(&self, canon: &'a Path) -> Option<Cow<'a, Path>> {
        if let Some(root) = self.one() {
            return root.rel_of(canon).map(Cow::Borrowed);
        }
        self.mounts
            .iter()
            .find_map(|m| Some(Cow::Owned(under(m, m.root.rel_of(canon)?))))
    }

    /// The filesystem path of a root-relative path (virtual with a top level), with no disk
    /// access. `None` for the top level itself and for a name that is no root.
    pub fn fs_path(&self, vrel: &Path) -> Option<PathBuf> {
        if let Some(root) = self.one() {
            return Some(root.canon.join(vrel));
        }
        let mut parts = vrel.components();
        let Component::Normal(name) = parts.next()? else {
            return None;
        };
        let mount = self.mount(name.to_str()?)?;
        let rest = parts.as_path();
        if !rest.components().all(|c| matches!(c, Component::Normal(_))) {
            return None;
        }
        Some(if rest.as_os_str().is_empty() {
            mount.root.canon.clone()
        } else {
            mount.root.canon.join(rest)
        })
    }

    /// The canonical folder of the root that holds `path`, to open folders from.
    pub fn base_of(&self, path: &Path) -> Option<&Path> {
        self.mounts
            .iter()
            .map(|m| m.root.canon.as_path())
            .find(|canon| path.starts_with(canon))
    }

    /// Whether a canonical path is inside some root.
    pub fn contains(&self, canon: &Path) -> bool {
        self.base_of(canon).is_some()
    }

    /// Whether the canonical `target` of the link at `link` is inside the root that holds the
    /// link; anything else is an external link. `link`'s folder must be canonical. With one
    /// root only `target` counts.
    pub fn stays_in_root(&self, link: &Path, target: &Path) -> bool {
        match self.one() {
            Some(root) => target.starts_with(&root.canon),
            None => self
                .base_of(link)
                .is_some_and(|base| target.starts_with(base)),
        }
    }

    /// Whether an absolute location is in the reserved cache or trash. Pass the real location
    /// when the path has been reached through a symlink.
    pub fn hides(&self, names: &NameFilter, path: &Path) -> bool {
        if let Some(root) = self.one() {
            return names.hides_path(&root.canon, path);
        }
        names.has_hidden_cache()
            && self
                .rel_of(path)
                .is_some_and(|vrel| names.hides_real(&vrel))
    }

    /// [`safe_path::resolve_new`] in the parent's root, which the write never leaves. Nothing
    /// can be made in the top level.
    pub fn resolve_new(&self, parent_url: &str, rel_name: &str) -> Result<PathBuf, PathError> {
        if let Some(root) = self.one() {
            return safe_path::resolve_new(root, parent_url, rel_name);
        }
        if self.is_top(parent_url) {
            return Err(PathError::Forbidden);
        }
        let opts = ResolveOpts {
            follow_external_symlinks: false,
            ..ResolveOpts::default()
        };
        let parent = self.resolve(parent_url, &opts)?;
        let mount = self
            .mounts
            .iter()
            .find(|m| parent.fs_path.starts_with(&m.root.canon))
            .ok_or(PathError::Forbidden)?;
        safe_path::join_new(&mount.root, parent, rel_name)
    }

    /// An upload into `/` whose name starts with a root (`Videos/a.mp4`) is an upload into that
    /// root: returns the parent (percent-encoded, as given) and name to use. Anything else comes
    /// back unchanged, except a name that would land in the top level itself (`Forbidden`).
    pub fn rebase_new<'a>(
        &self,
        parent_url: &'a str,
        rel_name: &'a str,
    ) -> Result<(Cow<'a, str>, &'a str), PathError> {
        if !self.is_top(parent_url) {
            return Ok((Cow::Borrowed(parent_url), rel_name));
        }
        let (mount, rest) = rel_name
            .split_once('/')
            .and_then(|(first, rest)| Some((self.mount(first)?, rest)))
            .ok_or(PathError::Forbidden)?;
        let parent = format!("/{}", utf8_percent_encode(&mount.name, NON_ALPHANUMERIC));
        Ok((Cow::Owned(parent), rest))
    }

    /// [`safe_path::real_of_new`], in whichever root really holds the target. `Forbidden`
    /// outside every root.
    pub fn real_of_new(&self, target: &Path) -> Result<PathBuf, PathError> {
        if let Some(root) = self.one() {
            return safe_path::real_of_new(root, target);
        }
        let canon = safe_path::canon_of_new(target)?;
        self.rel_of(&canon)
            .map(Cow::into_owned)
            .ok_or(PathError::Forbidden)
    }

    /// Refuses a write target in a reserved cache, including aliases and missing paths.
    pub fn check_cache_target(&self, names: &NameFilter, target: &Path) -> Result<(), PathError> {
        if let Some(root) = self.one() {
            return safe_path::check_cache_target(root, names, target);
        }
        if names.has_hidden_cache()
            && (self.hides(names, target)
                || self
                    .real_of_new(target)
                    .is_ok_and(|real| names.hides_real(&real)))
        {
            return Err(PathError::NotFound);
        }
        Ok(())
    }

    /// Whether a request URL names a reserved cache, including through an alias. Used when a
    /// missing file would otherwise be handed off to a fallback.
    pub fn cache_request(&self, names: &NameFilter, url_path: &str) -> bool {
        if let Some(root) = self.one() {
            return safe_path::cache_request(root, names, url_path);
        }
        names.has_hidden_cache()
            && safe_path::asked(url_path, &NameFilter::default()).is_ok_and(|vrel| {
                self.fs_path(&vrel)
                    .is_some_and(|path| self.check_cache_target(names, &path).is_err())
            })
    }

    /// [`safe_path::rule_folder`]. With a top level `vrel` starts with a root's exact name, and
    /// the empty path is the rule for the top level and for every root.
    pub fn rule_folder(&self, vrel: &Path) -> Result<PathBuf, RuleFolderError> {
        if let Some(root) = self.one() {
            return safe_path::rule_folder(root, vrel);
        }
        let mut parts = vrel.components();
        let Some(first) = parts.next() else {
            return Ok(PathBuf::new());
        };
        let shown = format!("/{}", vrel.display());
        let mount = match first {
            Component::Normal(name) => name.to_str().and_then(|name| self.mount(name)),
            _ => None,
        };
        let Some(mount) = mount else {
            return Err(RuleFolderError::UnknownRoot(shown));
        };
        // The errors name the folder as written, root included.
        let rel = safe_path::rule_folder(&mount.root, parts.as_path()).map_err(|e| match e {
            RuleFolderError::Missing(_, looked) => RuleFolderError::Missing(shown, looked),
            RuleFolderError::NotFolder(_) => RuleFolderError::NotFolder(shown),
            RuleFolderError::Symlink(_) => RuleFolderError::Symlink(shown),
            RuleFolderError::Outside(_) => RuleFolderError::Outside(shown),
            RuleFolderError::Io(_, error) => RuleFolderError::Io(shown, error),
            e @ RuleFolderError::UnknownRoot(_) => e,
        })?;
        Ok(under(mount, &rel))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use tempfile::TempDir;

    use super::*;
    use crate::names::Pattern;

    /// A temp folder (canonical) holding `dirs`.
    fn tree(dirs: &[&str]) -> (TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(tmp.path()).unwrap();
        for dir in dirs {
            fs::create_dir_all(base.join(dir)).unwrap();
        }
        (tmp, base)
    }

    fn unnamed(path: impl Into<PathBuf>) -> Spec {
        Spec {
            name: None,
            path: path.into(),
        }
    }

    fn named(name: &str, path: impl Into<PathBuf>) -> Spec {
        Spec {
            name: Some(name.to_string()),
            path: path.into(),
        }
    }

    fn build(specs: &[Spec]) -> Result<Roots, RootError> {
        Roots::build(specs, &NameFilter::default(), Reserved::default())
    }

    /// Roots `A` and `B`, each with a file and a subfolder.
    fn two() -> (TempDir, PathBuf, Roots) {
        let (tmp, base) = tree(&["A/sub", "B/sub", "outside"]);
        for file in ["A/a.txt", "B/b.txt", "outside/o.txt"] {
            fs::write(base.join(file), "x").unwrap();
        }
        let roots = build(&[unnamed(base.join("A")), unnamed(base.join("B"))]).unwrap();
        (tmp, base, roots)
    }

    #[cfg(unix)]
    fn follow() -> ResolveOpts {
        ResolveOpts {
            follow_external_symlinks: true,
            ..ResolveOpts::default()
        }
    }

    fn names_of(roots: &Roots) -> Vec<&str> {
        roots.mounts().iter().map(|m| m.name.as_str()).collect()
    }

    /// `read_arg` as run from `cwd`.
    fn read_in(cwd: &Path, arg: &str) -> Result<Spec, RootError> {
        read_arg_with(Path::new(arg), |p| cwd.join(p).exists())
    }

    #[test]
    fn an_existing_path_with_an_equals_sign_is_a_path() {
        let (_tmp, base) = tree(&["a=b", "videos="]);
        for arg in ["a=b", "videos="] {
            assert_eq!(read_in(&base, arg).unwrap(), unnamed(arg));
        }
    }

    #[test]
    fn name_equals_path_is_split_at_the_first_equals() {
        let (_tmp, base) = tree(&[]);
        assert_eq!(
            read_in(&base, "vids=/srv/x=y").unwrap(),
            named("vids", "/srv/x=y")
        );
        // No name can be read from these, so they are paths.
        for arg in ["=x", "..=x", "a/b=x", "plain"] {
            assert_eq!(read_in(&base, arg).unwrap(), unnamed(arg), "{arg}");
        }
    }

    #[test]
    fn a_path_and_a_name_reading_that_both_exist_is_refused() {
        let (_tmp, base) = tree(&["a=b", "b"]);
        let error = read_in(&base, "a=b").unwrap_err();
        assert!(matches!(error, RootError::Ambiguous { .. }), "{error}");
        let message = error.to_string();
        assert!(message.contains("./a=b"), "{message}");
        assert!(message.contains("a=./b"), "{message}");
        // Both suggestions settle it.
        assert_eq!(read_in(&base, "./a=b").unwrap(), unnamed("./a=b"));
        assert_eq!(read_in(&base, "a=./b").unwrap(), named("a", "./b"));
    }

    #[test]
    fn a_dot_slash_prefix_is_never_a_name() {
        let (_tmp, base) = tree(&["b"]);
        assert_eq!(read_in(&base, "./a=b").unwrap(), unnamed("./a=b"));
    }

    #[test]
    fn an_empty_path_after_the_name_is_refused() {
        let (_tmp, base) = tree(&[]);
        let error = read_in(&base, "videos=").unwrap_err();
        assert!(matches!(error, RootError::EmptyPath(_)), "{error}");
    }

    #[test]
    fn a_tilde_after_the_equals_is_not_expanded_and_the_error_says_so() {
        let spec = read_arg(Path::new("vids=~/serv-no-such-folder")).unwrap();
        assert_eq!(spec, named("vids", "~/serv-no-such-folder"));
        let message = build(&[spec]).unwrap_err().to_string();
        assert!(message.contains("does not exist"), "{message}");
        assert!(message.contains("$HOME"), "{message}");
    }

    #[test]
    fn a_missing_unnamed_path_keeps_its_message() {
        let (_tmp, base) = tree(&["A"]);
        let gone = base.join("gone");
        for specs in [
            vec![unnamed(&gone)],
            vec![unnamed(base.join("A")), unnamed(&gone)],
        ] {
            assert_eq!(
                build(&specs).unwrap_err().to_string(),
                format!("{} does not exist", gone.display())
            );
        }
    }

    #[test]
    fn the_default_name_is_the_last_component_as_given() {
        let canon = Path::new("/srv/real");
        for (given, name) in [
            ("videos", "videos"),
            ("/a/videos/", "videos"),
            ("videos/.", "videos"),
            (".", "real"),
            ("videos/..", "real"),
        ] {
            assert_eq!(
                default_name(Path::new(given), canon),
                Some(OsStr::new(name)),
                "{given}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_is_named_by_the_link() {
        let (_tmp, base) = tree(&["real", "other"]);
        std::os::unix::fs::symlink(base.join("real"), base.join("link")).unwrap();
        let roots = build(&[unnamed(base.join("link")), unnamed(base.join("other"))]).unwrap();
        assert_eq!(names_of(&roots), ["link", "other"]);
        assert_eq!(roots.mounts()[0].root.canon, base.join("real"));
    }

    #[test]
    fn the_filesystem_root_needs_a_name() {
        assert_eq!(default_name(Path::new("/"), Path::new("/")), None);
        let (_tmp, base) = tree(&["A"]);
        let error = build(&[unnamed("/"), unnamed(base.join("A"))]).unwrap_err();
        assert!(matches!(error, RootError::NeedsName(_)), "{error}");
        // Alone and unnamed it is served at `/`, as ever.
        assert!(!build(&[unnamed("/")]).unwrap().has_top());
    }

    #[test]
    fn bad_names_are_refused() {
        let (_tmp, base) = tree(&["A"]);
        let long = "x".repeat(256);
        for name in ["", ".", "..", "a/b", "a\\b", "a\u{1}b", long.as_str()] {
            let error = build(&[named(name, base.join("A"))]).unwrap_err();
            assert!(
                matches!(error, RootError::BadName { .. }),
                "{name:?}: {error}"
            );
        }
        assert!(check_name(&"x".repeat(255)).is_ok());
    }

    #[test]
    fn clashing_basenames_are_refused() {
        let (_tmp, base) = tree(&["one/photos", "two/photos"]);
        let (one, two) = (base.join("one/photos"), base.join("two/photos"));
        let error = build(&[unnamed(&one), unnamed(&two)]).unwrap_err();
        assert!(matches!(error, RootError::Clash { .. }), "{error}");
        let message = error.to_string();
        assert!(message.contains(&shown(&one)), "{message}");
        assert!(message.contains(&shown(&two)), "{message}");
        assert!(message.contains("NAME=PATH"), "{message}");
    }

    #[test]
    fn names_differing_only_by_case_are_refused() {
        let (_tmp, base) = tree(&["A", "B"]);
        for (first, second) in [("Videos", "videos"), ("ÉTÉ", "été")] {
            let error =
                build(&[named(first, base.join("A")), named(second, base.join("B"))]).unwrap_err();
            assert!(matches!(error, RootError::Clash { .. }), "{error}");
        }
    }

    #[test]
    fn names_differing_only_by_unicode_normalization_are_refused() {
        let (_tmp, base) = tree(&["A", "B"]);
        let error = build(&[
            named("caf\u{e9}", base.join("A")),
            named("cafe\u{301}", base.join("B")),
        ])
        .unwrap_err();
        assert!(matches!(error, RootError::Clash { .. }), "{error}");
    }

    #[test]
    fn reserved_names_are_refused() {
        let (_tmp, base) = tree(&["A"]);
        let try_name = |name: &str, webdav: bool, robots: bool| {
            Roots::build(
                &[named(name, base.join("A"))],
                &NameFilter::default(),
                Reserved { webdav, robots },
            )
        };
        for (name, webdav, robots) in [
            ("__serv", false, false),
            ("__SERV", false, false),
            ("dav", true, false),
            ("DAV", true, false),
            ("robots.txt", false, true),
            ("Robots.TXT", false, true),
        ] {
            let error = try_name(name, webdav, robots).unwrap_err();
            assert!(
                matches!(error, RootError::Reserved { .. }),
                "{name}: {error}"
            );
        }
        assert!(try_name("dav", false, true).is_ok());
        assert!(try_name("robots.txt", true, false).is_ok());
    }

    #[test]
    fn a_name_the_filter_hides_is_refused() {
        let (_tmp, base) = tree(&["A", ".config", "B"]);
        let hide: Vec<Pattern> = vec!["secret*".parse().unwrap()];
        let names = NameFilter::new(false, &hide).unwrap();
        for name in [".dot", "Secrets", ".serv-trash", ".serv-upload-x.part"] {
            let error = Roots::build(&[named(name, base.join("A"))], &names, Reserved::default())
                .unwrap_err();
            assert!(
                matches!(error, RootError::Filtered { .. }),
                "{name}: {error}"
            );
        }
        let specs = [unnamed(base.join(".config")), unnamed(base.join("B"))];
        let error = Roots::build(&specs, &names, Reserved::default()).unwrap_err();
        assert!(matches!(error, RootError::Filtered { .. }), "{error}");
        assert!(error.to_string().contains("NAME=PATH"), "{error}");
        // Without the flag a dot name is fine.
        assert!(build(&specs).is_ok());
    }

    #[test]
    fn the_same_folder_twice_is_refused() {
        let (_tmp, base) = tree(&["a"]);
        let a = base.join("a");
        let error = build(&[unnamed(&a), named("other", a.join("."))]).unwrap_err();
        assert!(matches!(error, RootError::SameFolder { .. }), "{error}");
        // Unnamed, `a` and `a/.` are refused for their equal names first.
        assert!(build(&[unnamed(&a), unnamed(a.join("."))]).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn the_same_folder_through_a_symlink_is_refused() {
        let (_tmp, base) = tree(&["a"]);
        std::os::unix::fs::symlink(base.join("a"), base.join("link")).unwrap();
        let error = build(&[unnamed(base.join("a")), unnamed(base.join("link"))]).unwrap_err();
        assert!(matches!(error, RootError::SameFolder { .. }), "{error}");
    }

    #[test]
    fn a_root_inside_another_is_refused() {
        let (_tmp, base) = tree(&["outer/deep/inner"]);
        let (outer, inner) = (base.join("outer"), base.join("outer/deep/inner"));
        for specs in [
            [unnamed(&outer), unnamed(&inner)],
            [unnamed(&inner), unnamed(&outer)],
        ] {
            match build(&specs).unwrap_err() {
                RootError::Nested {
                    inner: got_inner,
                    outer: got_outer,
                } => {
                    assert_eq!(got_inner, shown(&inner));
                    assert_eq!(got_outer, shown(&outer));
                }
                other => panic!("{other}"),
            }
        }
    }

    #[test]
    fn a_file_among_several_roots_is_refused() {
        let (_tmp, base) = tree(&["A"]);
        fs::write(base.join("f"), "x").unwrap();
        let error = build(&[unnamed(base.join("A")), unnamed(base.join("f"))]).unwrap_err();
        assert!(matches!(error, RootError::File(_)), "{error}");
    }

    #[test]
    fn a_named_file_is_refused() {
        let (_tmp, base) = tree(&[]);
        fs::write(base.join("f"), "x").unwrap();
        let error = build(&[named("n", base.join("f"))]).unwrap_err();
        assert!(matches!(error, RootError::File(_)), "{error}");
        let single = build(&[unnamed(base.join("f"))]).unwrap();
        assert_eq!(single.file(), Some("f"));
    }

    #[test]
    fn one_named_folder_has_a_top_level() {
        let (_tmp, base) = tree(&["A"]);
        let roots = build(&[named("v", base.join("A"))]).unwrap();
        assert!(roots.has_top());
        assert_eq!(roots.file(), None);
        assert_eq!(names_of(&roots), ["v"]);
        assert!(roots.mount("v").is_some());
        assert!(!build(&[unnamed(base.join("A"))]).unwrap().has_top());
    }

    #[test]
    fn single_mode_matches_safe_path() {
        let (_tmp, base) = tree(&["root/sub", "root/cache", "outside"]);
        fs::write(base.join("root/a.txt"), "x").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(base.join("outside"), base.join("root/out")).unwrap();
        let root = Root::new(base.join("root")).unwrap();
        let roots = build(&[unnamed(base.join("root"))]).unwrap();
        let mut names = NameFilter::default();
        names.hide_cache("cache".into(), None, &root.canon, vec![false]);
        let names = Arc::new(names);
        for follow_external_symlinks in [false, true] {
            let opts = ResolveOpts {
                names: names.clone(),
                follow_external_symlinks,
            };
            for path in [
                "/",
                "",
                "/a.txt",
                "/a.txt/",
                "/sub",
                "/sub/",
                "/missing",
                "/..",
                "/%ff",
                "/cache",
                "/out",
                "/out/x",
                "/.serv-trash",
            ] {
                let seen =
                    |r: Result<Resolved, PathError>| r.map(|r| (r.fs_path, r.rel, r.is_symlink));
                assert_eq!(
                    seen(roots.resolve(path, &opts)),
                    seen(safe_path::resolve(&root, path, &opts)),
                    "{path}"
                );
            }
        }
        assert!(!roots.is_top("/"));
        assert_eq!(
            roots.fs_path(Path::new("sub")),
            Some(root.canon.join("sub"))
        );
        assert_eq!(
            roots.rel_of(&root.canon.join("sub")).as_deref(),
            Some(Path::new("sub"))
        );
        assert_eq!(
            roots.rebase_new("/", "sub/x").unwrap(),
            (Cow::Borrowed("/"), "sub/x")
        );
    }

    #[test]
    fn resolve_prefixes_rel_with_the_root_name() {
        let (_tmp, base, roots) = two();
        let opts = ResolveOpts::default();
        for (path, rel, fs_path) in [
            ("/A", "/A/", "A"),
            ("/A/", "/A/", "A"),
            ("/A/a.txt", "/A/a.txt", "A/a.txt"),
            ("/%41/a.txt", "/A/a.txt", "A/a.txt"),
            ("/B/sub", "/B/sub/", "B/sub"),
        ] {
            let found = roots.resolve(path, &opts).unwrap();
            assert_eq!(found.rel, rel, "{path}");
            assert_eq!(found.fs_path, base.join(fs_path), "{path}");
        }
    }

    #[test]
    fn the_top_level_is_not_resolvable() {
        let (_tmp, _base, roots) = two();
        for path in ["/", "", "//", "/.", "%2F"] {
            assert!(roots.is_top(path), "{path}");
            assert_eq!(
                roots.resolve(path, &ResolveOpts::default()).unwrap_err(),
                PathError::NotFound,
                "{path}"
            );
        }
        for path in ["/A", "/nope", "/..", "/%ff"] {
            assert!(!roots.is_top(path), "{path}");
        }
    }

    #[test]
    fn an_unknown_root_is_not_found() {
        let (_tmp, _base, roots) = two();
        for path in ["/C", "/a.txt", "/sub"] {
            assert_eq!(
                roots.resolve(path, &ResolveOpts::default()).unwrap_err(),
                PathError::NotFound,
                "{path}"
            );
        }
    }

    #[test]
    fn a_root_name_is_matched_exactly() {
        let (_tmp, base) = tree(&["A"]);
        let roots = build(&[named("Caf\u{e9}", base.join("A"))]).unwrap();
        let opts = ResolveOpts::default();
        assert!(roots.resolve("/Caf%C3%A9", &opts).is_ok());
        for path in ["/caf%C3%A9", "/CAF%C3%89", "/Cafe%CC%81"] {
            assert_eq!(
                roots.resolve(path, &opts).unwrap_err(),
                PathError::NotFound,
                "{path}"
            );
        }
    }

    #[test]
    fn dot_dot_is_a_bad_request_before_any_root_is_chosen() {
        let (_tmp, _base, roots) = two();
        for path in ["/..", "/A/../B/b.txt", "/nope/..", "/%2e%2e/A"] {
            assert_eq!(
                roots.resolve(path, &ResolveOpts::default()).unwrap_err(),
                PathError::BadRequest,
                "{path}"
            );
        }
    }

    #[test]
    fn rel_of_and_fs_path_round_trip() {
        let (_tmp, base, roots) = two();
        for (vrel, path) in [("A", "A"), ("A/a.txt", "A/a.txt"), ("B/sub", "B/sub")] {
            let path = base.join(path);
            assert_eq!(roots.fs_path(Path::new(vrel)), Some(path.clone()), "{vrel}");
            // Compared as strings: `Path` equality would hide a trailing separator.
            assert_eq!(
                roots.rel_of(&path).map(|r| r.into_owned().into_os_string()),
                Some(
                    Path::new(vrel)
                        .components()
                        .collect::<PathBuf>()
                        .into_os_string()
                ),
                "{vrel}"
            );
        }
        assert_eq!(
            roots.base_of(&base.join("B/sub/new")),
            Some(base.join("B").as_path())
        );
    }

    #[test]
    fn rel_of_is_none_outside_every_root() {
        let (_tmp, base, roots) = two();
        for path in [base.clone(), base.join("outside"), base.join("AB")] {
            assert_eq!(roots.rel_of(&path), None, "{}", path.display());
            assert!(!roots.contains(&path));
        }
    }

    #[test]
    fn fs_path_is_none_for_the_top_and_unknown_names() {
        let (_tmp, _base, roots) = two();
        for vrel in ["", "C", "a.txt", "/A", "A/../B", "../A"] {
            assert_eq!(roots.fs_path(Path::new(vrel)), None, "{vrel}");
        }
    }

    #[test]
    fn a_reservation_applies_in_every_way_of_reaching_it() {
        let (_tmp, base, roots) = two();
        // A reservation in one root, as a top level keeps them.
        let mut names = NameFilter::default();
        names.hide_cache("sub".into(), Some("B"), &base.join("B"), vec![false]);
        assert!(roots.hides(&names, &base.join("B/sub/x")));
        assert!(!roots.hides(&names, &base.join("A/sub/x")));
        assert!(roots.cache_request(&names, "/B/sub/x"));
        assert!(!roots.cache_request(&names, "/A/sub/x"));
        assert!(!roots.cache_request(&names, "/"));
        assert_eq!(
            roots.check_cache_target(&names, &base.join("B/sub/new")),
            Err(PathError::NotFound)
        );
        assert_eq!(
            roots.check_cache_target(&names, &base.join("A/sub/new")),
            Ok(())
        );
        let opts = ResolveOpts {
            names: Arc::new(names),
            follow_external_symlinks: true,
        };
        assert_eq!(
            roots.resolve("/B/sub", &opts).unwrap_err(),
            PathError::NotFound
        );
        assert!(roots.resolve("/A/sub", &opts).is_ok());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(base.join("B/sub"), base.join("A/alias")).unwrap();
            assert_eq!(
                roots.resolve("/A/alias", &opts).unwrap_err(),
                PathError::NotFound
            );
            assert!(roots.cache_request(&opts.names, "/A/alias/x"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_into_another_root_is_forbidden_without_follow() {
        let (_tmp, base, roots) = two();
        std::os::unix::fs::symlink(base.join("B"), base.join("A/to-b")).unwrap();
        for path in ["/A/to-b", "/A/to-b/b.txt"] {
            assert_eq!(
                roots.resolve(path, &ResolveOpts::default()).unwrap_err(),
                PathError::Forbidden,
                "{path}"
            );
        }
        let link = base.join("A/to-b");
        assert!(!roots.stays_in_root(&link, &base.join("B")));
        assert!(roots.stays_in_root(&link, &base.join("A/sub")));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_into_another_root_resolves_with_follow_and_rel_of_names_that_root() {
        let (_tmp, base, roots) = two();
        std::os::unix::fs::symlink(base.join("B"), base.join("A/to-b")).unwrap();
        let found = roots.resolve("/A/to-b/b.txt", &follow()).unwrap();
        assert_eq!(found.rel, "/A/to-b/b.txt");
        assert_eq!(found.fs_path, base.join("B/b.txt"));
        assert_eq!(
            roots.rel_of(&found.fs_path).as_deref(),
            Some(Path::new("B/b.txt"))
        );
        assert_eq!(
            roots.real_of_new(&base.join("A/to-b/new")),
            Ok(PathBuf::from("B/new"))
        );
    }

    #[test]
    fn resolve_new_refuses_the_top_level() {
        let (_tmp, base, roots) = two();
        assert_eq!(roots.resolve_new("/", "new"), Err(PathError::Forbidden));
        assert_eq!(roots.resolve_new("/", "A/new"), Err(PathError::Forbidden));
        assert_eq!(roots.resolve_new("/C", "new"), Err(PathError::NotFound));
        assert_eq!(
            roots.resolve_new("/A/sub", "d/new"),
            Ok(base.join("A/sub/d/new"))
        );
        assert_eq!(
            roots.resolve_new("/A", "../B/x"),
            Err(PathError::BadRequest)
        );
    }

    #[cfg(unix)]
    #[test]
    fn resolve_new_refuses_a_link_into_another_root() {
        let (_tmp, base, roots) = two();
        std::os::unix::fs::symlink(base.join("B"), base.join("A/to-b")).unwrap();
        // As the parent, and on the way to the new name.
        assert_eq!(
            roots.resolve_new("/A/to-b", "new"),
            Err(PathError::Forbidden)
        );
        assert_eq!(
            roots.resolve_new("/A", "to-b/new"),
            Err(PathError::Forbidden)
        );
    }

    #[test]
    fn rebase_new_moves_a_leading_root_name_into_the_parent() {
        let (_tmp, base) = tree(&["A"]);
        let roots = build(&[named("My %41 files", base.join("A"))]).unwrap();
        let (parent, name) = roots.rebase_new("/", "My %41 files/d/a.mp4").unwrap();
        assert_eq!(name, "d/a.mp4");
        // The parent comes back percent-encoded, so it decodes to the root's exact name.
        assert_eq!(roots.resolve_new(&parent, name), Ok(base.join("A/d/a.mp4")));
        for name in ["My %41 files", "other/a.mp4", "a.mp4"] {
            assert_eq!(
                roots.rebase_new("/", name),
                Err(PathError::Forbidden),
                "{name}"
            );
        }
        assert_eq!(
            roots.rebase_new("/x", "a/b").unwrap(),
            (Cow::Borrowed("/x"), "a/b")
        );
    }

    #[test]
    fn rule_folder_needs_a_root_name() {
        let (_tmp, _base, roots) = two();
        let rule = |p: &str| roots.rule_folder(Path::new(p));
        assert_eq!(rule("").unwrap(), PathBuf::new());
        assert_eq!(rule("A").unwrap().into_os_string(), "A");
        assert_eq!(rule("B/sub").unwrap(), PathBuf::from("B/sub"));
        for path in ["sub", "a", "C/sub"] {
            assert!(
                matches!(rule(path), Err(RuleFolderError::UnknownRoot(_))),
                "{path}"
            );
        }
        match rule("A/nope") {
            Err(RuleFolderError::Missing(shown, _)) => assert_eq!(shown, "/A/nope"),
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            rule("A/a.txt"),
            Err(RuleFolderError::NotFolder(_))
        ));
    }
}
