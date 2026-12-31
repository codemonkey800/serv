//! The embedded web UI: the SPA shell and its assets.
//!
//! `build.rs` builds `web/` into `web/dist`, which is embedded here. Vite writes hashed files
//! under `immutable/`, so those are cached forever. Everything else, such as `index.html` and
//! files copied from `web/public/`, is served `no-cache`.

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, ETAG, IF_NONE_MATCH, REFERRER_POLICY,
    X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use rust_embed::RustEmbed;

use crate::prefix::PathPrefix;
use crate::state::AppState;

#[derive(RustEmbed)]
#[folder = "web/dist"]
struct Dist;

/// The Content-Security-Policy sent with the shell, for one response's script `nonce`.
///
/// Scripts run only with the nonce: `render_shell` writes it into every `<script>` of the page,
/// and `'strict-dynamic'` passes that trust on to what those scripts load (lazy chunks, pdf.js,
/// Mermaid, the highlighter), so a file served from this origin can't be run as a script by
/// markup that doesn't carry the nonce. Host sources such as `'self'` are ignored next to
/// `'strict-dynamic'`, so `script-src` lists none. Nothing inline runs: anything that must run
/// before first paint is an external file in `web/public/`. `base-uri 'none'` stops an injected
/// `<base>` from moving the page's relative URLs, and `form-action 'self'` keeps forms on this
/// origin. `frame-ancestors` stops another site from framing the UI to click its write buttons.
/// The `<noscript>` link `render_shell` adds is plain navigation, which none of these directives
/// restrict, so it needs no change.
pub fn csp(nonce: &str) -> String {
    format!(
        "default-src 'self'; \
        img-src * data: blob:; \
        media-src 'self' blob:; \
        style-src 'self' 'unsafe-inline'; \
        script-src 'nonce-{nonce}' 'strict-dynamic' 'wasm-unsafe-eval'; \
        worker-src 'self' blob:; \
        font-src 'self' blob: data:; \
        frame-src 'self'; \
        frame-ancestors 'self'; \
        base-uri 'none'; \
        form-action 'self'"
    )
}

/// The `Referrer-Policy` sent with the shell. A `--random-route` secret is part of the page's
/// URL, so it must not reach other sites through the `Referer` header of links and images.
const REFERRER: &str = "same-origin";

/// Random bytes in a script nonce: 128 bits, as the CSP spec recommends at least.
const NONCE_BYTES: usize = 16;

/// A fresh script nonce, base64 encoded. Every shell response gets its own, so the shell is
/// never sent with an ETag: a 304 would hand back a cached page whose nonce no longer matches
/// the new header.
fn new_nonce() -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(rand::random::<[u8; NONCE_BYTES]>())
}

const IMMUTABLE: &str = "public, max-age=31536000, immutable";
const NO_CACHE: &str = "no-cache";

/// The SPA `index.html`, rewritten for the configured path prefix.
pub fn shell(s: &AppState) -> Response {
    let Some(file) = Dist::get("index.html") else {
        return crate::api::error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "the UI shell is missing from this build",
        );
    };
    let nonce = new_nonce();
    let mut html = render_shell(
        &String::from_utf8_lossy(&file.data),
        &s.config.path_prefix,
        &nonce,
    );
    if s.roots.file().is_some() {
        mark_single_file(&mut html);
    }
    if !s.config.sort.is_default() {
        set_default_sort(&mut html, &s.config.sort.to_string());
    }
    if let Some(title) = &s.config.title {
        set_title(&mut html, title);
    }
    let mut headers = HeaderMap::new();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    headers.insert(CACHE_CONTROL, HeaderValue::from_static(NO_CACHE));
    if let Ok(v) = HeaderValue::from_str(&csp(&nonce)) {
        headers.insert(CONTENT_SECURITY_POLICY, v);
    }
    headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(REFERRER_POLICY, HeaderValue::from_static(REFERRER));
    (headers, Body::from(html)).into_response()
}

/// The `name` of the meta tag that tells the UI where serv is mounted.
const PREFIX_META: &str = "serv-path-prefix";

/// Turns the built `index.html` into the page for `prefix`.
///
/// The build uses a relative Vite base, so the shell references `./immutable/...`,
/// `./favicon.svg` and the like. The shell is served at any path, so those can't stay relative:
/// every `src="./…"` and `href="./…"` value becomes `{prefix}/__serv/assets/…`. The page also
/// gets `<meta name="serv-path-prefix" content="{prefix}">` before its first script (empty
/// content with no prefix), which is how the UI learns the prefix at runtime. The prefix only
/// holds unreserved characters, so it is safe to write into an attribute.
///
/// Right after the `<body …>` tag goes a `<noscript>` block that links to the plain version of
/// the page, for text browsers and other clients without JavaScript. A page with no `<body>` tag
/// gets none. The href is the relative reference `?raw`: a query-only reference keeps the current
/// path, so it carries the prefix by construction and needs no request path here. It lands on
/// the plain listing when the shell is a folder and on the raw file when it is a `?view` page.
///
/// Every `<script` tag gets ` nonce="{nonce}"` right after its name, which the shell's CSP
/// requires before a script runs. `nonce` is base64, so it is safe to write into an attribute.
pub fn render_shell(html: &str, prefix: &PathPrefix, nonce: &str) -> String {
    let base = prefix.join("/__serv/assets/");
    let mut out = String::with_capacity(html.len() + 128);
    let mut rest = html;
    while let Some(i) = next_relative_url(rest) {
        let (before, after) = rest.split_at(i);
        out.push_str(before);
        out.push_str(&base);
        rest = &after[2..];
    }
    out.push_str(rest);

    let meta = format!("<meta name=\"{PREFIX_META}\" content=\"{prefix}\" />");
    let head_end = out.find("</head>").unwrap_or(out.len());
    let at = out[..head_end].find("<script").unwrap_or(head_end);
    out.insert_str(at, &format!("{meta}\n    "));

    if let Some(at) = body_tag_end(&out) {
        out.insert_str(at, NOSCRIPT);
    }
    add_script_nonce(&out, nonce)
}

/// `html` with ` nonce="{nonce}"` after the name of every `<script` tag. A `<script` followed by
/// anything but whitespace or `>` is some other name, such as `<scripts>`, and is left alone.
fn add_script_nonce(html: &str, nonce: &str) -> String {
    let attr = format!(" nonce=\"{nonce}\"");
    let mut out = String::with_capacity(html.len() + 2 * attr.len());
    let mut rest = html;
    while let Some(i) = rest.find("<script") {
        let end = i + "<script".len();
        out.push_str(&rest[..end]);
        rest = &rest[end..];
        if rest.starts_with(|c: char| c == '>' || c.is_ascii_whitespace()) {
            out.push_str(&attr);
        }
    }
    out.push_str(rest);
    out
}

/// The `name` of the meta tag that tells the UI it is serving one file.
const SINGLE_FILE_META: &str = "serv-single-file";

/// The `name` of the meta tag that carries the default sort, such as `date desc`.
const SORT_META: &str = "serv-sort";

/// Adds `<meta name="serv-single-file" content="1" />` right after the path-prefix tag that
/// `render_shell` wrote, so the UI knows synchronously that it is a viewer for one file. The
/// value is a constant, so nothing needs escaping. A page without the prefix tag is left alone.
fn mark_single_file(html: &mut String) {
    insert_meta_after_prefix(html, SINGLE_FILE_META, "1");
}

/// Adds `<meta name="serv-sort" content="{sort}" />` right after the path-prefix tag, so the UI
/// knows the default sort before first paint. `sort` is a `Sort`'s `Display` text (a key and an
/// order from fixed word lists), so nothing needs escaping. A page without the prefix tag is
/// left alone.
fn set_default_sort(html: &mut String, sort: &str) {
    insert_meta_after_prefix(html, SORT_META, sort);
}

/// Inserts `<meta name="{name}" content="{content}" />` on its own line right after the
/// path-prefix tag. `content` must not need escaping. A page without the prefix tag is left
/// alone.
fn insert_meta_after_prefix(html: &mut String, name: &str, content: &str) {
    let anchor = format!("<meta name=\"{PREFIX_META}\"");
    let Some(start) = html.find(&anchor) else {
        return;
    };
    let Some(end) = html[start..].find("/>") else {
        return;
    };
    let at = start + end + "/>".len();
    html.insert_str(
        at,
        &format!("\n    <meta name=\"{name}\" content=\"{content}\" />"),
    );
}

/// Writes `title`, HTML-escaped, between the first `<title>` and the `</title>` after it. A page
/// with no such pair is left alone. It must run after `render_shell`, so the title is never seen
/// by the `./` URL rewrite or the meta-tag search.
fn set_title(html: &mut String, title: &str) {
    let Some(open) = html.find("<title>") else {
        return;
    };
    let start = open + "<title>".len();
    let Some(len) = html[start..].find("</title>") else {
        return;
    };
    html.replace_range(start..start + len, &crate::fallback::escape_html(title));
}

/// What a client without JavaScript sees in place of the UI.
const NOSCRIPT: &str = "<noscript><p>This page needs JavaScript. <a href=\"?raw\">Open the plain version</a>.</p></noscript>";

/// The byte offset just past the `>` that closes the `<body …>` tag, if there is one.
fn body_tag_end(html: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(found) = html[from..].find("<body") {
        let start = from + found;
        let after = start + "<body".len();
        let boundary = html[after..]
            .chars()
            .next()
            .is_some_and(|c| c == '>' || c.is_ascii_whitespace());
        if boundary {
            return html[after..].find('>').map(|i| after + i + 1);
        }
        from = after;
    }
    None
}

/// The byte offset of the next `./` that starts an `src="…"` or `href="…"` value.
fn next_relative_url(s: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(found) = s[from..].find("=\"./") {
        let eq = from + found;
        let name = s[..eq].trim_end_matches(|c: char| c.is_ascii_alphanumeric() || c == '-');
        let attr = &s[name.len()..eq];
        let boundary = name.ends_with(|c: char| c.is_ascii_whitespace());
        if boundary && (attr == "src" || attr == "href") {
            return Some(eq + 2);
        }
        from = eq + 1;
    }
    None
}

/// `GET /__serv/assets/*file`.
///
/// Lookups go to the embedded table, never the filesystem, so the request path needs no
/// `safe_path` resolution: a name that isn't in the table is a 404.
pub async fn asset(
    State(_s): State<AppState>,
    Path(file): Path<String>,
    headers: HeaderMap,
) -> Response {
    let name = file.trim_start_matches('/');
    let Some(entry) = Dist::get(name) else {
        return crate::api::error(StatusCode::NOT_FOUND, "not_found", "unknown asset");
    };

    let etag = etag_for(&entry.metadata.sha256_hash());
    let cache = if is_hashed(name) { IMMUTABLE } else { NO_CACHE };
    let mut out = HeaderMap::new();
    out.insert(CACHE_CONTROL, HeaderValue::from_static(cache));
    out.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    if let Ok(v) = HeaderValue::from_str(&etag) {
        out.insert(ETAG, v);
    }

    if matches_etag(&headers, &etag) {
        return (StatusCode::NOT_MODIFIED, out).into_response();
    }

    if let Ok(v) = HeaderValue::from_str(&content_type(name)) {
        out.insert(CONTENT_TYPE, v);
    }
    (out, Body::from(entry.data.into_owned())).into_response()
}

/// Whether `name` is a content-hashed Vite output, which never changes under the same name.
pub fn is_hashed(name: &str) -> bool {
    name.starts_with("immutable/")
}

fn content_type(name: &str) -> String {
    let mime = mime_guess::from_path(name).first_or_octet_stream();
    let textual = mime.type_() == mime_guess::mime::TEXT
        || matches!(
            mime.essence_str(),
            "application/javascript" | "application/json" | "image/svg+xml"
        );
    if textual && mime.get_param(mime_guess::mime::CHARSET).is_none() {
        format!("{}; charset=utf-8", mime.essence_str())
    } else {
        mime.to_string()
    }
}

fn etag_for(hash: &[u8; 32]) -> String {
    let hex: String = hash[..16].iter().map(|b| format!("{b:02x}")).collect();
    format!("\"{hex}\"")
}

fn matches_etag(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get_all(IF_NONE_MATCH)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(|t| t.trim().trim_start_matches("W/"))
        .any(|t| t == "*" || t == etag)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BUILT: &str = r#"<!doctype html>
<html lang="en">
  <head>
    <title>serv</title>
    <link rel="icon" href="./favicon.svg" type="image/svg+xml" />
    <script src="./theme-boot.js"></script>
    <script type="module" crossorigin src="./immutable/index-abc.js"></script>
    <link rel="stylesheet" crossorigin href="./immutable/index-abc.css">
  </head>
  <body></body>
</html>
"#;

    const NONCE: &str = "bm9uY2U+bm9uY2U/bm9uY2U=";

    fn prefix(s: &str) -> PathPrefix {
        PathPrefix::parse(s).unwrap()
    }

    #[test]
    fn default_sort_tag_lands_after_the_prefix_tag_and_before_the_first_script() {
        let mut out = render_shell(BUILT, &prefix("/files"), NONCE);
        set_default_sort(&mut out, "date desc");
        let prefix_tag = out.find("<meta name=\"serv-path-prefix\"").unwrap();
        let sort_tag = out
            .find("<meta name=\"serv-sort\" content=\"date desc\" />")
            .expect(&out);
        assert!(prefix_tag < sort_tag, "{out}");
        assert!(sort_tag < out.find("<script").unwrap(), "{out}");
        assert_eq!(out.matches("serv-sort").count(), 1);
    }

    #[test]
    fn default_sort_tag_skips_a_page_without_the_prefix_tag() {
        let mut out = BUILT.to_string();
        set_default_sort(&mut out, "size asc");
        assert_eq!(out, BUILT);
    }

    #[test]
    fn default_sort_tag_coexists_with_the_single_file_tag() {
        let mut out = render_shell(BUILT, &PathPrefix::default(), NONCE);
        mark_single_file(&mut out);
        set_default_sort(&mut out, "kind desc");
        for tag in [
            "<meta name=\"serv-path-prefix\" content=\"\" />",
            "<meta name=\"serv-single-file\" content=\"1\" />",
            "<meta name=\"serv-sort\" content=\"kind desc\" />",
        ] {
            assert_eq!(out.matches(tag).count(), 1, "{tag} in {out}");
        }
        assert!(out.find("serv-sort").unwrap() < out.find("<script").unwrap());
    }

    #[test]
    fn set_title_replaces_the_title_text() {
        let mut out = BUILT.to_string();
        set_title(&mut out, "Family photos");
        assert!(out.contains("<title>Family photos</title>"));
        assert!(!out.contains("<title>serv</title>"));
        assert_eq!(
            out,
            BUILT.replace("<title>serv</title>", "<title>Family photos</title>")
        );
    }

    #[test]
    fn set_title_escapes_html() {
        let mut out = BUILT.to_string();
        set_title(&mut out, "</title><script>alert(1)</script>&\"'");
        assert!(out.contains(
            "<title>&lt;/title&gt;&lt;script&gt;alert(1)&lt;/script&gt;&amp;&quot;&#39;</title>"
        ));
        assert_eq!(out.matches("<title>").count(), 1);
        assert_eq!(out.matches("</title>").count(), 1);
    }

    #[test]
    fn set_title_leaves_a_page_without_a_title_alone() {
        for page in ["<head></head>", "<head><title>no end</head>"] {
            let mut out = page.to_string();
            set_title(&mut out, "Family photos");
            assert_eq!(out, page);
        }
    }

    #[test]
    fn prefixes_every_relative_url() {
        let out = render_shell(BUILT, &prefix("/files"), NONCE);
        for url in [
            "href=\"/files/__serv/assets/favicon.svg\"",
            "src=\"/files/__serv/assets/theme-boot.js\"",
            "src=\"/files/__serv/assets/immutable/index-abc.js\"",
            "href=\"/files/__serv/assets/immutable/index-abc.css\"",
        ] {
            assert!(out.contains(url), "{url} missing from {out}");
        }
        assert!(!out.contains("=\"./"), "{out}");
    }

    #[test]
    fn no_prefix_keeps_the_asset_root() {
        let out = render_shell(BUILT, &PathPrefix::default(), NONCE);
        assert!(
            out.contains("src=\"/__serv/assets/theme-boot.js\""),
            "{out}"
        );
        assert!(out.contains("href=\"/__serv/assets/favicon.svg\""), "{out}");
        assert!(!out.contains("=\"./"), "{out}");
    }

    #[test]
    fn meta_comes_before_the_first_script() {
        let out = render_shell(BUILT, &prefix("/a/b"), NONCE);
        let meta = out
            .find("<meta name=\"serv-path-prefix\" content=\"/a/b\" />")
            .unwrap();
        assert!(meta < out.find("<script").unwrap(), "{out}");
        assert!(meta > out.find("<head>").unwrap(), "{out}");
        assert_eq!(out.matches("serv-path-prefix").count(), 1);
    }

    #[test]
    fn meta_is_always_present_and_empty_without_a_prefix() {
        let out = render_shell(BUILT, &PathPrefix::default(), NONCE);
        assert!(
            out.contains("<meta name=\"serv-path-prefix\" content=\"\" />"),
            "{out}"
        );
    }

    #[test]
    fn placeholder_page_gets_only_the_meta_and_the_noscript_block() {
        let page = "<!doctype html><html><head><title>serv</title></head><body></body></html>";
        let out = render_shell(page, &prefix("/files"), NONCE);
        let meta = "<meta name=\"serv-path-prefix\" content=\"/files\" />";
        let at = out.find(meta).expect(&out);
        assert!(at < out.find("</head>").unwrap(), "{out}");
        assert_eq!(
            out.replacen(meta, "", 1)
                .replacen(NOSCRIPT, "", 1)
                .split_whitespace()
                .collect::<String>(),
            page.split_whitespace().collect::<String>()
        );
    }

    #[test]
    fn noscript_link_comes_right_after_the_body_tag_once() {
        let out = render_shell(BUILT, &prefix("/files"), NONCE);
        assert_eq!(out.matches("<noscript>").count(), 1, "{out}");
        assert!(out.contains(&format!("<body>{NOSCRIPT}</body>")), "{out}");
        assert!(NOSCRIPT.contains("href=\"?raw\""));

        let page = r#"<html><head></head><body class="a" id="b"><p>hi</p></body></html>"#;
        let out = render_shell(page, &PathPrefix::default(), NONCE);
        assert_eq!(out.matches("<noscript>").count(), 1, "{out}");
        assert!(
            out.contains(&format!("<body class=\"a\" id=\"b\">{NOSCRIPT}<p>hi")),
            "{out}"
        );
    }

    #[test]
    fn a_page_without_a_body_tag_gets_no_noscript_block() {
        for page in ["<head></head>", "<bodyguard>x</bodyguard>", "<body"] {
            let out = render_shell(page, &PathPrefix::default(), NONCE);
            assert!(!out.contains("<noscript>"), "{page}: {out}");
        }
    }

    #[test]
    fn leaves_other_attributes_and_absolute_urls_alone() {
        let page = r#"<head><a data-src="./x" href="/abs" href="https://e.com/./y" src="a./b"></a></head>"#;
        let out = render_shell(page, &prefix("/files"), NONCE);
        assert!(out.contains(r#"data-src="./x""#), "{out}");
        assert!(out.contains(r#"href="/abs""#), "{out}");
        assert!(out.contains(r#"href="https://e.com/./y""#), "{out}");
        assert!(out.contains(r#"src="a./b""#), "{out}");
    }

    #[test]
    fn every_script_tag_gets_the_nonce() {
        let out = render_shell(BUILT, &prefix("/files"), NONCE);
        let attr = format!("<script nonce=\"{NONCE}\" ");
        assert_eq!(out.matches("<script").count(), 2, "{out}");
        assert_eq!(out.matches(&attr).count(), 2, "{out}");
        assert!(
            out.contains(&format!(
                "<script nonce=\"{NONCE}\" src=\"/files/__serv/assets/theme-boot.js\"></script>"
            )),
            "{out}"
        );
    }

    #[test]
    fn nonce_skips_other_names_and_covers_bare_tags() {
        let out = add_script_nonce("<scripts><script>x</script><script\ttype=m></script>", "n");
        assert_eq!(
            out,
            "<scripts><script nonce=\"n\">x</script><script nonce=\"n\"\ttype=m></script>"
        );
    }

    #[test]
    fn csp_carries_the_nonce_and_limits_base_and_forms() {
        let policy = csp(NONCE);
        let directives: Vec<&str> = policy.split(';').map(str::trim).collect();
        for d in [
            format!("script-src 'nonce-{NONCE}' 'strict-dynamic' 'wasm-unsafe-eval'"),
            "base-uri 'none'".to_string(),
            "form-action 'self'".to_string(),
            "frame-ancestors 'self'".to_string(),
        ] {
            assert!(
                directives.contains(&d.as_str()),
                "{d} missing from {policy}"
            );
        }
        assert!(HeaderValue::from_str(&policy).is_ok());
    }

    #[test]
    fn nonces_are_fresh_base64() {
        let (a, b) = (new_nonce(), new_nonce());
        assert_ne!(a, b);
        assert_eq!(a.len(), NONCE_BYTES.div_ceil(3) * 4);
        assert!(
            a.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=')),
            "{a}"
        );
    }
}
