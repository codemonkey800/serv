//! Path safety: every path taken from a URL, query or body goes through here.
//!
//! Everything is synchronous; async callers wrap these calls in `spawn_blocking`.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use percent_encoding::percent_decode_str;

use crate::names::NameFilter;

/// The served root, stored canonicalized: a folder, or the one served file.
#[derive(Debug, Clone)]
pub struct Root {
    /// Canonical path of the root folder, or of the file when serving a single file.
    pub canon: PathBuf,
    /// The name the file is served under, when the root is one file; `None` for a folder.
    pub file: Option<String>,
}

impl Root {
    /// Canonicalizes `path` so every later containment check compares canonical paths.
    /// When `path` is a regular file, the root is that file alone (see [`served_name`]).
    pub fn new(path: impl AsRef<Path>) -> io::Result<Root> {
        let path = path.as_ref();
        let canon = fs::canonicalize(path)?;
        let file = fs::metadata(&canon)?
            .is_file()
            .then(|| served_name(path, &canon));
        Ok(Root { canon, file })
    }
}

/// The name a single served file answers to: the last component of the path as given (so a
/// symlink is served under the link's name), else the canonical file's name. Non-UTF-8 names
/// are used lossily.
pub fn served_name(given: &Path, canon: &Path) -> String {
    given
        .file_name()
        .or_else(|| canon.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// A request path that exists and is allowed to be served.
#[derive(Debug, Clone)]
pub struct Resolved {
    /// Canonical filesystem path of the target.
    pub fs_path: PathBuf,
    /// Root-relative path built from the requested segments: leading `/`, `/` separators,
    /// and a trailing `/` for folders.
    pub rel: String,
    /// Metadata of the target, following symlinks.
    pub meta: fs::Metadata,
    /// Whether the final requested path is itself a symlink.
    pub is_symlink: bool,
}

impl Resolved {
    pub fn is_dir(&self) -> bool {
        self.meta.is_dir()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PathError {
    #[error("bad request path")]
    BadRequest,
    #[error("forbidden path")]
    Forbidden,
    #[error("path not found")]
    NotFound,
}

#[derive(Debug, Clone, Default)]
pub struct ResolveOpts {
    /// Names that read as not found: dotfiles with `--no-dotfiles`, and `--hide` matches.
    pub names: Arc<NameFilter>,
    pub follow_external_symlinks: bool,
}

/// Decodes a still percent-encoded path exactly once and splits it into checked segments.
/// Returns the segments and whether the decoded path ended with `/`.
fn segments(url_path: &str, names: &NameFilter) -> Result<(Vec<String>, bool), PathError> {
    let decoded = percent_decode_str(url_path)
        .decode_utf8()
        .map_err(|_| PathError::BadRequest)?;
    if decoded.contains('\0') {
        return Err(PathError::BadRequest);
    }
    let segs: Vec<String> = decoded
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .map(str::to_owned)
        .collect();
    for s in &segs {
        if s == ".." || bad_on_platform(s) {
            return Err(PathError::BadRequest);
        }
    }
    if segs.iter().any(|s| names.excludes(s)) {
        return Err(PathError::NotFound);
    }
    Ok((segs, decoded.ends_with('/')))
}

/// Segments that Windows would treat as separators or path prefixes.
fn bad_on_platform(seg: &str) -> bool {
    cfg!(windows) && (seg.contains('\\') || seg.contains(':'))
}

fn join_all(base: &Path, segs: &[String]) -> PathBuf {
    let mut p = base.to_path_buf();
    for s in segs {
        p.push(s);
    }
    p
}

fn build_rel(segs: &[String], is_dir: bool) -> String {
    let mut rel = String::from("/");
    rel.push_str(&segs.join("/"));
    if is_dir && !segs.is_empty() {
        rel.push('/');
    }
    rel
}

/// Resolves a percent-encoded URL path or query value against `root`.
pub fn resolve(root: &Root, url_path: &str, opts: &ResolveOpts) -> Result<Resolved, PathError> {
    if let Some(name) = &root.file {
        return resolve_file(root, name, url_path);
    }
    let (segs, trailing_slash) = segments(url_path, &opts.names)?;
    let joined = join_all(&root.canon, &segs);
    // Missing paths, symlink loops and non-folder intermediates all read as not found.
    let canon = fs::canonicalize(&joined).map_err(|_| PathError::NotFound)?;
    if !canon.starts_with(&root.canon) && !opts.follow_external_symlinks {
        return Err(PathError::Forbidden);
    }
    let meta = fs::metadata(&canon).map_err(|_| PathError::NotFound)?;
    if trailing_slash && !meta.is_dir() {
        return Err(PathError::NotFound);
    }
    let is_symlink = fs::symlink_metadata(&joined)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false);
    let rel = build_rel(&segs, meta.is_dir());
    Ok(Resolved {
        fs_path: canon,
        rel,
        meta,
        is_symlink,
    })
}

/// Resolves a request against a root that is one file: only `/` and `/<name>` exist.
/// Nothing is ever joined onto the file's path, so no sibling can be reached.
fn resolve_file(root: &Root, name: &str, url_path: &str) -> Result<Resolved, PathError> {
    // The operator named this file, so no name is filtered here (startup refuses a file that
    // `--no-dotfiles` or `--hide` would hide); `..`, NUL and bad UTF-8 still fail.
    let (segs, trailing_slash) = segments(url_path, &NameFilter::default())?;
    let hit = match segs.as_slice() {
        [] => true,
        [only] => only == name && !trailing_slash,
        _ => false,
    };
    if !hit {
        return Err(PathError::NotFound);
    }
    let meta = served_file_meta(root).ok_or(PathError::NotFound)?;
    Ok(Resolved {
        fs_path: root.canon.clone(),
        rel: format!("/{name}"),
        meta,
        is_symlink: false,
    })
}

/// Metadata of the served file, or `None` when it is gone, is no longer a regular file, or
/// its path now resolves somewhere else (a symlink swapped in after startup). The path was
/// canonical when the server started, so anything else means it was replaced.
pub fn served_file_meta(root: &Root) -> Option<fs::Metadata> {
    if fs::canonicalize(&root.canon).ok()? != root.canon {
        return None;
    }
    let meta = fs::metadata(&root.canon).ok()?;
    meta.is_file().then_some(meta)
}

/// Checks a single file or folder name supplied by a client.
pub fn validate_name(name: &str) -> Result<(), PathError> {
    let bad = name.is_empty()
        || name == "."
        || name == ".."
        || name.len() > 255
        || name
            .chars()
            .any(|c| c == '/' || c == '\\' || c.is_control());
    if bad {
        Err(PathError::BadRequest)
    } else {
        Ok(())
    }
}

/// Resolves the target of a write: `parent_rel` (percent-encoded, like [`resolve`]) must be
/// a folder inside the root, and `rel_name` (already decoded) holds one or more
/// `/`-separated names. The returned path may not exist yet. Writes never leave the root,
/// whatever `--follow-external-symlinks` says.
///
/// The name filter (`--no-dotfiles`, `--hide`) is not applied here; callers enforce it
/// themselves.
pub fn resolve_new(root: &Root, parent_rel: &str, rel_name: &str) -> Result<PathBuf, PathError> {
    if root.file.is_some() {
        return Err(PathError::Forbidden);
    }
    let opts = ResolveOpts {
        names: Arc::default(),
        follow_external_symlinks: false,
    };
    let parent = resolve(root, parent_rel, &opts)?;
    if !parent.is_dir() {
        return Err(PathError::BadRequest);
    }
    let names: Vec<&str> = rel_name.split('/').collect();
    for n in &names {
        validate_name(n)?;
        if bad_on_platform(n) {
            return Err(PathError::BadRequest);
        }
    }
    let mut cur = parent.fs_path;
    let mut exists = true;
    let last = names.len() - 1;
    for (i, n) in names.iter().enumerate() {
        cur.push(n);
        if !exists {
            continue;
        }
        let meta = match fs::symlink_metadata(&cur) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                exists = false;
                continue;
            }
            Err(_) => return Err(PathError::Forbidden),
        };
        let is_dir = if meta.file_type().is_symlink() {
            // A dangling or escaping link would let a write land outside the root.
            let target = fs::canonicalize(&cur).map_err(|_| PathError::Forbidden)?;
            if !target.starts_with(&root.canon) {
                return Err(PathError::Forbidden);
            }
            target.is_dir()
        } else {
            meta.is_dir()
        };
        if i < last && !is_dir {
            return Err(PathError::BadRequest);
        }
    }
    Ok(cur)
}
