//! The embedded UI shell and `/__serv/assets/*`.

mod common;

use axum::body::to_bytes;
use axum::http::StatusCode;
use axum::http::header::{CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, REFERRER_POLICY};
use serv::config::Config;
use serv::prefix::PathPrefix;
use serv::state::AppState;

/// Calls `ui::shell` directly: routing `?view`/`?browse` to it belongs to the file responder.
async fn shell_html() -> (axum::http::HeaderMap, String) {
    shell_html_with(PathPrefix::default()).await
}

async fn shell_html_with(prefix: PathPrefix) -> (axum::http::HeaderMap, String) {
    let root = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let mut config = Config::for_root(root.path());
    config.cache_dir = cache.path().to_path_buf();
    config.path_prefix = prefix;
    let state = AppState::new(
        config,
        "127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap(),
    )
    .unwrap();
    let res = serv::ui::shell(&state);
    assert_eq!(res.status(), StatusCode::OK);
    let headers = res.headers().clone();
    let body = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    (headers, String::from_utf8(body.to_vec()).unwrap())
}

/// The first hashed `/__serv/assets/immutable/...` URL in the shell's `src` or `href` attributes.
/// Unhashed files such as `theme-boot.js` are skipped.
fn first_asset(html: &str) -> Option<String> {
    for attr in ["src=\"", "href=\""] {
        for part in html.split(attr).skip(1) {
            let url = part.split('"').next().unwrap_or("");
            if url.starts_with("/__serv/assets/immutable/") {
                return Some(url.to_string());
            }
        }
    }
    None
}

#[tokio::test]
async fn shell_has_html_no_cache_and_strict_csp() {
    let (headers, body) = shell_html().await;
    assert_eq!(headers[CONTENT_TYPE], "text/html; charset=utf-8");
    assert_eq!(headers[CACHE_CONTROL], "no-cache");
    let csp = headers[CONTENT_SECURITY_POLICY].to_str().unwrap();
    for directive in [
        "default-src 'self'",
        "img-src * data: blob:",
        "media-src 'self' blob:",
        "style-src 'self' 'unsafe-inline'",
        "worker-src 'self' blob:",
        "font-src 'self' blob: data:",
        "frame-src 'self'",
    ] {
        assert!(
            csp.split(';').any(|d| d.trim() == directive),
            "CSP {csp:?} lacks {directive:?}"
        );
    }
    let script_src = csp
        .split(';')
        .map(str::trim)
        .find(|d| d.starts_with("script-src"))
        .unwrap();
    for token in script_src.split_whitespace() {
        assert!(
            token != "'unsafe-inline'" && token != "'unsafe-eval'",
            "script-src allows {token}"
        );
    }
    for token in ["'strict-dynamic'", "'wasm-unsafe-eval'"] {
        assert!(
            script_src.split_whitespace().any(|t| t == token),
            "script-src lacks {token}: {script_src}"
        );
    }
    assert!(body.contains("<html"), "shell body: {body}");
}

#[tokio::test]
async fn shell_has_no_inline_scripts() {
    let (_, body) = shell_html().await;
    for tag in body.split("<script").skip(1) {
        let open = tag.split('>').next().unwrap_or("");
        assert!(
            open.contains("src="),
            "inline <script> in shell: <script{tag}"
        );
    }
}

#[tokio::test]
async fn hashed_asset_is_immutable_with_mime_and_etag() {
    let (_, html) = shell_html().await;
    let Some(url) = first_asset(&html) else {
        eprintln!(
            "note: skipping, the shell references no assets (built with SERV_SKIP_WEB_BUILD)"
        );
        return;
    };
    let s = common::spawn(|_| {}).await;
    let res = s.get(&url).await;
    assert_eq!(res.status(), 200, "GET {url}");
    let h = res.headers().clone();
    let ct = h[CONTENT_TYPE.as_str()].to_str().unwrap();
    if url.ends_with(".js") {
        assert!(ct.contains("javascript"), "{url} has Content-Type {ct}");
    } else if url.ends_with(".css") {
        assert!(ct.starts_with("text/css"), "{url} has Content-Type {ct}");
    }
    assert_eq!(
        h[CACHE_CONTROL.as_str()],
        "public, max-age=31536000, immutable"
    );
    let etag = h["etag"].to_str().unwrap().to_string();
    assert!(etag.starts_with('"') && etag.ends_with('"'), "etag {etag}");

    let again = s
        .client
        .get(s.at(&url))
        .header("If-None-Match", &etag)
        .send()
        .await
        .unwrap();
    assert_eq!(again.status(), 304);
}

#[tokio::test]
async fn unhashed_asset_is_no_cache() {
    let s = common::spawn(|_| {}).await;
    let res = s.get("/__serv/assets/index.html").await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()[CACHE_CONTROL.as_str()], "no-cache");
    assert!(
        res.headers()[CONTENT_TYPE.as_str()]
            .to_str()
            .unwrap()
            .starts_with("text/html")
    );
    assert!(res.headers().contains_key("etag"));
}

#[tokio::test]
async fn unknown_asset_is_json_404() {
    let s = common::spawn(|_| {}).await;
    for path in [
        "/__serv/assets/immutable/nope-0000.js",
        "/__serv/assets/missing.css",
        "/__serv/assets/../Cargo.toml",
    ] {
        let res = s.get(path).await;
        assert_eq!(res.status(), 404, "GET {path}");
        if path.contains("..") {
            continue; // the client may normalize this path away from /__serv/assets/
        }
        let body: serde_json::Value = res.json().await.unwrap();
        assert_eq!(body["error"], "not_found", "GET {path}");
    }
}

#[test]
fn only_vite_output_is_hashed() {
    assert!(serv::ui::is_hashed("immutable/index-B89JeIby.js"));
    assert!(!serv::ui::is_hashed("index.html"));
    assert!(!serv::ui::is_hashed("theme-boot.js"));
}

/// Every `src="…"` and `href="…"` value in `html`, except the one `?raw` link of the
/// `<noscript>` block, which is not an asset URL.
fn attr_urls(html: &str) -> Vec<String> {
    ["src=\"", "href=\""]
        .iter()
        .flat_map(|attr| html.split(attr).skip(1))
        .map(|part| part.split('"').next().unwrap_or("").to_string())
        .filter(|url| url != "?raw")
        .collect()
}

#[tokio::test]
async fn shell_urls_start_at_the_asset_root_without_a_prefix() {
    let (_, html) = shell_html().await;
    assert!(
        html.contains("<meta name=\"serv-path-prefix\" content=\"\""),
        "{html}"
    );
    for url in attr_urls(&html) {
        assert!(url.starts_with("/__serv/assets/"), "{url} in {html}");
    }
}

#[tokio::test]
async fn shell_urls_carry_the_prefix() {
    let prefix = PathPrefix::parse("/files").unwrap();
    let (_, html) = shell_html_with(prefix.clone()).await;
    assert!(
        html.contains("<meta name=\"serv-path-prefix\" content=\"/files\""),
        "{html}"
    );
    let shell_urls = attr_urls(&html);
    for url in &shell_urls {
        assert!(url.starts_with("/files/__serv/assets/"), "{url} in {html}");
    }

    let s = common::spawn(move |c| c.path_prefix = prefix).await;
    let res = s.get("/files/?browse").await;
    assert_eq!(res.status(), 200);
    let served = res.text().await.unwrap();
    assert!(
        served.contains("<meta name=\"serv-path-prefix\" content=\"/files\""),
        "{served}"
    );
    assert_eq!(attr_urls(&served), shell_urls);

    if shell_urls.is_empty() {
        eprintln!("note: skipping the asset fetches, the shell references no assets");
    }
    for url in &shell_urls {
        let res = s.get(url).await;
        assert_eq!(res.status(), 200, "GET {url}");
    }
    assert_eq!(s.get("/files/__serv/assets/index.html").await.status(), 200);
    assert_eq!(s.get("/__serv/assets/index.html").await.status(), 404);
}

#[tokio::test]
async fn shell_has_one_noscript_link_to_the_plain_listing() {
    for prefix in [PathPrefix::default(), PathPrefix::parse("/files").unwrap()] {
        let (_, html) = shell_html_with(prefix.clone()).await;
        assert_eq!(html.matches("<noscript>").count(), 1, "{html}");
        assert_eq!(html.matches("</noscript>").count(), 1, "{html}");
        assert_eq!(html.matches("href=\"?raw\"").count(), 1, "{html}");
        let open = html.find("<noscript>").unwrap();
        let close = html.find("</noscript>").unwrap();
        assert!(html[open..close].contains("href=\"?raw\""), "{html}");
        assert!(open > html.find("<body").unwrap(), "{html}");
        assert!(close < html.find("</body>").unwrap(), "{html}");
    }
}

/// The directive named `name` in `csp`, trimmed, if there is one.
fn directive<'a>(csp: &'a str, name: &str) -> Option<&'a str> {
    csp.split(';')
        .map(str::trim)
        .find(|d| d.split_whitespace().next() == Some(name))
}

#[tokio::test]
async fn shell_csp_restricts_base_and_form_targets() {
    let (headers, _) = shell_html().await;
    let csp = headers[CONTENT_SECURITY_POLICY].to_str().unwrap();
    assert_eq!(directive(csp, "base-uri"), Some("base-uri 'none'"), "{csp}");
    assert_eq!(
        directive(csp, "form-action"),
        Some("form-action 'self'"),
        "{csp}"
    );
}

#[tokio::test]
async fn shell_sends_a_same_origin_referrer_policy() {
    let (headers, _) = shell_html().await;
    assert_eq!(headers[REFERRER_POLICY], "same-origin");

    let s = common::spawn(|_| {}).await;
    let res = s.get("/?browse").await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()[REFERRER_POLICY.as_str()], "same-origin");
}

/// The nonce in the shell CSP's `script-src`.
fn script_nonce(headers: &axum::http::HeaderMap) -> String {
    let csp = headers[CONTENT_SECURITY_POLICY].to_str().unwrap();
    let script = directive(csp, "script-src").expect(csp);
    let token = script
        .split_whitespace()
        .find_map(|t| t.strip_prefix("'nonce-")?.strip_suffix('\''))
        .unwrap_or_else(|| panic!("no nonce in {script}"));
    token.to_string()
}

#[tokio::test]
async fn every_shell_script_carries_the_header_nonce() {
    let (headers, body) = shell_html().await;
    let nonce = script_nonce(&headers);
    assert!(nonce.len() >= 22, "short nonce {nonce}");
    let tags: Vec<&str> = body.split("<script").skip(1).collect();
    assert!(!tags.is_empty(), "{body}");
    for tag in tags {
        let open = tag.split('>').next().unwrap_or("");
        assert!(
            open.contains(&format!(" nonce=\"{nonce}\"")),
            "<script{open}> lacks nonce {nonce}"
        );
    }
}

#[tokio::test]
async fn two_shell_responses_get_different_nonces() {
    let (a, _) = shell_html().await;
    let (b, _) = shell_html().await;
    assert_ne!(script_nonce(&a), script_nonce(&b));
}

#[tokio::test]
async fn a_conditional_shell_request_gets_the_page_for_its_nonce() {
    let s = common::spawn(|_| {}).await;
    let first = s.get("/?browse").await;
    assert_eq!(first.status(), 200);
    assert!(
        !first.headers().contains_key("etag"),
        "{:?}",
        first.headers()
    );
    let res = s
        .client
        .get(s.at("/?browse"))
        .header("If-None-Match", "*")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let nonce = script_nonce(res.headers());
    let body = res.text().await.unwrap();
    assert!(body.contains(&format!("nonce=\"{nonce}\"")), "{body}");
}
