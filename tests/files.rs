mod common;

use reqwest::header::HeaderMap;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use common::TestServer;

fn hv<'a>(h: &'a HeaderMap, name: &str) -> &'a str {
    h.get(name)
        .unwrap_or_else(|| panic!("missing header {name}"))
        .to_str()
        .unwrap()
}

async fn get_with(srv: &TestServer, path: &str, headers: &[(&str, &str)]) -> reqwest::Response {
    let mut req = srv.client.get(srv.at(path));
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    req.send().await.unwrap()
}

/// Sends a request line byte-for-byte, bypassing URL normalization. Returns (status, body).
async fn raw_get(srv: &TestServer, path: &str) -> (u16, Vec<u8>) {
    let addr = srv.url.trim_start_matches("http://");
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let req = format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut out = Vec::new();
    stream.read_to_end(&mut out).await.unwrap();
    let text = String::from_utf8_lossy(&out);
    let status = text
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let body = match out.windows(4).position(|w| w == b"\r\n\r\n") {
        Some(i) => out[i + 4..].to_vec(),
        None => Vec::new(),
    };
    (status, body)
}

/// Like [`raw_get`], returning the status and the raw response head.
async fn raw_head(srv: &TestServer, path: &str) -> (u16, String) {
    let addr = srv.url.trim_start_matches("http://");
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let req = format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut out = Vec::new();
    stream.read_to_end(&mut out).await.unwrap();
    let text = String::from_utf8_lossy(&out).to_string();
    let status = text
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let head = text.split("\r\n\r\n").next().unwrap_or("").to_string() + "\r\n";
    (status, head)
}

const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";

// ---------- basic headers ----------

#[tokio::test]
async fn serves_file_with_standard_headers() {
    let srv = common::spawn(|_| {}).await;
    srv.write("a.txt", DIGITS);
    let res = srv.get("/a.txt").await;
    assert_eq!(res.status(), 200);
    let h = res.headers().clone();
    assert_eq!(hv(&h, "content-type"), "text/plain; charset=utf-8");
    assert_eq!(hv(&h, "content-length"), DIGITS.len().to_string());
    assert_eq!(hv(&h, "accept-ranges"), "bytes");
    assert_eq!(hv(&h, "x-content-type-options"), "nosniff");
    assert_eq!(hv(&h, "cache-control"), "no-cache");
    assert!(h.contains_key("last-modified"));
    let etag = hv(&h, "etag");
    let meta = std::fs::metadata(srv.path("a.txt")).unwrap();
    let nanos = meta
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    assert_eq!(etag, format!("\"{:x}-{nanos:x}\"", DIGITS.len()));
    assert_eq!(res.bytes().await.unwrap().as_ref(), DIGITS);
}

async fn assert_service_worker_refused(srv: &TestServer, path: &str, accept: &str) {
    let res = get_with(
        srv,
        path,
        &[("service-worker", "script"), ("accept", accept)],
    )
    .await;
    assert_eq!(res.status(), 403, "{path}");
    assert_eq!(hv(res.headers(), "content-type"), "application/json");
    let body: serde_json::Value = res.json().await.unwrap();
    assert_eq!(body["error"], "forbidden");
    assert!(body["message"].as_str().is_some_and(|msg| !msg.is_empty()));
}

#[tokio::test]
async fn service_worker_script_fetch_is_refused_for_raw_files() {
    let srv = common::spawn(|c| c.webdav = true).await;
    srv.write("script.js", b"export {};");
    for path in ["/script.js", "/dav/script.js"] {
        let res = srv.get(path).await;
        assert_eq!(res.status(), 200, "{path}");
        assert_eq!(hv(res.headers(), "vary"), "service-worker");
        assert_eq!(res.text().await.unwrap(), "export {};");
        assert_service_worker_refused(&srv, path, "*/*").await;
    }
}

#[tokio::test]
async fn service_worker_script_fetch_is_refused_for_spa_fallback() {
    let srv = common::spawn(|c| c.spa = Some("app.html".into())).await;
    srv.write("app.html", b"<p>App</p>");
    let res = get_with(&srv, "/missing", &[("accept", "text/html")]).await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.text().await.unwrap(), "<p>App</p>");
    assert_service_worker_refused(&srv, "/missing", "text/html").await;
}

#[tokio::test]
async fn service_worker_script_fetch_is_refused_for_custom_404() {
    let srv = common::spawn(|_| {}).await;
    srv.write("404.html", b"<p>Missing</p>");
    let res = srv.get("/missing.js").await;
    assert_eq!(res.status(), 404);
    assert_eq!(res.text().await.unwrap(), "<p>Missing</p>");
    assert_service_worker_refused(&srv, "/missing.js", "*/*").await;
}

#[tokio::test]
async fn mime_types_and_charset() {
    let srv = common::spawn(|_| {}).await;
    for (name, want) in [
        ("x.json", "application/json; charset=utf-8"),
        ("x.html", "text/html; charset=utf-8"),
        ("x.css", "text/css; charset=utf-8"),
        ("x.png", "image/png"),
        ("x.unknownext", "application/octet-stream"),
    ] {
        srv.write(name, b"x");
        let res = srv.get(&format!("/{name}")).await;
        assert_eq!(hv(res.headers(), "content-type"), want, "{name}");
    }
    srv.write("x.js", b"x");
    let res = srv.get("/x.js").await;
    let ct = hv(res.headers(), "content-type");
    assert!(
        ct.contains("javascript") && ct.ends_with("; charset=utf-8"),
        "{ct}"
    );
}

#[tokio::test]
async fn mimetypes_file_overrides() {
    let types = tempfile::tempdir().unwrap();
    let file = types.path().join("extra.types");
    std::fs::write(
        &file,
        "# custom\napplication/x-thing thing\ntext/x-note note\n",
    )
    .unwrap();
    let srv = common::spawn(|c| c.mimetypes = Some(file.clone())).await;
    srv.write("a.thing", b"x");
    srv.write("a.note", b"x");
    let res = srv.get("/a.thing").await;
    assert_eq!(hv(res.headers(), "content-type"), "application/x-thing");
    let res = srv.get("/a.note").await;
    assert_eq!(
        hv(res.headers(), "content-type"),
        "text/x-note; charset=utf-8"
    );
}

#[tokio::test]
async fn head_has_headers_and_no_body() {
    let srv = common::spawn(|_| {}).await;
    srv.write("a.txt", DIGITS);
    let res = srv.client.head(srv.at("/a.txt")).send().await.unwrap();
    assert_eq!(res.status(), 200);
    let h = res.headers().clone();
    assert_eq!(hv(&h, "content-length"), DIGITS.len().to_string());
    assert_eq!(hv(&h, "content-type"), "text/plain; charset=utf-8");
    assert!(h.contains_key("etag"));
    assert!(res.bytes().await.unwrap().is_empty());
}

#[tokio::test]
async fn other_methods_get_405() {
    let srv = common::spawn(|_| {}).await;
    srv.write("a.txt", DIGITS);
    for method in [
        reqwest::Method::POST,
        reqwest::Method::PUT,
        reqwest::Method::DELETE,
    ] {
        let res = srv
            .client
            .request(method.clone(), srv.at("/a.txt"))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 405, "{method}");
        let body: serde_json::Value = res.json().await.unwrap();
        assert_eq!(body["error"], "bad_request");
    }
}

#[tokio::test]
async fn cache_control_flag() {
    for (cache, want) in [
        (None, "no-cache"),
        (Some(60), "max-age=60"),
        (Some(-1), "no-store"),
    ] {
        let srv = common::spawn(|c| c.cache = cache).await;
        srv.write("a.txt", b"x");
        let res = srv.get("/a.txt").await;
        assert_eq!(hv(res.headers(), "cache-control"), want);
    }
}

// ---------- conditional requests ----------

#[tokio::test]
async fn not_modified_by_etag_and_date() {
    let srv = common::spawn(|_| {}).await;
    srv.write("a.txt", DIGITS);
    let first = srv.get("/a.txt").await;
    let etag = hv(first.headers(), "etag").to_string();
    let lm = hv(first.headers(), "last-modified").to_string();

    let res = get_with(&srv, "/a.txt", &[("if-none-match", &etag)]).await;
    assert_eq!(res.status(), 304);
    assert_eq!(hv(res.headers(), "etag"), etag);
    assert!(res.bytes().await.unwrap().is_empty());

    let list = format!("\"nope\", {etag}");
    let res = get_with(&srv, "/a.txt", &[("if-none-match", &list)]).await;
    assert_eq!(res.status(), 304);

    let res = get_with(&srv, "/a.txt", &[("if-modified-since", &lm)]).await;
    assert_eq!(res.status(), 304);

    let old = httpdate::fmt_http_date(std::time::UNIX_EPOCH);
    let res = get_with(&srv, "/a.txt", &[("if-modified-since", &old)]).await;
    assert_eq!(res.status(), 200);

    // If-None-Match takes precedence: a mismatch serves 200 even with a matching date.
    let res = get_with(
        &srv,
        "/a.txt",
        &[("if-none-match", "\"other\""), ("if-modified-since", &lm)],
    )
    .await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.bytes().await.unwrap().as_ref(), DIGITS);
}

// ---------- ranges ----------

async fn range(srv: &TestServer, spec: &str) -> reqwest::Response {
    get_with(srv, "/r.bin", &[("range", spec)]).await
}

#[tokio::test]
async fn range_forms() {
    let srv = common::spawn(|_| {}).await;
    srv.write("r.bin", DIGITS);
    let len = DIGITS.len();
    for (spec, a, b) in [
        ("bytes=0-4", 0, 4),
        ("bytes=10-", 10, len - 1),
        ("bytes=-5", len - 5, len - 1),
        ("bytes=30-1000", 30, len - 1),
        ("bytes=-1000", 0, len - 1),
    ] {
        let res = range(&srv, spec).await;
        assert_eq!(res.status(), 206, "{spec}");
        let h = res.headers().clone();
        assert_eq!(
            hv(&h, "content-range"),
            format!("bytes {a}-{b}/{len}"),
            "{spec}"
        );
        assert_eq!(hv(&h, "content-length"), (b - a + 1).to_string(), "{spec}");
        assert_eq!(
            res.bytes().await.unwrap().as_ref(),
            &DIGITS[a..=b],
            "{spec}"
        );
    }
}

#[tokio::test]
async fn range_unsatisfiable_gives_416() {
    let srv = common::spawn(|_| {}).await;
    srv.write("r.bin", DIGITS);
    for spec in ["bytes=36-", "bytes=1000-2000", "bytes=-0"] {
        let res = range(&srv, spec).await;
        assert_eq!(res.status(), 416, "{spec}");
        assert_eq!(hv(res.headers(), "content-range"), "bytes */36", "{spec}");
    }
}

#[tokio::test]
async fn multi_range_and_bad_syntax_get_full_200() {
    let srv = common::spawn(|_| {}).await;
    srv.write("r.bin", DIGITS);
    for spec in ["bytes=0-1,5-6", "bytes=5-1", "lines=0-1", "bytes=abc"] {
        let res = range(&srv, spec).await;
        assert_eq!(res.status(), 200, "{spec}");
        assert!(!res.headers().contains_key("content-range"), "{spec}");
        assert_eq!(res.bytes().await.unwrap().as_ref(), DIGITS, "{spec}");
    }
}

#[tokio::test]
async fn if_range_match_and_mismatch() {
    let srv = common::spawn(|_| {}).await;
    srv.write("r.bin", DIGITS);
    let first = srv.get("/r.bin").await;
    let etag = hv(first.headers(), "etag").to_string();
    let lm = hv(first.headers(), "last-modified").to_string();

    let res = get_with(
        &srv,
        "/r.bin",
        &[("range", "bytes=0-1"), ("if-range", &etag)],
    )
    .await;
    assert_eq!(res.status(), 206);
    assert_eq!(res.bytes().await.unwrap().as_ref(), b"01");

    let res = get_with(&srv, "/r.bin", &[("range", "bytes=0-1"), ("if-range", &lm)]).await;
    assert_eq!(res.status(), 206);

    let res = get_with(
        &srv,
        "/r.bin",
        &[("range", "bytes=0-1"), ("if-range", "\"stale-etag\"")],
    )
    .await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.bytes().await.unwrap().as_ref(), DIGITS);

    let old = httpdate::fmt_http_date(std::time::UNIX_EPOCH);
    let res = get_with(
        &srv,
        "/r.bin",
        &[("range", "bytes=0-1"), ("if-range", &old)],
    )
    .await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.bytes().await.unwrap().as_ref(), DIGITS);
}

#[tokio::test]
async fn range_from_tail_of_20mb_file() {
    let srv = common::spawn(|_| {}).await;
    let len: usize = 20 * 1024 * 1024;
    let data: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
    srv.write("big.bin", &data);

    let res = get_with(&srv, "/big.bin", &[("range", "bytes=-1000")]).await;
    assert_eq!(res.status(), 206);
    assert_eq!(
        hv(res.headers(), "content-range"),
        format!("bytes {}-{}/{len}", len - 1000, len - 1)
    );
    assert_eq!(res.bytes().await.unwrap().as_ref(), &data[len - 1000..]);

    let start = len - 70_000;
    let spec = format!("bytes={start}-{}", len - 2);
    let res = get_with(&srv, "/big.bin", &[("range", &spec)]).await;
    assert_eq!(res.status(), 206);
    assert_eq!(res.bytes().await.unwrap().as_ref(), &data[start..len - 1]);

    let res = srv.get("/big.bin").await;
    assert_eq!(hv(res.headers(), "content-length"), len.to_string());
    assert_eq!(res.bytes().await.unwrap().len(), len);
}

// ---------- precompressed siblings ----------

async fn precompressed() -> TestServer {
    let srv = common::spawn(|c| {
        c.brotli = true;
        c.gzip = true;
    })
    .await;
    srv.write("app.js", b"ORIGINAL");
    srv.write("app.js.br", b"BROTLI-BYTES");
    srv.write("app.js.gz", b"GZIP-BYTES!");
    srv
}

#[tokio::test]
async fn precompressed_prefers_br() {
    let srv = precompressed().await;
    let orig_etag = hv(srv.get("/app.js").await.headers(), "etag").to_string();
    let res = get_with(&srv, "/app.js", &[("accept-encoding", "gzip, deflate, br")]).await;
    assert_eq!(res.status(), 200);
    let h = res.headers().clone();
    assert_eq!(hv(&h, "content-encoding"), "br");
    assert!(hv(&h, "vary").eq_ignore_ascii_case("accept-encoding, service-worker"));
    assert!(hv(&h, "content-type").contains("javascript"));
    assert_eq!(hv(&h, "content-length"), "12");
    assert_ne!(hv(&h, "etag"), orig_etag);
    assert_eq!(res.bytes().await.unwrap().as_ref(), b"BROTLI-BYTES");
}

#[tokio::test]
async fn precompressed_gz_when_only_gzip_allowed() {
    let srv = precompressed().await;
    let res = get_with(&srv, "/app.js", &[("accept-encoding", "gzip, br;q=0")]).await;
    let h = res.headers().clone();
    assert_eq!(hv(&h, "content-encoding"), "gzip");
    assert!(hv(&h, "content-type").contains("javascript"));
    assert_eq!(res.bytes().await.unwrap().as_ref(), b"GZIP-BYTES!");
}

#[tokio::test]
async fn precompressed_neither() {
    let srv = precompressed().await;
    for ae in [None, Some("identity"), Some("deflate")] {
        let res = match ae {
            Some(v) => get_with(&srv, "/app.js", &[("accept-encoding", v)]).await,
            None => srv.get("/app.js").await,
        };
        assert!(!res.headers().contains_key("content-encoding"), "{ae:?}");
        assert_eq!(res.bytes().await.unwrap().as_ref(), b"ORIGINAL", "{ae:?}");
    }
    // Flags off: siblings are never used.
    let plain = common::spawn(|_| {}).await;
    plain.write("app.js", b"ORIGINAL");
    plain.write("app.js.br", b"BROTLI-BYTES");
    let res = get_with(&plain, "/app.js", &[("accept-encoding", "br")]).await;
    assert!(!res.headers().contains_key("content-encoding"));
    assert_eq!(res.bytes().await.unwrap().as_ref(), b"ORIGINAL");
}

#[tokio::test]
async fn range_disables_precompressed() {
    let srv = precompressed().await;
    let res = get_with(
        &srv,
        "/app.js",
        &[("accept-encoding", "br, gzip"), ("range", "bytes=0-3")],
    )
    .await;
    assert_eq!(res.status(), 206);
    assert!(!res.headers().contains_key("content-encoding"));
    assert_eq!(res.bytes().await.unwrap().as_ref(), b"ORIG");
}

#[tokio::test]
async fn precompressed_etag_gives_304() {
    let srv = precompressed().await;
    let res = get_with(&srv, "/app.js", &[("accept-encoding", "br")]).await;
    let etag = hv(res.headers(), "etag").to_string();
    let res = get_with(
        &srv,
        "/app.js",
        &[("accept-encoding", "br"), ("if-none-match", &etag)],
    )
    .await;
    assert_eq!(res.status(), 304);
}

// ---------- ?download, ?view ----------

#[tokio::test]
async fn download_sets_attachment() {
    let srv = common::spawn(|_| {}).await;
    srv.write("résumé file.pdf", b"%PDF");
    let res = srv.get("/r%C3%A9sum%C3%A9%20file.pdf?download").await;
    assert_eq!(res.status(), 200);
    assert_eq!(
        hv(res.headers(), "content-disposition"),
        "attachment; filename=\"r_sum_ file.pdf\"; filename*=UTF-8''r%C3%A9sum%C3%A9%20file.pdf"
    );
    let res = srv.get("/r%C3%A9sum%C3%A9%20file.pdf").await;
    assert!(!res.headers().contains_key("content-disposition"));
}

#[tokio::test]
async fn view_with_html_accept_returns_ui_not_bytes() {
    let srv = common::spawn(|_| {}).await;
    srv.write("note.txt", b"RAW-NOTE-BYTES");
    let res = get_with(&srv, "/note.txt?view", &[("accept", "text/html,*/*;q=0.8")]).await;
    assert_ne!(
        res.headers()
            .get("content-type")
            .map(|v| v.to_str().unwrap()),
        Some("text/plain; charset=utf-8")
    );
    let body = res.bytes().await.unwrap();
    assert!(!body.windows(14).any(|w| w == b"RAW-NOTE-BYTES"));
}

#[tokio::test]
async fn view_without_html_accept_returns_raw_bytes() {
    let srv = common::spawn(|_| {}).await;
    srv.write("note.txt", b"RAW-NOTE-BYTES");
    for accept in [None, Some("*/*"), Some("application/json")] {
        let res = match accept {
            Some(a) => get_with(&srv, "/note.txt?view", &[("accept", a)]).await,
            None => srv.get("/note.txt?view").await,
        };
        assert_eq!(res.status(), 200, "{accept:?}");
        assert_eq!(res.bytes().await.unwrap().as_ref(), b"RAW-NOTE-BYTES");
    }
}

// ---------- live reload ----------

#[tokio::test]
async fn live_reload_html_has_no_range_support() {
    let srv = common::spawn(|c| c.live_reload = true).await;
    let html = b"<html><body>hi</body></html>";
    srv.write("index.html", html);
    let res = get_with(&srv, "/index.html", &[("range", "bytes=0-3")]).await;
    assert_eq!(res.status(), 200);
    assert_eq!(hv(res.headers(), "accept-ranges"), "none");
    let cl: usize = hv(res.headers(), "content-length").parse().unwrap();
    let body = res.bytes().await.unwrap();
    assert_eq!(cl, body.len());
    assert!(body.len() >= html.len());
    // Non-HTML files keep range support.
    srv.write("a.txt", DIGITS);
    let res = get_with(&srv, "/a.txt", &[("range", "bytes=0-3")]).await;
    assert_eq!(res.status(), 206);
}

#[tokio::test]
async fn oversized_html_is_served_without_live_reload_injection() {
    let srv = common::spawn(|c| c.live_reload = true).await;
    let html = format!("<html><body>{}</body></html>", "x".repeat(4 * 1024 * 1024));
    srv.write("index.html", html.as_bytes());

    let res = srv.get("/index.html").await;
    assert_eq!(res.status(), 200);
    assert!(
        res.text().await.unwrap() == html,
        "HTML should be unchanged"
    );

    let res = get_with(&srv, "/index.html", &[("range", "bytes=0-5")]).await;
    assert_eq!(res.status(), 206);
    assert_eq!(res.text().await.unwrap(), "<html>");
}

// ---------- not found, -e ----------

#[tokio::test]
async fn default_extension_fallback() {
    let srv = common::spawn(|_| {}).await;
    srv.write("about.html", b"ABOUT");
    srv.write("docs/guide.html", b"GUIDE");
    let res = srv.get("/about").await;
    assert_eq!(res.status(), 200);
    assert_eq!(
        hv(res.headers(), "content-type"),
        "text/html; charset=utf-8"
    );
    assert_eq!(res.bytes().await.unwrap().as_ref(), b"ABOUT");
    assert_eq!(
        srv.get("/docs/guide").await.bytes().await.unwrap().as_ref(),
        b"GUIDE"
    );
    // A name with an extension is never rewritten.
    assert_eq!(srv.get("/about.txt").await.status(), 404);
    assert_eq!(srv.get("/missing").await.status(), 404);

    let srv = common::spawn(|c| c.ext = "htm".into()).await;
    srv.write("about.htm", b"HTM");
    assert_eq!(
        srv.get("/about").await.bytes().await.unwrap().as_ref(),
        b"HTM"
    );
}

#[tokio::test]
async fn missing_file_is_json_404() {
    let srv = common::spawn(|_| {}).await;
    let res = srv
        .client
        .get(srv.at("/nope.txt"))
        .header("accept", "application/json")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 404);
    let body: serde_json::Value = res.json().await.unwrap();
    assert_eq!(body["error"], "not_found");
}

// ---------- folders ----------

#[tokio::test]
async fn folder_without_slash_redirects_keeping_query() {
    let srv = common::spawn(|_| {}).await;
    srv.mkdir("sub dir");
    let res = srv.get("/sub%20dir?x=1&browse").await;
    assert_eq!(res.status(), 301);
    assert_eq!(hv(res.headers(), "location"), "/sub%20dir/?x=1&browse");
    let res = srv.get("/sub%20dir").await;
    assert_eq!(hv(res.headers(), "location"), "/sub%20dir/");
}

#[tokio::test]
async fn folder_redirect_carries_the_path_prefix() {
    let srv =
        common::spawn(|c| c.path_prefix = serv::prefix::PathPrefix::parse("/files").unwrap()).await;
    srv.mkdir("dir");
    let res = srv.get("/files/dir?x=1").await;
    assert_eq!(res.status(), 301);
    assert_eq!(hv(res.headers(), "location"), "/files/dir/?x=1");
    let res = srv.get("/files/dir").await;
    assert_eq!(hv(res.headers(), "location"), "/files/dir/");
}

#[tokio::test]
async fn redirect_never_leaves_the_origin() {
    let srv = common::spawn(|_| {}).await;
    srv.mkdir("evil.com");
    let (status, head) = raw_head(&srv, "//evil.com").await;
    assert_eq!(status, 301);
    assert!(
        head.to_ascii_lowercase()
            .contains("\r\nlocation: /evil.com/\r\n"),
        "{head}"
    );
    let res = srv.get("/evil.com").await;
    assert_eq!(hv(res.headers(), "location"), "/evil.com/");
}

#[tokio::test]
async fn index_html_with_index_on() {
    let srv = common::spawn(|c| c.index = true).await;
    srv.write("site/index.html", b"INDEX-PAGE");
    let res = srv.get("/site/").await;
    assert_eq!(res.status(), 200);
    assert_eq!(
        hv(res.headers(), "content-type"),
        "text/html; charset=utf-8"
    );
    assert_eq!(res.bytes().await.unwrap().as_ref(), b"INDEX-PAGE");
    srv.write("index.html", b"ROOT-INDEX");
    assert_eq!(
        srv.get("/").await.bytes().await.unwrap().as_ref(),
        b"ROOT-INDEX"
    );
}

#[tokio::test]
async fn browse_forces_ui_over_index() {
    let srv = common::spawn(|c| c.index = true).await;
    srv.write("site/index.html", b"INDEX-PAGE");
    let res = srv.get("/site/?browse").await;
    assert_ne!(res.status(), 404);
    let body = res.bytes().await.unwrap();
    assert!(!body.windows(10).any(|w| w == b"INDEX-PAGE"));
}

#[tokio::test]
async fn index_off_serves_ui() {
    let srv = common::spawn(|c| c.index = false).await;
    srv.write("site/index.html", b"INDEX-PAGE");
    let res = srv.get("/site/").await;
    assert_ne!(res.status(), 404);
    let body = res.bytes().await.unwrap();
    assert!(!body.windows(10).any(|w| w == b"INDEX-PAGE"));
}

#[tokio::test]
async fn show_dir_off_is_404() {
    let srv = common::spawn(|c| c.show_dir = false).await;
    srv.mkdir("empty");
    srv.write("site/index.html", b"INDEX-PAGE");
    assert_eq!(srv.get("/empty/").await.status(), 404);
    assert_eq!(srv.get("/").await.status(), 404);
    // index.html still wins when -i is on.
    assert_eq!(
        srv.get("/site/").await.bytes().await.unwrap().as_ref(),
        b"INDEX-PAGE"
    );
}

#[tokio::test]
async fn folder_json_accept_returns_listing_json() {
    let srv = common::spawn(|_| {}).await;
    srv.write("pics/a.png", b"x");
    let res = get_with(&srv, "/pics/", &[("accept", "application/json")]).await;
    assert_ne!(res.status(), 404);
    assert!(hv(res.headers(), "content-type").starts_with("application/json"));
    let body = res.bytes().await.unwrap();
    assert!(serde_json::from_slice::<serde_json::Value>(&body).is_ok());
}

// ---------- dotfiles and traversal ----------

#[tokio::test]
async fn dotfiles_hidden_with_no_dotfiles() {
    let srv = common::spawn(|c| c.dotfiles = false).await;
    srv.write(".env", b"SECRET=1");
    srv.write(".git/config", b"SECRET-CONFIG");
    srv.write("ok.txt", b"ok");
    for path in ["/.env", "/.git/config", "/.git/", "/.git", "/%2Eenv"] {
        let (status, body) = raw_get(&srv, path).await;
        assert_eq!(status, 404, "{path}");
        assert!(!String::from_utf8_lossy(&body).contains("SECRET"), "{path}");
    }
    assert_eq!(srv.get("/ok.txt").await.status(), 200);

    let open = common::spawn(|_| {}).await;
    open.write(".env", b"SECRET=1");
    assert_eq!(
        open.get("/.env").await.bytes().await.unwrap().as_ref(),
        b"SECRET=1"
    );
}

async fn hiding(globs: &[&str]) -> TestServer {
    let globs: Vec<String> = globs.iter().map(|s| (*s).to_owned()).collect();
    common::spawn(move |c| c.hide = globs.iter().map(|g| g.parse().unwrap()).collect()).await
}

#[tokio::test]
async fn hide_refuses_matching_names_at_any_depth() {
    let srv = hiding(&["*.log", "node_modules"]).await;
    srv.write("a.log", b"SECRET-A");
    srv.write("node_modules/pkg/index.js", b"SECRET-B");
    srv.write("sub/deep/b.log", b"SECRET-C");
    srv.write("ERROR.LOG", b"SECRET-D");
    srv.write("ok.txt", b"ok");
    srv.write("sub/ok.txt", b"ok");
    for path in [
        "/a.log",
        "/node_modules/pkg/index.js",
        "/node_modules/",
        "/node_modules",
        "/sub/deep/b.log",
        "/ERROR.LOG",
        "/%61.log",
    ] {
        let (status, body) = raw_get(&srv, path).await;
        assert_eq!(status, 404, "{path}");
        assert!(!String::from_utf8_lossy(&body).contains("SECRET"), "{path}");
    }
    assert_eq!(srv.get("/ok.txt").await.status(), 200);
    assert_eq!(srv.get("/sub/ok.txt").await.status(), 200);
}

#[tokio::test]
async fn hide_dot_git_leaves_other_dotfiles_alone() {
    let srv = hiding(&[".git"]).await;
    srv.write(".git/config", b"CONFIG");
    srv.write(".env", b"ENV");
    assert_eq!(srv.get("/.git/config").await.status(), 404);
    assert_eq!(srv.get("/.env").await.status(), 200);
}

#[tokio::test]
async fn hide_does_not_hide_the_precompressed_sibling_for_its_file() {
    let srv = common::spawn(|c| {
        c.gzip = true;
        c.hide = vec!["*.gz".parse().unwrap()];
    })
    .await;
    srv.write("app.js", b"ORIGINAL");
    srv.write("app.js.gz", b"GZIP-BYTES!");
    let res = get_with(&srv, "/app.js", &[("accept-encoding", "gzip")]).await;
    assert_eq!(res.status(), 200);
    assert_eq!(hv(res.headers(), "content-encoding"), "gzip");
    assert_eq!(res.bytes().await.unwrap().as_ref(), b"GZIP-BYTES!");
    assert_eq!(srv.get("/app.js.gz").await.status(), 404);
}

#[tokio::test]
async fn traversal_never_returns_file_bytes() {
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.txt"), b"TOP-SECRET").unwrap();
    let srv = common::spawn(|_| {}).await;
    srv.write("a/b.txt", b"fine");
    let dir = outside.path().file_name().unwrap().to_str().unwrap();
    let paths = [
        format!("/../{dir}/secret.txt"),
        format!("/a/../../{dir}/secret.txt"),
        format!("/%2e%2e/{dir}/secret.txt"),
        format!("/%2E%2e%2F{dir}%2Fsecret.txt"),
        format!("/a/..%2f..%2f{dir}%2fsecret.txt"),
        format!("/%252e%252e/{dir}/secret.txt"),
        "/a/%00/../secret.txt".to_string(),
        "/../../../../../../etc/passwd".to_string(),
        "/%2e%2e/%2e%2e/%2e%2e/%2e%2e/etc/passwd".to_string(),
    ];
    for p in &paths {
        let (status, body) = raw_get(&srv, p).await;
        assert!(status == 400 || status == 404, "{p}: {status}");
        let text = String::from_utf8_lossy(&body);
        assert!(
            !text.contains("TOP-SECRET") && !text.contains("root:"),
            "{p}"
        );
    }
    let (status, body) = raw_get(&srv, "/a/b.txt").await;
    assert_eq!(status, 200);
    assert_eq!(body, b"fine");
}

#[cfg(unix)]
#[tokio::test]
async fn escaping_symlink_is_403() {
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.txt"), b"TOP-SECRET").unwrap();
    let srv = common::spawn(|_| {}).await;
    std::os::unix::fs::symlink(outside.path().join("secret.txt"), srv.path("link.txt")).unwrap();
    let res = srv.get("/link.txt").await;
    assert_eq!(res.status(), 403);
    let body = res.bytes().await.unwrap();
    assert!(!String::from_utf8_lossy(&body).contains("TOP-SECRET"));
}

#[cfg(unix)]
#[tokio::test]
async fn precompressed_sibling_symlink_outside_root_is_ignored() {
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("x.br"), b"TOP-SECRET").unwrap();
    let srv = common::spawn(|c| c.brotli = true).await;
    srv.write("app.js", b"ORIGINAL");
    std::os::unix::fs::symlink(outside.path().join("x.br"), srv.path("app.js.br")).unwrap();
    let res = get_with(&srv, "/app.js", &[("accept-encoding", "br")]).await;
    assert!(!res.headers().contains_key("content-encoding"));
    assert_eq!(res.bytes().await.unwrap().as_ref(), b"ORIGINAL");
}
