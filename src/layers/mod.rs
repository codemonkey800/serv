//! Middleware stack: compression, CORS, basic auth, path prefix, request log, robots.
//!
//! Outermost first: request log, path prefix, basic auth, CORS, compression, then the router.
//! The prefix is stripped before auth, so a request outside it gets its 404 without being
//! asked for credentials, and everything inside it sees unprefixed paths.
//!
//! The request log writes its line when serv answers, with the signed-in user's name when
//! there is one. The log layer is outside the auth layer, so it puts a [`CallerSlot`] in the
//! request extensions and the auth layer fills it on a good login. The line is written from
//! a drop guard that reads the slot, so a request dropped before serv answers (stalled proxy,
//! slow handler, panic) still names its user.
//!
//! The auth layer is the gate, always installed. It puts the [`Caller`] in the request
//! extensions (and in the response's). With no users defined it ignores `Authorization` and
//! every caller is anonymous. With users defined, a request with a good login is that user
//! and its `Authorization` header is removed before it goes inward, so serv's credentials
//! never reach a `-P` proxy upstream. A request with a bad login is a 401, never anonymous.
//! A request with no login passes as anonymous only when some access rule grants `anyone`
//! something, and each route then checks its own path; otherwise it is a 401. The one
//! exception is `/__serv/health`, matched by exact path: it is answered without credentials
//! and its `Authorization` header is ignored.
//!
//! CORS steps aside for the write routes under `/__serv/api/fs/`, for `/dav` under `--webdav`,
//! and for a raw `PUT` on a file's own path and its preflight while that door is on
//! (see [`crate::api::fs::raw_put_on`]): a write never gets CORS headers.
//!
//! With `--header`, one more layer, [`headers`], sits outside all of the above, so the 401 and
//! the prefix layer's 404 and 301 carry the custom headers too. It isn't installed without them.

pub mod headers;

use std::io::Write;
use std::net::SocketAddr;
use std::sync::{Arc, OnceLock};

use axum::Router;
use axum::extract::{ConnectInfo, Request};
use axum::http::{HeaderMap, HeaderName, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use base64::Engine;
use chrono::{DateTime, Local, TimeZone, Utc};
use tower::{Layer, ServiceExt};
use tower_http::compression::CompressionLayer;
use tower_http::compression::predicate::{NotForContentType, Predicate, SizeAbove};
use tower_http::cors::{AllowOrigin, CorsLayer};

use crate::access::{Caller, Users};
use crate::api::authz::{self, Asker};
use crate::config::Config;
use crate::state::AppState;

/// Where the auth layer reports the signed-in [`Caller`] to the log layer outside it.
///
/// The log layer puts one in the request extensions; the auth layer fills it when a login
/// succeeds. Cloning shares the slot.
#[derive(Clone, Default)]
pub struct CallerSlot(Arc<OnceLock<Caller>>);

impl CallerSlot {
    /// Records the caller. The first one wins; a request signs in once.
    pub fn fill(&self, caller: Caller) {
        let _ = self.0.set(caller);
    }

    /// The signed-in user's name, once the slot is filled with a user.
    pub fn name(&self) -> Option<&str> {
        self.0.get().and_then(Caller::name)
    }
}

/// Prefix of the write routes, which never get CORS headers. `/dav` is skipped too under
/// `--webdav`: `CorsLayer` answers every OPTIONS itself, which would hide the `DAV` header.
const FS_PREFIX: &str = "/__serv/api/fs/";

/// Bodies smaller than this are sent uncompressed.
pub const MIN_COMPRESS_SIZE: u64 = 1024;

/// Headers always allowed with `--cors`, as in http-server.
const DEFAULT_CORS_HEADERS: [&str; 5] = [
    "origin",
    "x-requested-with",
    "content-type",
    "accept",
    "range",
];

pub fn apply(router: Router, s: &AppState) -> Router {
    let config = &s.config;
    let mut router = router;

    if let Some(body) = config.robots.clone() {
        router = router.route(
            "/robots.txt",
            get(move || {
                let body = body.clone();
                async move { ([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], body) }
            }),
        );
    }

    if config.compress {
        router = router.layer(
            CompressionLayer::new()
                .br(true)
                .gzip(true)
                .no_deflate()
                .no_zstd()
                .compress_when(compress_predicate()),
        );
    }

    if let Some(extra) = &config.cors {
        let cors = Arc::new(cors_layer(extra));
        let webdav = config.webdav;
        // Fixed for the life of the server.
        let raw_put = crate::api::fs::raw_put_on(s);
        router = router.layer(middleware::from_fn(move |req: Request, next: Next| {
            let cors = cors.clone();
            async move {
                let path = req.uri().path();
                if path.starts_with(FS_PREFIX)
                    || (webdav && crate::dav::is_dav_path(path))
                    || cors_skips_raw_put(raw_put, req.method(), req.headers(), path)
                {
                    return next.run(req).await;
                }
                match cors.layer(next).oneshot(req).await {
                    Ok(res) => res.into_response(),
                    Err(never) => match never {},
                }
            }
        }));
    }

    // Always installed, so every request carries a `Caller`. With no users it never reads
    // `Authorization`: `-P` proxy setups send their own bearer tokens upstream. The health
    // check is answered without a login, for its exact path only. See [`gate`].
    let users = s.users.clone();
    let access = s.access.clone();
    let webdav = config.webdav;
    router = router.layer(middleware::from_fn(move |mut req: Request, next: Next| {
        let users = users.clone();
        let access = access.clone();
        async move {
            // WebDAV clients don't send credentials unasked, so under `/dav` an anonymous
            // request is always challenged once a user is defined, even at an open gate.
            if webdav
                && !users.is_empty()
                && !req.headers().contains_key(header::AUTHORIZATION)
                && crate::dav::is_dav_path(req.uri().path())
            {
                return authz::unauthorized(true);
            }
            let caller = match gate(&users, access.open_to_anyone(), &req) {
                Ok(caller) => caller,
                Err(res) => return res,
            };
            if matches!(caller, Caller::User(_)) {
                // serv's own credentials are not for the `-P` upstream.
                req.headers_mut().remove(header::AUTHORIZATION);
            }
            if let Some(slot) = req.extensions().get::<CallerSlot>() {
                slot.fill(caller.clone());
            }
            req.extensions_mut().insert(caller.clone());
            let mut res = next.run(req).await;
            res.extensions_mut().insert(caller);
            res
        }
    }));

    router = crate::prefix::mount(router, &config.path_prefix);

    if !config.silent {
        let log = Arc::new(LogOpts::from_config(config));
        router = router.layer(middleware::from_fn(move |mut req: Request, next: Next| {
            let log = log.clone();
            async move {
                let ip = req
                    .extensions()
                    .get::<ConnectInfo<SocketAddr>>()
                    .map(|ConnectInfo(addr)| addr.ip());
                // The line is written when this guard drops, after serv answers, or when the
                // request is dropped before that (client gone, handler panic).
                let caller = CallerSlot::default();
                req.extensions_mut().insert(caller.clone());
                let entry = LogEntry {
                    date: log.date(),
                    ip: log.log_ip.then_some(ip).flatten(),
                    caller,
                    method: req.method().clone(),
                    path: req
                        .uri()
                        .path_and_query()
                        .map(|p| p.as_str())
                        .unwrap_or("/")
                        .to_owned(),
                    user_agent: req
                        .headers()
                        .get(header::USER_AGENT)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_owned(),
                };
                let res = next.run(req).await;
                drop(entry);
                res
            }
        }));
    }

    // Outermost, so the auth layer's 401 and the prefix layer's 404 and 301 get the headers too.
    router = headers::layer(router, &s.headers);

    router
}

/// Whether the CORS layer steps aside for a raw `PUT` (a write on a file's own path) or its
/// preflight: an `OPTIONS` that asks about `PUT`. serv never approves a preflight for a write
/// and never marks a write's response as readable from another origin. Only when `raw_put` is
/// on; `/__serv/` paths are the API's, handled by their own skip.
fn cors_skips_raw_put(raw_put: bool, method: &Method, headers: &HeaderMap, path: &str) -> bool {
    if !raw_put || path.starts_with("/__serv/") {
        return false;
    }
    match *method {
        Method::PUT => true,
        Method::OPTIONS => headers
            .get(header::ACCESS_CONTROL_REQUEST_METHOD)
            .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"PUT")),
        _ => false,
    }
}

/// The `--cors` layer: any origin, GET/HEAD/OPTIONS, the default headers plus `extra`.
fn cors_layer(extra: &[String]) -> CorsLayer {
    let headers: Vec<HeaderName> = DEFAULT_CORS_HEADERS
        .iter()
        .map(|h| h.to_string())
        .chain(extra.iter().map(|h| h.to_ascii_lowercase()))
        .filter_map(|h| HeaderName::try_from(h).ok())
        .collect();
    CorsLayer::new()
        .allow_origin(AllowOrigin::any())
        .allow_methods([Method::GET, Method::HEAD, Method::OPTIONS])
        .allow_headers(headers)
}

/// A response extension that keeps the compression layer off a response.
#[derive(Debug, Clone, Copy)]
pub struct NoCompress;

/// Compress only bodies of at least 1 KB that aren't partial, already encoded, or media
/// that is already compressed.
pub fn compress_predicate() -> impl Predicate {
    SizeAbove::new(MIN_COMPRESS_SIZE)
        .and(NotForContentType::IMAGES)
        .and(
            |status: StatusCode, _v, headers: &HeaderMap, e: &axum::http::Extensions| {
                status != StatusCode::PARTIAL_CONTENT
                    && e.get::<NoCompress>().is_none()
                    && !headers.contains_key(header::CONTENT_ENCODING)
                    && !headers.contains_key(header::CONTENT_RANGE)
                    && headers
                        .get(header::CONTENT_TYPE)
                        .and_then(|v| v.to_str().ok())
                        .is_none_or(compressible_type)
            },
        )
}

/// False for content types that are already compressed or streamed.
pub fn compressible_type(content_type: &str) -> bool {
    let ct = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if ct.starts_with("image/") {
        return ct == "image/svg+xml";
    }
    !(ct.starts_with("video/")
        || ct.starts_with("audio/")
        || ct.contains("zip")
        || ct == "font/woff2"
        || ct == "application/font-woff2"
        || ct == "text/event-stream")
}

/// Reads a basic `Authorization` header and checks it against every user.
///
/// The scheme is case-insensitive, the payload is standard base64, and the name and password
/// split at the first `:`. Anything else, or no header, is `None`.
fn sign_in(users: &Users, headers: &HeaderMap) -> Option<Caller> {
    let raw = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())?;
    let (scheme, b64) = raw.trim().split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .ok()?;
    let colon = decoded.iter().position(|&b| b == b':')?;
    users.verify(&decoded[..colon], &decoded[colon + 1..])
}

/// Who may pass, by the gate table:
///
/// | Request | Result |
/// | --- | --- |
/// | `/__serv/health` | Anonymous, whatever it carries. |
/// | No user defined | Anonymous. `Authorization` is ignored. |
/// | `Authorization` valid | That user. |
/// | `Authorization` present and not valid | 401 with the challenge. Never anonymous. |
/// | No `Authorization`, and no rule grants `anyone` anything | 401. |
/// | No `Authorization`, and some rule grants `anyone` something | Anonymous. Each route checks its own path. |
///
/// A 401 carries the challenge unless the request is the UI's own or a sub-resource's (see
/// [`Asker`]), except for `GET /__serv?login`, which exists to start one.
fn gate(users: &Users, open_to_anyone: bool, req: &Request) -> Result<Caller, Response> {
    if users.is_empty() || req.uri().path() == crate::api::health::PATH {
        return Ok(Caller::Anonymous);
    }
    if req.headers().contains_key(header::AUTHORIZATION) {
        return sign_in(users, req.headers()).ok_or_else(|| refused(req));
    }
    if open_to_anyone {
        Ok(Caller::Anonymous)
    } else {
        Err(refused(req))
    }
}

/// The gate's 401 for `req`.
fn refused(req: &Request) -> Response {
    let challenge = Asker::of(req).challenge || is_login_url(req);
    authz::unauthorized(challenge)
}

/// Whether `req` is a GET or HEAD of the exact path `/__serv` with a `login` query key.
fn is_login_url(req: &Request) -> bool {
    matches!(*req.method(), Method::GET | Method::HEAD)
        && req.uri().path() == "/__serv"
        && req.uri().query().is_some_and(|q| {
            q.split('&')
                .any(|pair| pair.split('=').next() == Some("login"))
        })
}

struct LogOpts {
    log_ip: bool,
    utc: bool,
}

impl LogOpts {
    fn from_config(config: &Config) -> LogOpts {
        LogOpts {
            log_ip: config.log_ip,
            utc: config.utc,
        }
    }

    /// The current time, read per request so daylight-saving changes are picked up.
    fn date(&self) -> String {
        if self.utc {
            format_utc(&Utc::now())
        } else {
            format_local(&Local::now())
        }
    }
}

/// A request's log line, written to stdout when it drops.
struct LogEntry {
    date: String,
    ip: Option<std::net::IpAddr>,
    caller: CallerSlot,
    method: Method,
    path: String,
    user_agent: String,
}

impl LogEntry {
    /// The line as it stands now: the name is whatever the auth layer has filled in so far.
    fn line(&self) -> String {
        log_line(
            &self.date,
            self.ip,
            self.caller.name(),
            &self.method,
            &self.path,
            &self.user_agent,
        )
    }
}

impl Drop for LogEntry {
    fn drop(&mut self) {
        // `println!` panics on a closed stdout, and a panic while unwinding aborts.
        let _ = writeln!(std::io::stdout().lock(), "{}", self.line());
    }
}

/// One http-server-style request line: `[date] "GET /path" "ua"`, with the client IP after
/// the date when given, then the signed-in user's name.
pub fn log_line(
    date: &str,
    ip: Option<std::net::IpAddr>,
    user: Option<&str>,
    method: &Method,
    path: &str,
    user_agent: &str,
) -> String {
    let mut line = format!("[{date}] ");
    if let Some(ip) = ip {
        line.push_str(&format!("{ip} "));
    }
    if let Some(user) = user {
        line.push_str(user);
        line.push(' ');
    }
    line.push_str(&format!("\"{method} {path}\" \"{user_agent}\""));
    line
}

/// `-U` dates, like JavaScript's `toUTCString()`: `Tue, 01 Dec 2026 18:00:00 GMT`.
pub fn format_utc(t: &DateTime<Utc>) -> String {
    t.format("%a, %d %b %Y %H:%M:%S GMT").to_string()
}

/// Local dates, like JavaScript's `Date` string: `Tue Dec 01 2026 10:00:00 GMT-0800`.
/// Generic so tests can pass a fixed offset; the log passes `Local::now()`.
pub fn format_local<Tz: TimeZone>(t: &DateTime<Tz>) -> String
where
    Tz::Offset: std::fmt::Display,
{
    t.format("%a %b %d %Y %H:%M:%S GMT%z").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(caller: CallerSlot) -> LogEntry {
        LogEntry {
            date: "D".into(),
            ip: None,
            caller,
            method: Method::GET,
            path: "/a".into(),
            user_agent: "ua".into(),
        }
    }

    /// The guard reads the slot when it writes, so a name filled in after the entry was made
    /// (the auth layer runs inside the log layer) still reaches the line.
    #[test]
    fn log_entry_reads_the_name_from_the_slot() {
        let slot = CallerSlot::default();
        let e = entry(slot.clone());
        assert_eq!(e.line(), "[D] \"GET /a\" \"ua\"");
        slot.fill(Caller::User("alice".into()));
        assert_eq!(e.line(), "[D] alice \"GET /a\" \"ua\"");
    }

    #[test]
    fn cors_steps_aside_for_a_raw_put_and_its_preflight() {
        let mut preflight = HeaderMap::new();
        preflight.insert(
            header::ACCESS_CONTROL_REQUEST_METHOD,
            header::HeaderValue::from_static("put"),
        );
        let none = HeaderMap::new();
        assert!(cors_skips_raw_put(true, &Method::PUT, &none, "/a.txt"));
        assert!(cors_skips_raw_put(
            true,
            &Method::OPTIONS,
            &preflight,
            "/a.txt"
        ));
        // Off, or not a write, or the API's own prefix: the layer decides as before.
        assert!(!cors_skips_raw_put(false, &Method::PUT, &none, "/a.txt"));
        assert!(!cors_skips_raw_put(true, &Method::OPTIONS, &none, "/a.txt"));
        assert!(!cors_skips_raw_put(true, &Method::GET, &none, "/a.txt"));
        assert!(!cors_skips_raw_put(true, &Method::PUT, &none, "/__serv/x"));
        let mut get_pre = HeaderMap::new();
        get_pre.insert(
            header::ACCESS_CONTROL_REQUEST_METHOD,
            header::HeaderValue::from_static("GET"),
        );
        assert!(!cors_skips_raw_put(
            true,
            &Method::OPTIONS,
            &get_pre,
            "/a.txt"
        ));
    }

    #[test]
    fn anonymous_caller_adds_no_name() {
        let slot = CallerSlot::default();
        slot.fill(Caller::Anonymous);
        assert_eq!(entry(slot).line(), "[D] \"GET /a\" \"ua\"");
    }
}
