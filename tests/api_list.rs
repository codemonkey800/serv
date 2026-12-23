mod common;

use serde_json::Value;

async fn list(srv: &common::TestServer, query: &str) -> (u16, Value) {
    let res = srv.get(&format!("/__serv/api/list{query}")).await;
    let status = res.status().as_u16();
    assert!(
        res.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("application/json"),
        "{query}"
    );
    (status, res.json().await.unwrap())
}

fn names(body: &Value) -> Vec<String> {
    body["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap().to_string())
        .collect()
}

fn entry<'a>(body: &'a Value, name: &str) -> &'a Value {
    body["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["name"] == name)
        .unwrap_or_else(|| panic!("no entry {name} in {body}"))
}

// ---------- shape and order ----------

#[tokio::test]
async fn listing_shape() {
    let srv = common::spawn(|_| {}).await;
    srv.write("pics/photo.jpg", b"12345");
    srv.mkdir("pics/sub");
    let (status, body) = list(&srv, "?path=/pics/").await;
    assert_eq!(status, 200);
    assert_eq!(body["path"], "/pics/");
    assert_eq!(body["parent"], "/");
    assert_eq!(body["writable"], false);

    let photo = entry(&body, "photo.jpg");
    assert_eq!(photo["path"], "/pics/photo.jpg");
    assert_eq!(photo["kind"], "image");
    assert_eq!(photo["mime"], "image/jpeg");
    assert_eq!(photo["size"], 5);
    assert_eq!(photo["isDir"], false);
    assert_eq!(photo["isSymlink"], false);
    assert_eq!(photo["hidden"], false);
    let mtime = photo["mtime"].as_u64().unwrap();
    let expected = std::fs::metadata(srv.path("pics/photo.jpg"))
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    assert_eq!(mtime, expected);

    let sub = entry(&body, "sub");
    assert_eq!(sub["path"], "/pics/sub/");
    assert_eq!(sub["kind"], "directory");
    assert_eq!(sub["size"], 0);
    assert_eq!(sub["isDir"], true);

    let keys: Vec<&String> = photo.as_object().unwrap().keys().collect();
    for k in [
        "name",
        "path",
        "kind",
        "mime",
        "size",
        "mtime",
        "isDir",
        "isSymlink",
        "hidden",
    ] {
        assert!(photo.get(k).is_some(), "missing {k} in {keys:?}");
    }
}

#[tokio::test]
async fn folders_first_then_natural_case_insensitive() {
    let srv = common::spawn(|_| {}).await;
    for f in ["img10.png", "img2.png", "Img1.png", "b.txt", "A.txt"] {
        srv.write(f, b"x");
    }
    srv.mkdir("zdir");
    srv.mkdir("Adir");
    srv.mkdir("dir10");
    srv.mkdir("dir9");
    let (status, body) = list(&srv, "").await;
    assert_eq!(status, 200);
    assert_eq!(
        names(&body),
        [
            "Adir",
            "dir9",
            "dir10",
            "zdir",
            "A.txt",
            "b.txt",
            "Img1.png",
            "img2.png",
            "img10.png"
        ]
    );
}

#[tokio::test]
async fn root_has_null_parent_and_writable_mirrors_write() {
    let srv = common::spawn(|_| {}).await;
    let (_, body) = list(&srv, "?path=/").await;
    assert_eq!(body["path"], "/");
    assert!(body["parent"].is_null());
    let (_, body) = list(&srv, "").await;
    assert!(body["parent"].is_null());
    assert_eq!(body["writable"], false);

    let srv = common::spawn(|c| c.write = true).await;
    srv.mkdir("a/b");
    let (_, body) = list(&srv, "").await;
    assert_eq!(body["writable"], true);
    let (_, body) = list(&srv, "?path=/a/b/").await;
    assert_eq!(body["parent"], "/a/");
    // Without the trailing slash the path still names the folder.
    let (_, body) = list(&srv, "?path=/a/b").await;
    assert_eq!(body["path"], "/a/b/");
}

#[tokio::test]
async fn encoded_path_values_decode_once() {
    let srv = common::spawn(|_| {}).await;
    srv.write("sub dir/a&b.txt", b"x");
    let (status, body) = list(&srv, "?path=/sub%20dir/").await;
    assert_eq!(status, 200);
    assert_eq!(body["path"], "/sub dir/");
    assert_eq!(entry(&body, "a&b.txt")["path"], "/sub dir/a&b.txt");
    let (status, _) = list(&srv, "?path=/sub+dir/").await;
    assert_eq!(status, 200);
}

// ---------- dotfiles ----------

#[tokio::test]
async fn hidden_off_and_on() {
    let srv = common::spawn(|_| {}).await;
    srv.write(".env", b"x");
    srv.mkdir(".git");
    srv.write("visible.txt", b"x");
    let (_, body) = list(&srv, "").await;
    assert_eq!(names(&body), ["visible.txt"]);
    let (_, body) = list(&srv, "?hidden=0").await;
    assert_eq!(names(&body), ["visible.txt"]);
    let (_, body) = list(&srv, "?hidden=1").await;
    assert_eq!(names(&body), [".git", ".env", "visible.txt"]);
    assert_eq!(entry(&body, ".env")["hidden"], true);
    assert_eq!(entry(&body, "visible.txt")["hidden"], false);
}

#[tokio::test]
async fn no_dotfiles_never_lists_them() {
    let srv = common::spawn(|c| c.dotfiles = false).await;
    srv.write(".env", b"x");
    srv.write(".hidden/inner.txt", b"x");
    srv.write("visible.txt", b"x");
    let (_, body) = list(&srv, "?hidden=1").await;
    assert_eq!(names(&body), ["visible.txt"]);
    let (status, body) = list(&srv, "?path=/.hidden/&hidden=1").await;
    assert_eq!(status, 404);
    assert_eq!(body["error"], "not_found");
}

// ---------- symlinks ----------

#[cfg(unix)]
#[tokio::test]
async fn symlink_inside_root_is_listed() {
    let srv = common::spawn(|_| {}).await;
    srv.write("real/file.txt", b"hello");
    std::os::unix::fs::symlink(srv.path("real/file.txt"), srv.path("link.txt")).unwrap();
    std::os::unix::fs::symlink(srv.path("real"), srv.path("linkdir")).unwrap();
    let (_, body) = list(&srv, "").await;
    let link = entry(&body, "link.txt");
    assert_eq!(link["isSymlink"], true);
    assert_eq!(link["size"], 5);
    assert_eq!(link["isDir"], false);
    let linkdir = entry(&body, "linkdir");
    assert_eq!(linkdir["isSymlink"], true);
    assert_eq!(linkdir["isDir"], true);
    assert_eq!(linkdir["path"], "/linkdir/");
    assert_eq!(entry(&body, "real")["isSymlink"], false);
    assert_eq!(link["linkTarget"], "/real/file.txt");
    assert_eq!(linkdir["linkTarget"], "/real/");
    assert!(entry(&body, "real").get("linkTarget").is_none());
}

#[cfg(unix)]
#[tokio::test]
async fn link_target_is_the_final_root_relative_path() {
    use std::os::unix::fs::symlink;
    let srv = common::spawn(|_| {}).await;
    srv.write("real/file.txt", b"hello");
    srv.mkdir("a");
    symlink("real/file.txt", srv.path("rel")).unwrap();
    symlink("../real/file.txt", srv.path("a/l")).unwrap();
    symlink("b", srv.path("a_link")).unwrap();
    symlink("real/file.txt", srv.path("b")).unwrap();
    let (_, body) = list(&srv, "").await;
    assert_eq!(entry(&body, "rel")["linkTarget"], "/real/file.txt");
    assert_eq!(entry(&body, "a_link")["linkTarget"], "/real/file.txt");
    let (_, body) = list(&srv, "?path=/a/").await;
    assert_eq!(entry(&body, "l")["linkTarget"], "/real/file.txt");
}

#[cfg(unix)]
#[tokio::test]
async fn link_target_is_carried_by_the_folder_json_route() {
    let srv = common::spawn(|_| {}).await;
    srv.write("real/file.txt", b"hello");
    std::os::unix::fs::symlink(srv.path("real/file.txt"), srv.path("link.txt")).unwrap();
    let res = srv
        .client
        .get(srv.at("/"))
        .header("accept", "application/json")
        .send()
        .await
        .unwrap();
    let body: Value = res.json().await.unwrap();
    assert_eq!(entry(&body, "link.txt")["linkTarget"], "/real/file.txt");
    assert!(entry(&body, "real").get("linkTarget").is_none());
}

#[cfg(unix)]
#[tokio::test]
async fn link_target_is_withheld_for_dot_paths_without_dotfiles() {
    let srv = common::spawn(|_| {}).await;
    srv.write(".secret/key.txt", b"k");
    std::os::unix::fs::symlink(srv.path(".secret/key.txt"), srv.path("to_dot")).unwrap();
    let (_, body) = list(&srv, "").await;
    assert_eq!(entry(&body, "to_dot")["linkTarget"], "/.secret/key.txt");

    let srv = common::spawn(|c| c.dotfiles = false).await;
    srv.write(".secret/key.txt", b"k");
    std::os::unix::fs::symlink(srv.path(".secret/key.txt"), srv.path("to_dot")).unwrap();
    let (_, body) = list(&srv, "").await;
    let link = entry(&body, "to_dot");
    assert_eq!(link["isSymlink"], true);
    assert!(link.get("linkTarget").is_none());
}

/// A tree with a hidden file at the root, a hidden folder holding a visible file, and a hidden
/// file two levels down.
fn hide_tree(srv: &common::TestServer) {
    srv.write("a.log", b"x");
    srv.write("node_modules/pkg/index.js", b"x");
    srv.write("docs/deep/b.LOG", b"x");
    srv.write("docs/deep/c.txt", b"x");
    srv.write("docs/shown.txt", b"x");
    srv.write(".env", b"x");
    srv.write("visible.txt", b"x");
}

fn hide_logs_and_modules(c: &mut serv::config::Config) {
    c.hide = vec!["*.log".parse().unwrap(), "node_modules".parse().unwrap()];
}

#[tokio::test]
async fn hidden_names_are_never_listed() {
    let srv = common::spawn(hide_logs_and_modules).await;
    hide_tree(&srv);
    for hidden in ["", "&hidden=1"] {
        let (_, body) = list(&srv, &format!("?path=/{hidden}")).await;
        let want: &[&str] = if hidden.is_empty() {
            &["docs", "visible.txt"]
        } else {
            &["docs", ".env", "visible.txt"]
        };
        assert_eq!(names(&body), want, "{hidden}");
        let (_, body) = list(&srv, &format!("?path=/docs/deep/{hidden}")).await;
        assert_eq!(names(&body), ["c.txt"], "{hidden}");
    }
    let (status, _) = list(&srv, "?path=/node_modules/").await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn hidden_names_are_not_listed_by_the_folder_json_route() {
    let srv = common::spawn(hide_logs_and_modules).await;
    hide_tree(&srv);
    for (path, want) in [
        ("/?hidden=1", vec!["docs", ".env", "visible.txt"]),
        ("/docs/deep/", vec!["c.txt"]),
    ] {
        let res = srv
            .client
            .get(srv.at(path))
            .header("accept", "application/json")
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 200, "{path}");
        let body: Value = res.json().await.unwrap();
        assert_eq!(names(&body), want, "{path}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn link_target_is_withheld_for_hidden_names() {
    let srv = common::spawn(hide_logs_and_modules).await;
    srv.write("node_modules/pkg/index.js", b"x");
    srv.write("docs/b.log", b"x");
    srv.write("docs/c.txt", b"x");
    std::os::unix::fs::symlink(srv.path("node_modules/pkg/index.js"), srv.path("to_mod")).unwrap();
    std::os::unix::fs::symlink(srv.path("docs/b.log"), srv.path("to_log")).unwrap();
    std::os::unix::fs::symlink(srv.path("docs/c.txt"), srv.path("to_c")).unwrap();
    let (_, body) = list(&srv, "").await;
    for name in ["to_mod", "to_log"] {
        let link = entry(&body, name);
        assert_eq!(link["isSymlink"], true, "{name}");
        assert!(link.get("linkTarget").is_none(), "{name}");
    }
    assert_eq!(entry(&body, "to_c")["linkTarget"], "/docs/c.txt");
}

#[cfg(unix)]
#[tokio::test]
async fn escaping_symlink_is_omitted_unless_followed() {
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.txt"), b"TOP").unwrap();
    let srv = common::spawn(|_| {}).await;
    srv.write("ok.txt", b"x");
    std::os::unix::fs::symlink(outside.path().join("secret.txt"), srv.path("out.txt")).unwrap();
    std::os::unix::fs::symlink(outside.path(), srv.path("outdir")).unwrap();
    let (_, body) = list(&srv, "").await;
    assert_eq!(names(&body), ["ok.txt"]);
    let (status, body) = list(&srv, "?path=/outdir/").await;
    assert_eq!(status, 403);
    assert_eq!(body["error"], "forbidden");

    let srv = common::spawn(|c| c.follow_external_symlinks = true).await;
    std::os::unix::fs::symlink(outside.path().join("secret.txt"), srv.path("out.txt")).unwrap();
    let (_, body) = list(&srv, "").await;
    assert_eq!(names(&body), ["out.txt"]);
    assert_eq!(entry(&body, "out.txt")["isSymlink"], true);
    assert!(entry(&body, "out.txt").get("linkTarget").is_none());
}

#[tokio::test]
async fn readme_candidates_are_listed_like_any_file() {
    let srv = common::spawn(|_| {}).await;
    for name in ["README.md", "readme.markdown", "README.txt", "README"] {
        srv.write(&format!("docs/{name}"), b"# hi");
    }
    let (status, body) = list(&srv, "?path=/docs/").await;
    assert_eq!(status, 200);
    for (name, kind) in [
        ("README.md", "markdown"),
        ("readme.markdown", "markdown"),
        ("README.txt", "text"),
        ("README", "text"),
    ] {
        assert_eq!(entry(&body, name)["kind"], kind, "{name}");
    }
    assert_eq!(names(&body).len(), 4);
}

#[cfg(unix)]
#[tokio::test]
async fn escaping_readme_symlink_is_omitted_unless_followed() {
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("README.md"), b"# secret").unwrap();
    let srv = common::spawn(|_| {}).await;
    srv.write("ok.txt", b"x");
    std::os::unix::fs::symlink(outside.path().join("README.md"), srv.path("README.md")).unwrap();
    let (_, body) = list(&srv, "").await;
    assert_eq!(names(&body), ["ok.txt"]);

    let srv = common::spawn(|c| c.follow_external_symlinks = true).await;
    std::os::unix::fs::symlink(outside.path().join("README.md"), srv.path("README.md")).unwrap();
    let (_, body) = list(&srv, "").await;
    assert_eq!(names(&body), ["README.md"]);
    assert_eq!(entry(&body, "README.md")["isSymlink"], true);
}

#[cfg(unix)]
#[tokio::test]
async fn broken_symlink_is_omitted() {
    let srv = common::spawn(|_| {}).await;
    srv.write("ok.txt", b"x");
    std::os::unix::fs::symlink(srv.path("missing.txt"), srv.path("broken.txt")).unwrap();
    std::os::unix::fs::symlink(srv.path("loop2"), srv.path("loop1")).unwrap();
    std::os::unix::fs::symlink(srv.path("loop1"), srv.path("loop2")).unwrap();
    let (status, body) = list(&srv, "").await;
    assert_eq!(status, 200);
    assert_eq!(names(&body), ["ok.txt"]);
}

// ---------- bad paths ----------

#[tokio::test]
async fn file_path_is_bad_request() {
    let srv = common::spawn(|_| {}).await;
    srv.write("a.txt", b"x");
    let (status, body) = list(&srv, "?path=/a.txt").await;
    assert_eq!(status, 400);
    assert_eq!(body["error"], "bad_request");
    assert!(body["message"].is_string());
}

#[tokio::test]
async fn missing_folder_is_not_found() {
    let srv = common::spawn(|_| {}).await;
    let (status, body) = list(&srv, "?path=/nope/").await;
    assert_eq!(status, 404);
    assert_eq!(body["error"], "not_found");
}

#[tokio::test]
async fn show_dir_false_hides_listing() {
    let srv = common::spawn(|c| c.show_dir = false).await;
    srv.write("private/secret.txt", b"shh");
    assert_eq!(srv.get("/private/").await.status().as_u16(), 404);
    for q in ["?path=/private/", "", "?path=/"] {
        let (status, body) = list(&srv, q).await;
        assert_eq!(status, 404, "{q}");
        assert_eq!(body["error"], "not_found", "{q}");
        assert!(!body.to_string().contains("secret"), "{q}");
    }
}

#[tokio::test]
async fn traversal_is_rejected() {
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.txt"), b"TOP").unwrap();
    let srv = common::spawn(|_| {}).await;
    srv.mkdir("a");
    let dir = outside.path().file_name().unwrap().to_str().unwrap();
    for q in [
        "?path=..".to_string(),
        "?path=/../".to_string(),
        format!("?path=/../{dir}/"),
        format!("?path=/a/../../{dir}/"),
        format!("?path=/%2e%2e/{dir}/"),
        format!("?path=%2F..%2F{dir}%2F"),
        "?path=/a/%00/".to_string(),
        "?path=/../../../../../../etc/".to_string(),
    ] {
        let (status, body) = list(&srv, &q).await;
        assert!(status == 400 || status == 404, "{q}: {status}");
        assert!(body["error"].is_string(), "{q}");
        assert!(body.get("entries").is_none(), "{q}");
    }
}

// ---------- folder JSON via the raw route ----------

#[tokio::test]
async fn folder_accept_json_matches_api() {
    let srv = common::spawn(|_| {}).await;
    srv.write("pics/b.png", b"x");
    srv.write("pics/a.png", b"xy");
    srv.write("pics/.dot", b"x");
    srv.mkdir("pics/sub");
    let raw = |q: &'static str| {
        let srv = &srv;
        async move {
            let res = srv
                .client
                .get(srv.at(&format!("/pics/{q}")))
                .header("accept", "application/json")
                .send()
                .await
                .unwrap();
            assert_eq!(res.status(), 200);
            res.json::<Value>().await.unwrap()
        }
    };
    let (_, api) = list(&srv, "?path=/pics/").await;
    assert_eq!(raw("").await, api);
    let (_, api_hidden) = list(&srv, "?path=/pics/&hidden=1").await;
    assert_eq!(raw("?hidden=1").await, api_hidden);
    assert_ne!(api, api_hidden);
}

// ---------- large folders ----------

#[tokio::test]
async fn ten_thousand_files_list_completely() {
    let srv = common::spawn(|_| {}).await;
    srv.mkdir("big");
    for i in 0..10_000 {
        std::fs::write(srv.path(&format!("big/f{i}.txt")), b"").unwrap();
    }
    let (status, body) = list(&srv, "?path=/big/").await;
    assert_eq!(status, 200);
    let names = names(&body);
    assert_eq!(names.len(), 10_000);
    let expected: Vec<String> = (0..10_000).map(|i| format!("f{i}.txt")).collect();
    assert_eq!(names, expected);
}

// ---------- info ----------

async fn info(srv: &common::TestServer) -> Value {
    let res = srv.get("/__serv/api/info").await;
    assert_eq!(res.status(), 200);
    res.json().await.unwrap()
}

#[tokio::test]
async fn info_defaults() {
    let srv = common::spawn(|_| {}).await;
    let body = info(&srv).await;
    assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));
    let root_name = srv.root_path().file_name().unwrap().to_str().unwrap();
    assert_eq!(body["rootName"], root_name);
    assert_eq!(body["writable"], false);
    assert_eq!(body["auth"], false);
    assert_eq!(body["tls"], false);
    assert_eq!(body["liveReload"], false);
    assert_eq!(body["thumbs"], true);
    assert_eq!(body["readme"], true);
    assert_eq!(body["ffmpeg"], which::which("ffmpeg").is_ok());
    // Loopback binds have no LAN URLs, just like the banner.
    assert_eq!(body["lanUrls"], serde_json::json!([]));
    assert!(body["maxUpload"].is_null());
    assert_eq!(body["uploadExpiry"], 86_400);
}

#[tokio::test]
async fn info_reflects_flags() {
    let srv = common::spawn(|c| {
        c.write = true;
        c.live_reload = true;
        c.thumbs = false;
        c.readme = false;
        c.max_upload = Some("2M".into());
        c.upload_expiry = Some("7d".into());
        c.username = Some("u".into());
        c.password = Some("p".into());
    })
    .await;
    let res = srv
        .client
        .get(srv.at("/__serv/api/info"))
        .basic_auth("u", Some("p"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["writable"], true);
    assert_eq!(body["auth"], true);
    assert_eq!(body["liveReload"], true);
    assert_eq!(body["thumbs"], false);
    assert_eq!(body["readme"], false);
    assert_eq!(body["maxUpload"], 2 * 1024 * 1024);
    assert_eq!(body["uploadExpiry"], 604_800);
}

#[tokio::test]
async fn info_tls() {
    let certs = tempfile::tempdir().unwrap();
    let ck = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    let cert_pem = ck.cert.pem();
    let cert_path = certs.path().join("cert.pem");
    let key_path = certs.path().join("key.pem");
    std::fs::write(&cert_path, &cert_pem).unwrap();
    std::fs::write(&key_path, ck.signing_key.serialize_pem()).unwrap();
    let srv = common::spawn(|c| {
        c.tls = true;
        c.cert = cert_path.clone();
        c.key = key_path.clone();
    })
    .await;
    let client = reqwest::Client::builder()
        .tls_certs_only([reqwest::Certificate::from_pem(cert_pem.as_bytes()).unwrap()])
        .build()
        .unwrap();
    let res = client.get(srv.at("/__serv/api/info")).send().await.unwrap();
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["tls"], true);
}

#[tokio::test]
async fn info_lan_urls_match_banner() {
    let srv = common::spawn(|c| c.address = vec!["0.0.0.0".parse().unwrap()]).await;
    let port: u16 = srv.url.rsplit(':').next().unwrap().parse().unwrap();
    // Connect over loopback; the server listens on every interface.
    let res = srv
        .client
        .get(format!("http://127.0.0.1:{port}/__serv/api/info"))
        .send()
        .await
        .unwrap();
    let body: Value = res.json().await.unwrap();
    let mut cfg = serv::config::Config::for_root(srv.root_path());
    cfg.address = vec!["0.0.0.0".parse().unwrap()];
    let expected = serv::banner::lan_urls(&cfg, port);
    assert_eq!(body["lanUrls"], serde_json::json!(expected));
    for u in body["lanUrls"].as_array().unwrap() {
        assert!(u.as_str().unwrap().ends_with(&format!(":{port}")));
    }
}

// ---------- can: the caller's operations ----------

async fn raw_json(srv: &common::TestServer, path: &str) -> Value {
    let res = srv
        .client
        .get(srv.at(path))
        .header("accept", "application/json")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    res.json().await.unwrap()
}

#[tokio::test]
async fn listing_can_defaults_to_read() {
    let srv = common::spawn(|_| {}).await;
    let (_, body) = list(&srv, "").await;
    assert_eq!(body["can"], serde_json::json!(["read"]));
    assert_eq!(body["writable"], false);
    // `can` sits between `parent` and `writable`, and `entries` stays last.
    let res = srv.get("/__serv/api/list").await;
    let text = res.text().await.unwrap();
    let at = |k: &str| {
        text.find(&format!("\"{k}\":"))
            .unwrap_or_else(|| panic!("missing {k}"))
    };
    let order = ["path", "parent", "can", "writable", "entries"].map(at);
    assert!(order.windows(2).all(|w| w[0] < w[1]), "key order: {text}");
}

#[tokio::test]
async fn listing_can_follows_the_switches() {
    let srv = common::spawn(|c| c.allow_upload = true).await;
    srv.mkdir("d");
    let (_, body) = list(&srv, "").await;
    assert_eq!(body["can"], serde_json::json!(["read", "upload"]));
    assert_eq!(body["writable"], true);
    let (_, body) = list(&srv, "?path=/d/").await;
    assert_eq!(body["can"], serde_json::json!(["read", "upload"]));
    assert_eq!(body["writable"], true);

    let srv = common::spawn(|c| c.allow_delete = true).await;
    let (_, body) = list(&srv, "").await;
    assert_eq!(body["can"], serde_json::json!(["read", "delete"]));

    let srv = common::spawn(|c| c.write = true).await;
    let (_, body) = list(&srv, "").await;
    assert_eq!(
        body["can"],
        serde_json::json!(["read", "upload", "mkdir", "rename", "delete", "edit"])
    );
    assert_eq!(body["writable"], true);
}

#[tokio::test]
async fn folder_accept_json_carries_can() {
    let srv = common::spawn(|c| c.allow_upload = true).await;
    srv.mkdir("d");
    let body = raw_json(&srv, "/d/").await;
    assert_eq!(body["can"], serde_json::json!(["read", "upload"]));
    assert_eq!(body["writable"], true);
    let (_, api) = list(&srv, "?path=/d/").await;
    assert_eq!(body, api);
}

#[tokio::test]
async fn info_can_and_writable_follow_the_switches() {
    let srv = common::spawn(|_| {}).await;
    let body = info(&srv).await;
    assert_eq!(body["can"], serde_json::json!(["read"]));
    assert_eq!(body["writable"], false);

    let srv = common::spawn(|c| c.allow_upload = true).await;
    let body = info(&srv).await;
    assert_eq!(body["can"], serde_json::json!(["read", "upload"]));
    assert_eq!(body["writable"], true);

    let srv = common::spawn(|c| c.write = true).await;
    let body = info(&srv).await;
    assert_eq!(
        body["can"],
        serde_json::json!(["read", "upload", "mkdir", "rename", "delete", "edit"])
    );
    assert_eq!(body["writable"], true);
}

#[tokio::test]
async fn signed_in_listing_shows_the_switches() {
    let srv = common::spawn(|c| {
        c.allow_rename = true;
        c.username = Some("u".into());
        c.password = Some("p".into());
    })
    .await;
    let res = srv
        .client
        .get(srv.at("/__serv/api/list"))
        .basic_auth("u", Some("p"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["can"], serde_json::json!(["read", "rename"]));
    assert_eq!(body["writable"], true);
    let res = srv
        .client
        .get(srv.at("/__serv/api/info"))
        .basic_auth("u", Some("p"))
        .send()
        .await
        .unwrap();
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["can"], serde_json::json!(["read", "rename"]));
    assert_eq!(body["writable"], true);
}

// ---------- can: per-folder rules ----------

use serv::access::Op;

/// A server whose uploads are allowed only in `inbox` (with `inbox/sub`, `other` beside it).
async fn inbox_only(f: impl FnOnce(&mut serv::config::Config)) -> common::TestServer {
    common::spawn(|c| {
        for d in ["inbox/sub", "other", "trash"] {
            std::fs::create_dir_all(c.root.join(d)).unwrap();
        }
        c.allow_dirs.push((Op::Upload, "inbox".into()));
        f(c);
    })
    .await
}

async fn assert_inbox_values(srv: &common::TestServer, auth: Option<(&str, &str)>) {
    let get = |path: String| {
        let mut req = srv.client.get(srv.at(&path));
        if let Some((u, p)) = auth {
            req = req.basic_auth(u, Some(p));
        }
        req
    };
    let read = serde_json::json!(["read"]);
    let up = serde_json::json!(["read", "upload"]);
    for (q, can) in [
        ("", &read),
        ("?path=/other/", &read),
        ("?path=/inbox/", &up),
        ("?path=/inbox/sub/", &up),
    ] {
        let body: Value = get(format!("/__serv/api/list{q}"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(&body["can"], can, "{q}");
        assert_eq!(body["writable"], *can != read, "{q}");
    }
    for (p, can) in [
        ("/", &read),
        ("/other/", &read),
        ("/inbox/", &up),
        ("/inbox/sub/", &up),
    ] {
        let body: Value = get(p.to_string())
            .header("accept", "application/json")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(&body["can"], can, "{p}");
        assert_eq!(body["writable"], *can != read, "{p}");
    }
    let info: Value = get("/__serv/api/info".into())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(info["can"], read);
    assert_eq!(info["writable"], true);
}

#[tokio::test]
async fn listing_can_is_per_folder() {
    let srv = inbox_only(|_| {}).await;
    assert_inbox_values(&srv, None).await;
}

#[tokio::test]
async fn listing_can_is_per_folder_when_signed_in() {
    let srv = inbox_only(|c| {
        c.username = Some("u".into());
        c.password = Some("p".into());
    })
    .await;
    assert_inbox_values(&srv, Some(("u", "p"))).await;
}

#[tokio::test]
async fn listing_can_stacks_a_bare_switch_and_a_folder() {
    let srv = common::spawn(|c| {
        std::fs::create_dir_all(c.root.join("trash")).unwrap();
        c.allow_upload = true;
        c.allow_dirs.push((Op::Delete, "trash".into()));
    })
    .await;
    let (_, body) = list(&srv, "?path=/trash/").await;
    assert_eq!(body["can"], serde_json::json!(["read", "upload", "delete"]));
    let (_, body) = list(&srv, "").await;
    assert_eq!(body["can"], serde_json::json!(["read", "upload"]));
}

#[cfg(unix)]
#[tokio::test]
async fn listing_can_checks_a_link_at_both_ends() {
    let srv = inbox_only(|_| {}).await;
    std::os::unix::fs::symlink(srv.path("other"), srv.path("inbox/out")).unwrap();
    std::os::unix::fs::symlink(srv.path("inbox"), srv.path("other/in")).unwrap();
    let read = serde_json::json!(["read"]);
    let (_, body) = list(&srv, "?path=/inbox/out/").await;
    assert_eq!(body["can"], read);
    let (_, body) = list(&srv, "?path=/other/in/").await;
    assert_eq!(body["can"], read);
    let (_, body) = list(&srv, "?path=/inbox/").await;
    assert_eq!(body["can"], serde_json::json!(["read", "upload"]));
}

#[cfg(unix)]
#[tokio::test]
async fn listing_can_is_read_only_in_an_external_folder() {
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("f.txt"), b"x").unwrap();
    let srv = common::spawn(|c| {
        c.follow_external_symlinks = true;
        c.write = true;
    })
    .await;
    std::os::unix::fs::symlink(outside.path(), srv.path("outdir")).unwrap();
    let (_, body) = list(&srv, "").await;
    assert_eq!(
        body["can"],
        serde_json::json!(["read", "upload", "mkdir", "rename", "delete", "edit"])
    );
    let (status, body) = list(&srv, "?path=/outdir/").await;
    assert_eq!(status, 200);
    assert_eq!(body["can"], serde_json::json!(["read"]));
    assert_eq!(body["writable"], false);
}

// ---------- the per-folder entry bound ----------

async fn bounded() -> common::TestServer {
    common::spawn(|c| c.conn_limits.max_dir_children = 3).await
}

fn assert_too_many(status: u16, body: &Value, what: &str) {
    assert_eq!(status, 507, "{what}");
    assert_eq!(body["error"], "too_many_entries", "{what}");
    assert_eq!(
        body["message"], "the folder has more than 3 entries",
        "{what}"
    );
}

#[tokio::test]
async fn a_folder_at_the_bound_lists_and_one_over_is_507() {
    let srv = bounded().await;
    for f in ["a", "b", "c"] {
        srv.write(&format!("big/{f}"), b"x");
    }
    let (status, body) = list(&srv, "?path=/big/").await;
    assert_eq!(status, 200);
    assert_eq!(names(&body), ["a", "b", "c"]);

    srv.write("big/d", b"x");
    let (status, body) = list(&srv, "?path=/big/").await;
    assert_too_many(status, &body, "api list");
}

#[tokio::test]
async fn hidden_names_count_towards_the_bound() {
    let srv = bounded().await;
    for f in ["a", "b", "c", ".dot"] {
        srv.write(&format!("big/{f}"), b"x");
    }
    let (status, body) = list(&srv, "?path=/big/").await;
    assert_too_many(status, &body, "hidden=0");
}

#[tokio::test]
async fn every_folder_listing_route_answers_the_same_507() {
    let srv = bounded().await;
    for f in ["a", "b", "c", "d"] {
        srv.write(&format!("big/{f}"), b"x");
    }
    for q in ["", "?raw", "?simple"] {
        let res = srv
            .client
            .get(srv.at(&format!("/big/{q}")))
            .header("accept", "application/json")
            .send()
            .await
            .unwrap();
        let status = res.status().as_u16();
        let body: Value = res.json().await.unwrap();
        assert_too_many(status, &body, q);
    }
    // `?raw` and `?simple` without the JSON `Accept` header too.
    for q in ["?raw", "?simple"] {
        let res = srv.get(&format!("/big/{q}")).await;
        let status = res.status().as_u16();
        let body: Value = res.json().await.unwrap();
        assert_too_many(status, &body, q);
    }
}

#[tokio::test]
async fn the_parent_of_an_oversized_folder_still_lists_it() {
    let srv = bounded().await;
    for f in ["a", "b", "c", "d"] {
        srv.write(&format!("big/{f}"), b"x");
    }
    let (status, body) = list(&srv, "?path=/").await;
    assert_eq!(status, 200);
    assert_eq!(names(&body), ["big"]);
    assert_eq!(entry(&body, "big")["isDir"], true);
}
