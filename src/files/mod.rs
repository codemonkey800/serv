//! Raw file responder: the fallback for every GET/HEAD outside `/__serv/`.

pub mod hash;
pub mod mime;
pub mod plain;
pub mod range;

use std::fs::Metadata;
use std::io::{self, SeekFrom};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::header::{self, HeaderMap, HeaderName, HeaderValue};
use axum::http::{Method, StatusCode};
use axum::response::Response;
use bytes::Bytes;
use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

use crate::access::{Access, Caller, Op};
use crate::api::authz::{self, Asker, ReadError};
use crate::prefix::PathPrefix;
use crate::roots::Roots;
use crate::safe_path::{PathError, Resolved};
use crate::state::AppState;

use self::range::RangeOutcome;

/// Characters escaped when a path segment goes back into a URL (`Location`).
const SEGMENT: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'`')
    .add(b'{')
    .add(b'}')
    .add(b'\\')
    .add(b'^')
    .add(b'|')
    .add(b'[')
    .add(b']')
    .add(b'/');

/// RFC 5987 `attr-char` complement: everything but ALPHA / DIGIT / `!#$&+-.^_`|~`.
const ATTR: &AsciiSet = &percent_encoding::NON_ALPHANUMERIC
    .remove(b'!')
    .remove(b'#')
    .remove(b'$')
    .remove(b'&')
    .remove(b'+')
    .remove(b'-')
    .remove(b'.')
    .remove(b'^')
    .remove(b'_')
    .remove(b'`')
    .remove(b'|')
    .remove(b'~');

const CHUNK: usize = 64 * 1024;

/// The query flags this handler cares about.
#[derive(Debug, Default, Clone, Copy)]
struct Flags {
    view: bool,
    browse: bool,
    download: bool,
    hidden: bool,
    /// Only the bare key: `?hash=1` is an ordinary query string, such as a cache-buster.
    hash: bool,
    /// `?upload`, bare key only: on a `HEAD` with the raw write door on, where a resumable
    /// upload of this file stands.
    upload: bool,
    /// `?raw` (HTML) or `?simple` (text), bare key only, like `hash`: a plain listing of the
    /// folder. `?simple` wins when both are given.
    plain: Option<plain::Plain>,
}

impl Flags {
    fn parse(query: Option<&str>) -> Flags {
        let mut f = Flags::default();
        for pair in query.unwrap_or("").split('&') {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            let k = percent_decode_str(k).decode_utf8_lossy();
            match k.as_ref() {
                "view" => f.view = true,
                "browse" => f.browse = true,
                "download" => f.download = true,
                "hidden" => f.hidden = v == "1",
                "hash" if !pair.contains('=') => f.hash = true,
                "upload" if !pair.contains('=') => f.upload = true,
                "raw" if !pair.contains('=') && f.plain != Some(plain::Plain::Text) => {
                    f.plain = Some(plain::Plain::Html);
                }
                "simple" if !pair.contains('=') => f.plain = Some(plain::Plain::Text),
                _ => {}
            }
        }
        f
    }
}

/// Everything about the request the responders need, so `Request` can go to the fallback.
struct Ctx {
    head: bool,
    path: String,
    query: Option<String>,
    headers: HeaderMap,
    flags: Flags,
    /// Serve the bytes on disk: no live-reload injection, no sibling, no UI shell.
    raw: bool,
    /// Who asked: a signed-in response is marked `private` when `-c` lets caches keep it.
    caller: Caller,
}

/// Whether the query has the bare `upload` key, which turns a raw `HEAD` into the upload's own
/// (`HEAD /<path>?upload`).
pub fn asks_upload_state(query: Option<&str>) -> bool {
    Flags::parse(query).upload
}

pub async fn handle(State(s): State<AppState>, req: Request) -> Response {
    if s.config.proxy.is_some() && req.uri() == "*" {
        return crate::api::error(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "proxy requires a path",
        );
    }
    let method = req.method().clone();
    let asker = Asker::of(&req);
    // Before any method is looked at: nothing on disk is the top level of several roots, so no
    // write door or proxy may take it.
    if s.roots.is_top(req.uri().path()) {
        return serve_top(&s, &asker, req).await;
    }
    let raw_put = crate::api::fs::raw_put_on(&s);
    if method == Method::PUT && raw_put {
        return crate::api::fs::put(&s, req).await;
    }
    if raw_put && method == Method::PATCH {
        return crate::api::fs::resume::raw_patch(&s, req).await;
    }
    if raw_put && method == Method::HEAD && asks_upload_state(req.uri().query()) {
        return crate::api::fs::resume::raw_head(&s, req).await;
    }
    if method != Method::GET && method != Method::HEAD {
        // With `-P`, other methods on a missing path go to the proxy. Existing files never do,
        // and a path the caller may not read is refused rather than proxied.
        if s.config.proxy.is_some() {
            match authz::resolve_read(&s, &asker, req.uri().path()).await {
                Err(ReadError::Path(PathError::NotFound)) => {
                    return crate::fallback::not_found(&s, req).await;
                }
                Err(e) => return e.into_response(),
                Ok(_) => {}
            }
        }
        return method_not_allowed(if raw_put {
            "GET, HEAD, PUT, PATCH"
        } else {
            "GET, HEAD"
        });
    }
    let query = req.uri().query().map(str::to_owned);
    let ctx = Ctx {
        head: method == Method::HEAD,
        path: req.uri().path().to_owned(),
        flags: Flags::parse(query.as_deref()),
        query,
        headers: req.headers().clone(),
        raw: false,
        caller: asker.caller.clone(),
    };
    match authz::resolve_read(&s, &asker, &ctx.path).await {
        Ok(r) if r.is_dir() => serve_dir(&s, &ctx, r, req).await,
        Ok(r) => serve_file(&s, &ctx, r).await,
        Err(ReadError::Path(PathError::NotFound)) => {
            // A default-extension file the caller may not read counts as missing.
            if let Some(alt) = with_default_ext(&ctx.path, &s.config.ext)
                && let Some(r) = authz::resolve_quiet(&s, &ctx.caller, &alt).await
                && !r.is_dir()
            {
                return serve_file(&s, &ctx, r).await;
            }
            crate::fallback::not_found(&s, req).await
        }
        Err(e) => e.into_response(),
    }
}

fn method_not_allowed(allow: &'static str) -> Response {
    let mut res = crate::api::error(
        StatusCode::METHOD_NOT_ALLOWED,
        "bad_request",
        "method not allowed",
    );
    res.headers_mut()
        .insert(header::ALLOW, HeaderValue::from_static(allow));
    res
}

/// The virtual top level of several roots, on every method. It is a folder listing and nothing
/// else: no `index.html`, no README, no hash, and nothing can be written there.
async fn serve_top(s: &AppState, asker: &Asker, req: Request) -> Response {
    let get = req.method() == Method::GET || req.method() == Method::HEAD;
    // As for any path: only with `-P` is the read check ahead of the 405.
    if !get && s.config.proxy.is_none() {
        return method_not_allowed("GET, HEAD");
    }
    if let Err(e) = authz::resolve_target(s, asker, req.uri().path()).await {
        return e.into_response();
    }
    if !get {
        return method_not_allowed("GET, HEAD");
    }
    let flags = Flags::parse(req.uri().query());
    if flags.hash {
        return hash_needs_a_file();
    }
    if !req.uri().path().ends_with('/') {
        return redirect_to_slash(&s.config.path_prefix, "/", req.uri().query());
    }
    if !s.listings_on() {
        return crate::fallback::not_found(s, req).await;
    }
    if let Some(kind) = flags.plain {
        return plain::respond(s, None, kind, flags.hidden, &asker.caller).await;
    }
    if prefers_json(req.headers()) {
        return crate::api::list::top_json(s, &asker.caller).await;
    }
    crate::ui::shell(s)
}

/// Serves `file` as it is on disk: Range, ETag, conditional requests and `-c` cache
/// headers, but no live-reload injection, no precompressed sibling and no UI shell.
///
/// WebDAV reports the length and ETag of the file itself, so the body must match them.
pub async fn serve_raw(
    s: &AppState,
    head: bool,
    headers: &HeaderMap,
    file: Resolved,
    caller: &Caller,
) -> Response {
    let ctx = Ctx {
        head,
        path: String::new(),
        query: None,
        headers: headers.clone(),
        flags: Flags::default(),
        raw: true,
        caller: caller.clone(),
    };
    serve_file(s, &ctx, file).await
}

/// `<path>.<ext>` when the last segment of a missing path has no extension.
fn with_default_ext(path: &str, ext: &str) -> Option<String> {
    if ext.is_empty() || path.ends_with('/') {
        return None;
    }
    let last = path.rsplit('/').next().unwrap_or("");
    let last = percent_decode_str(last).decode_utf8_lossy();
    if last.is_empty() || last.contains('.') {
        return None;
    }
    Some(format!("{path}.{}", utf8_percent_encode(ext, SEGMENT)))
}

fn hash_needs_a_file() -> Response {
    crate::api::error(StatusCode::BAD_REQUEST, "bad_request", "hash needs a file")
}

async fn serve_dir(s: &AppState, ctx: &Ctx, dir: Resolved, req: Request) -> Response {
    if ctx.flags.hash {
        return hash_needs_a_file();
    }
    if !ctx.path.ends_with('/') {
        return redirect_to_slash(&s.config.path_prefix, &dir.rel, ctx.query.as_deref());
    }
    if s.config.index && !ctx.flags.browse && ctx.flags.plain.is_none() {
        let index = format!("{}index.html", ctx.path);
        // An `index.html` the caller may not read (a link into a closed folder) isn't there.
        if let Some(r) = authz::resolve_quiet(s, &ctx.caller, &index).await
            && !r.is_dir()
        {
            return serve_file(s, ctx, r).await;
        }
    }
    if !s.listings_on() {
        return crate::fallback::not_found(s, req).await;
    }
    if let Some(kind) = ctx.flags.plain {
        return plain::respond(
            s,
            Some(&dir),
            kind,
            ctx.flags.hidden,
            &crate::access::Caller::of(req.extensions()),
        )
        .await;
    }
    if prefers_json(&ctx.headers) {
        return crate::api::list::listing_json(
            s,
            &dir,
            ctx.flags.hidden,
            &crate::access::Caller::of(req.extensions()),
        )
        .await;
    }
    crate::ui::shell(s)
}

/// `segment` percent-encoded for a URL path (`Location`, redirects): `/` is escaped too.
pub(crate) fn encode_segment(segment: &str) -> String {
    utf8_percent_encode(segment, SEGMENT).to_string()
}

/// 301 to the folder's slash form, under the path prefix. Built from the resolved segments, so
/// the target always stays on this origin.
fn redirect_to_slash(prefix: &PathPrefix, rel: &str, query: Option<&str>) -> Response {
    let mut loc = String::from("/");
    for seg in rel.split('/').filter(|s| !s.is_empty()) {
        loc.push_str(&encode_segment(seg));
        loc.push('/');
    }
    if let Some(q) = query {
        loc.push('?');
        loc.push_str(q);
    }
    let loc = prefix.join(&loc);
    let mut res = Response::new(Body::empty());
    *res.status_mut() = StatusCode::MOVED_PERMANENTLY;
    match HeaderValue::from_str(&loc) {
        Ok(v) => {
            res.headers_mut().insert(header::LOCATION, v);
            // Only a caller who may read the folder gets here, and a shared cache may keep a
            // 301 that says nothing, then tell anyone that the folder is there.
            res.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
            res
        }
        Err(_) => crate::api::error(StatusCode::BAD_REQUEST, "bad_request", "invalid path"),
    }
}

/// One servable representation, opened: the file itself or a precompressed sibling.
struct Variant {
    file: std::fs::File,
    /// Of the open file, so every header describes the bytes that are sent.
    meta: Metadata,
    encoding: Option<&'static str>,
    sibling: Option<PathBuf>,
}

/// Local files may be read as scripts but may not be installed as service workers.
pub(crate) fn refuse_service_worker(headers: &HeaderMap) -> Option<Response> {
    headers
        .get_all("service-worker")
        .iter()
        .any(|value| value == "script")
        .then(|| {
            crate::api::error(
                StatusCode::FORBIDDEN,
                "forbidden",
                "service worker scripts are not allowed",
            )
        })
}

async fn serve_file(s: &AppState, ctx: &Ctx, file: Resolved) -> Response {
    if let Some(refused) = refuse_service_worker(&ctx.headers) {
        return refused;
    }
    let name = file.rel.rsplit('/').next().unwrap_or_default().to_string();
    let content_type = content_type_for(s, &name).await;

    // Single-file mode: the file also answers at `/`, which carries no name.
    let nameless = s.roots.file().is_some() && !ctx.raw && !at_file_name(ctx, &file);

    if ctx.flags.view && accepts_html(&ctx.headers) {
        if nameless {
            return redirect_to_viewer(s, &name, ctx.query.as_deref());
        }
        return crate::ui::shell(s);
    }
    if ctx.flags.hash {
        return hash_response(s, ctx, &file).await;
    }

    // `HEAD` and `304` open it too: their headers describe this file.
    let Ok(own) = crate::opened::file_async(file.fs_path.clone()).await else {
        return crate::api::path_error(PathError::NotFound);
    };
    let is_html = mime::essence(&content_type) == "text/html";
    let inject = !ctx.raw && s.config.live_reload && is_html && own.meta.len() <= WHOLE_FILE_LIMIT;
    let has_range = ctx.headers.contains_key(header::RANGE);
    // `report.pdf.gz` is another file in the folder, so it is never a sibling of the one served.
    let precompress = !ctx.raw && s.roots.file().is_none() && (s.config.brotli || s.config.gzip);

    let variant = if precompress && !has_range && !inject {
        pick_sibling(s, &ctx.caller, &ctx.headers, &file).await
    } else {
        None
    }
    .unwrap_or(Variant {
        file: own.file,
        meta: own.meta,
        encoding: None,
        sibling: None,
    });

    let mtime = variant.meta.modified().unwrap_or(UNIX_EPOCH);
    let etag = etag(variant.meta.len(), mtime);
    let mut headers = HeaderMap::new();
    set(&mut headers, header::CONTENT_TYPE, &content_type);
    set(&mut headers, header::ETAG, &etag);
    set(
        &mut headers,
        header::LAST_MODIFIED,
        &httpdate::fmt_http_date(mtime),
    );
    set(
        &mut headers,
        header::CACHE_CONTROL,
        &cache_control(s.config.cache, ctx.caller != Caller::Anonymous),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if authz::sandbox_file(s, &file, &content_type)
        || variant
            .sibling
            .as_deref()
            .and_then(|path| s.roots.rel_of(path))
            .is_some_and(|real| authz::sandbox_for(s, &real, None, &content_type))
    {
        authz::add_sandbox(&mut headers);
    }
    headers.insert(
        header::ACCEPT_RANGES,
        HeaderValue::from_static(if inject { "none" } else { "bytes" }),
    );
    // A cached file must not satisfy a later service worker script fetch.
    headers.insert(
        header::VARY,
        HeaderValue::from_static(if precompress {
            "accept-encoding, service-worker"
        } else {
            "service-worker"
        }),
    );
    if let Some(enc) = variant.encoding {
        headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static(enc));
    }
    if ctx.flags.download {
        set(
            &mut headers,
            header::CONTENT_DISPOSITION,
            &content_disposition("attachment", &name),
        );
    } else if nameless {
        // The URL has no file name, so tell `curl -OJ` and the browser's Save what to call it.
        set(
            &mut headers,
            header::CONTENT_DISPOSITION,
            &content_disposition("inline", &name),
        );
    }

    if not_modified(&ctx.headers, &etag, mtime) {
        return respond(StatusCode::NOT_MODIFIED, headers, Body::empty());
    }

    let mut f = tokio::fs::File::from_std(variant.file);
    if inject {
        match read_whole(&mut f).await {
            Ok(Some(html)) => return serve_injected(s, ctx, html, headers),
            Ok(None) => {
                headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
            }
            Err(_) => return crate::api::path_error(PathError::NotFound),
        }
    }

    let len = variant.meta.len();
    let mut status = StatusCode::OK;
    let (mut start, mut count) = (0, len);
    if let Some(range) = ctx.headers.get(header::RANGE).and_then(|v| v.to_str().ok()) {
        let applies = match ctx.headers.get(header::IF_RANGE) {
            None => true,
            Some(v) => v
                .to_str()
                .is_ok_and(|v| range::if_range_matches(v, &etag, mtime)),
        };
        if applies {
            match range::parse(range, len) {
                RangeOutcome::Full => {}
                RangeOutcome::Partial { start: a, end: b } => {
                    status = StatusCode::PARTIAL_CONTENT;
                    start = a;
                    count = b - a + 1;
                    set(
                        &mut headers,
                        header::CONTENT_RANGE,
                        &format!("bytes {a}-{b}/{len}"),
                    );
                }
                RangeOutcome::Unsatisfiable => {
                    let mut res = crate::api::error(
                        StatusCode::RANGE_NOT_SATISFIABLE,
                        "bad_request",
                        "range not satisfiable",
                    );
                    let h = res.headers_mut();
                    set(h, header::CONTENT_RANGE, &format!("bytes */{len}"));
                    h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
                    return res;
                }
            }
        }
    }
    set(&mut headers, header::CONTENT_LENGTH, &count.to_string());

    if ctx.head {
        return respond(status, headers, Body::empty());
    }
    // Even to 0: the injection above may have read from this handle.
    if f.seek(SeekFrom::Start(start)).await.is_err() {
        return crate::api::path_error(PathError::NotFound);
    }
    let body = Body::from_stream(ReaderStream::with_capacity(f.take(count), CHUNK));
    respond(status, headers, body)
}

/// `?hash`: the SHA-256 of the file on disk as 64 lowercase hex characters. `HEAD` answers
/// with the headers alone, since the length is always 64.
async fn hash_response(s: &AppState, ctx: &Ctx, file: &Resolved) -> Response {
    if !file.meta.is_file() {
        return crate::api::error(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "hash needs a regular file",
        );
    }
    let digest = if ctx.head {
        String::new()
    } else {
        match s.hashes.sha256(file).await {
            Ok(d) => d,
            Err(hash::HashError::NotFound) => {
                return crate::api::path_error(PathError::NotFound);
            }
            Err(hash::HashError::Io(e)) => {
                tracing::warn!(path = %file.rel, error = %e, "hashing failed");
                return crate::api::error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal",
                    "could not read the file",
                );
            }
        }
    };
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from_static("64"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    respond(StatusCode::OK, headers, Body::from(digest))
}

/// Maximum file size buffered for fallback pages or live reload injection.
const WHOLE_FILE_LIMIT: u64 = 4 * 1024 * 1024;

/// Reads a resolved file up to the limit. `None` means the file is oversized.
pub(crate) async fn read_whole_file(file: &Resolved) -> io::Result<Option<Bytes>> {
    let opened = crate::opened::file_async(file.fs_path.clone()).await?;
    if opened.meta.len() > WHOLE_FILE_LIMIT {
        return Ok(None);
    }
    read_whole(&mut tokio::fs::File::from_std(opened.file)).await
}

/// Reads an open file from where it is, up to the limit. `None` means it is oversized.
async fn read_whole(file: &mut tokio::fs::File) -> io::Result<Option<Bytes>> {
    let mut bytes = Vec::new();
    // Check the bytes read as well in case the file grew since it was opened.
    file.take(WHOLE_FILE_LIMIT + 1)
        .read_to_end(&mut bytes)
        .await?;
    Ok((bytes.len() as u64 <= WHOLE_FILE_LIMIT).then(|| Bytes::from(bytes)))
}

/// HTML with live reload is served without Range support.
fn serve_injected(s: &AppState, ctx: &Ctx, html: Bytes, mut headers: HeaderMap) -> Response {
    let html = crate::livereload::maybe_inject(s, html.clone()).unwrap_or(html);
    set(
        &mut headers,
        header::CONTENT_LENGTH,
        &html.len().to_string(),
    );
    let body = if ctx.head {
        Body::empty()
    } else {
        Body::from(html)
    };
    respond(StatusCode::OK, headers, body)
}

fn respond(status: StatusCode, headers: HeaderMap, body: Body) -> Response {
    let mut res = Response::new(body);
    *res.status_mut() = status;
    *res.headers_mut() = headers;
    res
}

fn set(headers: &mut HeaderMap, name: HeaderName, value: &str) {
    if let Ok(v) = HeaderValue::from_str(value) {
        headers.insert(name, v);
    }
}

async fn content_type_for(s: &AppState, name: &str) -> String {
    let overrides = match &s.config.mimetypes {
        Some(p) => {
            let p = p.clone();
            tokio::task::spawn_blocking(move || mime::load_overrides(&p))
                .await
                .ok()
        }
        None => None,
    };
    mime::content_type(name, overrides.as_deref())
}

/// `"<len hex>-<mtime nanos hex>"`.
pub fn etag(len: u64, mtime: SystemTime) -> String {
    let nanos = mtime.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    format!("\"{len:x}-{nanos:x}\"")
}

/// Applies the file cache directives to subtitle and ZIP entry responses.
pub(crate) fn set_media_cache_control(s: &AppState, headers: &mut HeaderMap) {
    let private = !s.config.file_access.is_empty() || !s.users.is_empty();
    set(
        headers,
        header::CACHE_CONTROL,
        &cache_control(s.config.cache, private),
    );
}

/// `private` keeps a shared cache from handing a restricted response to someone else.
fn cache_control(cache: Option<i64>, private: bool) -> String {
    match cache {
        None => "no-cache".into(),
        Some(n) if n >= 0 && private => format!("private, max-age={n}"),
        Some(n) if n >= 0 => format!("max-age={n}"),
        Some(_) => "no-store".into(),
    }
}

/// Whether an `If-Match` / `If-None-Match` list holds `etag` (or `*`). `strong` is the
/// comparison of `If-Match`: a weak (`W/`) tag in the list never matches. Otherwise (weak, for
/// `If-None-Match`) the `W/` prefix is ignored on both sides.
pub(crate) fn etag_in_list(list: &str, etag: &str, strong: bool) -> bool {
    let ours = etag.trim_start_matches("W/");
    list.split(',').map(str::trim).any(|t| {
        t == "*"
            || if strong {
                !t.starts_with("W/") && t == etag
            } else {
                t.trim_start_matches("W/") == ours
            }
    })
}

/// `If-None-Match` wins over `If-Modified-Since`.
fn not_modified(headers: &HeaderMap, etag: &str, mtime: SystemTime) -> bool {
    if let Some(inm) = headers.get(header::IF_NONE_MATCH) {
        let Ok(inm) = inm.to_str() else { return false };
        return etag_in_list(inm, etag, false);
    }
    if let Some(ims) = headers
        .get(header::IF_MODIFIED_SINCE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| httpdate::parse_http_date(v).ok())
    {
        return range::secs(mtime) <= range::secs(ims);
    }
    false
}

/// Whether the request path, decoded, is exactly the resolved file's `/<name>`.
fn at_file_name(ctx: &Ctx, file: &Resolved) -> bool {
    percent_decode_str(&ctx.path).decode_utf8_lossy() == file.rel
}

/// 302 from the nameless `/?view` to the one URL that serves the viewer, `/<name>?view`.
fn redirect_to_viewer(s: &AppState, name: &str, query: Option<&str>) -> Response {
    let mut loc = format!("/{}", utf8_percent_encode(name, SEGMENT));
    if let Some(q) = query {
        loc.push('?');
        loc.push_str(q);
    }
    let loc = s.config.path_prefix.join(&loc);
    let mut res = Response::new(Body::empty());
    *res.status_mut() = StatusCode::FOUND;
    match HeaderValue::from_str(&loc) {
        Ok(v) => {
            res.headers_mut().insert(header::LOCATION, v);
            res
        }
        Err(_) => crate::api::error(StatusCode::BAD_REQUEST, "bad_request", "invalid path"),
    }
}

/// `disposition` (`attachment` or `inline`) with an ASCII fallback name and an RFC 5987
/// `filename*`.
fn content_disposition(disposition: &str, name: &str) -> String {
    let ascii: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() && c != '"' && c != '\\' || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let encoded = utf8_percent_encode(name, ATTR);
    format!("{disposition}; filename=\"{ascii}\"; filename*=UTF-8''{encoded}")
}

/// The `<base>.<ext>` sibling (`ext` is `br` or `gz`) when it is a file inside the root that
/// holds it (anywhere with `follow`) and `caller` may read it at its real location (a link into
/// a closed folder is skipped). The one lookup behind both [`pick_sibling`] and
/// [`sibling_etags`].
fn sibling_file(
    roots: &Roots,
    names: &crate::names::NameFilter,
    access: &Access,
    caller: &Caller,
    follow: bool,
    base: &std::path::Path,
    ext: &str,
) -> Option<(PathBuf, Metadata)> {
    let mut p = base.to_path_buf().into_os_string();
    p.push(".");
    p.push(ext);
    let p = PathBuf::from(p);
    let canon = std::fs::canonicalize(&p).ok()?;
    if !follow && !roots.stays_in_root(&p, &canon) {
        return None;
    }
    if let Some(real) = roots.rel_of(&canon)
        && (names.hides_real(&real) || !access.can(caller, &real, Op::Read))
    {
        return None;
    }
    let meta = std::fs::metadata(&canon).ok()?;
    meta.is_file().then_some((canon, meta))
}

/// The `ETag` of every precompressed sibling (`exts`: `br`, `gz`) of `base` that a `GET` of it
/// could serve to `caller`, whatever its `Accept-Encoding` says. A conditional upload accepts
/// these next to the file's own tag, because `GET` sends a sibling's tag when it serves one.
pub fn sibling_etags(
    roots: &Roots,
    names: &crate::names::NameFilter,
    access: &Access,
    caller: &Caller,
    follow: bool,
    base: &std::path::Path,
    exts: &[&str],
) -> Vec<String> {
    exts.iter()
        .filter_map(|ext| sibling_file(roots, names, access, caller, follow, base, ext))
        .map(|(_, meta)| etag(meta.len(), meta.modified().unwrap_or(UNIX_EPOCH)))
        .collect()
}

/// Finds an allowed `.br` (preferred) or `.gz` sibling that is a file inside its root. A sibling
/// the caller may not read at its real location (a link into a closed folder) is skipped.
async fn pick_sibling(
    s: &AppState,
    caller: &Caller,
    headers: &HeaderMap,
    file: &Resolved,
) -> Option<Variant> {
    let accept = headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let mut wanted: Vec<(&'static str, &'static str)> = Vec::new();
    if s.config.brotli && accepts_encoding(&accept, "br") {
        wanted.push(("br", "br"));
    }
    if s.config.gzip && accepts_encoding(&accept, "gzip") {
        wanted.push(("gzip", "gz"));
    }
    if wanted.is_empty() {
        return None;
    }
    let base = file.fs_path.clone();
    let names = s.names.clone();
    let roots = s.roots.clone();
    let access = s.access.clone();
    let caller = caller.clone();
    let follow = s.config.follow_external_symlinks;
    tokio::task::spawn_blocking(move || {
        wanted.into_iter().find_map(|(enc, ext)| {
            let (path, _) = sibling_file(&roots, &names, &access, &caller, follow, &base, ext)?;
            // One that no longer opens where it was checked counts as not there.
            let opened = crate::opened::file(&path).ok()?;
            Some(Variant {
                file: opened.file,
                meta: opened.meta,
                encoding: Some(enc),
                sibling: Some(path),
            })
        })
    })
    .await
    .ok()
    .flatten()
}

/// Splits a header list into `(token, q)` pairs.
fn qlist(header: &str) -> impl Iterator<Item = (String, f32)> + '_ {
    header.split(',').filter_map(|item| {
        let mut parts = item.split(';');
        let token = parts.next()?.trim().to_ascii_lowercase();
        if token.is_empty() {
            return None;
        }
        let q = parts
            .filter_map(|p| p.trim().strip_prefix("q=").or(p.trim().strip_prefix("Q=")))
            .find_map(|v| v.trim().parse::<f32>().ok())
            .unwrap_or(1.0);
        Some((token, q))
    })
}

fn accepts_encoding(header: &str, coding: &str) -> bool {
    let mut star = None;
    for (token, q) in qlist(header) {
        if token == coding {
            return q > 0.0;
        }
        if token == "*" {
            star = Some(q);
        }
    }
    star.is_some_and(|q| q > 0.0)
}

/// The q value and position of an exact media type in `Accept`.
fn accept_q(headers: &HeaderMap, ty: &str) -> Option<(f32, usize)> {
    let accept = headers.get(header::ACCEPT)?.to_str().ok()?;
    qlist(accept)
        .enumerate()
        .find(|(_, (t, _))| t == ty)
        .map(|(i, (_, q))| (q, i))
}

pub(crate) fn accepts_html(headers: &HeaderMap) -> bool {
    accept_q(headers, "text/html").is_some_and(|(q, _)| q > 0.0)
}

/// JSON is listed with q > 0 and beats `text/html` (by q, then by order).
pub(crate) fn prefers_json(headers: &HeaderMap) -> bool {
    let Some((jq, ji)) = accept_q(headers, "application/json") else {
        return false;
    };
    if jq <= 0.0 {
        return false;
    }
    match accept_q(headers, "text/html") {
        None => true,
        Some((hq, hi)) => jq > hq || (jq == hq && ji < hi),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn h(name: HeaderName, v: &str) -> HeaderMap {
        let mut m = HeaderMap::new();
        m.insert(name, HeaderValue::from_str(v).unwrap());
        m
    }

    #[test]
    fn json_preference() {
        assert!(prefers_json(&h(header::ACCEPT, "application/json")));
        assert!(prefers_json(&h(
            header::ACCEPT,
            "application/json, text/html"
        )));
        assert!(!prefers_json(&h(
            header::ACCEPT,
            "text/html, application/json"
        )));
        assert!(prefers_json(&h(
            header::ACCEPT,
            "text/html;q=0.5, application/json"
        )));
        assert!(!prefers_json(&h(header::ACCEPT, "*/*")));
        assert!(!prefers_json(&h(header::ACCEPT, "application/json;q=0")));
        assert!(!prefers_json(&HeaderMap::new()));
    }

    #[test]
    fn encodings() {
        assert!(accepts_encoding("gzip, br", "br"));
        assert!(accepts_encoding("*", "br"));
        assert!(!accepts_encoding("br;q=0, *", "br"));
        assert!(!accepts_encoding("gzip", "br"));
        assert!(!accepts_encoding("", "gzip"));
    }

    #[test]
    fn hash_flag_is_the_bare_key_only() {
        for q in ["hash", "download&hash", "hash&x=1", "x=1&hash", "%68ash"] {
            assert!(Flags::parse(Some(q)).hash, "{q}");
        }
        for q in ["hash=", "hash=1", "xhash", "hash2", "x=hash", ""] {
            assert!(!Flags::parse(Some(q)).hash, "{q}");
        }
        assert!(!Flags::parse(None).hash);
    }

    #[test]
    fn simple_flag_is_the_bare_key_only() {
        for q in ["simple", "x=1&simple", "%73imple"] {
            assert_eq!(Flags::parse(Some(q)).plain, Some(plain::Plain::Text), "{q}");
        }
        for q in ["simple=", "simple=1", "simple2", "x=simple", ""] {
            assert_eq!(Flags::parse(Some(q)).plain, None, "{q}");
        }
        assert_eq!(Flags::parse(None).plain, None);
    }

    #[test]
    fn raw_flag_is_the_bare_key_only_and_simple_wins() {
        for q in ["raw", "x=1&raw", "%72aw"] {
            assert_eq!(Flags::parse(Some(q)).plain, Some(plain::Plain::Html), "{q}");
        }
        for q in ["raw=", "raw=1", "raw2", "x=raw", ""] {
            assert_eq!(Flags::parse(Some(q)).plain, None, "{q}");
        }
        for q in ["raw&simple", "simple&raw"] {
            assert_eq!(Flags::parse(Some(q)).plain, Some(plain::Plain::Text), "{q}");
        }
    }

    #[test]
    fn default_ext() {
        assert_eq!(
            with_default_ext("/a/page", "html").as_deref(),
            Some("/a/page.html")
        );
        assert_eq!(with_default_ext("/a/page.txt", "html"), None);
        assert_eq!(with_default_ext("/a/", "html"), None);
        assert_eq!(with_default_ext("/a/page", ""), None);
    }

    #[test]
    fn disposition() {
        assert_eq!(
            content_disposition("attachment", "na\"me é.txt"),
            "attachment; filename=\"na_me _.txt\"; filename*=UTF-8''na%22me%20%C3%A9.txt"
        );
        assert!(content_disposition("inline", "a.txt").starts_with("inline; filename=\"a.txt\""));
    }

    fn state(
        root: &std::path::Path,
        cache: &std::path::Path,
        edit: impl FnOnce(&mut Config),
    ) -> AppState {
        let mut c = Config::for_root(root);
        c.cache_dir = cache.to_path_buf();
        edit(&mut c);
        AppState::new(c, "127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap()).unwrap()
    }

    async fn raw(s: &AppState, head: bool, headers: &HeaderMap, rel: &str) -> Response {
        let r = authz::resolve_quiet(s, &Caller::Anonymous, rel)
            .await
            .unwrap();
        serve_raw(s, head, headers, r, &Caller::Anonymous).await
    }

    async fn body(res: Response) -> Bytes {
        axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn raw_skips_live_reload() {
        let (root, cache) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let html = b"<html><body>hi</body></html>";
        std::fs::write(root.path().join("a.html"), html).unwrap();
        let s = state(root.path(), cache.path(), |c| c.live_reload = true);
        let res = raw(&s, false, &HeaderMap::new(), "/a.html").await;
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(
            res.headers()[header::CONTENT_LENGTH],
            html.len().to_string()
        );
        assert_eq!(res.headers()[header::ACCEPT_RANGES], "bytes");
        assert_eq!(body(res).await.as_ref(), html);
    }

    #[tokio::test]
    async fn raw_skips_precompressed_sibling() {
        let (root, cache) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(root.path().join("a.txt"), b"plain text").unwrap();
        std::fs::write(root.path().join("a.txt.gz"), b"not really gzip").unwrap();
        let s = state(root.path(), cache.path(), |c| c.gzip = true);
        let hdrs = h(header::ACCEPT_ENCODING, "gzip");
        let res = raw(&s, false, &hdrs, "/a.txt").await;
        assert_eq!(res.status(), StatusCode::OK);
        assert!(!res.headers().contains_key(header::CONTENT_ENCODING));
        assert_eq!(res.headers()[header::VARY], "service-worker");
        assert_eq!(body(res).await.as_ref(), b"plain text");
    }

    #[tokio::test]
    async fn raw_head_has_length_and_no_body() {
        let (root, cache) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(root.path().join("a.txt"), b"hello").unwrap();
        let s = state(root.path(), cache.path(), |_| {});
        let res = raw(&s, true, &HeaderMap::new(), "/a.txt").await;
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.headers()[header::CONTENT_LENGTH], "5");
        assert!(body(res).await.is_empty());
    }

    #[tokio::test]
    async fn raw_honors_range() {
        let (root, cache) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(root.path().join("a.txt"), b"hello").unwrap();
        let s = state(root.path(), cache.path(), |_| {});
        let res = raw(&s, false, &h(header::RANGE, "bytes=0-1"), "/a.txt").await;
        assert_eq!(res.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(res.headers()[header::CONTENT_RANGE], "bytes 0-1/5");
        assert_eq!(body(res).await.as_ref(), b"he");
    }

    /// `file` as a plain `GET` of its own path gets it: live reload and siblings apply.
    async fn served(s: &AppState, headers: &HeaderMap, file: Resolved) -> Response {
        let ctx = Ctx {
            head: false,
            path: file.rel.clone(),
            query: None,
            headers: headers.clone(),
            flags: Flags::default(),
            raw: false,
            caller: Caller::Anonymous,
        };
        serve_file(s, &ctx, file).await
    }

    async fn check(s: &AppState, rel: &str) -> Resolved {
        authz::resolve_quiet(s, &Caller::Anonymous, rel)
            .await
            .unwrap()
    }

    /// Just before `at` is opened, puts a link to `target` where `path` was.
    #[cfg(unix)]
    fn swap_before_open(at: &std::path::Path, path: PathBuf, target: PathBuf) {
        crate::opened::hook::before_open(at, move || {
            std::fs::rename(&path, path.with_extension("aside")).unwrap();
            std::os::unix::fs::symlink(target, path).unwrap();
        });
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn folder_swapped_after_the_check_is_not_found() {
        for head in [false, true] {
            let (root, cache) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
            let other = tempfile::tempdir().unwrap();
            std::fs::create_dir(root.path().join("a")).unwrap();
            std::fs::write(root.path().join("a/f.txt"), b"inside").unwrap();
            std::fs::write(other.path().join("f.txt"), b"elsewhere").unwrap();
            let s = state(root.path(), cache.path(), |_| {});
            let checked = check(&s, "/a/f.txt").await;
            let path = checked.fs_path.clone();
            let folder = path.parent().unwrap().to_path_buf();
            swap_before_open(&path, folder, other.path().canonicalize().unwrap());

            let res = serve_raw(&s, head, &HeaderMap::new(), checked, &Caller::Anonymous).await;

            assert_eq!(res.status(), StatusCode::NOT_FOUND, "head: {head}");
            let sent = body(res).await;
            assert!(!String::from_utf8_lossy(&sent).contains("elsewhere"));
            // The swap did happen: by name, the checked path now leads elsewhere.
            assert_eq!(std::fs::read(&path).unwrap(), b"elsewhere");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn whole_file_read_does_not_follow_a_swapped_folder() {
        let (root, cache) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let other = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("a")).unwrap();
        std::fs::write(root.path().join("a/404.html"), b"inside").unwrap();
        std::fs::write(other.path().join("404.html"), b"elsewhere").unwrap();
        let s = state(root.path(), cache.path(), |_| {});
        let checked = check(&s, "/a/404.html").await;
        let folder = checked.fs_path.parent().unwrap().to_path_buf();
        swap_before_open(
            &checked.fs_path,
            folder,
            other.path().canonicalize().unwrap(),
        );
        let err = read_whole_file(&checked).await.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn swapped_sibling_is_skipped() {
        let (root, cache) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let other = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("a.txt"), b"plain text").unwrap();
        std::fs::write(root.path().join("a.txt.gz"), b"packed").unwrap();
        std::fs::write(other.path().join("a.txt.gz"), b"elsewhere").unwrap();
        let s = state(root.path(), cache.path(), |c| c.gzip = true);
        let hdrs = h(header::ACCEPT_ENCODING, "gzip");
        let res = served(&s, &hdrs, check(&s, "/a.txt").await).await;
        assert_eq!(res.headers()[header::CONTENT_ENCODING], "gzip");
        assert_eq!(body(res).await.as_ref(), b"packed");

        let checked = check(&s, "/a.txt").await;
        let sibling = checked.fs_path.with_file_name("a.txt.gz");
        let target = other.path().canonicalize().unwrap().join("a.txt.gz");
        swap_before_open(&sibling, sibling.clone(), target);
        let res = served(&s, &hdrs, checked).await;

        assert_eq!(res.status(), StatusCode::OK);
        assert!(!res.headers().contains_key(header::CONTENT_ENCODING));
        assert_eq!(body(res).await.as_ref(), b"plain text");
        assert_eq!(std::fs::read(&sibling).unwrap(), b"elsewhere");
    }

    #[tokio::test]
    async fn headers_describe_the_file_that_was_opened() {
        let (root, cache) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(root.path().join("a.txt"), b"hello").unwrap();
        let s = state(root.path(), cache.path(), |_| {});
        let checked = check(&s, "/a.txt").await;
        std::fs::write(root.path().join("a.txt"), b"hello again").unwrap();
        let mtime = std::fs::metadata(&checked.fs_path)
            .unwrap()
            .modified()
            .unwrap();

        let res = serve_raw(&s, false, &HeaderMap::new(), checked, &Caller::Anonymous).await;

        assert_eq!(res.headers()[header::CONTENT_LENGTH], "11");
        assert_eq!(res.headers()[header::ETAG], etag(11, mtime));
        assert_eq!(
            res.headers()[header::LAST_MODIFIED],
            httpdate::fmt_http_date(mtime)
        );
        assert_eq!(body(res).await.as_ref(), b"hello again");
    }

    #[tokio::test]
    async fn oversized_page_streams_whole_with_live_reload() {
        let (root, cache) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let html = vec![b'a'; WHOLE_FILE_LIMIT as usize + 1];
        std::fs::write(root.path().join("a.html"), &html).unwrap();
        let s = state(root.path(), cache.path(), |c| c.live_reload = true);
        let res = served(&s, &HeaderMap::new(), check(&s, "/a.html").await).await;
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.headers()[header::ACCEPT_RANGES], "bytes");
        assert_eq!(
            res.headers()[header::CONTENT_LENGTH],
            html.len().to_string()
        );
        assert!(body(res).await.as_ref() == html.as_slice());
    }
}
