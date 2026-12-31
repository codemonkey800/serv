//! What happens when a path resolves to nothing: SPA file, proxy, 404.html, plain 404.
//!
//! Rules apply in order: `--spa`, then `-P` proxy, then a root `404.html`, then the
//! built-in 404 (JSON or a small HTML page). An oversized SPA file goes straight to the built-in 404.
//!
//! With several roots neither `--spa` nor `404.html` is used: the top level has no folder to
//! hold one, and one root's page must not answer for another root's miss.
//!
//! The caller's rights apply to each step: a `--spa` file or `404.html` they may not read counts
//! as missing (the next step runs), and a request they may not read is never proxied.

use std::io;
use std::net::SocketAddr;
use std::sync::OnceLock;
use std::time::Duration;

use axum::body::{Body, HttpBody};
use axum::extract::{ConnectInfo, Request};
use axum::http::header::{self, HeaderMap, HeaderName, HeaderValue};
use axum::http::{Method, StatusCode, Uri};
use axum::response::Response;
use bytes::Bytes;
use http_body_util::{BodyExt, StreamBody};
use hyper_rustls::HttpsConnector;
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use percent_encoding::percent_decode_str;
use rustls::crypto::aws_lc_rs;
use tokio::time::timeout;

use crate::access::{Caller, Op};
use crate::api::authz::{self, Asker};
use crate::files::{accepts_html, prefers_json, read_whole_file, refuse_service_worker};
use crate::names::NameFilter;
use crate::safe_path::{self, Resolved};
use crate::state::AppState;

type ProxyClient = Client<HttpsConnector<HttpConnector>, Body>;

/// Headers that describe one connection and are never forwarded (RFC 9110 7.6.1).
pub(crate) const HOP_BY_HOP: [&str; 8] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

pub async fn not_found(s: &AppState, req: Request) -> Response {
    if s.names.has_hidden_cache() {
        let roots = s.roots.clone();
        let names = s.names.clone();
        let path = req.uri().path().to_owned();
        if tokio::task::spawn_blocking(move || roots.cache_request(&names, &path))
            .await
            .unwrap_or(false)
        {
            return builtin_not_found(s, &req);
        }
    }
    let asker = Asker::of(&req);
    // Both are one site's own files.
    let one_root = !s.roots.has_top();
    if let Some(spa) = &s.config.spa
        && one_root
        && wants_spa(&req)
        && let Some(file) = resolve_root_file(s, &asker.caller, spa).await
        && let Ok(res) = serve_spa(s, req.headers(), &file).await
    {
        return res.unwrap_or_else(|| builtin_not_found(s, &req));
    }
    if let Some(upstream) = &s.config.proxy {
        if let Some(refused) = refuse_proxy(s, &asker, req.uri().path()) {
            return refused;
        }
        return proxy(s, upstream, req).await;
    }
    if one_root && let Some(res) = serve_404_html(s, &asker.caller, req.headers()).await {
        return res;
    }
    builtin_not_found(s, &req)
}

fn builtin_not_found(s: &AppState, req: &Request) -> Response {
    if prefers_json(req.headers()) {
        return crate::api::error(StatusCode::NOT_FOUND, "not_found", "not found");
    }
    let path = req.uri().path();
    let prefix = &s.config.path_prefix;
    // `path` comes from the request and may not start with `/` (`GET *`), so don't `join`.
    default_page(Some(&format!("{prefix}{path}")), Some(&prefix.join("/")))
}

/// The 404 for a request outside the `--path-prefix`: JSON when the client prefers it, else
/// the built-in page. It never consults `--spa`, `-P` or `404.html`, and it names neither the
/// path nor the prefix, so it reveals nothing about where serv is mounted.
pub fn outside_prefix(headers: &HeaderMap) -> Response {
    if prefers_json(headers) {
        return crate::api::error(StatusCode::NOT_FOUND, "not_found", "not found");
    }
    default_page(None, None)
}

/// A GET/HEAD that accepts HTML and whose last segment has no extension.
fn wants_spa(req: &Request) -> bool {
    let method = req.method();
    if method != Method::GET && method != Method::HEAD {
        return false;
    }
    if !accepts_html(req.headers()) {
        return false;
    }
    let last = req.uri().path().rsplit('/').next().unwrap_or("");
    !percent_decode_str(last).decode_utf8_lossy().contains('.')
}

/// The refusal for a request the caller may not read, so it never reaches the upstream. `None`
/// when the request may be proxied. A bad path (`..`) is proxied as before. A path with a hidden
/// name (`--no-dotfiles`, `--hide`) is checked with the names as asked, so hiding a name never
/// skips the read check.
fn refuse_proxy(s: &AppState, asker: &Asker, url_path: &str) -> Option<Response> {
    let asked = match safe_path::asked(url_path, &s.names) {
        Ok(asked) => asked,
        Err(safe_path::PathError::NotFound) => {
            safe_path::asked(url_path, &NameFilter::default()).ok()?
        }
        Err(_) => return None,
    };
    if s.access.can(&asker.caller, &asked, Op::Read) {
        return None;
    }
    let mut shown = String::new();
    for part in asked.components() {
        shown.push('/');
        shown.push_str(&part.as_os_str().to_string_lossy());
    }
    if shown.is_empty() {
        shown.push('/');
    }
    Some(authz::refuse(
        s,
        asker,
        format!("read is not allowed at {shown}"),
    ))
}

async fn serve_spa(
    s: &AppState,
    headers: &HeaderMap,
    file: &Resolved,
) -> io::Result<Option<Response>> {
    if let Some(refused) = refuse_service_worker(headers) {
        return Ok(Some(refused));
    }
    let Some(bytes) = read_whole_file(file).await? else {
        return Ok(None);
    };
    let bytes = crate::livereload::maybe_inject(s, bytes.clone()).unwrap_or(bytes);
    let ct = crate::files::mime::content_type(file.rel.rsplit('/').next().unwrap_or(""), None);
    let sandbox = authz::sandbox_file(s, file, &ct);
    Ok(Some(html_response(StatusCode::OK, &ct, bytes, sandbox)))
}

async fn serve_404_html(s: &AppState, caller: &Caller, headers: &HeaderMap) -> Option<Response> {
    let file = resolve_root_file(s, caller, "404.html").await?;
    if let Some(refused) = refuse_service_worker(headers) {
        return Some(refused);
    }
    let bytes = read_whole_file(&file).await.ok()??;
    let bytes = crate::livereload::maybe_inject(s, bytes.clone()).unwrap_or(bytes);
    let ct = "text/html; charset=utf-8";
    let sandbox = authz::sandbox_file(s, &file, ct);
    Some(html_response(StatusCode::NOT_FOUND, ct, bytes, sandbox))
}

/// Resolves a root-relative file name through `safe_path` and the read check; folders don't
/// count, and a file `caller` may not read counts as missing.
async fn resolve_root_file(s: &AppState, caller: &Caller, rel: &str) -> Option<Resolved> {
    let path = format!("/{}", rel.trim_start_matches('/'));
    let r = authz::resolve_quiet(s, caller, &path).await?;
    (!r.is_dir()).then_some(r)
}

fn html_response(status: StatusCode, content_type: &str, body: Bytes, sandbox: bool) -> Response {
    let mut res = Response::new(Body::from(body));
    *res.status_mut() = status;
    let h = res.headers_mut();
    if let Ok(v) = HeaderValue::from_str(content_type) {
        h.insert(header::CONTENT_TYPE, v);
    }
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if sandbox {
        authz::add_sandbox(h);
    }
    res
}

/// The built-in 404 page, in light and dark: the path when given, and a link to `home` when
/// given.
fn default_page(path: Option<&str>, home: Option<&str>) -> Response {
    let detail = match path {
        Some(path) => format!(
            "Nothing at <code>{}</code>",
            escape_html(&percent_decode_str(path).decode_utf8_lossy())
        ),
        None => "Not found".to_string(),
    };
    let link = match home {
        Some(home) => {
            let home = escape_html(home);
            format!("\n<p><a href=\"{home}\">Go to {home}</a></p>")
        }
        None => String::new(),
    };
    let html = format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="color-scheme" content="light dark">
<title>404 Not Found</title>
<style>
:root {{ --bg: #fafafa; --fg: #1c1c1e; --muted: #6b6b70; --accent: #0a66d8; --code: #ececef; }}
@media (prefers-color-scheme: dark) {{
  :root {{ --bg: #141416; --fg: #ececef; --muted: #9a9aa0; --accent: #5aa2ff; --code: #26262a; }}
}}
html, body {{ height: 100%; margin: 0; }}
body {{ display: grid; place-items: center; background: var(--bg); color: var(--fg);
  font: 16px/1.5 system-ui, -apple-system, "Segoe UI", sans-serif; }}
main {{ max-width: 36rem; padding: 2rem; text-align: center; }}
h1 {{ font-size: 3rem; margin: 0 0 .25rem; letter-spacing: -.02em; }}
p {{ color: var(--muted); margin: .5rem 0; }}
code {{ background: var(--code); color: var(--fg); padding: .1rem .4rem; border-radius: 4px;
  word-break: break-all; }}
a {{ color: var(--accent); text-decoration: none; }}
a:hover {{ text-decoration: underline; }}
</style>
</head>
<body>
<main>
<h1>404</h1>
<p>{detail}</p>{link}
</main>
</body>
</html>
"#
    );
    html_response(
        StatusCode::NOT_FOUND,
        "text/html; charset=utf-8",
        Bytes::from(html),
        false,
    )
}

pub(crate) fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

fn client() -> Option<&'static ProxyClient> {
    static CLIENT: OnceLock<Option<ProxyClient>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            let mut http = HttpConnector::new();
            http.enforce_http(false);
            http.set_connect_timeout(Some(Duration::from_secs(10)));
            let https = match hyper_rustls::HttpsConnectorBuilder::new()
                .with_provider_and_native_roots(aws_lc_rs::default_provider())
            {
                Ok(b) => b.https_or_http().enable_http1().wrap_connector(http),
                Err(e) => {
                    tracing::warn!("proxy: cannot load native TLS roots: {e}");
                    return None;
                }
            };
            Some(Client::builder(TokioExecutor::new()).build(https))
        })
        .as_ref()
}

fn bad_gateway(message: &str) -> Response {
    crate::api::error(StatusCode::BAD_GATEWAY, "bad_gateway", message)
}

/// Maximum wait for the upstream to send response headers.
const PROXY_HEADER_TIMEOUT: Duration = Duration::from_secs(60);

/// Maximum wait for the next upstream body frame while the downstream is reading.
const PROXY_BODY_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

/// Forwards the request to `upstream` + path and query, streaming both bodies.
async fn proxy(s: &AppState, upstream: &str, req: Request) -> Response {
    let Some(client) = client() else {
        return bad_gateway("proxy is unavailable");
    };
    let (parts, body) = req.into_parts();
    let pq = parts
        .uri
        .path_and_query()
        .map(|p| p.as_str())
        .unwrap_or("/");
    let Ok(uri) = format!("{}{pq}", upstream.trim_end_matches('/')).parse::<Uri>() else {
        return bad_gateway("invalid proxy target");
    };

    let mut headers = parts.headers;
    let original_host = headers.remove(header::HOST);
    strip_hop_by_hop(&mut headers);
    let client_ip = parts
        .extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(a)| a.ip().to_string());
    if let Some(ip) = client_ip {
        let xff = match headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
            Some(prev) if !prev.trim().is_empty() => format!("{prev}, {ip}"),
            _ => ip,
        };
        if let Ok(v) = HeaderValue::from_str(&xff) {
            headers.insert(HeaderName::from_static("x-forwarded-for"), v);
        }
    }
    let host = original_host
        .or_else(|| parts.uri.authority().and_then(|a| a.as_str().parse().ok()))
        .unwrap_or_else(|| {
            s.local_addr
                .and_then(|a| HeaderValue::from_str(&a.to_string()).ok())
                .unwrap_or(HeaderValue::from_static("localhost"))
        });
    headers.insert(HeaderName::from_static("x-forwarded-host"), host);
    headers.insert(
        HeaderName::from_static("x-forwarded-proto"),
        HeaderValue::from_static(s.config.scheme()),
    );
    // A client-sent value is never trusted; the upstream only hears serv's own prefix. The
    // path above is already inside the prefix, so tell the upstream where serv is mounted.
    headers.remove("x-forwarded-prefix");
    if !s.config.path_prefix.is_empty()
        && let Ok(v) = HeaderValue::from_str(s.config.path_prefix.as_str())
    {
        headers.insert(HeaderName::from_static("x-forwarded-prefix"), v);
    }

    let mut out = axum::http::Request::new(body);
    *out.method_mut() = parts.method;
    *out.uri_mut() = uri;
    *out.headers_mut() = headers;

    proxy_response(
        client,
        upstream,
        out,
        PROXY_HEADER_TIMEOUT,
        PROXY_BODY_IDLE_TIMEOUT,
    )
    .await
}

async fn proxy_response(
    client: &ProxyClient,
    upstream: &str,
    out: Request,
    header_timeout: Duration,
    body_idle_timeout: Duration,
) -> Response {
    match timeout(header_timeout, client.request(out)).await {
        Ok(Ok(res)) => {
            let (mut parts, incoming) = res.into_parts();
            strip_hop_by_hop(&mut parts.headers);
            let body = if incoming.is_end_stream() {
                Body::empty()
            } else {
                // Time each frame separately. The stream polls upstream only when the
                // downstream is ready, so downstream backpressure doesn't count as idle time.
                let frames =
                    futures_util::stream::try_unfold(incoming, move |mut incoming| async move {
                        let next = timeout(body_idle_timeout, incoming.frame())
                            .await
                            .map_err(|_| {
                                io::Error::new(io::ErrorKind::TimedOut, "upstream body stalled")
                            })?
                            .transpose()?;
                        Ok::<_, axum::BoxError>(next.map(|frame| (frame, incoming)))
                    });
                Body::new(StreamBody::new(frames))
            };
            Response::from_parts(parts, body)
        }
        Ok(Err(e)) => {
            tracing::debug!(%upstream, error = %e, "proxy request failed");
            bad_gateway("upstream unreachable")
        }
        Err(_) => crate::api::error(
            StatusCode::GATEWAY_TIMEOUT,
            "gateway_timeout",
            "upstream response headers timed out",
        ),
    }
}

/// Removes the fixed hop-by-hop headers and any named in `Connection`.
fn strip_hop_by_hop(headers: &mut HeaderMap) {
    let named: Vec<String> = headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(|t| t.trim().to_ascii_lowercase())
        .filter(|t| !t.is_empty())
        .collect();
    for name in HOP_BY_HOP
        .iter()
        .copied()
        .chain(named.iter().map(String::as_str))
    {
        headers.remove(name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use tokio::io::AsyncWriteExt;
    use tokio::net::TcpListener;

    async fn stalled_upstream(reply: &'static [u8]) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            socket.write_all(reply).await.unwrap();
            std::future::pending::<()>().await;
        });
        (url, task)
    }

    async fn request_upstream(url: &str) -> Response {
        let req = Request::builder().uri(url).body(Body::empty()).unwrap();
        proxy_response(
            client().unwrap(),
            url,
            req,
            Duration::from_millis(250),
            Duration::from_millis(50),
        )
        .await
    }

    #[tokio::test]
    async fn proxy_times_out_waiting_for_response_headers() {
        let (url, upstream) = stalled_upstream(b"").await;
        let res = timeout(Duration::from_secs(2), request_upstream(&url)).await;
        upstream.abort();
        let res = res.expect("proxy did not time out before the test deadline");
        assert_eq!(res.status(), StatusCode::GATEWAY_TIMEOUT);
        let bytes = axum::body::to_bytes(res.into_body(), 1024).await.unwrap();
        let error: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(error["error"], "gateway_timeout");
    }

    #[tokio::test]
    async fn proxy_times_out_waiting_for_more_body_data() {
        let (url, upstream) =
            stalled_upstream(b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\n\r\npart").await;
        let res = timeout(Duration::from_secs(2), request_upstream(&url))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let mut body = res.into_body();
        let frame = timeout(Duration::from_secs(2), body.frame())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(frame.into_data().unwrap(), "part");
        let frame = timeout(Duration::from_secs(2), body.frame()).await;
        upstream.abort();
        let err = frame
            .expect("body did not time out before the test deadline")
            .unwrap()
            .unwrap_err();
        assert_eq!(
            std::error::Error::source(&err)
                .unwrap()
                .downcast_ref::<std::io::Error>()
                .unwrap()
                .kind(),
            std::io::ErrorKind::TimedOut
        );
        assert!(body.frame().await.is_none());
    }

    #[test]
    fn strips_hop_by_hop_and_connection_named() {
        let mut h = HeaderMap::new();
        h.insert(
            header::CONNECTION,
            HeaderValue::from_static("close, x-custom"),
        );
        h.insert("x-custom", HeaderValue::from_static("1"));
        h.insert(header::TE, HeaderValue::from_static("trailers"));
        h.insert("keep-alive", HeaderValue::from_static("timeout=5"));
        h.insert(header::ACCEPT, HeaderValue::from_static("*/*"));
        strip_hop_by_hop(&mut h);
        assert_eq!(h.len(), 1);
        assert!(h.contains_key(header::ACCEPT));
    }

    #[test]
    fn escapes_html() {
        assert_eq!(
            escape_html("<a href=\"x\">&'"),
            "&lt;a href=&quot;x&quot;&gt;&amp;&#39;"
        );
    }
}
