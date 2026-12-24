//! The auth file: users read from a file, one per line.
//!
//! `--auth-file <FILE>` names a text file. Every line is one entry in the same syntax `--auth`
//! takes: `USER:PASS`, or with `--auth-header` a bare `USER`, who has no password. Each entry is
//! parsed later, when [`Config`](crate::config::Config) builds the users, as an `--auth` value
//! is, so the name rules and the hash rules live in one place. This module only turns text into
//! entries with their line numbers.
//!
//! - A line that is empty or only whitespace is skipped.
//! - A line whose first non-whitespace character is `#` is a comment and is skipped. There are
//!   no inline comments: a `#` later in a line is part of the password.
//! - Any other line is an entry, taken as written and not trimmed: spaces are legal in names and
//!   passwords. A name that starts with `#` can't be written in a file; use `--auth`.
//! - `\n` and `\r\n` both end a line. A leading UTF-8 byte order mark is dropped. An entry that
//!   still holds a `\r` (a CR-only line ending, or `\r` ending a last line with no `\n`) is
//!   refused when the users are built, since it would silently become part of the password.
//!
//! The file is read once, at startup.

use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use thiserror::Error;

/// A file that could not be read.
#[derive(Debug, Error)]
#[error("cannot read auth file {}: {source}", path.display())]
pub struct AuthFileError {
    path: PathBuf,
    source: io::Error,
}

/// The entries of an auth file, with the line each came from.
#[derive(Clone)]
pub struct AuthFile {
    /// The path as it was given.
    pub path: PathBuf,
    /// Each entry as written, with its 1-based line number.
    pub entries: Vec<(usize, String)>,
    /// The file's permission bits (`mode & 0o777`) when group or others can access it. `None`
    /// when only the owner can, when the file was not loaded from disk, and off Unix.
    pub open_mode: Option<u32>,
}

impl AuthFile {
    /// Reads the entries out of `text`. Pure: nothing is read from disk, and `open_mode` is `None`.
    pub fn parse(path: &Path, text: &str) -> AuthFile {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let entries = text
            .lines()
            .enumerate()
            .filter(|(_, line)| {
                let first = line.trim_start().chars().next();
                first.is_some_and(|c| c != '#')
            })
            .map(|(i, line)| (i + 1, line.to_string()))
            .collect();
        AuthFile {
            path: path.to_path_buf(),
            entries,
            open_mode: None,
        }
    }

    /// Opens and reads the file at `path`, and notes its permission bits.
    pub fn load(path: &Path) -> Result<AuthFile, AuthFileError> {
        let fail = |source| AuthFileError {
            path: path.to_path_buf(),
            source,
        };
        let mut file = File::open(path).map_err(fail)?;
        #[cfg(unix)]
        let open_mode = {
            use std::os::unix::fs::PermissionsExt;
            let mode = file.metadata().map_err(fail)?.permissions().mode();
            (mode & 0o077 != 0).then_some(mode & 0o777)
        };
        #[cfg(not(unix))]
        let open_mode = None;
        let mut text = String::new();
        file.read_to_string(&mut text).map_err(fail)?;
        let mut loaded = AuthFile::parse(path, &text);
        loaded.open_mode = open_mode;
        Ok(loaded)
    }

    /// Names one line of the file, for messages: `auth file <path>:<line>`.
    pub fn source(&self, line: usize) -> String {
        format!("auth file {}:{line}", self.path.display())
    }
}

/// Shows the path, the number of entries and the mode, never an entry: entries hold passwords.
impl fmt::Debug for AuthFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthFile")
            .field("path", &self.path)
            .field("entries", &self.entries.len())
            .field("open_mode", &self.open_mode)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(text: &str) -> Vec<(usize, String)> {
        AuthFile::parse(Path::new("users"), text).entries
    }

    #[test]
    fn entries_keep_their_line_numbers() {
        let text = "# header\n\nalice:one\n   \n# note\nbob:two\n";
        assert_eq!(
            entries(text),
            vec![(3, "alice:one".to_string()), (6, "bob:two".to_string())]
        );
    }

    #[test]
    fn blanks_and_comments_are_skipped() {
        assert!(entries("\n   \n\t\n# x\n  # x\n\t# x").is_empty());
    }

    #[test]
    fn entries_are_kept_as_written() {
        for line in ["a:p#w", "a:b:c", " a : p ", "a:"] {
            assert_eq!(entries(line), vec![(1, line.to_string())], "{line:?}");
        }
    }

    #[test]
    fn crlf_leaves_no_carriage_return() {
        let got = entries("a:1\r\nb:2\r\n");
        assert_eq!(got, vec![(1, "a:1".to_string()), (2, "b:2".to_string())]);
    }

    #[test]
    fn a_bare_carriage_return_stays_in_the_entry_so_it_can_be_refused() {
        let got = entries("a:1\r");
        assert_eq!(got, vec![(1, "a:1\r".to_string())]);
        let got = entries("a:1\rb:2");
        assert_eq!(got, vec![(1, "a:1\rb:2".to_string())]);
    }

    #[test]
    fn a_leading_byte_order_mark_is_dropped() {
        assert_eq!(
            entries("\u{feff}a:1\nb:2"),
            vec![(1, "a:1".to_string()), (2, "b:2".to_string())]
        );
        assert!(entries("\u{feff}# only a comment").is_empty());
    }

    #[test]
    fn empty_and_comment_only_texts_give_no_entries() {
        assert!(entries("").is_empty());
        assert!(entries("# one\n# two\n").is_empty());
    }

    #[test]
    fn debug_shows_no_entry() {
        let file = AuthFile::parse(Path::new("users"), "alice:hunter2\nbob:swordfish\n");
        let shown = format!("{file:?}");
        for secret in ["alice", "hunter2", "bob", "swordfish"] {
            assert!(!shown.contains(secret), "{shown}");
        }
        assert!(shown.contains("users"), "{shown}");
    }

    #[test]
    fn source_names_the_file_and_line() {
        let file = AuthFile::parse(Path::new("etc/users"), "a:b");
        assert_eq!(file.source(3), "auth file etc/users:3");
    }

    #[test]
    fn a_missing_file_is_an_error_naming_the_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nope");
        let message = AuthFile::load(&path).unwrap_err().to_string();
        assert!(message.starts_with("cannot read auth file"), "{message}");
        assert!(message.contains(&path.display().to_string()), "{message}");
    }

    #[test]
    fn a_file_that_is_not_utf8_is_an_error_without_its_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("users");
        std::fs::write(&path, b"alice:\xff\xfepassword\n").unwrap();
        let message = AuthFile::load(&path).unwrap_err().to_string();
        assert!(message.starts_with("cannot read auth file"), "{message}");
        assert!(message.contains(&path.display().to_string()), "{message}");
        assert!(
            !message.contains("alice") && !message.contains("password"),
            "{message}"
        );
    }

    #[test]
    fn load_reads_the_entries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("users");
        std::fs::write(&path, "# c\nalice:pw\n").unwrap();
        let file = AuthFile::load(&path).unwrap();
        assert_eq!(file.path, path);
        assert_eq!(file.entries, vec![(2, "alice:pw".to_string())]);
    }

    #[cfg(unix)]
    #[test]
    fn load_reports_the_mode_when_others_can_access_it() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("users");
        std::fs::write(&path, "a:b\n").unwrap();
        for (mode, want) in [
            (0o644, Some(0o644)),
            (0o640, Some(0o640)),
            (0o600, None),
            (0o400, None),
        ] {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
            assert_eq!(AuthFile::load(&path).unwrap().open_mode, want, "{mode:o}");
        }
    }
}
