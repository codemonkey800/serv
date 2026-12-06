//! The path prefix serv is mounted under (`--path-prefix /files`).
//!
//! [`PathPrefix`] owns parsing, stripping and URL building. Every URL the server writes goes
//! through [`PathPrefix::join`] or [`PathPrefix::url`].

use std::fmt;

use thiserror::Error;

/// A normalized path prefix: `""` (none) or `/seg[/seg...]`, never with a trailing slash.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PathPrefix(String);

/// Why a prefix was rejected by [`PathPrefix::parse`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PrefixError {
    #[error("path prefix has an empty segment (a doubled slash)")]
    EmptySegment,
    #[error("path prefix segment {0:?} is not allowed; `.` and `..` cannot be used")]
    DotSegment(String),
    #[error(
        "path prefix segment {segment:?} contains {ch:?}; only letters, digits and `-` `.` `_` `~` are allowed"
    )]
    InvalidChar { segment: String, ch: char },
}

/// The result of [`PathPrefix::strip`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stripped<'a> {
    /// The path is under the prefix; the rest starts with `/`.
    Inside(&'a str),
    /// The path is exactly the prefix, with no trailing slash.
    Bare,
    /// The path is not under the prefix.
    Outside,
}

impl PathPrefix {
    /// Parses and normalizes a prefix: `files`, `/files` and `/files/` all mean `/files`;
    /// an empty string or `/` means no prefix.
    pub fn parse(s: &str) -> Result<PathPrefix, PrefixError> {
        let s = s.strip_prefix('/').unwrap_or(s);
        let s = s.strip_suffix('/').unwrap_or(s);
        if s.is_empty() {
            return Ok(PathPrefix::default());
        }
        for segment in s.split('/') {
            if segment.is_empty() {
                return Err(PrefixError::EmptySegment);
            }
            if segment == "." || segment == ".." {
                return Err(PrefixError::DotSegment(segment.to_string()));
            }
            if let Some(ch) = segment
                .chars()
                .find(|c| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | '~')))
            {
                return Err(PrefixError::InvalidChar {
                    segment: segment.to_string(),
                    ch,
                });
            }
        }
        Ok(PathPrefix(format!("/{s}")))
    }

    /// True when there is no prefix.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The normalized prefix: `""` or `/files`.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Splits a raw request path into inside, bare or outside the prefix. Matching is
    /// byte-exact, case-sensitive and by whole segments.
    pub fn strip<'a>(&self, path: &'a str) -> Stripped<'a> {
        if self.0.is_empty() {
            return Stripped::Inside(path);
        }
        match path.strip_prefix(self.0.as_str()) {
            Some("") => Stripped::Bare,
            Some(rest) if rest.starts_with('/') => Stripped::Inside(rest),
            _ => Stripped::Outside,
        }
    }

    /// The prefix followed by `path`, which must start with `/`.
    pub fn join(&self, path: &str) -> String {
        debug_assert!(path.starts_with('/'), "join needs a root-relative path");
        format!("{}{path}", self.0)
    }

    /// `origin` followed by `join(path)`.
    pub fn url(&self, origin: &str, path: &str) -> String {
        format!("{origin}{}", self.join(path))
    }
}

impl fmt::Display for PathPrefix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> PathPrefix {
        PathPrefix::parse(s).unwrap()
    }

    #[test]
    fn normalizes() {
        assert_eq!(p("files").as_str(), "/files");
        assert_eq!(p("/files").as_str(), "/files");
        assert_eq!(p("/files/").as_str(), "/files");
        assert_eq!(p("/a/b").as_str(), "/a/b");
        assert_eq!(p("/a.b/c-d_e~f").as_str(), "/a.b/c-d_e~f");
        assert!(p("").is_empty());
        assert!(p("/").is_empty());
        assert_eq!(p("/files").to_string(), "/files");
        assert!(PathPrefix::default().is_empty());
    }

    #[test]
    fn rejects_bad_values() {
        assert_eq!(PathPrefix::parse("a//b"), Err(PrefixError::EmptySegment));
        assert_eq!(PathPrefix::parse("//a"), Err(PrefixError::EmptySegment));
        assert_eq!(
            PathPrefix::parse(".."),
            Err(PrefixError::DotSegment("..".into()))
        );
        assert_eq!(
            PathPrefix::parse("/a/./b"),
            Err(PrefixError::DotSegment(".".into()))
        );
        for (input, ch) in [
            ("a b", ' '),
            ("a%2Fb", '%'),
            ("a?b", '?'),
            ("caf\u{e9}", '\u{e9}'),
        ] {
            match PathPrefix::parse(input) {
                Err(PrefixError::InvalidChar { ch: got, .. }) => assert_eq!(got, ch, "{input}"),
                other => panic!("{input:?} gave {other:?}"),
            }
        }
    }

    #[test]
    fn error_messages_name_the_bad_part() {
        let msg = PathPrefix::parse("a/b c").unwrap_err().to_string();
        assert!(msg.contains("b c"), "{msg}");
        let msg = PathPrefix::parse("a/../b").unwrap_err().to_string();
        assert!(msg.contains(".."), "{msg}");
    }

    #[test]
    fn strips_whole_segments() {
        let f = p("/files");
        assert_eq!(f.strip("/files/x"), Stripped::Inside("/x"));
        assert_eq!(f.strip("/files/"), Stripped::Inside("/"));
        assert_eq!(f.strip("/files"), Stripped::Bare);
        assert_eq!(f.strip("/filesx"), Stripped::Outside);
        assert_eq!(f.strip("/filesx/a"), Stripped::Outside);
        assert_eq!(f.strip("/FILES/x"), Stripped::Outside);
        assert_eq!(f.strip("/x/files"), Stripped::Outside);
        assert_eq!(f.strip("/"), Stripped::Outside);
        assert_eq!(p("/a/b").strip("/a/b/c"), Stripped::Inside("/c"));
        assert_eq!(p("/a/b").strip("/a"), Stripped::Outside);
    }

    #[test]
    fn no_prefix_is_always_inside() {
        let none = PathPrefix::default();
        assert_eq!(none.strip("/x/y"), Stripped::Inside("/x/y"));
        assert_eq!(none.strip("/"), Stripped::Inside("/"));
    }

    #[test]
    fn join_and_url() {
        assert_eq!(p("/files").join("/a/b"), "/files/a/b");
        assert_eq!(p("/files").join("/"), "/files/");
        assert_eq!(PathPrefix::default().join("/a"), "/a");
        assert_eq!(
            p("/files").url("http://h:1", "/dav/"),
            "http://h:1/files/dav/"
        );
        assert_eq!(PathPrefix::default().url("http://h:1", "/"), "http://h:1/");
    }
}
