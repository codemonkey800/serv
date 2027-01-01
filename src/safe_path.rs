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

    /// `canon` as a path below the root (empty for the root itself), or `None` when it lies
    /// outside. `canon` must already be canonical.
    pub fn rel_of<'a>(&self, canon: &'a Path) -> Option<&'a Path> {
        canon.strip_prefix(&self.canon).ok()
    }
}

/// A root-relative path as a message shows it: `/` or `/a/b`, with `/` on every platform.
pub(crate) fn virtual_path(rel: &Path) -> String {
    let mut out = String::new();
    for part in rel.components() {
        out.push('/');
        out.push_str(&part.as_os_str().to_string_lossy());
    }
    if out.is_empty() {
        out.push('/');
    }
    out
}

/// Why a folder named by `--allow-*=DIR` can't hold a rule.
#[derive(Debug, thiserror::Error)]
pub enum RuleFolderError {
    #[error(
        "the folder {0} does not exist: a folder is relative to the served folder, so \
         {1} was looked up"
    )]
    Missing(String, String),
    #[error("{0} is not a folder")]
    NotFolder(String),
    #[error("the folder {0} goes through a symlink; name the real folder instead")]
    Symlink(String),
    #[error("the folder {0} is outside the served folder")]
    Outside(String),
    /// With several roots: the folder's first segment is no root's name.
    #[error("the folder {0} doesn't start with the name of a served folder")]
    UnknownRoot(String),
    #[error("cannot read the folder {0}: {1}")]
    Io(String, io::Error),
}

/// Checks a folder named for a rule and returns its canonical root-relative path (D8).
///
/// `rel` is already parsed (no `..`). Each component below the root is read with
/// `symlink_metadata`: it must exist, must not be a symlink, and the last one must be a folder.
/// Only the components below the root are checked, not the root's own path.
pub fn rule_folder(root: &Root, rel: &Path) -> Result<PathBuf, RuleFolderError> {
    let shown = virtual_path(rel);
    let mut cur = root.canon.clone();
    for part in rel.components() {
        cur.push(part);
        let meta = match fs::symlink_metadata(&cur) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Err(RuleFolderError::Missing(
                    shown,
                    root.canon.join(rel).display().to_string(),
                ));
            }
            Err(e) => return Err(RuleFolderError::Io(shown, e)),
        };
        if meta.file_type().is_symlink() {
            return Err(RuleFolderError::Symlink(shown));
        }
    }
    let meta = fs::metadata(&cur).map_err(|e| RuleFolderError::Io(shown.clone(), e))?;
    if !meta.is_dir() {
        return Err(RuleFolderError::NotFolder(shown));
    }
    let canon = fs::canonicalize(&cur).map_err(|e| RuleFolderError::Io(shown.clone(), e))?;
    root.rel_of(&canon)
        .map(Path::to_path_buf)
        .ok_or(RuleFolderError::Outside(shown))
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
pub(crate) fn segments(
    url_path: &str,
    names: &NameFilter,
) -> Result<(Vec<String>, bool), PathError> {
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
    resolve_segments(root, &segs, trailing_slash, opts)
}

/// The rest of [`resolve`] for a folder root, after [`segments`]: `segs` are decoded and checked,
/// and relative to `root`.
pub(crate) fn resolve_segments(
    root: &Root,
    segs: &[String],
    trailing_slash: bool,
    opts: &ResolveOpts,
) -> Result<Resolved, PathError> {
    let joined = join_all(&root.canon, segs);
    if opts.names.hides_path(&root.canon, &joined) {
        return Err(PathError::NotFound);
    }
    // Missing paths, symlink loops and non-folder intermediates all read as not found.
    let canon = fs::canonicalize(&joined).map_err(|_| PathError::NotFound)?;
    if opts.names.hides_path(&root.canon, &canon) {
        return Err(PathError::NotFound);
    }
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
    let rel = build_rel(segs, meta.is_dir());
    Ok(Resolved {
        fs_path: canon,
        rel,
        meta,
        is_symlink,
    })
}

/// The file a raw `PUT` names: the decoded segments of `url_path` joined by `/`, with no
/// leading slash. Normalized like a `GET` path (empty and `.` segments are dropped, `..` and bad
/// encodings are refused), so the `PUT` and `GET` URLs name the same file. `BadRequest` when
/// there is no segment or the decoded path ends in `/`. Hidden names are not filtered here:
/// the upload's own name check gives them the same refusal an API upload gets.
pub fn asked_file(url_path: &str) -> Result<String, PathError> {
    let (segs, trailing_slash) = segments(url_path, &NameFilter::default())?;
    if segs.is_empty() || trailing_slash {
        return Err(PathError::BadRequest);
    }
    Ok(segs.join("/"))
}

/// The decoded, checked segments of a request path as a root-relative path (the root is the
/// empty path), with no disk access. This is the folder as asked, before any link is followed.
pub fn asked(url_path: &str, names: &NameFilter) -> Result<PathBuf, PathError> {
    let (segs, _) = segments(url_path, names)?;
    let rel: PathBuf = segs.iter().collect();
    if names.hides_real(&rel) {
        return Err(PathError::NotFound);
    }
    Ok(rel)
}

/// Checks every `/`-separated name of an upload's `name` (already decoded), with no disk access.
pub fn validate_rel_name(rel_name: &str) -> Result<(), PathError> {
    for n in rel_name.split('/') {
        validate_name(n)?;
        if bad_on_platform(n) {
            return Err(PathError::BadRequest);
        }
    }
    Ok(())
}

/// The real, root-relative location of `target`, which may not exist yet: the canonical deepest
/// existing ancestor plus the names that are missing. `Forbidden` when that ancestor is outside
/// the root, or when a link on the way can't be resolved.
pub fn real_of_new(root: &Root, target: &Path) -> Result<PathBuf, PathError> {
    let canon = canon_of_new(target)?;
    root.rel_of(&canon)
        .map(Path::to_path_buf)
        .ok_or(PathError::Forbidden)
}

/// The canonical path `target` has, or will have once made: [`real_of_new`] before it is placed
/// in a root, so it may lie outside every one.
pub(crate) fn canon_of_new(target: &Path) -> Result<PathBuf, PathError> {
    let mut missing = Vec::new();
    let mut cur = target;
    let mut canon = loop {
        match fs::canonicalize(cur) {
            Ok(c) => break c,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                // A dangling link is not a missing name: its target is unknown.
                if fs::symlink_metadata(cur).is_ok() {
                    return Err(PathError::Forbidden);
                }
                match (cur.components().next_back(), cur.parent()) {
                    (Some(name), Some(parent)) => {
                        missing.push(name);
                        cur = parent;
                    }
                    _ => return Err(PathError::Forbidden),
                }
            }
            Err(_) => return Err(PathError::Forbidden),
        }
    };
    for component in missing.into_iter().rev() {
        match component {
            std::path::Component::ParentDir => {
                canon.pop();
            }
            std::path::Component::Normal(name) => canon.push(name),
            _ => return Err(PathError::Forbidden),
        }
    }
    Ok(canon)
}

/// Whether a request URL names the cache, including through an alias. Used when a
/// missing file would otherwise be handed off to a fallback.
pub(crate) fn cache_request(root: &Root, names: &NameFilter, url_path: &str) -> bool {
    names.has_hidden_cache()
        && asked(url_path, &NameFilter::default())
            .is_ok_and(|rel| check_cache_target(root, names, &root.canon.join(rel)).is_err())
}

/// Refuses a write target in the reserved cache, including aliases and missing paths.
pub(crate) fn check_cache_target(
    root: &Root,
    names: &NameFilter,
    target: &Path,
) -> Result<(), PathError> {
    if names.has_hidden_cache()
        && (names.hides_path(&root.canon, target)
            || real_of_new(root, target).is_ok_and(|real| names.hides_real(&real)))
    {
        return Err(PathError::NotFound);
    }
    Ok(())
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
    join_new(root, parent, rel_name)
}

/// The rest of [`resolve_new`], with the parent already resolved inside `root` without following
/// external links.
pub(crate) fn join_new(
    root: &Root,
    parent: Resolved,
    rel_name: &str,
) -> Result<PathBuf, PathError> {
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

#[cfg(test)]
mod tests {
    use super::{rule_folder, virtual_path, Root};
    use std::path::Path;

    #[test]
    fn virtual_path_uses_url_separators_for_nested_paths() {
        assert_eq!(
            virtual_path(Path::new("nested/folder/file.txt")),
            "/nested/folder/file.txt"
        );
    }

    #[test]
    fn nested_rule_folder_error_uses_url_separators() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("nested")).unwrap();
        let root = Root::new(dir.path()).unwrap();

        let error = rule_folder(&root, Path::new("nested/missing"))
            .unwrap_err()
            .to_string();

        assert!(
            error.contains("the folder /nested/missing does not exist"),
            "{error}"
        );
    }
}
