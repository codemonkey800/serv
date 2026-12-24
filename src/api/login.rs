//! `GET /__serv?login&next=<path>`: the sign-in URL.
//!
//! A browser only sends basic-auth credentials after a `401` with a challenge, so the UI's
//! "Sign in" link points here. An anonymous caller gets that challenge, always. A signed-in
//! caller (the browser answered it and now sends the credentials unasked) is sent on to `next`.
//! Without a user who has a password there is nothing a browser could sign in with, so the route
//! is "unknown".

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::response::Response;
use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};

use crate::access::Caller;
use crate::api::{authz, unknown};
use crate::state::AppState;

/// Bytes that can't appear in a URL as they are. `%`, `?`, `#`, `&` and `=` stay: `next` is a
/// path plus query the UI already encoded, and it went through one more layer of encoding to
/// travel in this URL's query.
const UNSAFE: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'<')
    .add(b'>')
    .add(b'`')
    .add(b'{')
    .add(b'}')
    .add(b'|')
    .add(b'^');

pub async fn handler(State(s): State<AppState>, req: Request) -> Response {
    let is_read = matches!(*req.method(), Method::GET | Method::HEAD);
    let query = req.uri().query().unwrap_or("");
    if !is_read || query_value(query, "login").is_none() || !s.users.has_passwords() {
        return unknown().await;
    }
    if Caller::of(req.extensions()) == Caller::Anonymous {
        return authz::unauthorized(true);
    }
    let next = safe_next(query_value(query, "next"));
    let prefix = &s.config.path_prefix;
    let location = HeaderValue::from_str(&prefix.join(&next))
        .unwrap_or_else(|_| HeaderValue::from_str(&prefix.join("/")).expect("a prefix is ASCII"));
    let mut res = Response::new(Body::empty());
    *res.status_mut() = StatusCode::SEE_OTHER;
    let h = res.headers_mut();
    h.insert(header::LOCATION, location);
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

/// The raw (still encoded) value of query key `key`: `Some("")` for a bare key, `None` when
/// the key is absent. The first occurrence wins.
fn query_value<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        (k == key).then_some(v)
    })
}

/// The root-relative path to send a signed-in caller to, from the raw `next` query value.
/// Anything that could leave this origin or split a header becomes `/`.
pub fn safe_next(raw: Option<&str>) -> String {
    let Some(raw) = raw.filter(|r| !r.is_empty()) else {
        return "/".into();
    };
    let Ok(next) = percent_decode_str(raw).decode_utf8() else {
        return "/".into();
    };
    if !next.starts_with('/')
        || next.contains("//")
        || next.contains('\\')
        || next.chars().any(char::is_control)
    {
        return "/".into();
    }
    utf8_percent_encode(&next, UNSAFE).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_defaults_to_the_root() {
        assert_eq!(safe_next(None), "/");
        assert_eq!(safe_next(Some("")), "/");
    }

    #[test]
    fn next_is_decoded_once() {
        assert_eq!(
            safe_next(Some("%2Fdocs%2Fa%2520b.md%3Fview")),
            "/docs/a%20b.md?view"
        );
        assert_eq!(safe_next(Some("%2Fa+b")), "/a+b");
        assert_eq!(safe_next(Some("%2Fa%3Fx%3D1%26y%3D2%23z")), "/a?x=1&y=2#z");
    }

    #[test]
    fn next_that_could_leave_the_origin_is_the_root() {
        for raw in [
            "%2F%2Fevil.example",
            "%2F%2509%2Fevil.example".replace("%2509", "%09").as_str(),
            "%2F%5Cevil.example",
            "https%3A%2F%2Fevil.example",
            "evil.example",
            "%2Fa%2F%2Fb",
            "%2Fa%0D%0AX%3A%20y",
            "%2Fa%00",
            "%2Fa%7F",
            "%2F%FF",
            "%2Fa%5Cb",
        ] {
            assert_eq!(safe_next(Some(raw)), "/", "{raw}");
        }
    }

    #[test]
    fn a_double_encoded_control_stays_encoded() {
        assert_eq!(
            safe_next(Some("%2F%2509%2Fevil.example")),
            "/%09/evil.example"
        );
    }

    #[test]
    fn characters_a_url_can_not_hold_are_encoded() {
        assert_eq!(safe_next(Some("%2Fa b")), "/a%20b");
        assert_eq!(safe_next(Some("%2F%C3%A9")), "/%C3%A9");
        assert_eq!(
            safe_next(Some("%2F%22%3C%3E%60%7B%7D%7C%5E")),
            "/%22%3C%3E%60%7B%7D%7C%5E"
        );
    }

    #[test]
    fn query_values() {
        assert_eq!(query_value("login", "login"), Some(""));
        assert_eq!(query_value("login&next=%2Fa", "next"), Some("%2Fa"));
        assert_eq!(query_value("next=a&next=b", "next"), Some("a"));
        assert_eq!(query_value("loginx=1", "login"), None);
    }
}
