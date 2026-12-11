mod common;

use reqwest::header::{ACCEPT, CACHE_CONTROL, CONTENT_TYPE, WWW_AUTHENTICATE};

async fn simple(srv: &common::TestServer, path: &str) -> (u16, String) {
    let res = srv.get(path).await;
    let status = res.status().as_u16();
    (status, res.text().await.unwrap())
}

fn lines(body: &str) -> Vec<&str> {
    body.lines().collect()
}

// ---------- shape and order ----------

#[tokio::test]
async fn simple_lists_names_folders_first_in_natural_order() {
    let srv = common::spawn(|_| {}).await;
    srv.mkdir("zdir");
    srv.mkdir("Adir");
    srv.write("img10.png", b"1");
    srv.write("img2.png", b"2");
    srv.write("b.txt", b"3");
    let res = srv.get("/?simple").await;
    assert_eq!(res.status(), 200);
    let h = res.headers();
    assert_eq!(h[CONTENT_TYPE], "text/plain; charset=utf-8");
    assert_eq!(h[CACHE_CONTROL], "no-cache");
    assert_eq!(h["x-content-type-options"], "nosniff");
    assert_eq!(
        res.text().await.unwrap(),
        "Adir/\nzdir/\nb.txt\nimg2.png\nimg10.png\n"
    );
}

#[tokio::test]
async fn simple_of_an_empty_folder_is_empty_and_a_subfolder_lists_its_own_names() {
    let srv = common::spawn(|_| {}).await;
    srv.mkdir("empty");
    srv.write("Adir/inner.txt", b"x");
    srv.write("top.txt", b"x");
    assert_eq!(simple(&srv, "/empty/?simple").await, (200, String::new()));
    assert_eq!(
        simple(&srv, "/Adir/?simple").await,
        (200, "inner.txt\n".to_string())
    );
}

#[tokio::test]
async fn simple_names_are_not_encoded() {
    let srv = common::spawn(|_| {}).await;
    for name in ["a b.txt", "100% & more.txt", "日本語.txt"] {
        srv.write(name, b"x");
    }
    let (_, body) = simple(&srv, "/?simple").await;
    let mut got = lines(&body);
    got.sort();
    assert_eq!(got, ["100% & more.txt", "a b.txt", "日本語.txt"]);
}

#[cfg(unix)]
#[tokio::test]
async fn simple_leaves_out_names_with_control_characters() {
    let srv = common::spawn(|_| {}).await;
    srv.write("a\nb.txt", b"x");
    srv.write("esc\x1b[31m.txt", b"x");
    srv.write("fine.txt", b"x");
    let (status, body) = simple(&srv, "/?simple").await;
    assert_eq!(status, 200);
    assert_eq!(body, "fine.txt\n");
    assert!(!body.contains('\x1b'));
}

// ---------- dotfiles ----------

#[tokio::test]
async fn simple_hides_dotfiles_unless_asked() {
    let srv = common::spawn(|_| {}).await;
    srv.write(".env", b"x");
    srv.mkdir(".git");
    srv.write("a.txt", b"x");
    assert_eq!(simple(&srv, "/?simple").await.1, "a.txt\n");
    assert_eq!(
        simple(&srv, "/?simple&hidden=1").await.1,
        ".git/\n.env\na.txt\n"
    );
}

#[tokio::test]
async fn simple_never_shows_dotfiles_with_no_dotfiles() {
    let srv = common::spawn(|c| c.dotfiles = false).await;
    srv.write(".env", b"x");
    srv.write(".git/config", b"x");
    srv.write("a.txt", b"x");
    assert_eq!(simple(&srv, "/?simple&hidden=1").await.1, "a.txt\n");
    assert_eq!(simple(&srv, "/.git/?simple").await.0, 404);
}

#[tokio::test]
async fn simple_and_raw_leave_out_hidden_names() {
    let srv = common::spawn(|c| {
        c.hide = vec!["*.log".parse().unwrap(), "node_modules".parse().unwrap()];
    })
    .await;
    srv.write("a.log", b"x");
    srv.write("node_modules/pkg/index.js", b"x");
    srv.write("docs/deep/b.LOG", b"x");
    srv.write("docs/deep/c.txt", b"x");
    srv.write(".env", b"x");
    srv.write("visible.txt", b"x");
    assert_eq!(simple(&srv, "/?simple").await.1, "docs/\nvisible.txt\n");
    assert_eq!(
        simple(&srv, "/?simple&hidden=1").await.1,
        "docs/\n.env\nvisible.txt\n"
    );
    assert_eq!(simple(&srv, "/docs/deep/?simple").await.1, "c.txt\n");
    assert_eq!(simple(&srv, "/node_modules/?simple").await.0, 404);
    for path in ["/?raw&hidden=1", "/docs/deep/?raw"] {
        let (status, html) = raw(&srv, path).await;
        assert_eq!(status, 200, "{path}");
        assert!(!html.contains("a.log"), "{path}");
        assert!(!html.contains("b.LOG"), "{path}");
        assert!(!html.contains("node_modules"), "{path}");
    }
}

// ---------- listings off, index.html, files ----------

#[tokio::test]
async fn simple_is_not_found_when_listings_are_off() {
    let srv = common::spawn(|c| c.show_dir = false).await;
    srv.write("sub/a.txt", b"x");
    srv.write("site/index.html", b"<p>hi</p>");
    assert_eq!(simple(&srv, "/?simple").await.0, 404);
    assert_eq!(simple(&srv, "/sub/?simple").await.0, 404);
    assert_eq!(simple(&srv, "/site/?simple").await.0, 404);
    assert_eq!(simple(&srv, "/sub/a.txt").await, (200, "x".to_string()));
}

#[tokio::test]
async fn simple_wins_over_index_html_but_not_as_an_ordinary_query_string() {
    let srv = common::spawn(|_| {}).await;
    srv.write("site/index.html", b"<p>the index</p>");
    assert_eq!(simple(&srv, "/site/").await.1, "<p>the index</p>");
    let (status, body) = simple(&srv, "/site/?simple").await;
    assert_eq!(status, 200);
    assert_eq!(body, "index.html\n");
    assert_eq!(simple(&srv, "/site/?simple=1").await.1, "<p>the index</p>");
}

#[tokio::test]
async fn simple_on_a_file_serves_the_file() {
    let srv = common::spawn(|_| {}).await;
    srv.write("a.txt", b"file bytes");
    assert_eq!(
        simple(&srv, "/a.txt?simple").await,
        (200, "file bytes".to_string())
    );
}

// ---------- auth ----------

#[tokio::test]
async fn simple_needs_the_login() {
    let srv = common::spawn(|c| c.auth = vec!["alice:pw1".into()]).await;
    srv.write("a.txt", b"x");
    let res = srv.get("/?simple").await;
    assert_eq!(res.status(), 401);
    assert!(res.headers().contains_key(WWW_AUTHENTICATE));
    let res = srv
        .client
        .get(srv.at("/?simple"))
        .basic_auth("alice", Some("wrong"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 401);
    let res = srv
        .client
        .get(srv.at("/?simple"))
        .basic_auth("alice", Some("pw1"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(res.text().await.unwrap(), "a.txt\n");
}

// ---------- symlinks ----------

#[cfg(unix)]
#[tokio::test]
async fn simple_follows_the_symlink_rules() {
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.txt"), b"s").unwrap();
    let srv = common::spawn(|_| {}).await;
    srv.write("real/file.txt", b"x");
    std::os::unix::fs::symlink(srv.path("real/file.txt"), srv.path("link.txt")).unwrap();
    std::os::unix::fs::symlink(srv.path("real"), srv.path("linkdir")).unwrap();
    std::os::unix::fs::symlink(outside.path().join("secret.txt"), srv.path("out.txt")).unwrap();
    std::os::unix::fs::symlink(outside.path(), srv.path("outdir")).unwrap();
    std::os::unix::fs::symlink(srv.path("missing.txt"), srv.path("broken.txt")).unwrap();
    let (status, body) = simple(&srv, "/?simple").await;
    assert_eq!(status, 200);
    assert_eq!(body, "linkdir/\nreal/\nlink.txt\n");

    let res = srv.get("/outdir/?simple").await;
    assert_eq!(res.status(), 403);
    let body: serde_json::Value = res.json().await.unwrap();
    assert_eq!(body["error"], "forbidden");

    let srv = common::spawn(|c| c.follow_external_symlinks = true).await;
    std::os::unix::fs::symlink(outside.path().join("secret.txt"), srv.path("out.txt")).unwrap();
    assert_eq!(simple(&srv, "/?simple").await.1, "out.txt\n");
}

// ---------- prefix ----------

#[tokio::test]
async fn simple_works_under_a_path_prefix() {
    let srv = common::spawn(|c| {
        c.path_prefix = serv::prefix::PathPrefix::parse("/files").unwrap();
    })
    .await;
    srv.write("sub/a.txt", b"x");
    srv.mkdir("sub/deep");
    assert_eq!(
        simple(&srv, "/files/sub/?simple").await,
        (200, "deep/\na.txt\n".to_string())
    );
    assert_eq!(simple(&srv, "/sub/?simple").await.0, 404);
    let res = srv.get("/files/sub?simple").await;
    assert_eq!(res.status(), 301);
    assert_eq!(res.headers()["location"], "/files/sub/?simple");
}

// ---------- precedence ----------

#[tokio::test]
async fn simple_beats_accept_json_and_hash_stays_a_bad_request() {
    let srv = common::spawn(|_| {}).await;
    srv.write("a.txt", b"x");
    let res = srv
        .client
        .get(srv.at("/?simple"))
        .header(ACCEPT, "application/json")
        .send()
        .await
        .unwrap();
    assert_eq!(res.headers()[CONTENT_TYPE], "text/plain; charset=utf-8");
    assert_eq!(res.text().await.unwrap(), "a.txt\n");
    assert_eq!(simple(&srv, "/?hash&simple").await.0, 400);
}

#[tokio::test]
async fn head_simple_has_the_headers_and_no_body() {
    let srv = common::spawn(|_| {}).await;
    srv.write("a.txt", b"x");
    let res = srv.client.head(srv.at("/?simple")).send().await.unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()[CONTENT_TYPE], "text/plain; charset=utf-8");
    assert!(res.text().await.unwrap().is_empty());
}

// =============================================================================================
// ?raw
// =============================================================================================

const CSP: &str = "default-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'self'";

async fn raw(srv: &common::TestServer, path: &str) -> (u16, String) {
    simple(srv, path).await
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

/// Every `href` on the page, unescaped.
fn hrefs(html: &str) -> Vec<String> {
    html.split("href=\"")
        .skip(1)
        .map(|rest| unescape(rest.split('"').next().unwrap()))
        .collect()
}

/// The text of every link on the page, still escaped.
fn link_texts(html: &str) -> Vec<String> {
    html.split("<a href=\"")
        .skip(1)
        .map(|rest| {
            let after = rest.split_once("\">").unwrap().1;
            after.split_once("</a>").unwrap().0.to_string()
        })
        .collect()
}

fn path_of(href: &str) -> &str {
    href.split('?').next().unwrap()
}

fn query_of(href: &str) -> &str {
    href.find('?').map_or("", |i| &href[i..])
}

#[tokio::test]
async fn raw_lists_a_table_of_links_folders_first() {
    let srv = common::spawn(|_| {}).await;
    srv.write("sub/b.txt", b"b");
    srv.write("a.txt", b"hello");
    srv.write("img10.png", b"1");
    srv.write("img2.png", b"2");
    srv.mkdir("a/b");
    let res = srv.get("/?raw").await;
    assert_eq!(res.status(), 200);
    let h = res.headers();
    assert_eq!(h[CONTENT_TYPE], "text/html; charset=utf-8");
    assert_eq!(h[CACHE_CONTROL], "no-cache");
    assert_eq!(h["x-content-type-options"], "nosniff");
    assert_eq!(h["content-security-policy"], CSP);
    let body = res.text().await.unwrap();
    assert!(!body.contains("<script"));
    assert!(!body.contains("<style"));
    assert!(body.contains("<h1>Index of /</h1>"));
    assert!(!body.contains("../"), "the root has no parent row");
    assert!(body.contains("<a href=\"/sub/?raw\">sub/</a>"));
    assert!(body.contains("<a href=\"/a.txt\">a.txt</a></td><td>5</td>"));
    assert_eq!(
        link_texts(&body),
        ["a/", "sub/", "a.txt", "img2.png", "img10.png"]
    );

    let (_, body) = raw(&srv, "/sub/?raw").await;
    assert!(body.contains("<a href=\"/?raw\">../</a>"));
    let (_, body) = raw(&srv, "/a/b/?raw").await;
    assert!(body.contains("<a href=\"/a/?raw\">../</a>"));
}

#[tokio::test]
async fn raw_hrefs_round_trip_for_awkward_names() {
    let srv = common::spawn(|_| {}).await;
    let files = [
        "a b.txt",
        "100% & more.txt",
        "it's #1.txt",
        "x+y=z.txt",
        "日本語.txt",
    ];
    for f in files {
        srv.write(f, f.as_bytes());
    }
    srv.write("d & d/in.txt", b"in");
    let (status, body) = raw(&srv, "/?raw").await;
    assert_eq!(status, 200);
    let links = hrefs(&body);
    assert_eq!(links.len(), files.len() + 1);
    let allowed = |c: char| c.is_ascii_alphanumeric() || "/%-._~!$'()*,;:@".contains(c);
    for l in &links {
        assert!(path_of(l).chars().all(allowed), "{l}");
        if path_of(l).ends_with('/') {
            assert_eq!(query_of(l), "?raw", "{l}");
            let res = srv.get(l).await;
            assert_eq!(res.status(), 200, "{l}");
            assert_eq!(res.headers()[CONTENT_TYPE], "text/html; charset=utf-8");
        } else {
            assert_eq!(query_of(l), "", "{l}");
            let res = srv.get(l).await;
            assert_eq!(res.status(), 200, "{l}");
            let bytes = res.bytes().await.unwrap();
            let name = files
                .iter()
                .find(|f| f.as_bytes() == bytes.as_ref())
                .unwrap_or_else(|| panic!("{l} served the wrong bytes"));
            let shown = name.replace('&', "&amp;").replace('\'', "&#39;");
            assert!(body.contains(&format!(">{shown}</a>")), "{name}");
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn raw_escapes_hostile_names() {
    let srv = common::spawn(|_| {}).await;
    let files = [
        "<script>alert(1)<b>.txt",
        "a\"b'c.txt",
        "q?x.txt",
        "a\nb.txt",
        "esc\x1b[31m.txt",
    ];
    for f in files {
        srv.write(f, f.as_bytes());
    }
    srv.mkdir("<img src=x onerror=alert(1)>");
    let (status, body) = raw(&srv, "/?raw").await;
    assert_eq!(status, 200);
    assert!(!body.contains("<script>"));
    assert!(!body.contains("<img"));
    assert!(body.contains("&lt;script&gt;alert(1)&lt;b&gt;.txt"));
    for t in link_texts(&body) {
        assert!(!t.contains('"'), "{t}");
    }
    assert!(body.contains("a\u{FFFD}b.txt"));
    assert!(body.contains("%0A"));
    assert!(!body.contains('\x1b'));
    for l in hrefs(&body) {
        if path_of(&l).ends_with('/') {
            continue;
        }
        let res = srv.get(&l).await;
        assert_eq!(res.status(), 200, "{l}");
        let bytes = res.bytes().await.unwrap();
        assert!(files.iter().any(|f| f.as_bytes() == bytes.as_ref()), "{l}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn plain_listings_of_an_unreadable_folder_are_403() {
    use std::os::unix::fs::PermissionsExt;

    let srv = common::spawn(|_| {}).await;
    srv.write("locked/a.txt", b"a");
    let locked = srv.path("locked");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let readable = std::fs::read_dir(&locked).is_ok(); // running as root
    let raw_res = srv.get("/locked/?raw").await;
    let simple_res = srv.get("/locked/?simple").await;
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    if readable {
        return;
    }
    for res in [raw_res, simple_res] {
        assert_eq!(res.status(), 403);
        let body: serde_json::Value = res.json().await.unwrap();
        assert_eq!(body["error"], "forbidden");
    }
}

async fn assert_prefixed_links(prefix: &str) {
    let p = serv::prefix::PathPrefix::parse(prefix).unwrap();
    let srv = common::spawn(move |c| c.path_prefix = p).await;
    srv.write("sub/b.txt", b"b");
    srv.write("sub/deep/c.txt", b"c");
    let (status, body) = raw(&srv, &format!("{prefix}/sub/?raw")).await;
    assert_eq!(status, 200);
    assert!(body.contains(&format!("<h1>Index of {prefix}/sub/</h1>")));
    assert!(body.contains(&format!("href=\"{prefix}/sub/deep/?raw\"")));
    assert!(body.contains(&format!("href=\"{prefix}/sub/b.txt\"")));
    assert!(body.contains(&format!("href=\"{prefix}/?raw\"")));
    let links = hrefs(&body);
    assert_eq!(links.len(), 3);
    for l in &links {
        assert!(l.starts_with(&format!("{prefix}/")), "{l}");
        assert_eq!(srv.get(l).await.status(), 200, "{l}");
        let stripped = l.strip_prefix(prefix).unwrap();
        assert_eq!(srv.get(stripped).await.status(), 404, "{stripped}");
    }
    assert_eq!(raw(&srv, "/sub/?raw").await.0, 404);
    let res = srv.get(&format!("{prefix}/sub?raw")).await;
    assert_eq!(res.status(), 301);
    assert_eq!(res.headers()["location"], format!("{prefix}/sub/?raw"));
}

#[tokio::test]
async fn raw_hrefs_carry_the_path_prefix() {
    assert_prefixed_links("/files").await;
    assert_prefixed_links("/a/b").await;
}

#[tokio::test]
async fn raw_hides_dotfiles_unless_asked_and_links_keep_hidden() {
    let srv = common::spawn(|_| {}).await;
    srv.write(".env", b"x");
    srv.write(".git/config", b"x");
    srv.write("sub/.hid", b"x");
    srv.write("a.txt", b"x");
    let (_, body) = raw(&srv, "/?raw").await;
    assert!(!body.contains(".env") && !body.contains(".git"));
    let (_, body) = raw(&srv, "/?raw&hidden=1").await;
    assert!(body.contains(">.env</a>") && body.contains(">.git/</a>"));
    assert!(body.contains("href=\"/.git/?raw&amp;hidden=1\""));
    assert!(body.contains("href=\"/sub/?raw&amp;hidden=1\""));
    let (_, body) = raw(&srv, "/sub/?raw&hidden=1").await;
    assert!(body.contains("<a href=\"/?raw&amp;hidden=1\">../</a>"));
    assert!(body.contains(">.hid</a>"));
}

#[tokio::test]
async fn raw_never_shows_dotfiles_with_no_dotfiles() {
    let srv = common::spawn(|c| c.dotfiles = false).await;
    srv.write(".env", b"x");
    srv.write(".git/config", b"x");
    srv.write("sub/a.txt", b"x");
    let (_, body) = raw(&srv, "/?raw&hidden=1").await;
    assert!(!body.contains(".env") && !body.contains(".git"));
    assert!(body.contains("href=\"/sub/?raw\""));
    assert!(!body.contains("hidden"));
    let (_, body) = raw(&srv, "/sub/?raw&hidden=1").await;
    assert!(body.contains("<a href=\"/?raw\">../</a>"));
    assert_eq!(raw(&srv, "/.git/?raw").await.0, 404);
}

#[tokio::test]
async fn raw_is_not_found_when_listings_are_off() {
    let srv = common::spawn(|c| c.show_dir = false).await;
    srv.write("sub/a.txt", b"x");
    srv.write("site/index.html", b"<p>hi</p>");
    assert_eq!(raw(&srv, "/?raw").await.0, 404);
    assert_eq!(raw(&srv, "/sub/?raw").await.0, 404);
    assert_eq!(raw(&srv, "/site/?raw").await.0, 404);
}

#[tokio::test]
async fn raw_wins_over_index_html_but_not_as_an_ordinary_query_string() {
    let srv = common::spawn(|_| {}).await;
    srv.write("site/index.html", b"<p>the index</p>");
    let (status, body) = raw(&srv, "/site/?raw").await;
    assert_eq!(status, 200);
    assert!(body.contains("Index of /site/"));
    assert!(body.contains("href=\"/site/index.html\""));
    assert_eq!(raw(&srv, "/site/?raw=1").await.1, "<p>the index</p>");
}

#[tokio::test]
async fn raw_on_a_file_serves_the_file() {
    let srv = common::spawn(|_| {}).await;
    srv.write("a.txt", b"file bytes");
    assert_eq!(
        raw(&srv, "/a.txt?raw").await,
        (200, "file bytes".to_string())
    );
}

#[tokio::test]
async fn raw_needs_the_login() {
    let srv = common::spawn(|c| c.auth = vec!["alice:pw1".into()]).await;
    srv.write("a.txt", b"x");
    let res = srv.get("/?raw").await;
    assert_eq!(res.status(), 401);
    assert!(res.headers().contains_key(WWW_AUTHENTICATE));
    let res = srv
        .client
        .get(srv.at("/?raw"))
        .basic_auth("alice", Some("wrong"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 401);
    let res = srv
        .client
        .get(srv.at("/?raw"))
        .basic_auth("alice", Some("pw1"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    assert!(res.text().await.unwrap().contains(">a.txt</a>"));
}

#[cfg(unix)]
#[tokio::test]
async fn raw_follows_the_symlink_rules() {
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.txt"), b"s").unwrap();
    let srv = common::spawn(|_| {}).await;
    srv.write("real/file.txt", b"x");
    std::os::unix::fs::symlink(srv.path("real/file.txt"), srv.path("link.txt")).unwrap();
    std::os::unix::fs::symlink(srv.path("real"), srv.path("linkdir")).unwrap();
    std::os::unix::fs::symlink(outside.path().join("secret.txt"), srv.path("out.txt")).unwrap();
    std::os::unix::fs::symlink(outside.path(), srv.path("outdir")).unwrap();
    std::os::unix::fs::symlink(srv.path("missing.txt"), srv.path("broken.txt")).unwrap();
    let (status, body) = raw(&srv, "/?raw").await;
    assert_eq!(status, 200);
    assert!(body.contains("href=\"/linkdir/?raw\""));
    assert!(body.contains("href=\"/link.txt\""));
    assert!(body.contains(">link.txt</a> -&gt; /real/file.txt</td>"));
    assert!(body.contains(">linkdir/</a> -&gt; /real/</td>"));
    assert!(!body.contains("(link)"));
    for gone in ["out.txt", "outdir", "broken.txt"] {
        assert!(!body.contains(gone), "{gone}");
    }

    let res = srv.get("/outdir/?raw").await;
    assert_eq!(res.status(), 403);
    let body: serde_json::Value = res.json().await.unwrap();
    assert_eq!(body["error"], "forbidden");

    let srv = common::spawn(|c| c.follow_external_symlinks = true).await;
    std::os::unix::fs::symlink(outside.path().join("secret.txt"), srv.path("out.txt")).unwrap();
    let body = raw(&srv, "/?raw").await.1;
    assert!(body.contains(">out.txt</a> (link)</td>"));
    let outside = outside.path().to_str().unwrap();
    assert!(!body.contains(outside));
}

#[tokio::test]
async fn raw_precedence() {
    let srv = common::spawn(|_| {}).await;
    srv.write("a.txt", b"x");
    let res = srv
        .client
        .get(srv.at("/?raw"))
        .header(ACCEPT, "application/json")
        .send()
        .await
        .unwrap();
    assert_eq!(res.headers()[CONTENT_TYPE], "text/html; charset=utf-8");
    for q in ["/?raw&simple", "/?simple&raw"] {
        let res = srv.get(q).await;
        assert_eq!(
            res.headers()[CONTENT_TYPE],
            "text/plain; charset=utf-8",
            "{q}"
        );
        assert_eq!(res.text().await.unwrap(), "a.txt\n", "{q}");
    }
    let (status, body) = raw(&srv, "/?browse&raw").await;
    assert_eq!(status, 200);
    assert!(body.contains("Index of"));
    assert_eq!(raw(&srv, "/?hash&raw").await.0, 400);
    let res = srv.client.head(srv.at("/?raw")).send().await.unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()[CONTENT_TYPE], "text/html; charset=utf-8");
    assert!(res.text().await.unwrap().is_empty());
}

#[tokio::test]
async fn raw_pages_can_be_walked_like_wget_does() {
    let srv = common::spawn(|_| {}).await;
    let files = [
        "top.txt",
        "a/one.txt",
        "a/b/two.txt",
        "a/b/c/three.txt",
        "z/four & five.txt",
        "site/index.html",
    ];
    for f in files {
        srv.write(f, b"x");
    }
    srv.write(".hidden", b"x");
    srv.write("a/.hidden", b"x");
    srv.mkdir("empty");
    let mut queue = std::collections::VecDeque::from(["/?raw".to_string()]);
    let mut seen = std::collections::BTreeSet::new();
    let mut found = std::collections::BTreeSet::new();
    while let Some(url) = queue.pop_front() {
        if !seen.insert(url.clone()) {
            continue;
        }
        let (status, body) = raw(&srv, &url).await;
        assert_eq!(status, 200, "{url}");
        for l in hrefs(&body) {
            if path_of(&l).ends_with('/') {
                queue.push_back(l);
            } else {
                found.insert(l);
            }
        }
    }
    let want: std::collections::BTreeSet<String> = files
        .iter()
        .map(|f| serv::media::encode_path(&format!("/{f}")))
        .collect();
    assert_eq!(found, want);
}

// ---------- the shell's noscript link ----------

async fn assert_shell_links_to_plain(srv: &common::TestServer, base: &str) {
    let noscript = r#"<a href="?raw">Open the plain version</a>"#;

    // A folder: the shell links to `?raw`, and `?raw` is the plain page.
    let (status, shell) = raw(srv, &format!("{base}/sub/")).await;
    assert_eq!(status, 200);
    assert!(shell.contains(noscript), "{shell}");
    assert!(shell.contains("<noscript>"), "{shell}");
    let (status, plain) = raw(srv, &format!("{base}/sub/?raw")).await;
    assert_eq!(status, 200);
    assert!(!plain.contains("<noscript>"), "{plain}");
    assert!(plain.contains("a.txt"), "{plain}");

    // A `?view` page: the shell links to `?raw`, and `?raw` is the file itself.
    let res = srv
        .client
        .get(srv.at(&format!("{base}/a.txt?view")))
        .header(ACCEPT, "text/html")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let shell = res.text().await.unwrap();
    assert!(shell.contains(noscript), "{shell}");
    assert_eq!(
        raw(srv, &format!("{base}/a.txt?raw")).await,
        (200, "file bytes".to_string())
    );
}

#[tokio::test]
async fn the_shell_links_to_the_plain_version() {
    let srv = common::spawn(|_| {}).await;
    srv.write("sub/a.txt", b"x");
    srv.write("a.txt", b"file bytes");
    assert_shell_links_to_plain(&srv, "").await;
}

#[tokio::test]
async fn the_shell_links_to_the_plain_version_under_a_path_prefix() {
    let srv = common::spawn(|c| {
        c.path_prefix = serv::prefix::PathPrefix::parse("/files").unwrap();
    })
    .await;
    srv.write("sub/a.txt", b"x");
    srv.write("a.txt", b"file bytes");
    assert_shell_links_to_plain(&srv, "/files").await;
}
