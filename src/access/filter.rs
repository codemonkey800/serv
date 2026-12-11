//! The read filter: what one caller may read, by folder, as a value that is cheap to ask.
//!
//! Search runs it on up to a million entries, so a question never allocates.

use std::path::{Path, PathBuf};

/// One rule's folder and whether the caller can `read` there.
#[derive(Debug, Clone)]
struct Entry {
    /// `/`-joined with a leading and a trailing `/`: the root is `/`, a folder `/a/b/`.
    text: String,
    /// The same folder as a root-relative path (empty for the root).
    path: PathBuf,
    read: bool,
}

/// Which folders one caller may read, from the closest rule.
///
/// Build it with [`Access::read_filter`](super::Access::read_filter).
#[derive(Debug, Clone)]
pub struct ReadFilter {
    /// Deepest folder first, so the first match is the closest rule.
    entries: Vec<Entry>,
    /// What every entry says, when they all agree.
    uniform: Option<bool>,
}

impl ReadFilter {
    /// A filter that allows everything, for callers with no rules to apply.
    pub fn all() -> ReadFilter {
        ReadFilter {
            entries: Vec::new(),
            uniform: Some(true),
        }
    }

    /// Builds the filter from `(folder, can read)` pairs, deepest folder first. Folders are
    /// root-relative with no leading `/` (the root is the empty path).
    pub(super) fn new(rules: impl Iterator<Item = (PathBuf, bool)>) -> ReadFilter {
        let entries: Vec<Entry> = rules
            .map(|(path, read)| {
                let mut text = String::from("/");
                for part in path.components() {
                    text.push_str(&part.as_os_str().to_string_lossy());
                    text.push('/');
                }
                Entry { text, path, read }
            })
            .collect();
        let uniform = match entries.first() {
            Some(first) if entries.iter().all(|e| e.read == first.read) => Some(first.read),
            Some(_) => None,
            None => Some(true),
        };
        ReadFilter { entries, uniform }
    }

    /// Whether the caller can read at `rel`: a root-relative path with a leading `/` and `/`
    /// separators. A trailing `/` is fine. The closest rule decides, by whole segments, so
    /// `/a/` covers `/a/b` and `/a` but not `/ab`.
    pub fn allows(&self, rel: &str) -> bool {
        for e in &self.entries {
            // `rel` without its trailing `/` is the folder itself when it is one byte short.
            if rel.starts_with(&e.text)
                || (rel.len() + 1 == e.text.len() && e.text.starts_with(rel))
            {
                return e.read;
            }
        }
        // Only an empty filter ends here, and it allows everything.
        true
    }

    /// Like [`allows`](Self::allows), for a root-relative [`Path`] with no leading `/`.
    pub fn allows_path(&self, rel: &Path) -> bool {
        for e in &self.entries {
            if rel.starts_with(&e.path) {
                return e.read;
            }
        }
        true
    }

    /// `Some(x)` when every rule gives the same answer, so a caller can skip the per-entry work.
    pub fn uniform(&self) -> Option<bool> {
        self.uniform
    }
}
