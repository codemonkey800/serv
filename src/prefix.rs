//! The path prefix serv is mounted under (`--path-prefix /files`).
//!
//! [`PathPrefix`] owns parsing, stripping and URL building. Every URL the server writes goes
//! through [`PathPrefix::join`] or [`PathPrefix::url`]. `--random-route` is the same mechanism:
//! [`PathPrefix::with_random_segment`] adds one random segment under the prefix.

use std::convert::Infallible;
use std::fmt::{self, Write as _};
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::Request;
use axum::http::header::{self, HeaderValue};
use axum::http::uri::{PathAndQuery, Uri};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use futures_util::stream;
use rand::TryRng;
use rand::rngs::{SysError, SysRng};
use serde::Deserialize;
use subtle::ConstantTimeEq;
use thiserror::Error;
use tower::ServiceExt;

/// Bytes of OS randomness in a `--random-route` segment: 128 bits.
pub const RANDOM_SEGMENT_BYTES: usize = 16;

/// A normalized path prefix: `""` (none) or `/seg[/seg...]`, never with a trailing slash.
///
/// Deserializes from a string through [`PathPrefix::parse`], so the config file normalizes and
/// validates it like the flag.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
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

    /// The last segment, without a slash. `None` when there is no prefix. With `--random-route`
    /// this is the secret.
    pub fn last_segment(&self) -> Option<&str> {
        self.0.rsplit('/').next().filter(|s| !s.is_empty())
    }

    /// This prefix with a fresh random segment under it, for `--random-route`:
    /// `""` becomes `/<32 hex>`, `/files` becomes `/files/<32 hex>`.
    ///
    /// The segment is [`RANDOM_SEGMENT_BYTES`] bytes from the operating system's
    /// random source, as lowercase hex. It is a secret: it is never stored.
    pub fn with_random_segment(&self) -> Result<PathPrefix, SysError> {
        let mut bytes = [0u8; RANDOM_SEGMENT_BYTES];
        SysRng.try_fill_bytes(&mut bytes)?;
        let mut out = String::with_capacity(self.0.len() + 1 + bytes.len() * 2);
        out.push_str(&self.0);
        out.push('/');
        for b in bytes {
            let _ = write!(out, "{b:02x}");
        }
        Ok(PathPrefix(out))
    }

    /// Splits a raw request path into inside, bare or outside the prefix. Matching is
    /// byte-exact, case-sensitive and by whole segments. The prefix bytes are compared in
    /// constant time, because the prefix may hold the `--random-route` secret.
    pub fn strip<'a>(&self, path: &'a str) -> Stripped<'a> {
        if self.0.is_empty() {
            return Stripped::Inside(path);
        }
        let n = self.0.len();
        let Some(head) = path.as_bytes().get(..n) else {
            return Stripped::Outside;
        };
        if !bool::from(head.ct_eq(self.0.as_bytes())) {
            return Stripped::Outside;
        }
        // The prefix is ASCII, so `n` is a char boundary once the bytes match.
        match &path[n..] {
            "" => Stripped::Bare,
            rest if rest.starts_with('/') => Stripped::Inside(rest),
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

impl TryFrom<String> for PathPrefix {
    type Error = PrefixError;

    fn try_from(s: String) -> Result<PathPrefix, PrefixError> {
        PathPrefix::parse(&s)
    }
}

impl fmt::Display for PathPrefix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Mounts `inner` under `prefix`: the one place the prefix is stripped.
///
/// A request inside the prefix reaches `inner` with the prefix removed from its path (the
/// scheme, authority, query and extensions are kept). The bare prefix is a 301 to
/// `{prefix}/`; anything else is a 404 that is never asked about auth, `--spa`, `-P` or
/// `404.html`. With no prefix `inner` is returned untouched.
///
/// This is a fallback service rather than a layer or `Router::nest`: layers run after routing,
/// so a rewrite there is too late, and `nest` can't redirect the bare prefix.
pub fn mount(inner: Router, prefix: &PathPrefix) -> Router {
    if prefix.is_empty() {
        return inner;
    }
    let prefix = Arc::new(prefix.clone());
    Router::new().fallback(move |req: Request| {
        let inner = inner.clone();
        let prefix = prefix.clone();
        async move { handle(inner, &prefix, req).await }
    })
}

async fn handle(inner: Router, prefix: &PathPrefix, req: Request) -> Response {
    let (mut parts, body) = req.into_parts();
    let query = parts.uri.query().map(str::to_owned);
    let rest = match prefix.strip(parts.uri.path()) {
        Stripped::Inside(rest) => rest.to_owned(),
        Stripped::Bare => return redirect_to_root(prefix, query.as_deref()),
        Stripped::Outside => return crate::fallback::outside_prefix(&parts.headers),
    };
    let pq = match &query {
        Some(q) => format!("{rest}?{q}"),
        None => rest,
    };
    let Ok(pq) = pq.parse::<PathAndQuery>() else {
        return bad_path();
    };
    let mut uri_parts = parts.uri.clone().into_parts();
    uri_parts.path_and_query = Some(pq);
    let Ok(uri) = Uri::from_parts(uri_parts) else {
        return bad_path();
    };
    parts.uri = uri;
    let head = parts.method == Method::HEAD;
    let res = match inner.oneshot(Request::from_parts(parts, body)).await {
        Ok(res) => res,
        Err(never) => match never {},
    };
    if head && !res.headers().contains_key(header::CONTENT_LENGTH) {
        // The inner router already emptied this HEAD body. Without a size hint the outer
        // router would read it as an exact zero and add `Content-Length: 0`.
        let (parts, _) = res.into_parts();
        let empty = stream::empty::<Result<Bytes, Infallible>>();
        return Response::from_parts(parts, Body::from_stream(empty));
    }
    res
}

/// 301 from the bare prefix to `{prefix}/`, keeping the query.
fn redirect_to_root(prefix: &PathPrefix, query: Option<&str>) -> Response {
    let mut loc = prefix.join("/");
    if let Some(q) = query {
        loc.push('?');
        loc.push_str(q);
    }
    match HeaderValue::from_str(&loc) {
        Ok(v) => (StatusCode::MOVED_PERMANENTLY, [(header::LOCATION, v)]).into_response(),
        Err(_) => bad_path(),
    }
}

fn bad_path() -> Response {
    crate::api::error(StatusCode::BAD_REQUEST, "bad_request", "invalid path")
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
    fn strip_handles_short_and_non_ascii_paths() {
        let f = p("/files");
        for path in ["/fil", "", "/file\u{e9}/x", "/files\u{e9}"] {
            assert_eq!(f.strip(path), Stripped::Outside, "{path:?}");
        }
    }

    #[test]
    fn random_segment_goes_under_the_base() {
        for base in ["", "/files", "/a/b"] {
            let got = p(base).with_random_segment().unwrap();
            let rest = got
                .as_str()
                .strip_prefix(&format!("{base}/"))
                .unwrap_or_else(|| panic!("{got} does not start with {base}/"));
            assert_eq!(rest.len(), 32, "{got}");
            assert!(
                rest.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')),
                "{got}"
            );
            assert_eq!(PathPrefix::parse(got.as_str()), Ok(got.clone()));
        }
    }

    #[test]
    fn random_segments_differ() {
        let base = PathPrefix::default();
        let all: std::collections::HashSet<String> = (0..100)
            .map(|_| base.with_random_segment().unwrap().to_string())
            .collect();
        assert_eq!(all.len(), 100);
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
