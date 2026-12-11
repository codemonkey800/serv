//! Live reload: file watcher, SSE events and HTML injection.
//!
//! With `--live-reload`, a recursive notify watcher on the root feeds a debounce thread.
//! When the root is one file, the watcher is on its parent folder instead (non-recursive, so
//! an atomic save that renames over the file is still seen) and events for anything but the
//! file itself are dropped.
//! Each quiet batch becomes one [`Change`] on a broadcast channel: `css` when every changed
//! file is a `.css`, else `reload`. Upload temp files (`.serv-upload-*.part`) and paths with a
//! name the [`NameFilter`] excludes are ignored.

use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use bytes::Bytes;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::broadcast;

use crate::config::Config;
use crate::names::NameFilter;
use crate::prefix::PathPrefix;
use crate::state::AppState;

/// How long the watcher waits for quiet before publishing a batch.
pub const DEBOUNCE: Duration = Duration::from_millis(100);

/// The tag inserted into served HTML. The script URL carries the path prefix, and the script
/// finds its event stream from that URL.
pub fn script_tag(prefix: &PathPrefix) -> String {
    format!(
        r#"<script src="{}"></script>"#,
        prefix.join("/__serv/livereload.js")
    )
}

/// One published change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// `"css"` or `"reload"`.
    pub event: &'static str,
    /// Root-relative path with `/` separators and no leading slash.
    pub path: String,
}

/// Live reload state. Inert (no watcher, no channel) without `--live-reload`.
pub struct Reload {
    inner: Option<Inner>,
}

struct Inner {
    tx: broadcast::Sender<Change>,
    /// Kept alive for the watch; dropping it stops the debounce thread too.
    _watcher: Option<RecommendedWatcher>,
}

impl std::fmt::Debug for Reload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reload")
            .field("enabled", &self.inner.is_some())
            .finish()
    }
}

impl Reload {
    pub fn new(config: &Config, names: Arc<NameFilter>) -> Reload {
        if !config.live_reload {
            return Reload { inner: None };
        }
        let (tx, _) = broadcast::channel(64);
        let root = std::fs::canonicalize(&config.root).unwrap_or_else(|_| config.root.clone());
        let watcher = match start_watcher(&root, &config.root, names, tx.clone()) {
            Ok(w) => Some(w),
            Err(e) => {
                tracing::warn!("live reload: cannot watch {}: {e}", root.display());
                None
            }
        };
        Reload {
            inner: Some(Inner {
                tx,
                _watcher: watcher,
            }),
        }
    }

    pub fn enabled(&self) -> bool {
        self.inner.is_some()
    }

    /// A receiver for future changes, or `None` when live reload is off.
    pub fn subscribe(&self) -> Option<broadcast::Receiver<Change>> {
        self.inner.as_ref().map(|i| i.tx.subscribe())
    }
}

fn start_watcher(
    canon: &Path,
    given: &Path,
    names: Arc<NameFilter>,
    tx: broadcast::Sender<Change>,
) -> notify::Result<RecommendedWatcher> {
    let (raw_tx, raw_rx) = mpsc::channel::<PathBuf>();
    let roots = vec![canon.to_path_buf(), given.to_path_buf()];
    // A file root is watched through its parent folder, so drop siblings here: they must not
    // reach the debounce loop, where each one would restart the quiet timer.
    let only_file = canon.is_file().then(|| roots.clone());
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        let Ok(ev) = res else { return };
        if matches!(ev.kind, EventKind::Access(_)) {
            return;
        }
        for p in ev.paths {
            if only_file.as_deref().is_some_and(|f| !is_one_of(&p, f)) {
                continue;
            }
            let _ = raw_tx.send(p);
        }
    })?;
    match canon.parent().filter(|_| canon.is_file()) {
        Some(parent) => watcher.watch(parent, RecursiveMode::NonRecursive)?,
        None => watcher.watch(canon, RecursiveMode::Recursive)?,
    }
    std::thread::Builder::new()
        .name("serv-livereload".into())
        .spawn(move || debounce_loop(raw_rx, &roots, &names, &tx))
        .map_err(|e| notify::Error::generic(&e.to_string()))?;
    Ok(watcher)
}

/// Whether `p` is exactly one of `files`.
fn is_one_of(p: &Path, files: &[PathBuf]) -> bool {
    files.iter().any(|f| f == p)
}

/// Collects paths until [`DEBOUNCE`] passes with nothing new, then publishes one change.
/// Ends when the watcher (the only sender) is dropped.
fn debounce_loop(
    rx: mpsc::Receiver<PathBuf>,
    roots: &[PathBuf],
    names: &NameFilter,
    tx: &broadcast::Sender<Change>,
) {
    while let Ok(first) = rx.recv() {
        let mut batch = vec![first];
        loop {
            match rx.recv_timeout(DEBOUNCE) {
                Ok(p) => batch.push(p),
                Err(mpsc::RecvTimeoutError::Timeout) => break,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    if let Some(c) = classify(&batch, roots, names) {
                        let _ = tx.send(c);
                    }
                    return;
                }
            }
        }
        if let Some(c) = classify(&batch, roots, names) {
            // No subscribers is fine.
            let _ = tx.send(c);
        }
    }
}

/// Turns a batch of absolute paths into one change, or `None` when every path is ignored.
/// A path with a segment `names` excludes (a `--hide` match, or a dotfile with
/// `--no-dotfiles`) is ignored, so its name never reaches a client. A root that is the one
/// served file is never filtered: the operator named it, and startup refuses a served name the
/// filter excludes.
pub fn classify(batch: &[PathBuf], roots: &[PathBuf], names: &NameFilter) -> Option<Change> {
    let rels: Vec<String> = batch
        .iter()
        .filter_map(|p| {
            let rel = relative(p, roots)?;
            let file_root = roots.iter().any(|r| r == p && r.is_file());
            let hidden = !file_root && rel.split('/').any(|seg| names.excludes(seg));
            (!ignored(&rel) && !hidden).then_some(rel)
        })
        .collect();
    let last = rels.last()?.clone();
    let all_css = rels.iter().all(|r| is_css(r));
    Some(Change {
        event: if all_css { "css" } else { "reload" },
        path: last,
    })
}

fn relative(p: &Path, roots: &[PathBuf]) -> Option<String> {
    let (root, rel) = roots
        .iter()
        .find_map(|r| p.strip_prefix(r).ok().map(|rel| (r, rel)))?;
    let parts: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    if parts.is_empty() && root.is_file() {
        // The root is the one served file: its path is its name.
        return Some(root.file_name()?.to_string_lossy().into_owned());
    }
    Some(parts.join("/"))
}

/// Upload temp files: a last segment like `.serv-upload-<id>.part`.
fn ignored(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    name.starts_with(".serv-upload-") && name.ends_with(".part")
}

fn is_css(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    name.len() > 4 && name[name.len() - 4..].eq_ignore_ascii_case(".css")
}

/// Injects the live reload script into `html`. `None` when live reload is off.
pub fn maybe_inject(s: &AppState, html: Bytes) -> Option<Bytes> {
    if !s.config.live_reload {
        return None;
    }
    Some(inject(&html, &s.config.path_prefix))
}

/// Inserts [`script_tag`] before the last `</body>`, else the last `</html>`, else at the end.
/// Matching is ASCII case-insensitive.
pub fn inject(html: &[u8], prefix: &PathPrefix) -> Bytes {
    let tag = script_tag(prefix);
    let at = rfind_ci(html, b"</body>")
        .or_else(|| rfind_ci(html, b"</html>"))
        .unwrap_or(html.len());
    let mut out = Vec::with_capacity(html.len() + tag.len());
    out.extend_from_slice(&html[..at]);
    out.extend_from_slice(tag.as_bytes());
    out.extend_from_slice(&html[at..]);
    Bytes::from(out)
}

fn rfind_ci(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.len() > hay.len() {
        return None;
    }
    (0..=hay.len() - needle.len())
        .rev()
        .find(|&i| hay[i..i + needle.len()].eq_ignore_ascii_case(needle))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_batches() {
        let roots = vec![PathBuf::from("/r")];
        let names = NameFilter::default();
        let c = classify(&[PathBuf::from("/r/a/site.css")], &roots, &names).unwrap();
        assert_eq!(c.event, "css");
        assert_eq!(c.path, "a/site.css");
        let c = classify(
            &[PathBuf::from("/r/site.css"), PathBuf::from("/r/index.html")],
            &roots,
            &names,
        )
        .unwrap();
        assert_eq!(c.event, "reload");
        assert_eq!(c.path, "index.html");
        assert!(classify(&[PathBuf::from("/r/.serv-upload-abc.part")], &roots, &names).is_none());
        assert!(classify(&[PathBuf::from("/elsewhere/x.html")], &roots, &names).is_none());
        let c = classify(
            &[
                PathBuf::from("/r/.serv-upload-1.part"),
                PathBuf::from("/r/b.CSS"),
            ],
            &roots,
            &names,
        )
        .unwrap();
        assert_eq!(c.event, "css");
    }

    #[test]
    fn only_the_served_file_passes_the_watcher_filter() {
        let files = vec![
            PathBuf::from("/d/report.html"),
            PathBuf::from("rel/report.html"),
        ];
        assert!(is_one_of(Path::new("/d/report.html"), &files));
        assert!(is_one_of(Path::new("rel/report.html"), &files));
        assert!(!is_one_of(Path::new("/d/other.html"), &files));
        assert!(!is_one_of(Path::new("/d/report.html.swp"), &files));
        assert!(!is_one_of(Path::new("/d"), &files));
    }

    #[test]
    fn classify_with_a_file_root() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("report.html");
        std::fs::write(&file, "x").unwrap();
        let roots = vec![file.clone()];
        let names = NameFilter::default();
        let c = classify(std::slice::from_ref(&file), &roots, &names).unwrap();
        assert_eq!((c.event, c.path.as_str()), ("reload", "report.html"));
        assert!(classify(&[dir.path().join("other.html")], &roots, &names).is_none());
        assert!(classify(&[dir.path().join("report.html.bak")], &roots, &names).is_none());
        assert!(classify(&[dir.path().to_path_buf()], &roots, &names).is_none());

        let css = dir.path().join("site.css");
        std::fs::write(&css, "a{}").unwrap();
        let c = classify(
            std::slice::from_ref(&css),
            std::slice::from_ref(&css),
            &names,
        )
        .unwrap();
        assert_eq!((c.event, c.path.as_str()), ("css", "site.css"));
    }

    #[test]
    fn classify_never_filters_the_served_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".secret.html");
        std::fs::write(&file, "x").unwrap();
        let names = NameFilter::new(false, &[]).unwrap();
        let c = classify(
            std::slice::from_ref(&file),
            std::slice::from_ref(&file),
            &names,
        )
        .unwrap();
        assert_eq!(c.path, ".secret.html");
    }

    #[test]
    fn classify_drops_excluded_names() {
        use crate::names::Pattern;
        let roots = vec![PathBuf::from("/r")];
        let hide: Vec<Pattern> = vec!["*.key".parse().unwrap(), "node_modules".parse().unwrap()];
        let names = NameFilter::new(false, &hide).unwrap();
        let c = |p: &str| classify(&[PathBuf::from(p)], &roots, &names);
        assert!(c("/r/vis/secret.key").is_none());
        assert!(c("/r/vis/SECRET.KEY").is_none());
        assert!(c("/r/node_modules/pkg/a.js").is_none());
        assert!(c("/r/.git/HEAD").is_none());
        assert!(c("/r/a/.env").is_none());
        let both = classify(
            &[
                PathBuf::from("/r/vis/secret.key"),
                PathBuf::from("/r/vis/a.html"),
            ],
            &roots,
            &names,
        )
        .unwrap();
        assert_eq!(both.path, "vis/a.html");
        assert_eq!(c("/r/vis/a.html").unwrap().path, "vis/a.html");
    }
}
