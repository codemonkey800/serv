//! Middleware stack: compression, CORS, basic auth, path prefix, allowed hosts, request log, robots.
//!
//! Outermost first: request log, host allowlist, path prefix, basic auth, CORS, compression,
//! then the router.
//! The prefix is stripped before auth, so a request outside it gets its 404 without being
//! asked for credentials, and everything inside it sees unprefixed paths.
//!
//! The request log ([`log`]) writes one line per request, with the signed-in user's name when
//! there is one. The log layer is outside the auth layer, so it puts a [`CallerSlot`] in the
//! request extensions and the auth layer fills it on a good login. The line is written from
//! a drop guard that reads the slot, so a request dropped before serv answers (stalled proxy,
//! slow handler, panic) still names its user.
//!
//! Lines go to stdout, or to `--log-file` instead (append only, no colour). `--silent` silences
//! the terminal only: a log file is still written. The `default` format is written when serv
//! answers, as it always was. Every other format is written when the response body ends (or the
//! client goes away), because the status, size and time are only known then; a request that
//! ends before serv answers is logged as status 499. The `--random-route` secret is masked as
//! `***` in every format, and `Authorization` is never read.
//!
//! The auth layer is the gate, always installed. It puts the [`Caller`] in the request
//! extensions (and in the response's). With no users defined it ignores `Authorization` and
//! every caller is anonymous. With users defined, a request with a good login is that user
//! and its `Authorization` header is removed before it goes inward, so serv's credentials
//! never reach a `-P` proxy upstream. A bad login is a 401 and counts toward a lockout. During a lockout,
//! the gate returns 429 for requests with credentials before verifying them.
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
//! the host layer's 403 and the prefix layer's 404 and 301 carry the custom headers too.

pub mod auth_header;
pub mod headers;
pub mod log;
mod throttle;

pub use log::{format_local, format_utc, log_line};

use std::sync::{Arc, OnceLock};
use std::time::Instant;

use axum::Router;
use axum::extract::Request;
use axum::http::{HeaderMap, HeaderName, Method, StatusCode, Uri, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use base64::Engine;
use tower::{Layer, ServiceExt};
use tower_http::compression::CompressionLayer;
use tower_http::compression::predicate::{NotForContentType, Predicate, SizeAbove};
use tower_http::cors::{AllowOrigin, CorsLayer};

use crate::access::{Caller, Users};
use crate::api::authz::{self, Asker};
use crate::state::AppState;

use throttle::Throttle;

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
                    || cors_skips_raw_put(
                        raw_put,
                        req.method(),
                        req.headers(),
                        path,
                        req.uri().query(),
                    )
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
    let throttle = Arc::new(Throttle::new());
    let access = s.access.clone();
    let webdav = config.webdav;
    router = router.layer(middleware::from_fn(move |mut req: Request, next: Next| {
        let users = users.clone();
        let throttle = throttle.clone();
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
            let caller = match gate(&users, &throttle, access.open_to_anyone(), &mut req).await {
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

    // The write guard in `crate::api::fs` skips its own host check when this layer is on, so the
    // layer must stay in front of every route, the prefix mount included.
    if let Some(entries) = &config.allowed_hosts {
        let entries: Arc<[String]> = entries
            .iter()
            .map(|name| name.strip_suffix('.').unwrap_or(name).to_ascii_lowercase())
            .collect();
        router = router.layer(middleware::from_fn(move |req: Request, next: Next| {
            let entries = Arc::clone(&entries);
            async move {
                let allowed = request_host(req.headers(), req.uri())
                    .and_then(host_name)
                    .is_some_and(|host| literal_host_name(host) || listed_host(host, &entries));
                if !allowed {
                    return crate::api::error(
                        StatusCode::FORBIDDEN,
                        "host_not_allowed",
                        "request host is not allowed",
                    );
                }
                next.run(req).await
            }
        }));
    }

    router = log::layer(router, &s.log);

    // Outermost, so refusals and redirects from the layers above get the headers too.
    router = headers::layer(router, &s.headers);

    router
}

/// The `Host` header takes precedence over the URI authority (used by HTTP/2).
pub(crate) fn request_host<'a>(headers: &'a HeaderMap, uri: &'a Uri) -> Option<&'a str> {
    match headers.get(header::HOST) {
        Some(host) => host.to_str().ok(),
        None => uri.authority().map(|authority| authority.as_str()),
    }
}

/// Drops the port, keeping IPv6 brackets so the literal check can tell the address family.
fn host_name(host: &str) -> Option<&str> {
    if host.starts_with('[') {
        let close = host.find(']')?;
        Some(&host[..=close])
    } else {
        Some(host.rsplit_once(':').map_or(host, |(name, _)| name))
    }
}

/// Whether an anonymous write is using an IP literal, localhost or a subdomain of localhost.
pub(crate) fn host_is_literal(headers: &HeaderMap, uri: &Uri) -> bool {
    request_host(headers, uri)
        .and_then(host_name)
        .is_some_and(literal_host_name)
}

fn literal_host_name(name: &str) -> bool {
    if let Some(v6) = name
        .strip_prefix('[')
        .and_then(|name| name.strip_suffix(']'))
    {
        return v6.parse::<std::net::Ipv6Addr>().is_ok();
    }
    let name = name.trim_end_matches('.').to_ascii_lowercase();
    name.parse::<std::net::Ipv4Addr>().is_ok()
        || name == "localhost"
        || name.ends_with(".localhost")
}

/// A hostname consists of nonempty ASCII labels with optional interior hyphens.
pub(crate) fn valid_hostname(name: &str) -> bool {
    name.split('.').all(|label| {
        let bytes = label.as_bytes();
        bytes.first().is_some_and(u8::is_ascii_alphanumeric)
            && bytes.last().is_some_and(u8::is_ascii_alphanumeric)
            && bytes
                .iter()
                .all(|&b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

fn listed_host(host: &str, entries: &[String]) -> bool {
    let host = host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase();
    valid_hostname(&host)
        && entries.iter().any(|entry| match entry.strip_prefix('*') {
            Some(suffix) => host.len() > suffix.len() && host.ends_with(suffix),
            None => host == *entry,
        })
}

/// Whether the CORS layer steps aside for a raw `PUT` or `PATCH` (a write on a file's own path),
/// a raw `HEAD /<path>?upload` (where an upload stands) or a preflight: an `OPTIONS` that asks
/// about `PUT` or `PATCH`. serv never approves a preflight for a write and never marks a
/// write's response as readable from another origin. Only when `raw_put` is on; `/__serv/` paths
/// are the API's, handled by their own skip.
fn cors_skips_raw_put(
    raw_put: bool,
    method: &Method,
    headers: &HeaderMap,
    path: &str,
    query: Option<&str>,
) -> bool {
    if !raw_put || path.starts_with("/__serv/") {
        return false;
    }
    match *method {
        Method::PUT | Method::PATCH => true,
        Method::HEAD => crate::files::asks_upload_state(query),
        Method::OPTIONS => headers
            .get(header::ACCESS_CONTROL_REQUEST_METHOD)
            .is_some_and(|v| {
                v.as_bytes().eq_ignore_ascii_case(b"PUT")
                    || v.as_bytes().eq_ignore_ascii_case(b"PATCH")
            }),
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
async fn sign_in(users: &Users, authorization: &header::HeaderValue) -> Option<Caller> {
    let raw = authorization.to_str().ok()?;
    let (scheme, b64) = raw.trim().split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .ok()?;
    let colon = decoded.iter().position(|&b| b == b':')?;
    users
        .verify_async(&decoded[..colon], &decoded[colon + 1..])
        .await
}

async fn authenticate(
    users: &Users,
    throttle: &Throttle,
    key: throttle::ClientKey,
    authorization: &header::HeaderValue,
) -> Option<Caller> {
    let caller = sign_in(users, authorization).await;
    if caller.is_some() {
        throttle.succeeded(&key);
    } else {
        throttle.failed(&key, Instant::now());
    }
    caller
}

/// Who may pass, by the gate table:
///
/// | Request | Result |
/// | --- | --- |
/// | `/__serv/health` | Anonymous, whatever it carries. |
/// | No user defined | Anonymous. `Authorization` is ignored. |
/// | `Authorization` present and client locked out | 429 with `Retry-After`. |
/// | `Authorization` valid | That user. |
/// | `Authorization` present and not valid | 401 with the challenge. Never anonymous. |
/// | No `Authorization`, and no rule grants `anyone` anything | 401. |
/// | No `Authorization`, and some rule grants `anyone` something | Anonymous. Each route checks its own path. |
///
/// A 401 carries the challenge unless the request is the UI's own or a sub-resource's (see
/// [`Asker`]), except for `GET /__serv?login`, which exists to start one.
async fn gate(
    users: &Arc<Users>,
    throttle: &Arc<Throttle>,
    open_to_anyone: bool,
    req: &mut Request,
) -> Result<Caller, Response> {
    if users.is_empty() || req.uri().path() == crate::api::health::PATH {
        return Ok(Caller::Anonymous);
    }
    if let Some(authorization) = req.headers().get(header::AUTHORIZATION) {
        let key = Throttle::key_of(req);
        let attempt = throttle.lock_client(&key).await;
        if let Err(remaining) = throttle.check(&key, Instant::now()) {
            let seconds = remaining.as_secs() + u64::from(remaining.subsec_nanos() != 0);
            let mut res = crate::api::error(
                StatusCode::TOO_MANY_REQUESTS,
                "too_many_attempts",
                "Too many failed sign-ins. Try again after the lockout.",
            );
            res.headers_mut()
                .insert(header::RETRY_AFTER, header::HeaderValue::from(seconds));
            return Err(res);
        }

        let caller = if users.has_argon2() {
            // Finish accounting for the attempt even if the client disconnects during Argon2id.
            let users = users.clone();
            let throttle = throttle.clone();
            let authorization = authorization.clone();
            tokio::spawn(async move {
                let _attempt = attempt;
                authenticate(&users, &throttle, key, &authorization).await
            })
            .await
            .ok()
            .flatten()
        } else {
            let _attempt = attempt;
            authenticate(users, throttle, key, authorization).await
        };
        return caller.ok_or_else(|| refused(req));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cors_steps_aside_for_a_raw_put_and_its_preflight() {
        let mut preflight = HeaderMap::new();
        preflight.insert(
            header::ACCESS_CONTROL_REQUEST_METHOD,
            header::HeaderValue::from_static("put"),
        );
        let none = HeaderMap::new();
        assert!(cors_skips_raw_put(
            true,
            &Method::PUT,
            &none,
            "/a.txt",
            None
        ));
        assert!(cors_skips_raw_put(
            true,
            &Method::OPTIONS,
            &preflight,
            "/a.txt",
            None
        ));
        // Off, or not a write, or the API's own prefix: the layer decides as before.
        assert!(cors_skips_raw_put(
            true,
            &Method::PATCH,
            &none,
            "/a.txt",
            None
        ));
        let mut patch_pre = HeaderMap::new();
        patch_pre.insert(
            header::ACCESS_CONTROL_REQUEST_METHOD,
            header::HeaderValue::from_static("PATCH"),
        );
        assert!(cors_skips_raw_put(
            true,
            &Method::OPTIONS,
            &patch_pre,
            "/a.txt",
            None
        ));
        assert!(!cors_skips_raw_put(
            false,
            &Method::PATCH,
            &none,
            "/a.txt",
            None
        ));
        assert!(!cors_skips_raw_put(
            true,
            &Method::PATCH,
            &none,
            "/__serv/api/fs/upload",
            None
        ));
        assert!(!cors_skips_raw_put(
            false,
            &Method::PUT,
            &none,
            "/a.txt",
            None
        ));
        assert!(!cors_skips_raw_put(
            true,
            &Method::OPTIONS,
            &none,
            "/a.txt",
            None
        ));
        assert!(!cors_skips_raw_put(
            true,
            &Method::GET,
            &none,
            "/a.txt",
            None
        ));
        // `HEAD /<path>?upload` is the upload's, not the file's: the bare key only.
        let up = Some("upload");
        assert!(cors_skips_raw_put(true, &Method::HEAD, &none, "/a.txt", up));
        assert!(!cors_skips_raw_put(
            false,
            &Method::HEAD,
            &none,
            "/a.txt",
            up
        ));
        assert!(!cors_skips_raw_put(
            true,
            &Method::HEAD,
            &none,
            "/a.txt",
            None
        ));
        assert!(!cors_skips_raw_put(
            true,
            &Method::HEAD,
            &none,
            "/a.txt",
            Some("upload=1")
        ));
        assert!(!cors_skips_raw_put(true, &Method::GET, &none, "/a.txt", up));
        assert!(!cors_skips_raw_put(
            true,
            &Method::PUT,
            &none,
            "/__serv/x",
            None
        ));
        let mut get_pre = HeaderMap::new();
        get_pre.insert(
            header::ACCESS_CONTROL_REQUEST_METHOD,
            header::HeaderValue::from_static("GET"),
        );
        assert!(!cors_skips_raw_put(
            true,
            &Method::OPTIONS,
            &get_pre,
            "/a.txt",
            None
        ));
    }
}
