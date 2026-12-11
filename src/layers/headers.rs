//! Custom response headers (`--header 'Name: value'`).
//!
//! The layer is outermost, so every response gets the headers: files, the API, the UI, errors,
//! redirects and `-P` proxied responses.
//!
//! - A custom header never replaces a header the response already has. The check is per
//!   response and per name (case-insensitive): when the response carries any header of that
//!   name, none of the custom values for that name are added.
//! - The same name given twice sends both values, as separate header lines in the order given.
//! - A spec is `Name: value`, split at the first `:`, with both sides trimmed. The name must be
//!   a valid HTTP token. The value must be printable ASCII (space and tab allowed inside) and
//!   not empty: `--header` can add a header but can't remove one.
//! - Some names are refused: the hop-by-hop headers, which describe one connection, and
//!   `Content-Length`, `Content-Encoding`, `Content-Range` and `Date`, which hyper or the body
//!   decide and no fixed value fits every response.

use std::sync::Arc;

use axum::Router;
use axum::extract::Request;
use axum::http::{HeaderMap, HeaderName, HeaderValue};
use axum::middleware::{self, Next};

use crate::fallback::HOP_BY_HOP;

/// Connection-level names refused on top of [`HOP_BY_HOP`].
const CONNECTION_LEVEL: [&str; 1] = ["proxy-connection"];

/// Names serv or hyper write for each response.
const RESERVED: [&str; 4] = [
    "content-length",
    "content-encoding",
    "content-range",
    "date",
];

/// Why a `--header` value was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HeaderError {
    #[error("expected `Name: value`")]
    NoColon,
    #[error("the header name is empty")]
    EmptyName,
    #[error("{0:?} is not a valid header name")]
    BadName(String),
    #[error("{0:?} has no value; --header can add a header but can't remove one")]
    EmptyValue(String),
    #[error("the value of {0:?} has a character that isn't allowed; use printable ASCII")]
    BadValue(String),
    #[error("{0:?} describes one connection and can't be set")]
    ConnectionLevel(String),
    #[error("{0:?} can't be set; serv writes it for each response")]
    Reserved(String),
}

/// Reads one `Name: value`.
pub fn parse(spec: &str) -> Result<(HeaderName, HeaderValue), HeaderError> {
    let (name, value) = spec.split_once(':').ok_or(HeaderError::NoColon)?;
    let (name, value) = (name.trim(), value.trim());
    if name.is_empty() {
        return Err(HeaderError::EmptyName);
    }
    let header_name = HeaderName::from_bytes(name.as_bytes())
        .map_err(|_| HeaderError::BadName(name.to_owned()))?;
    if HOP_BY_HOP.contains(&header_name.as_str())
        || CONNECTION_LEVEL.contains(&header_name.as_str())
    {
        return Err(HeaderError::ConnectionLevel(name.to_owned()));
    }
    if RESERVED.contains(&header_name.as_str()) {
        return Err(HeaderError::Reserved(name.to_owned()));
    }
    if value.is_empty() {
        return Err(HeaderError::EmptyValue(name.to_owned()));
    }
    // `HeaderValue::from_str` lets bytes above 127 through; browsers would read them as Latin-1.
    if !value.is_ascii() {
        return Err(HeaderError::BadValue(name.to_owned()));
    }
    let header_value =
        HeaderValue::from_str(value).map_err(|_| HeaderError::BadValue(name.to_owned()))?;
    Ok((header_name, header_value))
}

/// The `--header` values, grouped by name in first-seen order.
#[derive(Debug, Clone, Default)]
pub struct ResponseHeaders(Vec<(HeaderName, Vec<HeaderValue>)>);

impl ResponseHeaders {
    /// Groups `pairs` by name; the values of one name keep their order.
    pub fn new(pairs: impl IntoIterator<Item = (HeaderName, HeaderValue)>) -> ResponseHeaders {
        let mut groups: Vec<(HeaderName, Vec<HeaderValue>)> = Vec::new();
        for (name, value) in pairs {
            match groups.iter_mut().find(|(n, _)| *n == name) {
                Some((_, values)) => values.push(value),
                None => groups.push((name, vec![value])),
            }
        }
        ResponseHeaders(groups)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Adds every value of each name `headers` doesn't have yet.
    pub fn add_to(&self, headers: &mut HeaderMap) {
        for (name, values) in &self.0 {
            // Check first, then append all, so a name's second value isn't blocked by its first.
            if headers.contains_key(name) {
                continue;
            }
            for value in values {
                headers.append(name.clone(), value.clone());
            }
        }
    }
}

/// Wraps `router` so every response gets the headers. Returns it unchanged when there are none.
pub fn layer(router: Router, headers: &Arc<ResponseHeaders>) -> Router {
    if headers.is_empty() {
        return router;
    }
    let headers = headers.clone();
    router.layer(middleware::from_fn(move |req: Request, next: Next| {
        let headers = headers.clone();
        async move {
            let mut res = next.run(req).await;
            headers.add_to(res.headers_mut());
            res
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::StatusCode;
    use axum::routing::get;
    use tower::ServiceExt;

    fn ok(spec: &str) -> (String, String) {
        let (n, v) = parse(spec).unwrap_or_else(|e| panic!("{spec:?}: {e}"));
        (n.as_str().to_owned(), v.to_str().unwrap().to_owned())
    }

    fn pair(n: &str, v: &str) -> (HeaderName, HeaderValue) {
        (n.parse().unwrap(), v.parse().unwrap())
    }

    #[test]
    fn parse_accepts_and_trims() {
        for spec in ["X-A: b", "X-A:b", "  X-A :  b  "] {
            assert_eq!(ok(spec), ("x-a".into(), "b".into()), "{spec:?}");
        }
    }

    #[test]
    fn a_value_keeps_its_colons_commas_and_semicolons() {
        let csp = "default-src 'self'; img-src https://x:8443";
        assert_eq!(ok(&format!("Content-Security-Policy: {csp}")).1, csp);
        assert_eq!(
            ok("Cache-Control: no-cache, no-store").1,
            "no-cache, no-store"
        );
    }

    #[test]
    fn parse_refuses_bad_specs() {
        assert_eq!(parse("X-A"), Err(HeaderError::NoColon));
        assert_eq!(parse(": v"), Err(HeaderError::EmptyName));
        assert_eq!(parse("  : v"), Err(HeaderError::EmptyName));
        for spec in ["X A: b", "X(A): b", "X-Ä: b"] {
            assert!(
                matches!(parse(spec), Err(HeaderError::BadName(_))),
                "{spec:?}"
            );
        }
        assert_eq!(parse("X-A:"), Err(HeaderError::EmptyValue("X-A".into())));
        assert_eq!(parse("X-A:   "), Err(HeaderError::EmptyValue("X-A".into())));
        for bad in ["a\nb", "a\rb", "a\0b", "a\x7fb"] {
            assert_eq!(
                parse(&format!("X-A: {bad}")),
                Err(HeaderError::BadValue("X-A".into())),
                "{bad:?}"
            );
        }
        assert_eq!(parse("X-A: café"), Err(HeaderError::BadValue("X-A".into())));
    }

    #[test]
    fn a_tab_inside_a_value_is_allowed() {
        assert_eq!(ok("X-A: a\tb").1, "a\tb");
    }

    #[test]
    fn reserved_names_are_refused_in_any_case() {
        let connection_level = [
            "Connection",
            "Keep-Alive",
            "Proxy-Connection",
            "Proxy-Authenticate",
            "Proxy-Authorization",
            "TE",
            "Trailer",
            "Transfer-Encoding",
            "Upgrade",
        ];
        let reserved = [
            "Content-Length",
            "Content-Encoding",
            "Content-Range",
            "Date",
        ];
        for (names, make) in [
            (
                &connection_level[..],
                HeaderError::ConnectionLevel as fn(String) -> HeaderError,
            ),
            (&reserved[..], HeaderError::Reserved),
        ] {
            for name in names {
                for variant in [
                    name.to_string(),
                    name.to_ascii_uppercase(),
                    name.to_ascii_lowercase(),
                ] {
                    assert_eq!(
                        parse(&format!("{variant}: x")),
                        Err(make(variant.clone())),
                        "{variant}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_two_refusals_say_different_things() {
        let hop = parse("Upgrade: x").unwrap_err().to_string();
        assert!(hop.contains("describes one connection"), "{hop}");
        assert!(!hop.contains("serv writes"), "{hop}");
        let own = parse("Date: x").unwrap_err().to_string();
        assert!(own.contains("serv writes it for each response"), "{own}");
    }

    #[test]
    fn near_misses_of_reserved_names_are_accepted() {
        ok("Content-Language: en");
        ok("X-Connection: close");
    }

    #[test]
    fn the_same_name_in_any_case_is_one_group_in_order() {
        let h = ResponseHeaders::new([
            pair("X-B", "1"),
            pair("X-A", "a"),
            pair("x-b", "2"),
            pair("X-A", "b"),
        ]);
        let groups: Vec<(&str, Vec<&str>)> =
            h.0.iter()
                .map(|(n, vs)| (n.as_str(), vs.iter().map(|v| v.to_str().unwrap()).collect()))
                .collect();
        assert_eq!(
            groups,
            vec![("x-b", vec!["1", "2"]), ("x-a", vec!["a", "b"])]
        );
        assert!(!h.is_empty());
        assert!(ResponseHeaders::default().is_empty());
    }

    fn values(map: &HeaderMap, name: &str) -> Vec<String> {
        map.get_all(name)
            .iter()
            .map(|v| v.to_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn add_to_adds_what_is_absent_and_keeps_what_is_there() {
        let h = ResponseHeaders::new([
            pair("X-New", "n"),
            pair("Cache-Control", "x"),
            pair("cache-control", "y"),
            pair("X-Twice", "1"),
            pair("x-twice", "2"),
        ]);
        let mut map = HeaderMap::new();
        map.insert("cache-control", "serv".parse().unwrap());
        h.add_to(&mut map);
        assert_eq!(values(&map, "x-new"), ["n"]);
        assert_eq!(values(&map, "cache-control"), ["serv"]);
        assert_eq!(values(&map, "x-twice"), ["1", "2"]);
    }

    fn app() -> Router {
        Router::new().route("/", get(|| async { "hi" }))
    }

    async fn status_and_headers(router: Router, uri: &str) -> (StatusCode, HeaderMap) {
        let res = router
            .oneshot(Request::get(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        (res.status(), res.headers().clone())
    }

    #[tokio::test]
    async fn the_layer_covers_the_routes_and_the_routers_404() {
        let h = Arc::new(ResponseHeaders::new([pair("X-Test", "1")]));
        let router = layer(app(), &h);
        let (status, headers) = status_and_headers(router.clone(), "/").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(values(&headers, "x-test"), ["1"]);
        let (status, headers) = status_and_headers(router, "/missing").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(values(&headers, "x-test"), ["1"]);
    }

    #[tokio::test]
    async fn the_layer_does_not_override_a_header_the_route_sets() {
        let h = Arc::new(ResponseHeaders::new([pair("Content-Type", "x/y")]));
        let router = layer(app(), &h);
        let (_, headers) = status_and_headers(router, "/").await;
        assert_eq!(
            values(&headers, "content-type"),
            ["text/plain; charset=utf-8"]
        );
    }

    #[tokio::test]
    async fn no_headers_adds_nothing() {
        let router = layer(app(), &Arc::new(ResponseHeaders::default()));
        let (_, headers) = status_and_headers(router, "/").await;
        assert!(!headers.contains_key("x-test"));
    }
}
