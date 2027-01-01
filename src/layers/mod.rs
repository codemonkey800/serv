//! Middleware stack: compression, CORS, basic auth, path prefix, allowed hosts, request log, robots.
//!
//! Outermost first: request log, host allowlist, path prefix, basic auth, CORS, compression,
//! then the router.
//! The prefix is stripped before auth, so a request outside it gets its 404 without being
//! asked for credentials, and everything inside it sees unprefixed paths.
//!
//! The request log ([`log`]) writes one line per request, with the signed-in user's name when
//! there is one. The log layer is outside the auth layer, so it puts a [`CallerSlot`] in the
//! request extensions and the auth layer fills it when the caller is named. The line is written
//! from a drop guard that reads the slot, so a request dropped before serv answers (stalled
//! proxy, slow handler, panic) still names its user.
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
//!
//! With `--auth-header`, a trusted proxy (`--trusted-proxy`) can name the caller instead. A
//! request with that header from any other peer is a 403, whatever else it carries. From a
//! trusted one, `Authorization` still decides when there is one; without it the header names a
//! declared user, and any other value is a 403, never anonymous. The header is left on the
//! request: it is no secret, and a `-P` upstream is one more hop of the same chain.
//!
//! The header is only taken on a host that DNS can't rebind: an IP address or `localhost`, or
//! any name `--allowed-hosts` lets in. And a response to a caller it named carries no
//! `Access-Control-*` header, whether `--cors` or a `-P` upstream set one, because such a proxy
//! may add its header to another site's request.
//!
//! A request with no login passes as anonymous only when some access rule grants `anyone`
//! something, and each route then checks its own path; otherwise it is a 401. A 401 carries the
//! challenge only when some user has a password, as nothing could answer it otherwise. Under
//! `/dav` with `--webdav`, a request with no `Authorization` is challenged before any of this
//! once a user has a password, header or not, so WebDAV keeps using passwords. The one
//! exception to all of it is `/__serv/health`, matched by exact path: it is answered without
//! credentials and its `Authorization` header is ignored.
//!
//! CORS steps aside for the write routes under `/__serv/api/fs/`, for `/dav` under `--webdav`,
//! and for a raw `PUT` on a file's own path and its preflight while that door is on
//! (see [`crate::api::fs::raw_put_on`]): a write never gets CORS headers. Neither does the form
//! `POST` of `/__serv/download` or its preflight: it only reads, but `--cors` promises `GET`,
//! `HEAD` and `OPTIONS`, so another origin never reads the answer to a `POST`.
//!
//! With `--header`, one more layer, [`headers`], sits outside all of the above, so the 401 and
//! the host layer's 403 and the prefix layer's 404 and 301 carry the custom headers too.

pub mod auth_header;
pub mod headers;
pub mod log;
mod throttle;

pub use log::{format_local, format_utc, log_line};

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use tokio::time::Instant;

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
use crate::trusted_proxy::Peer;

use auth_header::{AuthHeader, Claim};
use throttle::Throttle;

/// Where the auth layer reports the signed-in [`Caller`] to the log layer outside it.
///
/// The log layer puts one in the request extensions; the auth layer fills it when the caller
/// is named. Cloning shares the slot.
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
                    || cors_skips_form_download(req.method(), req.headers(), path)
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
    // check is answered without a login, for its exact path only. See [`Gate::pass`].
    let gate = Arc::new(Gate::new(
        s.users.clone(),
        s.access.open_to_anyone(),
        s.auth_header.clone(),
        config.allowed_hosts.is_some(),
    ));
    let webdav = config.webdav;
    router = router.layer(middleware::from_fn(move |mut req: Request, next: Next| {
        let gate = gate.clone();
        async move {
            // WebDAV clients don't send credentials unasked, so under `/dav` an anonymous
            // request is always challenged once a user has a password, even at an open gate.
            if webdav
                && gate.users.has_passwords()
                && !req.headers().contains_key(header::AUTHORIZATION)
                && crate::dav::is_dav_path(req.uri().path())
            {
                return authz::unauthorized(true);
            }
            let caller = match gate.pass(&mut req).await {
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
            if matches!(caller, Caller::Proxied(_)) {
                strip_cors(res.headers_mut());
            }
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

/// Removes every `Access-Control-*` header. A proxy that knows people by their connection, like
/// Tailscale Serve, adds its header to any site's plain `fetch`, so what the caller it names
/// gets must not be readable from another origin, whoever said it could be.
fn strip_cors(headers: &mut HeaderMap) {
    let names: Vec<HeaderName> = headers
        .keys()
        .filter(|name| name.as_str().starts_with("access-control-"))
        .cloned()
        .collect();
    for name in names {
        headers.remove(name);
    }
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

/// Whether the CORS layer steps aside for the form `POST` of a download, or for a preflight that
/// asks about it. The `GET` keeps its CORS headers.
fn cors_skips_form_download(method: &Method, headers: &HeaderMap, path: &str) -> bool {
    path == "/__serv/download"
        && match *method {
            Method::POST => true,
            Method::OPTIONS => headers
                .get(header::ACCESS_CONTROL_REQUEST_METHOD)
                .is_some_and(|m| m.as_bytes() == b"POST"),
            _ => false,
        }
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

/// What the `--auth-header` header says about one request, owned so that nothing borrows the
/// request while its `Authorization` is checked.
enum Named {
    /// Nobody: the feature is off, or there is no header, or an empty one from a trusted proxy.
    Nobody,
    /// From a trusted proxy, naming this declared user.
    User(Arc<str>),
    /// From a trusted proxy, naming someone who isn't declared.
    Unknown(String),
    /// From a trusted proxy, but no one value to read a name from: why, for the response.
    Unreadable(&'static str),
}

/// The auth layer's decision, with what it needs for the life of the server.
struct Gate {
    users: Arc<Users>,
    throttle: Arc<Throttle>,
    open_to_anyone: bool,
    auth_header: Option<Arc<AuthHeader>>,
    /// `--allowed-hosts` is on, so its layer has refused every name that isn't listed.
    hosts_listed: bool,
    /// Set by the first untrusted refusal and the first unknown name. Each is logged once, so a
    /// client repeating the request can't fill the log.
    warned_untrusted: AtomicBool,
    warned_unknown: AtomicBool,
}

impl Gate {
    fn new(
        users: Arc<Users>,
        open_to_anyone: bool,
        auth_header: Option<Arc<AuthHeader>>,
        hosts_listed: bool,
    ) -> Gate {
        Gate {
            users,
            throttle: Arc::new(Throttle::new()),
            open_to_anyone,
            auth_header,
            hosts_listed,
            warned_untrusted: AtomicBool::new(false),
            warned_unknown: AtomicBool::new(false),
        }
    }

    /// Who may pass, by the gate table, checked from the top. "Header" is the `--auth-header`
    /// header, and "trusted" means the peer is in `--trusted-proxy`.
    ///
    /// | Request | Result |
    /// | --- | --- |
    /// | `/__serv/health` | Anonymous, whatever it carries. |
    /// | No user defined | Anonymous. `Authorization` is ignored. |
    /// | Header present (any value), peer not trusted | 403 `auth_header_refused`, whatever `Authorization` says. Not counted by the throttle. |
    /// | `Authorization` present and client locked out | 429 with `Retry-After`. |
    /// | `Authorization` present and verification capacity is full for a new peer | 503 `sign_in_busy`. |
    /// | `Authorization` valid | That user, signed in by password. A header from a trusted peer is not read. |
    /// | `Authorization` present and not valid | 401 with the challenge. Never anonymous, never the header's name. Counted. |
    /// | No `Authorization`, trusted peer, header with any value, `--allowed-hosts` off and a host that is neither an IP address nor `localhost` | 403 `host_not_allowed`. |
    /// | No `Authorization`, trusted peer, header sent more than once or not UTF-8 | 403 `auth_header_refused`. |
    /// | No `Authorization`, trusted peer, header names a declared user | That user, signed in by header ([`Caller::Proxied`]). The throttle is not touched. |
    /// | No `Authorization`, trusted peer, header names anyone else | 403 `auth_header_refused`. Never anonymous. |
    /// | No `Authorization`, no header (or an empty one from a trusted peer), and no rule grants `anyone` anything | 401. |
    /// | No `Authorization`, no header (or an empty one from a trusted peer), and some rule grants `anyone` something | Anonymous. Each route checks its own path. |
    ///
    /// A 401 carries the challenge only when some user has a password, and then unless the
    /// request is the UI's own or a sub-resource's (see [`Asker`]), except for
    /// `GET /__serv?login`, which exists to start one.
    async fn pass(&self, req: &mut Request) -> Result<Caller, Response> {
        if self.users.is_empty() || req.uri().path() == crate::api::health::PATH {
            return Ok(Caller::Anonymous);
        }
        // Ahead of `Authorization`: a header that has no business being there gets nothing,
        // and a proxy left out of the list shows on the first request.
        let named = self.named(req)?;
        if let Some(authorization) = req.headers().get(header::AUTHORIZATION) {
            let key = Throttle::key_of(req);
            let attempt = self.throttle.lock_client(key).await;
            // Recheck under the peer's lock if admitted. A full verification table
            // still gives a locked-out peer its remaining delay.
            if let Err(remaining) = self.throttle.check(&key, Instant::now()) {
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
            let Some(attempt) = attempt else {
                return Err(crate::api::error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "sign_in_busy",
                    "Too many sign-ins are in progress. Try again shortly.",
                ));
            };

            let caller = if self.users.has_argon2() {
                // Finish accounting for the attempt even if the client disconnects during
                // Argon2id.
                let users = self.users.clone();
                let throttle = self.throttle.clone();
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
                authenticate(&self.users, &self.throttle, key, authorization).await
            };
            return caller.ok_or_else(|| refused(&self.users, req));
        }
        // A header sign-in, or its refusal, never reaches the throttle: there is no secret to
        // guess, and counting a proxy's unknown user would lock out everyone behind it.
        match named {
            Named::Nobody if self.open_to_anyone => Ok(Caller::Anonymous),
            Named::Nobody => Err(refused(&self.users, req)),
            // A page whose own name was rebound to serv's address is same-origin, so its script
            // can send the header itself, from the trusted address. Ahead of the name, so that
            // such a page can't find out who is declared.
            _ if !self.hosts_listed && !host_is_literal(req.headers(), req.uri()) => {
                Err(crate::api::error(
                    StatusCode::FORBIDDEN,
                    "host_not_allowed",
                    "the sign-in header is only taken on an IP address or localhost; list this \
                     hostname with --allowed-hosts",
                ))
            }
            Named::User(name) => Ok(Caller::Proxied(name)),
            Named::Unknown(name) => Err(self.refuse_unknown(&name)),
            Named::Unreadable(why) => Err(header_refused(why)),
        }
    }

    /// Reads the header, or refuses one that did not come from a trusted proxy.
    fn named(&self, req: &Request) -> Result<Named, Response> {
        let Some(auth_header) = &self.auth_header else {
            return Ok(Named::Nobody);
        };
        Ok(match auth_header.claim(req) {
            Claim::Absent => Named::Nobody,
            Claim::Untrusted => return Err(self.refuse_untrusted(req)),
            Claim::Repeated => Named::Unreadable("the sign-in header was sent more than once"),
            Claim::NotUtf8 => Named::Unreadable("the sign-in header is not valid UTF-8"),
            Claim::Name(name) => match self.users.find(name) {
                Some(user) => Named::User(user),
                None => Named::Unknown(name.to_string()),
            },
        })
    }

    fn refuse_untrusted(&self, req: &Request) -> Response {
        if let Some(auth_header) = &self.auth_header
            && !self.warned_untrusted.swap(true, Ordering::Relaxed)
        {
            let peer = match Peer::of(req.extensions()) {
                Peer::Ip(ip) => ip.to_string(),
                Peer::Unix => "a Unix socket".to_string(),
                Peer::Unknown => "an unknown peer".to_string(),
            };
            tracing::warn!(
                "refused the {} header from {peer}; add it to --trusted-proxy if it is your proxy",
                auth_header.name()
            );
        }
        header_refused("the sign-in header came from an address that is not a trusted proxy")
    }

    fn refuse_unknown(&self, name: &str) -> Response {
        if !self.warned_unknown.swap(true, Ordering::Relaxed) {
            // `{:?}` escapes control characters, so the value can't forge log lines.
            tracing::warn!(
                "the proxy named {name:?}, which is not a declared user; declare the user to let \
                 them in"
            );
        }
        header_refused("the proxy named a user that serv does not know")
    }
}

/// The 403 for a header that names nobody. It repeats neither the header's name nor its value,
/// nor the peer's address.
fn header_refused(message: &'static str) -> Response {
    crate::api::error(StatusCode::FORBIDDEN, "auth_header_refused", message)
}

/// The gate's 401 for `req`. Without a user who has a password there is nothing a browser's
/// login dialog could send.
fn refused(users: &Users, req: &Request) -> Response {
    let challenge = users.has_passwords() && (Asker::of(req).challenge || is_login_url(req));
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
    use std::net::SocketAddr;

    use axum::body::Body;
    use axum::extract::ConnectInfo;
    use axum::http::HeaderValue;

    use super::*;
    use crate::access::User;
    use crate::trusted_proxy::{TrustedProxy, UnixPeer};

    /// The one trusted address of most tests, and one that is not.
    const PROXY: From = From::Ip("10.0.0.1:5000");
    const STRANGER: From = From::Ip("10.0.0.2:5000");

    /// Where a test request comes from.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum From {
        Ip(&'static str),
        Socket,
        Nowhere,
    }

    /// `alice` has the password `pw` and `bob` has none.
    fn alice_and_bob() -> Vec<User> {
        vec![User::parse("alice:pw").unwrap(), User::passwordless("bob")]
    }

    /// A gate over `users`, naming callers from `x-user` when `trusted` is not empty.
    fn gate_of(users: Vec<User>, open: bool, trusted: &[&str]) -> Gate {
        let auth_header = (!trusted.is_empty()).then(|| {
            let trusted: Vec<TrustedProxy> = trusted.iter().map(|t| t.parse().unwrap()).collect();
            Arc::new(AuthHeader::new("x-user", trusted).unwrap())
        });
        Gate::new(
            Arc::new(Users::new(users).unwrap()),
            open,
            auth_header,
            false,
        )
    }

    fn gate(open: bool) -> Gate {
        gate_of(alice_and_bob(), open, &["10.0.0.1"])
    }

    /// A `GET /a.txt` from `from`, with one `x-user` line per value.
    fn request(from: From, values: &[&[u8]], authorization: Option<&str>) -> Request {
        let mut req = Request::builder()
            .uri("/a.txt")
            .header(header::HOST, "127.0.0.1:8080")
            .body(Body::empty())
            .unwrap();
        match from {
            From::Ip(addr) => {
                let addr: SocketAddr = addr.parse().unwrap();
                req.extensions_mut().insert(ConnectInfo(addr));
            }
            From::Socket => {
                req.extensions_mut().insert(UnixPeer);
            }
            From::Nowhere => {}
        }
        for value in values {
            let value = HeaderValue::from_bytes(value).unwrap();
            req.headers_mut()
                .append(HeaderName::from_static("x-user"), value);
        }
        if let Some(value) = authorization {
            let value = HeaderValue::from_str(value).unwrap();
            req.headers_mut().insert(header::AUTHORIZATION, value);
        }
        req
    }

    fn basic(user: &str, password: &str) -> String {
        let text = format!("{user}:{password}");
        format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(text)
        )
    }

    /// What the gate did with a request.
    #[derive(Debug, Clone, PartialEq)]
    enum Outcome {
        Passed(Caller),
        Refused(StatusCode, String),
    }

    fn passed_as_alice() -> Outcome {
        Outcome::Passed(Caller::User("alice".into()))
    }

    fn proxied(name: &str) -> Outcome {
        Outcome::Passed(Caller::Proxied(name.into()))
    }

    fn refusal(status: StatusCode, code: &str) -> Outcome {
        Outcome::Refused(status, code.to_string())
    }

    fn header_refusal() -> Outcome {
        refusal(StatusCode::FORBIDDEN, "auth_header_refused")
    }

    fn unauthorized() -> Outcome {
        refusal(StatusCode::UNAUTHORIZED, "unauthorized")
    }

    fn locked_out() -> Outcome {
        refusal(StatusCode::TOO_MANY_REQUESTS, "too_many_attempts")
    }

    async fn body(res: Response) -> serde_json::Value {
        let bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    async fn pass(gate: &Gate, mut req: Request) -> Outcome {
        match gate.pass(&mut req).await {
            Ok(caller) => Outcome::Passed(caller),
            Err(res) => {
                let status = res.status();
                let code = body(res).await["error"].as_str().unwrap().to_string();
                Outcome::Refused(status, code)
            }
        }
    }

    /// Records `n` failed sign-ins for the client `from`.
    fn fail(gate: &Gate, from: From, n: usize) {
        let key = Throttle::key_of(&request(from, &[], None));
        for _ in 0..n {
            gate.throttle.failed(&key, Instant::now());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn locked_out_peer_keeps_retry_after_when_verification_is_full() {
        let gate = gate(false);
        let peer = From::Ip("192.0.2.1:1234");
        fail(&gate, peer, 10);
        let auth = basic("alice", "pw");
        let mut held = Vec::new();
        for n in 0..throttle::MAX_ACTIVE as u32 {
            let ip = std::net::Ipv4Addr::from_bits(0x0a00_0000 + n);
            held.push(
                gate.throttle
                    .lock_client(throttle::ClientKey::Ip(ip.into()))
                    .await
                    .unwrap(),
            );
        }

        let mut req = request(peer, &[], Some(&auth));
        let res = gate.pass(&mut req).await.unwrap_err();
        assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(res.headers()[header::RETRY_AFTER], "1");
        assert_eq!(body(res).await["error"], "too_many_attempts");

        tokio::time::advance(std::time::Duration::from_secs(1)).await;
        assert_eq!(
            pass(&gate, request(peer, &[], Some(&auth))).await,
            refusal(StatusCode::SERVICE_UNAVAILABLE, "sign_in_busy")
        );
        held.pop();
        assert_eq!(
            pass(&gate, request(peer, &[], Some(&auth))).await,
            passed_as_alice()
        );
    }

    /// The states of the header in the table.
    #[derive(Debug, Clone, Copy)]
    enum Sent {
        Nothing,
        Empty,
        /// A declared name.
        Declared(&'static str),
        /// A name nobody declared, two lines, or bytes that aren't text.
        Bad(&'static [&'static [u8]]),
    }

    impl Sent {
        fn lines(self) -> Vec<&'static [u8]> {
            match self {
                Sent::Nothing => vec![],
                Sent::Empty => vec![b""],
                Sent::Declared(name) => vec![name.as_bytes()],
                Sent::Bad(lines) => lines.to_vec(),
            }
        }
    }

    #[derive(Debug, Clone, Copy)]
    enum Login {
        Absent,
        Valid,
        Invalid,
    }

    /// The gate table for a server with users and the feature on.
    fn table(trusted: bool, sent: Sent, login: Login, open: bool) -> Outcome {
        let anonymous_or_401 = || {
            if open {
                Outcome::Passed(Caller::Anonymous)
            } else {
                unauthorized()
            }
        };
        match (trusted, sent, login) {
            (false, Sent::Empty | Sent::Declared(_) | Sent::Bad(_), _) => header_refusal(),
            (_, _, Login::Valid) => passed_as_alice(),
            (_, _, Login::Invalid) => unauthorized(),
            (false, Sent::Nothing, Login::Absent) => anonymous_or_401(),
            (true, Sent::Nothing | Sent::Empty, Login::Absent) => anonymous_or_401(),
            (true, Sent::Declared(name), Login::Absent) => proxied(name),
            (true, Sent::Bad(_), Login::Absent) => header_refusal(),
        }
    }

    #[tokio::test]
    async fn the_gate_table_over_every_combination() {
        let peers = [
            (PROXY, true),
            (STRANGER, false),
            (From::Ip("[::ffff:10.0.0.1]:5000"), true),
            (From::Socket, false),
            (From::Nowhere, false),
        ];
        let headers = [
            Sent::Nothing,
            Sent::Empty,
            Sent::Declared("bob"),
            Sent::Declared("alice"),
            Sent::Bad(&[b"carol"]),
            Sent::Bad(&[b"anyone"]),
            Sent::Bad(&[b"users"]),
            Sent::Bad(&[b"Bob"]),
            Sent::Bad(&[b"bob, alice"]),
            Sent::Bad(&[b"bob", b"bob"]),
            Sent::Bad(&[b"", b"bob"]),
            Sent::Bad(&[b"\xff"]),
        ];
        let logins = [
            (None, Login::Absent),
            (Some(basic("alice", "pw")), Login::Valid),
            (Some(basic("alice", "no")), Login::Invalid),
            (Some(basic("bob", "")), Login::Invalid),
            (Some(basic("bob", "x")), Login::Invalid),
            (Some("Bearer token".to_string()), Login::Invalid),
        ];
        for open in [false, true] {
            for (from, trusted) in peers {
                for sent in headers {
                    for (authorization, login) in &logins {
                        // A gate each, so no case inherits another's failed sign-ins.
                        let gate = gate(open);
                        let req = request(from, &sent.lines(), authorization.as_deref());
                        assert_eq!(
                            pass(&gate, req).await,
                            table(trusted, sent, *login, open),
                            "open={open} {from:?} {sent:?} {authorization:?}"
                        );
                    }
                }
            }
        }
    }

    #[tokio::test]
    async fn a_header_needs_a_host_that_dns_cannot_rebind() {
        let hosts = [
            (Some("127.0.0.1:8080"), true),
            (Some("192.168.1.5"), true),
            (Some("[::1]:8080"), true),
            (Some("LocalHost.:8080"), true),
            (Some("files.localhost"), true),
            (Some("evil.example:8080"), false),
            (Some("localhost.evil.example"), false),
            (None, false),
        ];
        let values: [(&[&[u8]], Outcome); 4] = [
            (&[b"bob"], proxied("bob")),
            (&[b"carol"], header_refusal()),
            (&[b"bob", b"bob"], header_refusal()),
            (&[b"\xff"], header_refusal()),
        ];
        let at = |host: Option<&str>, lines: &[&[u8]], authorization: Option<&str>| {
            let mut req = request(PROXY, lines, authorization);
            req.headers_mut().remove(header::HOST);
            if let Some(host) = host {
                let host = HeaderValue::from_str(host).unwrap();
                req.headers_mut().insert(header::HOST, host);
            }
            req
        };
        for listed in [false, true] {
            // The host layer is what holds a listed server to its names, so the gate takes any.
            let mut gate = gate(true);
            gate.hosts_listed = listed;
            for (host, literal) in hosts {
                for (lines, expected) in &values {
                    let expected = if listed || literal {
                        expected.clone()
                    } else {
                        refusal(StatusCode::FORBIDDEN, "host_not_allowed")
                    };
                    assert_eq!(
                        pass(&gate, at(host, lines, None)).await,
                        expected,
                        "listed={listed} {host:?} {lines:?}"
                    );
                }
                // Nothing claimed, or a password: the hostname plays no part.
                for lines in [&[][..], &[&b""[..]]] {
                    assert_eq!(
                        pass(&gate, at(host, lines, None)).await,
                        Outcome::Passed(Caller::Anonymous),
                        "{host:?} {lines:?}"
                    );
                }
                let req = at(host, &[b"bob"], Some(&basic("alice", "pw")));
                assert_eq!(pass(&gate, req).await, passed_as_alice(), "{host:?}");
            }
        }
    }

    #[tokio::test]
    async fn an_http2_authority_is_the_host() {
        let gate = gate(false);
        for (uri, expected) in [
            ("http://127.0.0.1:8080/a.txt", proxied("bob")),
            (
                "http://evil.example/a.txt",
                refusal(StatusCode::FORBIDDEN, "host_not_allowed"),
            ),
        ] {
            let mut req = request(PROXY, &[b"bob"], None);
            req.headers_mut().remove(header::HOST);
            *req.uri_mut() = Uri::from_static(uri);
            assert_eq!(pass(&gate, req).await, expected, "{uri}");
        }
    }

    #[tokio::test]
    async fn a_lockout_stops_credentials_and_not_header_sign_ins() {
        for open in [false, true] {
            let gate = gate(open);
            fail(&gate, PROXY, 10);
            fail(&gate, STRANGER, 10);
            let valid = basic("alice", "pw");
            let invalid = basic("alice", "no");
            for from in [PROXY, STRANGER] {
                for authorization in [&valid, &invalid] {
                    let req = request(from, &[], Some(authorization));
                    assert_eq!(pass(&gate, req).await, locked_out(), "{from:?}");
                }
            }
            // A trusted header changes nothing about a request with credentials.
            for value in [&b"bob"[..], b"carol", b""] {
                let req = request(PROXY, &[value], Some(&valid));
                assert_eq!(pass(&gate, req).await, locked_out(), "{value:?}");
            }
            let req = request(PROXY, &[b"bob"], None);
            assert_eq!(pass(&gate, req).await, proxied("bob"));
            let req = request(STRANGER, &[b"bob"], Some(&valid));
            assert_eq!(pass(&gate, req).await, header_refusal());
        }
    }

    #[tokio::test]
    async fn header_traffic_never_reaches_the_throttle() {
        let gate = gate(true);
        let invalid = basic("alice", "no");
        for _ in 0..20 {
            for (from, lines, expected) in [
                (PROXY, &[&b"bob"[..]][..], proxied("bob")),
                (PROXY, &[b"carol"], header_refusal()),
                (PROXY, &[b"bob", b"bob"], header_refusal()),
                (PROXY, &[b"\xff"], header_refusal()),
                (STRANGER, &[b"bob"], header_refusal()),
            ] {
                let req = request(from, lines, None);
                assert_eq!(pass(&gate, req).await, expected, "{from:?} {lines:?}");
            }
            // An untrusted header with a wrong password is refused before it is counted.
            let req = request(STRANGER, &[b"bob"], Some(&invalid));
            assert_eq!(pass(&gate, req).await, header_refusal());
        }
        assert!(gate.throttle.is_empty());
    }

    #[tokio::test]
    async fn a_header_sign_in_does_not_clear_the_failure_count() {
        let gate = gate(false);
        fail(&gate, PROXY, 9);
        let req = request(PROXY, &[b"bob"], None);
        assert_eq!(pass(&gate, req).await, proxied("bob"));
        let invalid = basic("alice", "no");
        let req = request(PROXY, &[b"bob"], Some(&invalid));
        assert_eq!(pass(&gate, req).await, unauthorized());
        let req = request(PROXY, &[], Some(&invalid));
        assert_eq!(pass(&gate, req).await, locked_out());
    }

    #[tokio::test]
    async fn health_is_anonymous_whatever_it_carries() {
        let gate = gate(false);
        fail(&gate, STRANGER, 10);
        let invalid = basic("alice", "no");
        for from in [PROXY, STRANGER, From::Nowhere] {
            for (lines, authorization) in [
                (&[&b"bob"[..]][..], None),
                (&[b"carol", b"bob"], None),
                (&[], Some(invalid.as_str())),
                (&[b"bob"], Some(invalid.as_str())),
            ] {
                let mut req = request(from, lines, authorization);
                *req.uri_mut() = Uri::from_static("/__serv/health");
                assert_eq!(
                    pass(&gate, req).await,
                    Outcome::Passed(Caller::Anonymous),
                    "{from:?} {lines:?}"
                );
            }
        }
    }

    #[tokio::test]
    async fn without_users_every_caller_is_anonymous() {
        // `validate` refuses the header with no user, so the table's row 2 has it off.
        let gate = gate_of(Vec::new(), true, &[]);
        let invalid = basic("alice", "no");
        let req = request(STRANGER, &[b"bob"], Some(&invalid));
        assert_eq!(pass(&gate, req).await, Outcome::Passed(Caller::Anonymous));
    }

    #[tokio::test]
    async fn with_the_feature_off_the_header_is_an_ordinary_header() {
        for open in [false, true] {
            let gate = gate_of(alice_and_bob(), open, &[]);
            let anonymous_or_401 = if open {
                Outcome::Passed(Caller::Anonymous)
            } else {
                unauthorized()
            };
            for from in [PROXY, STRANGER, From::Socket, From::Nowhere] {
                for lines in [&[&b"bob"[..]][..], &[b"carol"], &[b"bob", b"alice"]] {
                    let req = request(from, lines, None);
                    assert_eq!(pass(&gate, req).await, anonymous_or_401, "{from:?}");
                    let req = request(from, lines, Some(&basic("alice", "pw")));
                    assert_eq!(pass(&gate, req).await, passed_as_alice(), "{from:?}");
                }
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_socket_peer_is_believed_only_with_unix_in_the_list() {
        let gate = gate_of(alice_and_bob(), false, &["unix"]);
        let req = request(From::Socket, &[b"bob"], None);
        assert_eq!(pass(&gate, req).await, proxied("bob"));
        for from in [PROXY, From::Nowhere] {
            let req = request(from, &[b"bob"], None);
            assert_eq!(pass(&gate, req).await, header_refusal(), "{from:?}");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn an_unknown_peer_is_never_believed() {
        let gate = gate_of(alice_and_bob(), true, &["unix", "10.0.0.0/8"]);
        let req = request(From::Nowhere, &[b"bob"], None);
        assert_eq!(pass(&gate, req).await, header_refusal());
    }

    #[tokio::test]
    async fn each_refusal_says_why_without_echoing_the_request() {
        let gate = gate(true);
        for (from, lines, message) in [
            (
                STRANGER,
                &[&b"carol"[..]][..],
                "the sign-in header came from an address that is not a trusted proxy",
            ),
            (
                PROXY,
                &[b"carol", b"carol"],
                "the sign-in header was sent more than once",
            ),
            (PROXY, &[b"\xff"], "the sign-in header is not valid UTF-8"),
            (
                PROXY,
                &[b"carol"],
                "the proxy named a user that serv does not know",
            ),
        ] {
            let mut req = request(from, lines, None);
            let res = gate.pass(&mut req).await.unwrap_err();
            assert!(!res.headers().contains_key(header::WWW_AUTHENTICATE));
            let expected = serde_json::json!({
                "error": "auth_header_refused",
                "message": message,
            });
            assert_eq!(body(res).await, expected);
        }
    }

    #[tokio::test]
    async fn the_challenge_needs_a_user_with_a_password() {
        let header_only = || vec![User::passwordless("bob")];
        for (users, expected) in [(header_only(), false), (alice_and_bob(), true)] {
            let gate = gate_of(users, false, &["10.0.0.1"]);
            for uri in ["/a.txt", "/__serv?login"] {
                for authorization in [None, Some(basic("bob", ""))] {
                    let mut req = request(PROXY, &[], authorization.as_deref());
                    *req.uri_mut() = uri.parse().unwrap();
                    let res = gate.pass(&mut req).await.unwrap_err();
                    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
                    assert_eq!(
                        res.headers().contains_key(header::WWW_AUTHENTICATE),
                        expected,
                        "{uri} {authorization:?}"
                    );
                }
            }
        }
    }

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
