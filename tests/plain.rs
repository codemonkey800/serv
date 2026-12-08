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
