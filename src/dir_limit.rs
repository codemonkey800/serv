//! A bound on how many direct children one request reads from a single directory, so a folder
//! with millions of names can't make a listing, a folder download or a `PROPFIND` do unbounded
//! work. Every entry the OS returns counts, before any filter (hidden, unreadable, probe names).

use std::fs;
use std::io;
use std::path::Path;

/// Most direct children one request reads from a single directory.
pub const MAX_DIR_CHILDREN: usize = 100_000;

/// The folder holds more than `limit` entries.
#[derive(Debug, thiserror::Error)]
#[error("the folder has more than {limit} entries")]
pub struct TooManyChildren {
    pub limit: usize,
}

/// `fs::read_dir` that fails once the directory has yielded more than `limit` entries.
pub fn read_dir(path: &Path, limit: usize) -> io::Result<Bounded> {
    Ok(Bounded {
        inner: fs::read_dir(path)?,
        seen: 0,
        limit,
        done: false,
    })
}

/// A `fs::ReadDir` that counts every item it yields, `Ok` or `Err`. The item after the
/// `limit`-th is `Err(io::Error::other(TooManyChildren { limit }))`, then `None` forever.
#[derive(Debug)]
pub struct Bounded {
    inner: fs::ReadDir,
    seen: usize,
    limit: usize,
    done: bool,
}

impl Iterator for Bounded {
    type Item = io::Result<fs::DirEntry>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        let item = self.inner.next()?;
        if self.seen >= self.limit {
            self.done = true;
            return Some(Err(io::Error::other(TooManyChildren { limit: self.limit })));
        }
        self.seen += 1;
        Some(item)
    }
}

/// Counts the directory without keeping anything: `Ok` at `limit` entries or fewer, the
/// `TooManyChildren` error above it.
pub fn check(path: &Path, limit: usize) -> io::Result<()> {
    for item in read_dir(path, limit)? {
        if let Err(e) = item
            && too_many(&e).is_some()
        {
            return Err(e);
        }
    }
    Ok(())
}

/// `Some(limit)` when `e` carries `TooManyChildren`.
pub fn too_many(e: &io::Error) -> Option<usize> {
    e.get_ref()?
        .downcast_ref::<TooManyChildren>()
        .map(|t| t.limit)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(n: usize) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..n {
            fs::write(dir.path().join(format!("f{i}")), "x").unwrap();
        }
        dir
    }

    #[test]
    fn exactly_the_limit_iterates_fully() {
        let dir = folder(3);
        let items: Vec<_> = read_dir(dir.path(), 3).unwrap().collect();
        assert_eq!(items.len(), 3);
        assert!(items.iter().all(Result::is_ok));
        check(dir.path(), 3).unwrap();
    }

    #[test]
    fn one_over_the_limit_yields_the_limit_then_an_error_then_none() {
        let dir = folder(4);
        let mut it = read_dir(dir.path(), 3).unwrap();
        for _ in 0..3 {
            assert!(it.next().unwrap().is_ok());
        }
        let err = it.next().unwrap().unwrap_err();
        assert_eq!(too_many(&err), Some(3));
        assert!(it.next().is_none());
        assert!(it.next().is_none());
        let err = check(dir.path(), 3).unwrap_err();
        assert_eq!(too_many(&err), Some(3));
    }

    #[test]
    fn too_many_ignores_other_errors() {
        let e = io::Error::from(io::ErrorKind::NotFound);
        assert_eq!(too_many(&e), None);
    }

    #[test]
    fn a_missing_folder_is_the_ordinary_error() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("nope");
        let e = read_dir(&missing, 3).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
        assert_eq!(too_many(&e), None);
        let e = check(&missing, 3).unwrap_err();
        assert_eq!(too_many(&e), None);
    }

    #[test]
    fn zero_limit_on_an_empty_folder_is_ok() {
        let dir = folder(0);
        assert_eq!(read_dir(dir.path(), 0).unwrap().count(), 0);
        check(dir.path(), 0).unwrap();
    }
}
