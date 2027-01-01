//! Scan and evict through the same directory. A path left behind by a move may name
//! something else by the time the eviction runs.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Resolves a configured cache path without creating its missing directories. An existing
/// symlink with a missing target still supplies a destination that can be reserved at startup.
pub(crate) fn location(path: &Path) -> io::Result<PathBuf> {
    const MAX_CACHE_SYMLINKS: usize = 40;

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

struct Entry {
    name: OsString,
    modified: SystemTime,
    len: u64,
    #[cfg(unix)]
    stat: crate::write::Stat,
}

pub(super) fn prune(path: &Path, cap: u64) -> io::Result<u64> {
    prune_with(path, cap, || {})
}

fn prune_with(path: &Path, cap: u64, before_evict: impl FnOnce()) -> io::Result<u64> {
    // A cache subdirectory that is a symlink isn't managed by eviction.
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Ok(0),
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(err) => return Err(err),
    }
    let mut dir = CacheDir::open(path)?;
    let mut entries = dir.entries()?;
    let mut total = entries
        .iter()
        .fold(0_u64, |n, entry| n.saturating_add(entry.len));
    if total > cap {
        let target = cap - cap.div_ceil(5);
        entries.sort_unstable_by(|a, b| (&a.modified, &a.name).cmp(&(&b.modified, &b.name)));
        before_evict();
        for entry in entries {
            if total <= target {
                break;
            }
            match dir.remove(&entry) {
                Err(err) if err.kind() != io::ErrorKind::NotFound => {
                    tracing::warn!(path = %path.join(&entry.name).display(), "could not evict thumbnail: {err}");
                }
                _ => total = total.saturating_sub(entry.len),
            }
        }
    }
    Ok(total)
}

fn is_cache_filename(name: &OsStr) -> bool {
    let Some((key, ext)) = name.to_str().and_then(|name| name.split_once('.')) else {
        return false;
    };
    matches!(ext, "jpg" | "png")
        && key.len() == 16
        && key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(unix)]
struct CacheDir(crate::write::Directory);

#[cfg(unix)]
impl CacheDir {
    fn open(path: &Path) -> io::Result<Self> {
        Ok(Self(crate::write::Directory::open(path)?))
    }

    fn entries(&mut self) -> io::Result<Vec<Entry>> {
        let mut entries = Vec::new();
        while let Some(name) = self.0.next_name()? {
            if !is_cache_filename(name) {
                continue;
            }
            let name = name.to_owned();
            match self.0.folder().stat_modified(&name) {
                Ok((stat, modified)) if stat.is_file() => entries.push(Entry {
                    name,
                    modified: modified.unwrap_or(UNIX_EPOCH),
                    len: stat.len(),
                    stat,
                }),
                Ok(_) => {}
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => return Err(err),
            }
        }
        Ok(entries)
    }

    fn remove(&self, entry: &Entry) -> io::Result<()> {
        let folder = self.0.folder();
        let current = folder.lstat(&entry.name)?;
        if current.is_file() && current.same_entry(&entry.stat) {
            folder.unlink(&entry.name)?;
        }
        Ok(())
    }
}

#[cfg(windows)]
struct CacheDir {
    path: std::path::PathBuf,
    pin: fs::File,
}

#[cfg(windows)]
impl CacheDir {
    fn open(path: &Path) -> io::Result<Self> {
        Ok(Self {
            path: path.to_owned(),
            pin: crate::opened::pinned_dir(path)?,
        })
    }

    fn entries(&mut self) -> io::Result<Vec<Entry>> {
        let mut entries = Vec::new();
        for item in fs::read_dir(&self.path)? {
            let item = item?;
            let name = item.file_name();
            if !is_cache_filename(&name) {
                continue;
            }
            match item.metadata() {
                Ok(meta) if meta.is_file() => entries.push(Entry {
                    name,
                    modified: meta.modified().unwrap_or(UNIX_EPOCH),
                    len: meta.len(),
                }),
                Ok(_) => {}
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => return Err(err),
            }
        }
        Ok(entries)
    }

    fn remove(&self, entry: &Entry) -> io::Result<()> {
        // The pin blocks a rename of the cache. Also stop if its path has changed.
        if crate::write::final_path(&self.pin)?.as_os_str() != self.path.as_os_str() {
            return Err(io::ErrorKind::NotFound.into());
        }
        let path = self.path.join(&entry.name);
        let meta = fs::symlink_metadata(&path)?;
        if meta.is_file() && meta.len() == entry.len && meta.modified().ok() == Some(entry.modified)
        {
            fs::remove_file(path)?;
        }
        Ok(())
    }
}

#[cfg(not(any(unix, windows)))]
struct CacheDir;

#[cfg(not(any(unix, windows)))]
impl CacheDir {
    fn open(_: &Path) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn entries(&mut self) -> io::Result<Vec<Entry>> {
        unreachable!()
    }

    fn remove(&self, _: &Entry) -> io::Result<()> {
        unreachable!()
    }
}

#[cfg(all(test, any(unix, windows)))]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn eviction_refuses_a_symlink_at_the_cache_subdirectory() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let elsewhere = base.join("elsewhere");
        let image = elsewhere.join("0123456789abcdef.png");
        fs::create_dir(&elsewhere).unwrap();
        fs::write(&image, b"unrelated").unwrap();
        let cache = base.join("thumbs");
        std::os::unix::fs::symlink(&elsewhere, &cache).unwrap();

        assert_eq!(prune(&cache, 0).unwrap(), 0);
        assert_eq!(fs::read(image).unwrap(), b"unrelated");
    }

    #[test]
    fn eviction_stays_with_the_directory_it_scanned() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let cache = base.join("thumbs");
        let relocated = base.join("relocated");
        let name = "0123456789abcdef.png";
        fs::create_dir(&cache).unwrap();
        fs::write(cache.join(name), b"thumbnail").unwrap();
        let remaining = prune_with(&cache, 0, || {
            #[cfg(unix)]
            {
                fs::rename(&cache, &relocated).unwrap();
                fs::create_dir(&cache).unwrap();
                fs::write(cache.join(name), b"unrelated").unwrap();
            }
            #[cfg(windows)]
            assert!(fs::rename(&cache, &relocated).is_err());
        })
        .unwrap();
        assert_eq!(remaining, 0);
        #[cfg(unix)]
        {
            assert!(!relocated.join(name).exists());
            assert_eq!(fs::read(cache.join(name)).unwrap(), b"unrelated");
        }
        #[cfg(windows)]
        assert!(!cache.join(name).exists());
    }
}
