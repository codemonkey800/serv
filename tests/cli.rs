use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use serv::cli::Cli;
use serv::config::{Config, DEFAULT_ROBOTS, default_root_in, parse_size};

/// Clap reads SERV_* env vars, so every parse holds this lock and env changes happen under it.
static ENV: Mutex<()> = Mutex::new(());

const ENV_VARS: [&str; 3] = ["SERV_USERNAME", "SERV_PASSWORD", "SERV_CACHE_DIR"];

fn lock() -> MutexGuard<'static, ()> {
    ENV.lock().unwrap_or_else(|e| e.into_inner())
}

fn try_parse_env(args: &[&str], env: &[(&str, &str)]) -> Result<Config, clap::Error> {
    let _g = lock();
    // SAFETY: every env access in this test binary happens while holding `ENV`.
    unsafe {
        for k in ENV_VARS {
            std::env::remove_var(k);
        }
        for (k, v) in env {
            std::env::set_var(k, v);
        }
    }
    let res = Cli::try_parse_from(std::iter::once("serv").chain(args.iter().copied()));
    unsafe {
        for (k, _) in env {
            std::env::remove_var(k);
        }
    }
    res.map(Config::from_args)
}

fn parse(args: &[&str]) -> Config {
    try_parse_env(args, &[]).unwrap_or_else(|e| panic!("{args:?}: {e}"))
}

fn parse_err(args: &[&str]) -> clap::Error {
    match try_parse_env(args, &[]) {
        Ok(_) => panic!("{args:?} should not parse"),
        Err(e) => e,
    }
}

#[test]
fn defaults() {
    let c = parse(&[]);
    assert_eq!(c.port, None);
    assert_eq!(c.address, IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    assert!(c.show_dir);
    assert!(c.index);
    assert!(!c.gzip && !c.brotli);
    assert!(c.compress);
    assert_eq!(c.ext, "html");
    assert!(!c.silent);
    assert_eq!(c.cors, None);
    assert_eq!(c.open, None);
    assert_eq!(c.cache, None);
    assert!(!c.utc && !c.log_ip);
    assert_eq!(c.proxy, None);
    assert_eq!(c.spa, None);
    assert_eq!(c.username, None);
    assert_eq!(c.password, None);
    assert!(!c.tls);
    assert_eq!(c.cert, PathBuf::from("cert.pem"));
    assert_eq!(c.key, PathBuf::from("key.pem"));
    assert_eq!(c.robots, None);
    assert!(c.dotfiles);
    assert_eq!(c.mimetypes, None);
    assert!(!c.live_reload);
    assert!(!c.write && !c.unsafe_open_write);
    assert!(!c.webdav);
    assert_eq!(c.max_upload, None);
    assert_eq!(c.max_upload_bytes(), None);
    assert!(!c.follow_external_symlinks);
    assert!(c.cache_dir.ends_with("serv") || c.cache_dir.ends_with("serv-cache"));
    assert!(c.thumbs && c.qr);
}

#[test]
fn root_path() {
    assert_eq!(parse(&["some/dir"]).root, PathBuf::from("some/dir"));
}

#[test]
fn default_root_prefers_public() {
    let base = tempfile::tempdir().unwrap();
    assert_eq!(default_root_in(base.path()), base.path());
    std::fs::create_dir(base.path().join("public")).unwrap();
    assert_eq!(default_root_in(base.path()), base.path().join("public"));
}

#[test]
fn port_and_address() {
    assert_eq!(parse(&["-p", "9000"]).port, Some(9000));
    assert_eq!(parse(&["--port", "0"]).port, Some(0));
    parse_err(&["-p", "70000"]);
    assert_eq!(
        parse(&["-a", "127.0.0.1"]).address,
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    );
    assert_eq!(
        parse(&["--address", "::1"]).address,
        "::1".parse::<IpAddr>().unwrap()
    );
    parse_err(&["-a", "localhost"]);
}

#[test]
fn bool_flags_take_values() {
    assert!(!parse(&["-d", "false"]).show_dir);
    assert!(parse(&["-d", "true"]).show_dir);
    assert!(!parse(&["-i", "false"]).index);
    assert!(parse(&["-i", "true"]).index);
    parse_err(&["-d", "nope"]);
}

#[test]
fn switches() {
    let c = parse(&[
        "-g",
        "-b",
        "--no-compress",
        "-s",
        "-U",
        "--log-ip",
        "--no-dotfiles",
        "--live-reload",
        "--write",
        "--unsafe-open-write",
        "--follow-external-symlinks",
        "--no-thumbs",
        "--no-qr",
    ]);
    assert!(c.gzip && c.brotli && !c.compress && c.silent && c.utc && c.log_ip);
    assert!(!c.dotfiles && c.live_reload && c.write && c.unsafe_open_write);
    assert!(c.follow_external_symlinks && !c.thumbs && !c.qr);
    let c = parse(&["--gzip", "--brotli", "--silent", "--utc"]);
    assert!(c.gzip && c.brotli && c.silent && c.utc);
}

#[test]
fn ext() {
    assert_eq!(parse(&["-e", "htm"]).ext, "htm");
    assert_eq!(parse(&["--ext", ".xhtml"]).ext, "xhtml");
}

#[test]
fn cors() {
    assert_eq!(parse(&["--cors"]).cors, Some(vec![]));
    assert_eq!(
        parse(&["--cors=X-Foo, X-Bar"]).cors,
        Some(vec!["X-Foo".to_string(), "X-Bar".to_string()])
    );
    assert_eq!(
        parse(&["--cors=X-Foo"]).cors,
        Some(vec!["X-Foo".to_string()])
    );
}

/// Optional values need `=`, so a following word is the root folder, not the flag's value.
#[test]
fn optional_values_never_swallow_the_root() {
    let c = parse(&["--spa", "dist"]);
    assert_eq!(c.spa.as_deref(), Some("index.html"));
    assert_eq!(c.root, PathBuf::from("dist"));

    let c = parse(&["--cors", "dist"]);
    assert_eq!(c.cors, Some(vec![]));
    assert_eq!(c.root, PathBuf::from("dist"));

    let c = parse(&["-o", "dist"]);
    assert_eq!(c.open.as_deref(), Some("/"));
    assert_eq!(c.root, PathBuf::from("dist"));

    let c = parse(&["-r", "dist"]);
    assert_eq!(c.robots.as_deref(), Some(DEFAULT_ROBOTS));
    assert_eq!(c.root, PathBuf::from("dist"));

    let c = parse(&["--robots", "dist", "-p", "0"]);
    assert_eq!(c.robots.as_deref(), Some(DEFAULT_ROBOTS));
    assert_eq!(c.root, PathBuf::from("dist"));
    assert_eq!(c.port, Some(0));
}

#[test]
fn open() {
    assert_eq!(parse(&["-o"]).open.as_deref(), Some("/"));
    assert_eq!(parse(&["-o=/docs/"]).open.as_deref(), Some("/docs/"));
}

/// http-server's documented `-o [path]` form: a space-separated value starting with `/` is the
/// open path, never the root folder.
#[test]
fn open_space_form_takes_a_slash_path() {
    let c = parse(&["-o", "/docs/"]);
    assert_eq!(c.open.as_deref(), Some("/docs/"));
    assert_eq!(c.root, default_root_in(std::path::Path::new(".")));

    let c = parse(&["-o", "/", "-a", "127.0.0.1"]);
    assert_eq!(c.open.as_deref(), Some("/"));
    assert_eq!(c.root, default_root_in(std::path::Path::new(".")));

    let c = parse(&["site", "-o", "/docs/", "-p", "0"]);
    assert_eq!(c.open.as_deref(), Some("/docs/"));
    assert_eq!(c.root, PathBuf::from("site"));
    assert_eq!(c.port, Some(0));

    // After `--` everything is positional, so `/srv` is the root.
    let c = parse(&["-o", "--", "/srv"]);
    assert_eq!(c.open.as_deref(), Some("/"));
    assert_eq!(c.root, PathBuf::from("/srv"));

    // `-o` ending a short cluster, and after another option's value.
    let c = parse(&["-so", "/docs/"]);
    assert!(c.silent);
    assert_eq!(c.open.as_deref(), Some("/docs/"));

    let c = parse(&["-c", "-1", "-o", "/docs/"]);
    assert_eq!(c.cache, Some(-1));
    assert_eq!(c.open.as_deref(), Some("/docs/"));
}

#[test]
fn cache_seconds() {
    assert_eq!(parse(&["-c", "3600"]).cache, Some(3600));
    assert_eq!(parse(&["-c", "-1"]).cache, Some(-1));
    assert_eq!(parse(&["-c", "0"]).cache, Some(0));
    parse_err(&["-c", "soon"]);
}

#[test]
fn proxy_and_spa() {
    assert_eq!(
        parse(&["-P", "http://localhost:3000"]).proxy.as_deref(),
        Some("http://localhost:3000")
    );
    assert_eq!(
        parse(&["--proxy", "https://x.test"]).proxy.as_deref(),
        Some("https://x.test")
    );
    assert_eq!(parse(&["--spa"]).spa.as_deref(), Some("index.html"));
    assert_eq!(parse(&["--spa=app.html"]).spa.as_deref(), Some("app.html"));
}

#[test]
fn auth_flags_and_env() {
    let c = parse(&["--username", "u", "--password", "p"]);
    assert_eq!(c.username.as_deref(), Some("u"));
    assert_eq!(c.password.as_deref(), Some("p"));
    assert!(c.has_auth());

    let c = try_parse_env(&[], &[("SERV_USERNAME", "eu"), ("SERV_PASSWORD", "ep")]).unwrap();
    assert_eq!(c.username.as_deref(), Some("eu"));
    assert_eq!(c.password.as_deref(), Some("ep"));

    // A flag beats the env var.
    let c = try_parse_env(&["--username", "flag"], &[("SERV_USERNAME", "env")]).unwrap();
    assert_eq!(c.username.as_deref(), Some("flag"));
}

#[test]
fn tls_flags() {
    for flag in ["-S", "--tls", "--ssl"] {
        assert!(parse(&[flag]).tls, "{flag}");
    }
    let c = parse(&["-C", "/x/c.pem", "-K", "/x/k.pem"]);
    assert_eq!(c.cert, PathBuf::from("/x/c.pem"));
    assert_eq!(c.key, PathBuf::from("/x/k.pem"));
    let c = parse(&["--cert", "a.pem", "--key", "b.pem"]);
    assert_eq!(c.cert, PathBuf::from("a.pem"));
    assert_eq!(c.key, PathBuf::from("b.pem"));
}

#[test]
fn robots() {
    assert_eq!(parse(&["-r"]).robots.as_deref(), Some(DEFAULT_ROBOTS));
    assert_eq!(DEFAULT_ROBOTS, "User-agent: *\nDisallow: /");
    assert_eq!(
        parse(&["--robots=User-agent: *\nAllow: /"])
            .robots
            .as_deref(),
        Some("User-agent: *\nAllow: /")
    );
}

#[test]
fn files_and_sizes() {
    assert_eq!(
        parse(&["--mimetypes", "my.types"]).mimetypes,
        Some(PathBuf::from("my.types"))
    );
    let c = parse(&["--max-upload", "500M"]);
    assert_eq!(c.max_upload.as_deref(), Some("500M"));
    assert_eq!(c.max_upload_bytes(), Some(500 << 20));
    assert_eq!(
        parse(&["--cache-dir", "/tmp/thumbs"]).cache_dir,
        PathBuf::from("/tmp/thumbs")
    );
    let c = try_parse_env(&[], &[("SERV_CACHE_DIR", "/tmp/env-cache")]).unwrap();
    assert_eq!(c.cache_dir, PathBuf::from("/tmp/env-cache"));
}

#[test]
fn help_and_version() {
    assert_eq!(
        parse_err(&["-v"]).kind(),
        clap::error::ErrorKind::DisplayVersion
    );
    assert_eq!(
        parse_err(&["--version"]).kind(),
        clap::error::ErrorKind::DisplayVersion
    );
    assert_eq!(
        parse_err(&["-h"]).kind(),
        clap::error::ErrorKind::DisplayHelp
    );
    assert_eq!(
        parse_err(&["--help"]).kind(),
        clap::error::ErrorKind::DisplayHelp
    );
    parse_err(&["--no-such-flag"]);
}

#[test]
fn sizes_parse() {
    assert_eq!(parse_size("0"), Some(0));
    assert_eq!(parse_size("1024"), Some(1024));
    assert_eq!(parse_size("1k"), Some(1024));
    assert_eq!(parse_size("500M"), Some(500 * 1024 * 1024));
    assert_eq!(parse_size("2G"), Some(2 << 30));
    assert_eq!(parse_size("2gb"), Some(2 << 30));
    assert_eq!(parse_size("1T"), Some(1 << 40));
    assert_eq!(parse_size("1.5G"), Some(3 << 29));
    for bad in [
        "",
        "M",
        "lots",
        "5X",
        "-1",
        "1..5G",
        "99999999999999999999T",
    ] {
        assert_eq!(parse_size(bad), None, "{bad:?}");
    }
}

// ---- validate() ----

fn valid(root: &tempfile::TempDir) -> Config {
    Config::for_root(root.path())
}

fn err_of(c: &Config) -> String {
    c.validate()
        .expect_err("should fail validation")
        .to_string()
}

#[test]
fn for_root_validates() {
    let root = tempfile::tempdir().unwrap();
    let c = valid(&root);
    c.validate().unwrap();
    assert_eq!(c.port, Some(0));
    assert!(c.address.is_loopback());
    assert!(c.silent && !c.qr);
}

#[test]
fn validate_missing_root() {
    let root = tempfile::tempdir().unwrap();
    let mut c = valid(&root);
    c.root = root.path().join("missing");
    assert!(err_of(&c).contains("does not exist"));
}

#[test]
fn validate_half_auth() {
    let root = tempfile::tempdir().unwrap();
    let mut c = valid(&root);
    c.username = Some("u".into());
    assert!(err_of(&c).contains("--password"));
    c.username = None;
    c.password = Some("p".into());
    assert!(err_of(&c).contains("--username"));
    c.username = Some("u".into());
    c.validate().unwrap();
}

#[test]
fn validate_tls_files() {
    let root = tempfile::tempdir().unwrap();
    let mut c = valid(&root);
    c.tls = true;
    c.cert = root.path().join("cert.pem");
    c.key = root.path().join("key.pem");
    let e = err_of(&c);
    assert!(e.contains("--cert") && e.contains("cert.pem"), "{e}");
    std::fs::write(&c.cert, "x").unwrap();
    let e = err_of(&c);
    assert!(e.contains("--key") && e.contains("key.pem"), "{e}");
    std::fs::write(&c.key, "x").unwrap();
    c.validate().unwrap();
    // Missing files don't matter without --tls.
    c.tls = false;
    c.cert = root.path().join("nope.pem");
    c.validate().unwrap();
}

#[test]
fn validate_max_upload() {
    let root = tempfile::tempdir().unwrap();
    let mut c = valid(&root);
    c.max_upload = Some("lots".into());
    let e = err_of(&c);
    assert!(e.contains("--max-upload") && e.contains("lots"), "{e}");
    c.max_upload = Some("2G".into());
    c.validate().unwrap();
    assert_eq!(c.max_upload_bytes(), Some(2 << 30));
}

#[test]
fn webdav_flag_parses() {
    assert!(parse(&["--webdav"]).webdav);
}

#[test]
fn validate_webdav_needs_listings() {
    let root = tempfile::tempdir().unwrap();
    let mut c = valid(&root);
    c.webdav = true;
    c.validate().unwrap();

    c.show_dir = false;
    let e = err_of(&c);
    assert!(e.contains("--webdav") && e.contains("-d false"), "{e}");
    assert!(e.contains("PROPFIND"), "{e}");

    c.webdav = false;
    c.validate().unwrap();
}

#[test]
fn validate_open_write() {
    let root = tempfile::tempdir().unwrap();
    let mut c = valid(&root);
    c.write = true;
    c.validate().unwrap(); // loopback is fine

    c.address = IpAddr::V4(Ipv4Addr::UNSPECIFIED);
    let e = err_of(&c);
    assert!(e.contains("--username") && e.contains("--password"), "{e}");
    assert!(e.contains("--unsafe-open-write"), "{e}");

    c.unsafe_open_write = true;
    c.validate().unwrap();

    c.unsafe_open_write = false;
    c.username = Some("u".into());
    c.password = Some("p".into());
    c.validate().unwrap();

    c.write = false;
    c.username = None;
    c.password = None;
    c.validate().unwrap(); // read-only on the LAN is fine
}

// ---- binding ----

#[tokio::test]
async fn port_zero_is_ephemeral() {
    let root = tempfile::tempdir().unwrap();
    let mut c = valid(&root);
    c.port = Some(0);
    let l = serv::server::bind(&c).await.unwrap();
    assert_ne!(l.local_addr().unwrap().port(), 0);
}

#[tokio::test]
async fn explicit_busy_port_fails() {
    let root = tempfile::tempdir().unwrap();
    let busy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut c = valid(&root);
    c.port = Some(busy.local_addr().unwrap().port());
    let err = serv::server::bind(&c).await.unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::AddrInUse);
}

#[tokio::test]
async fn auto_port_walks_to_next_free() {
    let root = tempfile::tempdir().unwrap();
    let busy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let start = busy.local_addr().unwrap().port();
    let end = start.saturating_add(20);
    let c = valid(&root);
    let l = serv::server::bind_first_free(&c, start, end).await.unwrap();
    let got = l.local_addr().unwrap().port();
    assert!(got > start && got <= end, "{got} not in ({start}, {end}]");

    // A fully busy range fails.
    let err = serv::server::bind_first_free(&c, start, start)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::AddrInUse);
}

#[test]
fn package_is_named_serv_cli() {
    assert_eq!(env!("CARGO_PKG_NAME"), "serv-cli");
}

#[test]
fn binary_prints_version() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_serv"))
        .arg("--version")
        .output()
        .unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).unwrap();
    let line = stdout.lines().next().unwrap();
    assert!(line.starts_with("serv "), "{line}");
    assert!(line.contains(env!("CARGO_PKG_VERSION")), "{line}");
}
