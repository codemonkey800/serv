//! Built-in response headers and `--header` handling. Custom headers apply to every response
//! without replacing a header the response already has.

mod common;

use std::io::{Cursor, Write};

use axum::Router;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use image::{DynamicImage, ImageFormat};
use reqwest::Method;
use serv::access::FileRule;
use serv::config::Config;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use common::{TestServer, spawn};

fn headers(c: &mut Config, list: &[&str]) {
    c.header = list.iter().map(|h| h.to_string()).collect();
}

async fn spawn_with(list: &'static [&'static str]) -> TestServer {
    spawn(move |c| headers(c, list)).await
}

fn values(res: &reqwest::Response, name: &str) -> Vec<String> {
    res.headers()
        .get_all(name)
        .iter()
        .map(|v| v.to_str().unwrap().to_owned())
        .collect()
}

#[track_caller]
fn has_test_header(res: &reqwest::Response, what: &str) {
    assert_eq!(values(res, "x-test"), ["1"], "{what}: {:?}", res.headers());
}

const VTT_URL: &str = "/__serv/vtt?path=/clip.srt";
const ZIP_ENTRY_URL: &str = "/__serv/zip/entry?path=/clip.zip&entry=in.txt";
const SRT: &[u8] = b"1\n00:00:01,000 --> 00:00:02,000\nhello\n";

#[tokio::test]
async fn vtt_sends_nosniff() {
    let s = spawn(|_| {}).await;
    s.write("clip.srt", SRT);

    let res = s.get(VTT_URL).await;
    assert_eq!(res.status(), 200);
    assert_eq!(values(&res, "x-content-type-options"), ["nosniff"]);
}

#[tokio::test]
async fn thumbnail_sends_nosniff_on_fresh_and_not_modified_responses() {
    let s = spawn(|_| {}).await;
    let mut png = Cursor::new(Vec::new());
    DynamicImage::new_rgb8(40, 30)
        .write_to(&mut png, ImageFormat::Png)
        .unwrap();
    s.write("pic.png", &png.into_inner());
    let url = "/__serv/thumb?path=/pic.png&size=128";

    let res = s.get(url).await;
    assert_eq!(res.status(), 200);
    assert_eq!(values(&res, "x-content-type-options"), ["nosniff"]);

    let cached = s
        .client
        .get(s.at(url))
        .header("if-none-match", res.headers()["etag"].clone())
        .send()
        .await
        .unwrap();
    assert_eq!(cached.status(), 304);
    assert_eq!(values(&cached, "x-content-type-options"), ["nosniff"]);
}

async fn check_media_cache_control(url: &str, write_fixture: impl Fn(&TestServer)) {
    for (cache, rules, auth, expected) in [
        (None, false, false, "no-cache"),
        (Some(-1), false, false, "no-store"),
        (Some(60), false, false, "max-age=60"),
        (Some(60), true, false, "private, max-age=60"),
        (Some(60), false, true, "private, max-age=60"),
    ] {
        let s = spawn(|c| {
            c.cache = cache;
            if rules {
                c.file_access = vec![FileRule::new("/", &[("anyone", "read")])];
            }
            if auth {
                c.auth = vec!["u:p".into()];
            }
        })
        .await;
        write_fixture(&s);
        let mut req = s.client.get(s.at(url));
        if auth {
            req = req.basic_auth("u", Some("p"));
        }
        let res = req.send().await.unwrap();
        assert_eq!(res.status(), 200);
        assert_eq!(
            values(&res, "cache-control"),
            [expected],
            "cache={cache:?}, rules={rules}, auth={auth}"
        );
    }
}

#[tokio::test]
async fn vtt_sends_file_cache_control() {
    check_media_cache_control(VTT_URL, |s| s.write("clip.srt", SRT)).await;
}

#[tokio::test]
async fn zip_entry_sends_file_cache_control() {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file("in.txt", SimpleFileOptions::default())
        .unwrap();
    zip.write_all(b"inside").unwrap();
    let zip = zip.finish().unwrap().into_inner();
    check_media_cache_control(ZIP_ENTRY_URL, |s| s.write("clip.zip", &zip)).await;
}

#[tokio::test]
async fn files_and_their_variants_carry_the_header() {
    let s = spawn_with(&["X-Test: 1"]).await;
    s.write("a.txt", b"0123456789");

    let res = s.get("/a.txt").await;
    assert_eq!(res.status(), 200);
    has_test_header(&res, "file");
    let etag = res.headers()["etag"].to_str().unwrap().to_owned();

    let res = s.client.head(s.at("/a.txt")).send().await.unwrap();
    assert_eq!(res.status(), 200);
    has_test_header(&res, "HEAD");

    let res = s
        .client
        .get(s.at("/a.txt"))
        .header("Range", "bytes=0-3")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 206);
    has_test_header(&res, "range");

    let res = s
        .client
        .get(s.at("/a.txt"))
        .header("If-None-Match", etag)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 304);
    has_test_header(&res, "304");
}

#[tokio::test]
async fn the_ui_the_api_and_the_health_check_carry_the_header() {
    let s = spawn_with(&["X-Test: 1"]).await;
    s.mkdir("sub");

    let res = s
        .client
        .get(s.at("/sub/"))
        .header("Accept", "text/html")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    has_test_header(&res, "UI shell");

    let res = s.get("/__serv/api/list?path=/").await;
    assert_eq!(res.status(), 200);
    has_test_header(&res, "JSON API");

    let res = s.get("/__serv/assets/index.html").await;
    assert_eq!(res.status(), 200);
    has_test_header(&res, "UI asset");

    let res = s.get("/__serv/health").await;
    assert_eq!(res.status(), 200);
    has_test_header(&res, "health");
}

#[tokio::test]
async fn robots_txt_carries_the_header() {
    let s = spawn(|c| {
        headers(c, &["X-Test: 1"]);
        c.robots = Some(serv::config::DEFAULT_ROBOTS.into());
    })
    .await;
    let res = s.get("/robots.txt").await;
    assert_eq!(res.status(), 200);
    has_test_header(&res, "robots.txt");
}

#[tokio::test]
async fn errors_and_redirects_carry_the_header() {
    let s = spawn_with(&["X-Test: 1"]).await;
    s.mkdir("sub");
    s.write("a.txt", b"x");

    let res = s.get("/missing.txt").await;
    assert_eq!(res.status(), 404);
    has_test_header(&res, "404");

    let res = s.get("/__serv/assets/nope.js").await;
    assert_eq!(res.status(), 404);
    has_test_header(&res, "asset 404");

    let res = s.get("/sub").await;
    assert_eq!(res.status(), 301);
    has_test_header(&res, "301");

    let res = s.client.post(s.at("/a.txt")).send().await.unwrap();
    assert_eq!(res.status(), 405);
    has_test_header(&res, "405");

    let res = s
        .client
        .post(s.at("/__serv/api/fs/mkdir"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 403);
    has_test_header(&res, "403");
}

#[tokio::test]
async fn the_401_carries_the_header_and_keeps_one_challenge() {
    let s = spawn(|c| {
        headers(c, &["X-Test: 1"]);
        c.auth = vec!["u:p".into()];
    })
    .await;
    let res = s.get("/").await;
    assert_eq!(res.status(), 401);
    has_test_header(&res, "401");
    assert_eq!(values(&res, "www-authenticate").len(), 1);

    let res = s
        .client
        .get(s.at("/"))
        .basic_auth("u", Some("p"))
        .send()
        .await;
    let res = res.unwrap();
    assert_eq!(res.status(), 200);
    has_test_header(&res, "signed in");
}

#[tokio::test]
async fn a_custom_www_authenticate_leaves_the_401_alone() {
    let s = spawn(|c| {
        headers(c, &["WWW-Authenticate: Bearer"]);
        c.auth = vec!["u:p".into()];
    })
    .await;
    let res = s.get("/").await;
    assert_eq!(res.status(), 401);
    let challenge = values(&res, "www-authenticate");
    assert_eq!(challenge.len(), 1, "{challenge:?}");
    assert!(challenge[0].starts_with("Basic"), "{challenge:?}");

    let res = s
        .client
        .get(s.at("/"))
        .basic_auth("u", Some("p"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(values(&res, "www-authenticate"), ["Bearer"]);
}

#[tokio::test]
async fn a_path_prefix_404_and_301_carry_the_header() {
    let s = spawn(|c| {
        headers(c, &["X-Test: 1"]);
        c.path_prefix = serv::prefix::PathPrefix::parse("/files").unwrap();
    })
    .await;
    let res = s.get("/elsewhere").await;
    assert_eq!(res.status(), 404);
    has_test_header(&res, "outside the prefix");

    let res = s.get("/files").await;
    assert_eq!(res.status(), 301);
    has_test_header(&res, "bare prefix");
}

#[tokio::test]
async fn a_random_route_and_its_404s_carry_the_header() {
    // What `serv::run` does for `--random-route`: one random segment under the prefix.
    let prefix = serv::prefix::PathPrefix::parse("/files")
        .unwrap()
        .with_random_segment()
        .unwrap();
    let route = prefix.as_str().to_string();
    let s = spawn(move |c| {
        headers(c, &["X-Test: 1"]);
        c.path_prefix = prefix;
    })
    .await;
    s.write("a.txt", b"hello");

    let res = s.get(&format!("{route}/a.txt")).await;
    assert_eq!(res.status(), 200);
    has_test_header(&res, "a file under the route");

    let res = s.get(&format!("{route}/missing.txt")).await;
    assert_eq!(res.status(), 404);
    has_test_header(&res, "a missing file under the route");

    for path in ["/files/a.txt", "/elsewhere"] {
        let res = s.get(path).await;
        assert_eq!(res.status(), 404, "{path}");
        has_test_header(&res, path);
    }

    let res = s.get(&route).await;
    assert_eq!(res.status(), 301);
    has_test_header(&res, "bare route");
}

#[tokio::test]
async fn a_custom_header_never_replaces_one_serv_sets() {
    let s = spawn(|c| {
        headers(
            c,
            &[
                "Cache-Control: max-age=1",
                "X-Content-Type-Options: other",
                "Content-Security-Policy: default-src *",
                "Access-Control-Allow-Origin: https://example.com",
            ],
        );
        c.cors = Some(Vec::new());
    })
    .await;
    s.write("a.txt", b"x");
    s.mkdir("sub");

    let res = s.get("/a.txt").await;
    assert_eq!(values(&res, "cache-control"), ["no-cache"]);
    assert_eq!(values(&res, "x-content-type-options"), ["nosniff"]);
    assert_eq!(values(&res, "access-control-allow-origin"), ["*"]);
    // serv sets no policy on a plain file, so the custom one lands.
    assert_eq!(values(&res, "content-security-policy"), ["default-src *"]);

    let res = s
        .client
        .get(s.at("/sub/"))
        .header("Accept", "text/html")
        .header("Origin", "https://other.example")
        .send()
        .await
        .unwrap();
    let csp = values(&res, "content-security-policy");
    assert_eq!(csp.len(), 1, "{csp:?}");
    assert_ne!(csp[0], "default-src *");
    assert_eq!(values(&res, "cache-control"), ["no-cache"]);

    let res = s.get("/__serv/api/list?path=/").await;
    assert_eq!(values(&res, "x-content-type-options"), ["nosniff"]);

    // The slash redirect says `no-cache` itself, so no custom value lets a cache keep it.
    let res = s.get("/sub").await;
    assert_eq!(res.status(), 301);
    assert_eq!(values(&res, "cache-control"), ["no-cache"]);
}

#[tokio::test]
async fn the_json_api_keeps_no_store_with_a_custom_cache_control() {
    let s = spawn_with(&["Cache-Control: public, max-age=3600"]).await;
    s.write("a.txt", b"x");

    for uri in [
        "/__serv/api/list?path=/",
        "/__serv/api/search?q=a",
        "/__serv/api/info",
        "/__serv/api/size?path=/",
        // Errors: a missing folder, a bad request and an unknown API route.
        "/__serv/api/list?path=/missing/",
        "/__serv/api/list",
        "/__serv/api/nope",
    ] {
        let res = s.get(uri).await;
        assert_eq!(values(&res, "cache-control"), ["no-store"], "{uri}");
    }
    let res = s.get("/__serv/api/list?path=/missing/").await;
    assert!(res.status().is_client_error());

    // The JSON listing of a folder URL is the same response.
    let res = s
        .client
        .get(s.at("/"))
        .header("Accept", "application/json")
        .send()
        .await
        .unwrap();
    assert_eq!(values(&res, "cache-control"), ["no-store"]);

    // Files still take the custom value where serv sets none, and keep serv's where it does.
    let res = s.get("/a.txt").await;
    assert_eq!(values(&res, "cache-control"), ["no-cache"]);
}

#[tokio::test]
async fn the_same_name_twice_sends_both_values_in_order() {
    let s = spawn_with(&["X-Multi: a", "x-multi: b"]).await;
    s.write("a.txt", b"x");
    for path in ["/a.txt", "/missing"] {
        let res = s.get(path).await;
        assert_eq!(values(&res, "x-multi"), ["a", "b"], "{path}");
    }
}

#[tokio::test]
async fn compression_still_works() {
    let s = spawn_with(&["X-Test: 1"]).await;
    s.write("big.txt", "hello hello hello ".repeat(500).as_bytes());
    let res = s
        .client
        .get(s.at("/big.txt"))
        .header("Accept-Encoding", "gzip")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(values(&res, "content-encoding"), ["gzip"]);
    has_test_header(&res, "compressed");
}

async fn upstream() -> String {
    async fn reply() -> impl IntoResponse {
        let mut h = HeaderMap::new();
        h.insert("x-upstream", "yes".parse().unwrap());
        (StatusCode::OK, h, "from upstream")
    }
    let app = Router::new().fallback(reply);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

#[tokio::test]
async fn a_proxied_response_keeps_the_upstreams_headers() {
    let url = upstream().await;
    let s = spawn(move |c| {
        headers(c, &["X-Upstream: custom", "X-Test: 1"]);
        c.proxy = Some(url);
    })
    .await;
    let res = s.get("/anything").await;
    assert_eq!(res.status(), 200);
    assert_eq!(values(&res, "x-upstream"), ["yes"]);
    has_test_header(&res, "proxied");
}

#[tokio::test]
async fn webdav_options_keeps_its_dav_header() {
    let s = spawn(|c| {
        headers(c, &["X-Test: 1"]);
        c.webdav = true;
    })
    .await;
    let res = s
        .client
        .request(Method::OPTIONS, s.at("/dav/"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    has_test_header(&res, "OPTIONS /dav/");
    assert_eq!(values(&res, "dav"), ["1"]);
}

#[tokio::test]
async fn no_header_adds_nothing() {
    let s = spawn(|_| {}).await;
    let res = s.get("/__serv/health").await;
    assert!(!res.headers().contains_key("x-test"));
}
