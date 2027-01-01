//! Folder handles for writes, and the ones behind [`crate::opened`]'s read opens.
//!
//! A [`Folder`] is the folder a write acts in. On Unix it is a descriptor reached from `/`
//! without following any symlink, so work done through it cannot be redirected by a component
//! that is swapped for a link or renamed after the path was checked: every entry is touched with
//! a `*at` call on that descriptor. Elsewhere it is the canonical path and the same `std::fs`
//! calls as before, with the callers' existing rechecks.
//!
//! The one place `unsafe` and the platform `cfg`s live is this module, so call sites have the
//! same shape on every OS.

use std::fs;
use std::time::SystemTime;

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub(crate) use unix::Directory;
#[cfg(unix)]
pub(crate) use unix::Folder;

#[cfg(not(unix))]
mod other;
#[cfg(not(unix))]
pub(crate) use other::Folder;
#[cfg(windows)]
pub(crate) use other::final_path;

#[cfg(test)]
mod tests;

/// A folder was swapped for a link, or replaced by something else, after it was checked (409).
pub(crate) const PATH_CHANGED: &str = "the folder changed during the request";

/// What kind of entry a [`Stat`] describes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    File,
    Dir,
    Symlink,
    Other,
}

/// The time and mode of a folder, which a folder download stores for it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DirStat {
    pub(crate) modified: Option<SystemTime>,
    /// The Unix `st_mode`; 0 elsewhere.
    pub(crate) mode: u32,
}

/// What `lstat` says about an entry: the kind, size and identity, without the
/// timestamps and ownership. Off Unix only the kind and the size are real; the rest are zero.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Stat {
    kind: Kind,
    len: u64,
    dev: u64,
    ino: u64,
    #[cfg(unix)]
    nlink: u64,
}

impl Stat {
    pub(crate) fn kind(&self) -> Kind {
        self.kind
    }

    pub(crate) fn is_file(&self) -> bool {
        self.kind == Kind::File
    }

    pub(crate) fn is_dir(&self) -> bool {
        self.kind == Kind::Dir
    }

    pub(crate) fn is_symlink(&self) -> bool {
        self.kind == Kind::Symlink
    }

    pub(crate) fn len(&self) -> u64 {
        self.len
    }

    /// The device the entry is on.
    pub(crate) fn dev(&self) -> u64 {
        self.dev
    }

    /// The entry's inode number.
    pub(crate) fn ino(&self) -> u64 {
        self.ino
    }

    #[cfg(unix)]
    pub(crate) fn nlink(&self) -> u64 {
        self.nlink
    }

    /// Both describe the same entry: same device and inode. Always `false` off Unix, where the
    /// identity is not known.
    pub(crate) fn same_entry(&self, other: &Stat) -> bool {
        cfg!(unix) && self.dev == other.dev && self.ino == other.ino
    }
}

impl From<&fs::Metadata> for Stat {
    fn from(meta: &fs::Metadata) -> Self {
        let kind = if meta.is_file() {
            Kind::File
        } else if meta.is_dir() {
            Kind::Dir
        } else if meta.is_symlink() {
            Kind::Symlink
        } else {
            Kind::Other
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Self {
                kind,
                len: meta.len(),
                dev: meta.dev(),
                ino: meta.ino(),
                nlink: meta.nlink(),
            }
        }
        #[cfg(not(unix))]
        Self {
            kind,
            len: meta.len(),
            dev: 0,
            ino: 0,
        }
    }
}

impl Folder {
    /// Canonicalize `dir` and open it as its own root, for unit tests.
    #[cfg(test)]
    pub(crate) fn at(dir: &std::path::Path) -> super::WriteResult<Self> {
        let dir = dir.canonicalize()?;
        Self::open(&dir, &dir)
    }
}

#[cfg(test)]
type OpenHook = Box<dyn FnOnce(&std::path::Path)>;

#[cfg(test)]
thread_local! {
    /// Runs once, at the start of the next `Folder::open*` on this thread, with the path about
    /// to be walked. Tests swap a folder for a link, or move one away, inside it.
    pub(crate) static BEFORE_OPEN: std::cell::Cell<Option<OpenHook>> =
        const { std::cell::Cell::new(None) };
}

#[cfg(test)]
fn run_before_open(path: &std::path::Path) {
    BEFORE_OPEN.with(|hook| {
        if let Some(hook) = hook.take() {
            hook(path);
        }
    });
}
