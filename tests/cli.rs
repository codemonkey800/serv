use std::net::{Ipv4Addr, Ipv6Addr};
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use serv::access::Scheme;
use serv::cli::Cli;
use serv::config::{
    Config, DEFAULT_ROBOTS, DEFAULT_TRASH_EXPIRY, DEFAULT_UPLOAD_EXPIRY, default_root_in,
    parse_duration, parse_size,
};
use serv::layers::log::LogFormat;
use serv::sort::{SortKey, SortOrder};

mod common;

/// Clap reads SERV_* env vars, so every parse holds this lock and env changes happen under it.
static ENV: Mutex<()> = Mutex::new(());

/// The derived command, without `Cli::command`'s env rules, which read the environment and drop the
/// names of variables that are empty right now. Tests that only inspect args use this one so they
/// don't depend on, or race with, the environment.
fn raw_command() -> clap::Command {
    <Cli as clap::CommandFactory>::command()
}

/// Every variable the command declares, so a new flag's variable is cleared without a list here.
fn env_vars() -> Vec<String> {
    raw_command()
        .get_arguments()
        .filter_map(|a| a.get_env())
        .map(|v| v.to_string_lossy().into_owned())
        .collect()
}

fn lock() -> MutexGuard<'static, ()> {
    ENV.lock().unwrap_or_else(|e| e.into_inner())
}

fn try_parse_env(args: &[&str], env: &[(&str, &str)]) -> Result<Config, clap::Error> {
    let _g = lock();
    let vars = env_vars();
    // SAFETY: every env access in this test binary happens while holding `ENV`.
    unsafe {
        for k in &vars {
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
    assert_eq!(c.address, vec![v4("0.0.0.0"), v6("::")]);
    assert!(c.address_is_default);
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
    assert_eq!(c.log_format, None);
    assert_eq!(c.log_file, None);
    assert_eq!(c.proxy, None);
    assert_eq!(c.spa, None);
    assert_eq!(c.username, None);
    assert_eq!(c.password, None);
    assert!(c.auth.is_empty());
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
    assert_eq!(c.upload_expiry, None);
    assert_eq!(c.upload_expiry(), Duration::from_secs(24 * 60 * 60));
    assert_eq!(c.upload_expiry(), DEFAULT_UPLOAD_EXPIRY);
    assert!(!c.trash);
    assert_eq!(c.trash(), None);
    assert_eq!(c.trash_expiry, None);
    assert_eq!(c.trash_expiry(), Duration::from_secs(30 * 24 * 60 * 60));
    assert_eq!(c.trash_expiry(), DEFAULT_TRASH_EXPIRY);
    assert!(!c.follow_external_symlinks);
    assert!(c.cache_dir.ends_with("serv") || c.cache_dir.ends_with("serv-cache"));
    assert!(c.thumbs && c.qr && c.readme);
    assert!(c.path_prefix.is_empty());
    assert!(!c.random_route);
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
        vec![Ipv4Addr::LOCALHOST.into()]
    );
    assert_eq!(
        parse(&["--address", "::1"]).address,
        vec![Ipv6Addr::LOCALHOST.into()]
    );
    parse_err(&["-a", "localhost"]);
}

fn v4(s: &str) -> serv::bind::BindAddr {
    s.parse::<Ipv4Addr>().unwrap().into()
}

fn v6(s: &str) -> serv::bind::BindAddr {
    s.parse::<Ipv6Addr>().unwrap().into()
}

#[test]
fn address_is_repeatable_and_comma_separated() {
    let want = vec![v4("127.0.0.1"), v6("::1")];
    assert_eq!(parse(&["-a", "127.0.0.1", "-a", "::1"]).address, want);
    assert_eq!(parse(&["-a", "127.0.0.1,::1"]).address, want);
    assert_eq!(parse(&["--address", "127.0.0.1,::1"]).address, want);
    let env = try_parse_env(&[], &[("SERV_ADDRESS", "127.0.0.1,::1")]).unwrap();
    assert_eq!(env.address, want);
}

#[test]
fn a_flag_or_a_variable_clears_address_is_default() {
    assert!(parse(&[]).address_is_default);
    assert!(!parse(&["-a", "0.0.0.0"]).address_is_default);
    let env = try_parse_env(&[], &[("SERV_ADDRESS", "::1")]).unwrap();
    assert!(!env.address_is_default);
}

#[test]
fn address_flag_replaces_the_variables_list() {
    let c = try_parse_env(&["-a", "::1"], &[("SERV_ADDRESS", "127.0.0.1,192.168.1.5")]).unwrap();
    assert_eq!(c.address, vec![v6("::1")]);
}

#[test]
fn address_repeats_and_covered_addresses_are_dropped() {
    assert_eq!(
        parse(&["-a", "127.0.0.1", "-a", "127.0.0.1"]).address,
        vec![v4("127.0.0.1")]
    );
    assert_eq!(
        parse(&["-a", "127.0.0.1,0.0.0.0,::1,::"]).address,
        vec![v4("0.0.0.0"), v6("::")]
    );
    assert_eq!(
        parse(&["-a", "0.0.0.0,::1"]).address,
        vec![v4("0.0.0.0"), v6("::1")]
    );
}

#[cfg(unix)]
fn sock(s: &str) -> serv::bind::BindAddr {
    s.parse().unwrap()
}

#[cfg(unix)]
#[test]
fn address_accepts_a_unix_socket() {
    let one = vec![sock("unix:/tmp/s.sock")];
    assert_eq!(parse(&["-a", "unix:/tmp/s.sock"]).address, one);
    let both = vec![v4("127.0.0.1"), sock("unix:/tmp/s.sock")];
    assert_eq!(parse(&["-a", "127.0.0.1,unix:/tmp/s.sock"]).address, both);
    let env = try_parse_env(&[], &[("SERV_ADDRESS", "unix:/tmp/s.sock")]).unwrap();
    assert_eq!(env.address, one);
    assert!(!env.address_is_default);
    assert!(!parse(&["-a", "unix:/tmp/s.sock"]).address_is_default);
}

#[cfg(unix)]
#[test]
fn a_unix_socket_needs_a_path() {
    let e = parse_err(&["-a", "unix:"]).to_string();
    assert!(e.contains("unix: needs a socket path"), "{e}");
}

#[test]
fn bad_addresses_fail() {
    parse_err(&["-a", "localhost"]);
    parse_err(&["-a", "127.0.0.1,nope"]);
    parse_err(&["-a", "[::1]"]);
}

#[test]
fn hide_is_empty_by_default() {
    assert!(parse(&[]).hide.is_empty());
}

#[test]
fn hide_is_repeatable_and_comma_separated() {
    let names = |c: Config| c.hide.iter().map(|p| p.to_string()).collect::<Vec<_>>();
    assert_eq!(
        names(parse(&["--hide", "*.log,node_modules"])),
        ["*.log", "node_modules"]
    );
    assert_eq!(names(parse(&["--hide", "a", "--hide", "b"])), ["a", "b"]);
    let env = try_parse_env(&[], &[("SERV_HIDE", "a,b")]).unwrap();
    assert_eq!(names(env), ["a", "b"]);
}

#[test]
fn hide_flag_beats_the_variable() {
    let c = try_parse_env(&["--hide", "x"], &[("SERV_HIDE", "a,b")]).unwrap();
    let got: Vec<String> = c.hide.iter().map(|p| p.to_string()).collect();
    assert_eq!(got, ["x"]);
}

#[test]
fn bad_hide_patterns_fail() {
    parse_err(&["--hide", "a/b"]);
    parse_err(&["--hide", "{a,b}"]);
    parse_err(&["--hide", "a,,b"]);
}

#[test]
fn title_is_unset_by_default() {
    assert_eq!(parse(&[]).title, None);
}

#[test]
fn title_flag_and_env() {
    let c = parse(&["--title", "Family photos"]);
    assert_eq!(c.title.as_deref(), Some("Family photos"));
    let c = try_parse_env(&[], &[("SERV_TITLE", "From env")]).unwrap();
    assert_eq!(c.title.as_deref(), Some("From env"));
    let c = try_parse_env(&["--title", "Flag"], &[("SERV_TITLE", "From env")]).unwrap();
    assert_eq!(
        c.title.as_deref(),
        Some("Flag"),
        "the flag beats the variable"
    );
    let c = parse(&["--title", "  Family photos  "]);
    assert_eq!(c.title.as_deref(), Some("Family photos"), "trimmed");
}

#[test]
fn empty_title_env_is_unset() {
    let c = try_parse_env(&[], &[("SERV_TITLE", "")]).unwrap();
    assert_eq!(c.title, None);
}

#[test]
fn sort_is_name_ascending_by_default() {
    let c = parse(&[]);
    assert_eq!((c.sort.key, c.sort.order), (SortKey::Name, SortOrder::Asc));
    assert!(c.sort.is_default());
}

#[test]
fn sort_and_order_values_parse() {
    for (word, key) in [
        ("name", SortKey::Name),
        ("size", SortKey::Size),
        ("date", SortKey::Date),
        ("kind", SortKey::Kind),
    ] {
        assert_eq!(parse(&["--sort", word]).sort.key, key, "{word}");
    }
    for (word, order) in [("asc", SortOrder::Asc), ("desc", SortOrder::Desc)] {
        assert_eq!(parse(&["--order", word]).sort.order, order, "{word}");
    }
}

#[test]
fn order_defaults_to_the_keys_natural_direction() {
    for (key, order) in [
        ("name", SortOrder::Asc),
        ("size", SortOrder::Desc),
        ("date", SortOrder::Desc),
        ("kind", SortOrder::Asc),
    ] {
        assert_eq!(parse(&["--sort", key]).sort.order, order, "--sort {key}");
    }
    let c = parse(&["--sort", "date", "--order", "asc"]);
    assert_eq!((c.sort.key, c.sort.order), (SortKey::Date, SortOrder::Asc));
}

#[test]
fn order_alone_applies_to_name() {
    let c = parse(&["--order", "desc"]);
    assert_eq!((c.sort.key, c.sort.order), (SortKey::Name, SortOrder::Desc));
}

#[test]
fn sort_and_order_env() {
    let c = try_parse_env(&[], &[("SERV_SORT", "size"), ("SERV_ORDER", "asc")]).unwrap();
    assert_eq!((c.sort.key, c.sort.order), (SortKey::Size, SortOrder::Asc));
    let c = try_parse_env(
        &["--sort", "kind", "--order", "desc"],
        &[("SERV_SORT", "size"), ("SERV_ORDER", "asc")],
    )
    .unwrap();
    assert_eq!(
        (c.sort.key, c.sort.order),
        (SortKey::Kind, SortOrder::Desc),
        "the flags beat the variables"
    );
}

#[test]
fn empty_sort_and_order_env_are_unset() {
    let c = try_parse_env(&[], &[("SERV_SORT", ""), ("SERV_ORDER", "")]).unwrap();
    assert!(c.sort.is_default());
}

#[test]
fn bad_sort_and_order_values_fail() {
    parse_err(&["--sort", "mtime"]);
    parse_err(&["--sort", "Date"]);
    parse_err(&["--sort", ""]);
    parse_err(&["--order", "up"]);
    parse_err(&["--order", "DESC"]);
    assert!(try_parse_env(&[], &[("SERV_SORT", "bogus")]).is_err());
    assert!(try_parse_env(&[], &[("SERV_ORDER", "bogus")]).is_err());
}

#[test]
fn header_is_empty_by_default() {
    assert!(parse(&[]).header.is_empty());
}

#[test]
fn header_is_repeatable_and_a_comma_is_not_a_separator() {
    let c = parse(&[
        "--header",
        "Cache-Control: no-cache, no-store",
        "--header",
        "X-A: 1",
    ]);
    assert_eq!(c.header, ["Cache-Control: no-cache, no-store", "X-A: 1"]);
}

#[test]
fn header_variable_takes_one_header_per_line() {
    let c = try_parse_env(&[], &[("SERV_HEADER", "X-A: 1\r\n\nX-B: a, b\n")]).unwrap();
    assert_eq!(c.header, ["X-A: 1", "X-B: a, b"]);
    // A whitespace-only line (a docker-compose `|` block can leave one) is dropped too.
    let c = try_parse_env(&[], &[("SERV_HEADER", "X-A: 1\n  \nX-B: 2")]).unwrap();
    assert_eq!(c.header, ["X-A: 1", "X-B: 2"]);
    // The flag replaces the whole variable, and its value isn't split.
    let c = try_parse_env(
        &["--header", "X-C: 1\nX-D: 2"],
        &[("SERV_HEADER", "X-A: 1")],
    )
    .unwrap();
    assert_eq!(c.header, ["X-C: 1\nX-D: 2"]);
}

#[test]
fn validate_header_rejects_bad_headers() {
    let root = tempfile::tempdir().unwrap();
    let fail = |list: &[&str]| {
        let mut c = valid(&root);
        c.header = list.iter().map(|h| h.to_string()).collect();
        err_of(&c)
    };

    let e = fail(&["X-A: 1", "nocolon"]);
    assert!(
        e.contains("--header value 2") && e.contains("Name: value"),
        "{e}"
    );
    let e = fail(&["X A: 1"]);
    assert!(
        e.contains("--header value 1") && e.contains("header name"),
        "{e}"
    );
    let e = fail(&["X-A: ok", "X-B: ok", "X-C:   "]);
    assert!(
        e.contains("--header value 3") && e.contains("no value"),
        "{e}"
    );
    let e = fail(&["X-A: a\u{7}b"]);
    assert!(e.contains("--header value 1") && e.contains("ASCII"), "{e}");
    for (name, why) in [
        ("Content-Length", "serv writes it"),
        ("Date", "serv writes it"),
        ("transfer-encoding", "describes one connection"),
        ("Upgrade", "describes one connection"),
    ] {
        let e = fail(&[&format!("{name}: 1")]);
        assert!(
            e.contains("--header value 1") && e.contains("can't be set") && e.contains(why),
            "{e}"
        );
    }

    let mut c = valid(&root);
    c.header = vec![
        "X-Frame-Options: DENY".into(),
        "Content-Security-Policy: default-src 'self'; img-src https://x:8443".into(),
        "x-frame-options: SAMEORIGIN".into(),
    ];
    c.validate().unwrap();
    assert!(!c.headers().unwrap().is_empty());
}

#[test]
fn binary_refuses_a_bad_header() {
    let root = tempfile::tempdir().unwrap();
    let mut cmd = serv_bin();
    cmd.args(["-a", "127.0.0.1", "-p", "0", "--no-qr"])
        .args(["--header", "Content-Length: 1"])
        .arg(root.path());
    let out = run_with_deadline(cmd, b"");
    assert!(!out.status.success(), "should not start");
    assert!(out.stderr.contains("Content-Length"), "{}", out.stderr);
    assert!(out.stderr.contains("--header"), "{}", out.stderr);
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
        "--no-readme",
        "--no-qr",
    ]);
    assert!(c.gzip && c.brotli && !c.compress && c.silent && c.utc && c.log_ip);
    assert!(!c.dotfiles && c.live_reload && c.write && c.unsafe_open_write);
    assert!(c.follow_external_symlinks && !c.thumbs && !c.qr && !c.readme);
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

    let c = parse(&["--anonymous", "dist"]);
    assert!(c.anonymous);
    assert_eq!(c.anonymous_dir, None);
    assert_eq!(c.root, PathBuf::from("dist"));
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
fn auth_flag_is_repeatable() {
    let c = parse(&["--auth", "a:1", "--auth", "b:2"]);
    assert_eq!(c.auth, ["a:1", "b:2"]);
    assert!(c.has_auth());

    let c = parse(&["--auth=a:1"]);
    assert_eq!(c.auth, ["a:1"]);

    // The shorthand pair comes first, then each `--auth` in order.
    let c = parse(&[
        "--auth",
        "a:1",
        "--username",
        "u",
        "--password",
        "p",
        "--auth",
        "b:2",
    ]);
    let users = c.users().unwrap();
    assert_eq!(users.names().collect::<Vec<_>>(), ["u", "a", "b"]);
}

#[test]
fn auth_env_takes_one_user_per_line() {
    let c = try_parse_env(&[], &[("SERV_AUTH", "a:1")]).unwrap();
    assert_eq!(c.auth, ["a:1"]);
    assert!(c.has_auth());

    // One user per line. CRLF works and blank lines are skipped. Spaces and commas stay in
    // the password.
    let c = try_parse_env(&[], &[("SERV_AUTH", "a:p w,1\r\n\nb:2\n")]).unwrap();
    assert_eq!(c.auth, ["a:p w,1", "b:2"]);

    // The shorthand pair still comes first.
    let c = try_parse_env(
        &["--username", "u", "--password", "p"],
        &[("SERV_AUTH", "a:1\nb:2")],
    )
    .unwrap();
    let users = c.users().unwrap();
    assert_eq!(users.names().collect::<Vec<_>>(), ["u", "a", "b"]);

    // `--auth` on the command line replaces the variable, and isn't split on newlines.
    let c = try_parse_env(&["--auth", "c:3"], &[("SERV_AUTH", "a:1\nb:2")]).unwrap();
    assert_eq!(c.auth, ["c:3"]);
}

#[test]
fn auth_flag_keeps_the_open_path_form() {
    let c = parse(&["--auth", "a:1", "-o", "/docs/"]);
    assert_eq!(c.auth, ["a:1"]);
    assert_eq!(c.open.as_deref(), Some("/docs/"));
    assert_eq!(c.root, default_root_in(std::path::Path::new(".")));

    let err = parse_err(&["--auth"]);
    assert_eq!(err.kind(), clap::error::ErrorKind::InvalidValue);
}

/// The binary with every variable the command declares removed, so neither a developer's own
/// settings nor a value another test has set right now (they share this process's environment, and
/// the child is spawned without holding `ENV`) can leak in.
fn serv_bin() -> std::process::Command {
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_serv"));
    for k in env_vars() {
        cmd.env_remove(k);
    }
    cmd
}

/// Kills the child when the test ends, however it ends.
struct KillOnDrop(std::process::Child);
impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// What a finished child printed and how it ended.
struct Finished {
    status: std::process::ExitStatus,
    stdout: String,
    stderr: String,
}

/// Runs `cmd` with `stdin` piped in and waits for it to exit. A run that doesn't exit within the
/// deadline fails the test and is killed, so a regression that starts the server can't hang it.
fn run_with_deadline(mut cmd: std::process::Command, stdin: &[u8]) -> Finished {
    use std::io::{Read, Write};
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut child = KillOnDrop(child);
    // The helper reads all of stdin before it prints, and these inputs are tiny, so writing
    // before waiting can't block. A child that exited early closes the pipe: ignore that.
    let mut pipe = child.0.stdin.take().unwrap();
    let _ = pipe.write_all(stdin);
    drop(pipe);
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "{cmd:?}: serv kept running instead of exiting"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    let mut stdout = String::new();
    child
        .0
        .stdout
        .as_mut()
        .unwrap()
        .read_to_string(&mut stdout)
        .unwrap();
    let mut stderr = String::new();
    child
        .0
        .stderr
        .as_mut()
        .unwrap()
        .read_to_string(&mut stderr)
        .unwrap();
    Finished {
        status,
        stdout,
        stderr,
    }
}

/// `anyone` and `users` used to be ordinary usernames. They are reserved now, so serv refuses to
/// start rather than silently giving them a meaning they never had.
///
/// If the check regressed, serv would start and serve forever, so each run has a deadline.
#[test]
fn binary_refuses_reserved_user_names() {
    let root = tempfile::tempdir().unwrap();
    let cases: [(&[&str], &str); 2] = [
        (&["--auth", "anyone:pw"], "anyone"),
        (&["--username", "users", "--password", "p"], "users"),
    ];
    for (args, name) in cases {
        let mut cmd = serv_bin();
        cmd.args(["-a", "127.0.0.1", "-p", "0", "--no-qr"])
            .args(args)
            .arg(root.path());
        let out = run_with_deadline(cmd, b"");
        assert!(!out.status.success(), "{args:?} should not start");
        assert!(out.stderr.contains(name), "{args:?}: {}", out.stderr);
    }
}

fn hash_password_bin(args: &[&str], stdin: &[u8]) -> Finished {
    let mut cmd = serv_bin();
    cmd.args(args);
    run_with_deadline(cmd, stdin)
}

#[test]
fn hash_password_prints_the_hash_of_piped_input() {
    let out = hash_password_bin(&["--hash-password"], b"hunter2\n");
    assert!(out.status.success(), "{}", out.stderr);
    assert!(out.stdout.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
    assert_eq!(out.stderr, "");

    let second = hash_password_bin(&["--hash-password"], b"hunter2\n");
    assert!(second.status.success(), "{}", second.stderr);
    let salt = |out: Finished| out.stdout.split('$').nth(4).unwrap().to_owned();
    assert_ne!(salt(out), salt(second));

    let out = hash_password_bin(&["--hash-password=sha256"], b"hunter2\n");
    assert!(out.status.success(), "{}", out.stderr);
    assert_eq!(out.stdout, format!("{}\n", Scheme::Sha256.hash(b"hunter2")));
    assert_eq!(out.stderr, "");

    let out = hash_password_bin(&["--hash-password=sha512"], b"hunter2\n");
    assert!(out.status.success(), "{}", out.stderr);
    assert_eq!(out.stdout, format!("{}\n", Scheme::Sha512.hash(b"hunter2")));
    assert_eq!(out.stderr, "");
}

#[test]
fn hash_password_ignores_one_trailing_line_ending() {
    let want = format!("{}\n", Scheme::Sha256.hash(b"hunter2"));
    for input in [&b"hunter2"[..], b"hunter2\n", b"hunter2\r\n"] {
        let out = hash_password_bin(&["--hash-password=sha256"], input);
        assert!(out.status.success(), "{input:?}: {}", out.stderr);
        assert_eq!(out.stdout, want, "{input:?}");
    }
}

#[test]
fn hash_password_refuses_empty_and_multi_line_input() {
    for input in [&b""[..], b"\n", b"one\ntwo\n"] {
        let out = hash_password_bin(&["--hash-password"], input);
        assert!(!out.status.success(), "{input:?} should fail");
        assert!(
            out.stderr.starts_with("serv: "),
            "{input:?}: {}",
            out.stderr
        );
        assert_eq!(out.stdout, "", "{input:?}");
    }
}

#[test]
fn hash_password_output_works_as_a_password() {
    let out = hash_password_bin(&["--hash-password"], b"hunter2\n");
    let hash = out.stdout.trim_end();
    let users = serv::access::Users::new(vec![
        serv::access::User::parse(&format!("me:{hash}")).unwrap(),
    ])
    .unwrap();
    assert!(users.verify(b"me", b"hunter2").is_some());
    assert!(users.verify(b"me", hash.as_bytes()).is_none());
}

#[test]
fn hash_password_skips_the_config_file() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("nope.toml");
    let mut cmd = serv_bin();
    cmd.env("SERV_CONFIG", &missing).arg("--hash-password");
    let out = run_with_deadline(cmd, b"hunter2\n");
    assert!(out.status.success(), "{}", out.stderr);
    assert!(out.stdout.starts_with("$argon2id$"), "{}", out.stdout);
}

/// The helper ignores the environment: an empty credential or a bad value in an unrelated
/// variable must not stop it.
#[test]
fn hash_password_ignores_the_environment() {
    for (var, value) in [
        ("SERV_PASSWORD", ""),
        ("SERV_USERNAME", ""),
        ("SERV_AUTH", ""),
        ("SERV_PORT", "abc"),
    ] {
        for arg in ["--hash-password", "--hash-password=sha512"] {
            let mut cmd = serv_bin();
            cmd.env(var, value).arg(arg);
            let out = run_with_deadline(cmd, b"hunter2\n");
            assert!(
                out.status.success(),
                "{var}={value:?} {arg}: {}",
                out.stderr
            );
            let prefix = if arg.ends_with("sha512") {
                "sha512:"
            } else {
                "$argon2id$"
            };
            assert!(out.stdout.starts_with(prefix), "{var}: {}", out.stdout);
        }
    }
}

#[test]
fn hash_password_scheme_is_case_insensitive() {
    let out = hash_password_bin(&["--hash-password=SHA512"], b"hunter2\n");
    assert!(out.status.success(), "{}", out.stderr);
    assert_eq!(out.stdout, format!("{}\n", Scheme::Sha512.hash(b"hunter2")));
}

#[test]
fn hash_password_refuses_control_characters() {
    let out = hash_password_bin(&["--hash-password"], b"a\tb\n");
    assert!(!out.status.success());
    assert!(out.stderr.contains("control"), "{}", out.stderr);
    assert_eq!(out.stdout, "");
}

/// A closed or full stdout is an error message and exit 1, not a panic.
#[cfg(target_os = "linux")]
#[test]
fn hash_password_reports_a_write_error() {
    use std::process::Stdio;
    let full = std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .unwrap();
    let mut cmd = serv_bin();
    cmd.arg("--hash-password")
        .stdin(Stdio::piped())
        .stdout(Stdio::from(full))
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    {
        use std::io::Write;
        child.stdin.take().unwrap().write_all(b"hunter2\n").unwrap();
    }
    let out = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.starts_with("serv: ") && stderr.contains("cannot write the hash"),
        "{stderr}"
    );
}

#[test]
fn help_lists_hash_password() {
    let out = serv_bin().arg("--help").output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("--hash-password"), "{stdout}");
}

const SHELLS: [&str; 5] = ["bash", "zsh", "fish", "elvish", "powershell"];

fn plain_bin(args: &[&str]) -> Finished {
    let mut cmd = serv_bin();
    cmd.args(args);
    run_with_deadline(cmd, b"")
}

#[test]
fn completions_print_a_script_for_every_shell() {
    for shell in SHELLS {
        let out = plain_bin(&["--completions", shell]);
        assert!(out.status.success(), "{shell}: {}", out.stderr);
        assert_eq!(out.stderr, "", "{shell}");
        assert!(out.stdout.contains("serv"), "{shell}: {}", out.stdout);
        assert!(out.stdout.contains("port"), "{shell}: {}", out.stdout);
    }
    let out = plain_bin(&["--completions=zsh"]);
    assert!(out.status.success(), "{}", out.stderr);
    assert!(out.stdout.contains("--port"), "{}", out.stdout);
    let out = plain_bin(&["--completions", "bash"]);
    assert!(out.stdout.contains("--port"), "{}", out.stdout);
}

#[test]
fn completions_need_a_known_shell() {
    for args in [&["--completions"][..], &["--completions", "nope"][..]] {
        let out = plain_bin(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {}", out.stderr);
        assert_eq!(out.stdout, "", "{args:?}");
    }
}

#[test]
fn manpage_prints_roff() {
    let out = plain_bin(&["--manpage"]);
    assert!(out.status.success(), "{}", out.stderr);
    assert_eq!(out.stderr, "");
    assert!(out.stdout.contains(".TH"), "{}", out.stdout);
    assert!(out.stdout.contains("NAME"), "{}", out.stdout);
    assert!(out.stdout.contains("SERV_PORT"), "{}", out.stdout);
}

/// The two actions ignore the environment and the config file, like `--hash-password`.
#[test]
fn completions_and_manpage_ignore_the_environment() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("nope.toml");
    let envs: [(&str, &std::ffi::OsStr); 3] = [
        ("SERV_PORT", "abc".as_ref()),
        ("SERV_USERNAME", "".as_ref()),
        ("SERV_CONFIG", missing.as_os_str()),
    ];
    for (var, value) in envs {
        for args in [&["--completions", "bash"][..], &["--manpage"][..]] {
            let mut cmd = serv_bin();
            cmd.env(var, value).args(args);
            let out = run_with_deadline(cmd, b"");
            assert!(out.status.success(), "{var} {args:?}: {}", out.stderr);
            assert!(!out.stdout.is_empty(), "{var} {args:?}");
        }
    }
}

/// The man page is the same whatever the build machine's environment holds, and never shows a
/// value.
#[test]
fn manpage_does_not_depend_on_the_environment() {
    let plain = plain_bin(&["--manpage"]).stdout;
    let mut cmd = serv_bin();
    cmd.env("SERV_PORT", "").arg("--manpage");
    assert_eq!(run_with_deadline(cmd, b"").stdout, plain);

    let mut cmd = serv_bin();
    cmd.env("SERV_PASSWORD", "hunter2-secret-value")
        .env("SERV_PORT", "9123")
        .arg("--manpage");
    let out = run_with_deadline(cmd, b"");
    assert_eq!(out.stdout, plain);
    assert!(!out.stdout.contains("hunter2-secret-value"));

    let mut cmd = serv_bin();
    cmd.env("SERV_PASSWORD", "hunter2-secret-value")
        .args(["--completions", "fish"]);
    assert!(
        !run_with_deadline(cmd, b"")
            .stdout
            .contains("hunter2-secret")
    );
}

/// A closed or full stdout is an error message and exit 1, not a panic.
#[cfg(target_os = "linux")]
#[test]
fn completions_and_manpage_report_a_write_error() {
    use std::process::Stdio;
    for args in [&["--completions", "bash"][..], &["--manpage"][..]] {
        let full = std::fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .unwrap();
        let out = serv_bin()
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::from(full))
            .stderr(Stdio::piped())
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{args:?}: {stderr}");
        assert!(
            stderr.starts_with("serv: ") && stderr.contains("cannot write"),
            "{args:?}: {stderr}"
        );
    }
}

#[test]
fn help_lists_completions_and_manpage() {
    let out = serv_bin().arg("--help").output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("--completions"), "{stdout}");
    assert!(stdout.contains("--manpage"), "{stdout}");
}

/// Parses with the `ENV` lock held and the SERV_* variables cleared, like `try_parse_env`, but
/// returns the `Cli` so the fields that `Config` doesn't carry can be read.
fn parse_cli(args: &[&str]) -> Result<Cli, clap::Error> {
    let _g = lock();
    // SAFETY: every env access in this test binary happens while holding `ENV`.
    unsafe {
        for k in env_vars() {
            std::env::remove_var(k);
        }
    }
    Cli::try_parse_from(std::iter::once("serv").chain(args.iter().copied()))
}

#[test]
fn hash_password_parses_a_scheme_only_after_equals() {
    assert_eq!(
        parse_cli(&["--hash-password"]).unwrap().hash_password,
        Some(Scheme::Argon2id)
    );
    assert_eq!(
        parse_cli(&["--hash-password=sha512"])
            .unwrap()
            .hash_password,
        Some(Scheme::Sha512)
    );
    parse_cli(&["--hash-password=md5"]).unwrap_err();
    // Without `=`, the next word is the folder to serve, not the scheme.
    let cli = parse_cli(&["--hash-password", "sha512"]).unwrap();
    assert_eq!(cli.hash_password, Some(Scheme::Argon2id));
    assert_eq!(cli.path, vec![PathBuf::from("sha512")]);
    assert_eq!(parse_cli(&[]).unwrap().hash_password, None);
}

#[test]
fn help_lists_the_auth_flag() {
    let out = serv_bin().arg("--help").output().unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("--auth <USER[:PASS]>"), "{stdout}");
}

#[test]
fn help_lists_the_header_flag() {
    let out = serv_bin().arg("--help").output().unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("--header <NAME: VALUE>"), "{stdout}");
    assert!(stdout.contains("SERV_HEADER"), "{stdout}");
}

/// The `--trusted-proxy` entries as they print.
fn trusted(c: &Config) -> Vec<String> {
    c.trusted_proxy.iter().map(ToString::to_string).collect()
}

/// `args` after a served folder of their own, so that `validate` has one to check.
fn with_header_args(root: &tempfile::TempDir, args: &[&str], env: &[(&str, &str)]) -> Config {
    let mut all = vec![root.path().to_str().unwrap()];
    all.extend_from_slice(args);
    try_parse_env(&all, env).unwrap_or_else(|e| panic!("{args:?} {env:?}: {e}"))
}

const HEADER_ON: [&str; 4] = [
    "--auth-header",
    "X-Forwarded-User",
    "--trusted-proxy",
    "127.0.0.1",
];

#[test]
fn auth_header_and_trusted_proxy_are_unset_by_default() {
    let c = parse(&[]);
    assert_eq!(c.auth_header, None);
    assert!(c.trusted_proxy.is_empty());
}

#[test]
fn auth_header_and_trusted_proxy_are_set_by_flag() {
    let c = parse(&HEADER_ON);
    assert_eq!(c.auth_header.as_deref(), Some("X-Forwarded-User"));
    assert_eq!(trusted(&c), ["127.0.0.1"]);

    let c = parse(&[
        "--trusted-proxy",
        "127.0.0.1,10.0.0.0/8",
        "--trusted-proxy",
        "::1",
    ]);
    assert_eq!(trusted(&c), ["127.0.0.1", "10.0.0.0/8", "::1"]);
}

#[test]
fn auth_header_and_trusted_proxy_are_set_by_variable_and_the_flag_wins() {
    let env = [
        ("SERV_AUTH_HEADER", "Remote-User"),
        ("SERV_TRUSTED_PROXY", "127.0.0.1,10.0.0.0/8"),
    ];
    let c = parse_env(&env);
    assert_eq!(c.auth_header.as_deref(), Some("Remote-User"));
    assert_eq!(trusted(&c), ["127.0.0.1", "10.0.0.0/8"]);

    let c = try_parse_env(&HEADER_ON, &env).unwrap();
    assert_eq!(c.auth_header.as_deref(), Some("X-Forwarded-User"));
    assert_eq!(trusted(&c), ["127.0.0.1"]);
}

#[cfg(unix)]
#[test]
fn trusted_proxy_takes_unix_next_to_addresses() {
    let c = parse_env(&[("SERV_TRUSTED_PROXY", "127.0.0.1,10.0.0.0/8,unix")]);
    assert_eq!(trusted(&c), ["127.0.0.1", "10.0.0.0/8", "unix"]);
}

#[test]
fn empty_auth_header_variables_are_unset() {
    let c = parse_env(&[("SERV_AUTH_HEADER", ""), ("SERV_TRUSTED_PROXY", "")]);
    assert_eq!(c.auth_header, None);
    assert!(c.trusted_proxy.is_empty());
}

#[test]
fn a_bad_trusted_proxy_entry_fails_with_the_reason() {
    for (value, reason) in [
        ("0.0.0.0/0", "would trust every client"),
        ("10.0.0.5/8", "write 10.0.0.0/8"),
        ("traefik", "hostnames are not looked up"),
        ("127.0.0.1,", "use an IP address"),
    ] {
        let flag = parse_err(&["--trusted-proxy", value]);
        let env = try_parse_env(&[], &[("SERV_TRUSTED_PROXY", value)]).unwrap_err();
        for e in [flag, env] {
            assert_eq!(e.kind(), clap::error::ErrorKind::ValueValidation);
            let e = e.to_string();
            assert!(e.contains("--trusted-proxy") && e.contains(reason), "{e}");
        }
    }
}

#[test]
fn a_bare_auth_value_needs_the_auth_header() {
    let root = tempfile::tempdir().unwrap();
    let mut args = vec!["--auth", "bob"];
    let e = err_of(&with_header_args(&root, &args, &[]));
    assert!(
        e.contains("--auth value 1") && e.contains("needs --auth-header"),
        "{e}"
    );

    args.extend(HEADER_ON);
    let c = with_header_args(&root, &args, &[]);
    c.validate().unwrap();
    assert!(c.has_auth() && !c.has_passwords());
}

#[test]
fn auth_env_takes_a_bare_user_line() {
    let root = tempfile::tempdir().unwrap();
    let c = with_header_args(&root, &HEADER_ON, &[("SERV_AUTH", "alice:pw\nbob")]);
    c.validate().unwrap();
    let users = c.users().unwrap();
    assert_eq!(users.names().collect::<Vec<_>>(), ["alice", "bob"]);
    assert!(users.verify(b"alice", b"pw").is_some());
    assert!(users.verify(b"bob", b"").is_none());
}

#[test]
fn an_auth_file_takes_a_bare_user_line_only_with_the_auth_header() {
    let root = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("users.txt");
    std::fs::write(&file, "bob\n").unwrap();
    let mut args = vec!["--auth-file", file.to_str().unwrap()];
    let e = err_of(&with_header_args(&root, &args, &[]));
    assert!(
        e.contains("users.txt:1") && e.contains("needs --auth-header"),
        "{e}"
    );

    args.extend(HEADER_ON);
    let c = with_header_args(&root, &args, &[]);
    c.validate().unwrap();
    assert_eq!(c.users().unwrap().names().collect::<Vec<_>>(), ["bob"]);
}

/// If the check regressed, serv would start and serve forever, so the run has a deadline.
#[test]
fn binary_refuses_an_auth_header_without_a_trusted_proxy() {
    let root = tempfile::tempdir().unwrap();
    let mut cmd = serv_bin();
    cmd.args(["-a", "127.0.0.1", "-p", "0", "--no-qr"])
        .args(["--auth", "bob", "--auth-header", "X-Forwarded-User"])
        .arg(root.path());
    let out = run_with_deadline(cmd, b"");
    assert!(!out.status.success());
    assert!(
        out.stderr.contains("--auth-header") && out.stderr.contains("needs --trusted-proxy"),
        "{}",
        out.stderr
    );
}

#[test]
fn help_lists_the_auth_header_flags() {
    let out = serv_bin().arg("--help").output().unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    for part in [
        "--auth-header <NAME>",
        "--trusted-proxy <ADDR>",
        "SERV_AUTH_HEADER",
        "SERV_TRUSTED_PROXY",
    ] {
        assert!(stdout.contains(part), "{part}: {stdout}");
    }
}

#[test]
fn log_format_and_log_file_are_set_by_flag_and_variable() {
    let c = parse(&["--log-format", "json", "--log-file", "/var/log/serv.log"]);
    assert_eq!(c.log_format.as_deref(), Some("json"));
    assert_eq!(c.log_file, Some(PathBuf::from("/var/log/serv.log")));

    let c = parse_env(&[
        ("SERV_LOG_FORMAT", "combined"),
        ("SERV_LOG_FILE", "/tmp/a.log"),
    ]);
    assert_eq!(c.log_format.as_deref(), Some("combined"));
    assert_eq!(c.log_file, Some(PathBuf::from("/tmp/a.log")));

    let c = try_parse_env(
        &["--log-format", "common", "--log-file", "/tmp/flag.log"],
        &[
            ("SERV_LOG_FORMAT", "json"),
            ("SERV_LOG_FILE", "/tmp/env.log"),
        ],
    )
    .unwrap();
    assert_eq!(c.log_format.as_deref(), Some("common"));
    assert_eq!(c.log_file, Some(PathBuf::from("/tmp/flag.log")));
}

#[test]
fn log_format_empty_flag_is_off_and_empty_variable_is_unset() {
    let root = tempfile::tempdir().unwrap();
    let mut c = parse(&["--log-format", ""]);
    c.root = root.path().to_path_buf();
    assert_eq!(c.log_format.as_deref(), Some(""));
    assert_eq!(c.log_format().unwrap(), LogFormat::Off);
    c.validate().unwrap();

    let c = parse_env(&[("SERV_LOG_FORMAT", ""), ("SERV_LOG_FILE", "")]);
    assert_eq!(c.log_format, None);
    assert_eq!(c.log_file, None);
    assert_eq!(c.log_format().unwrap(), LogFormat::Default);

    let c = parse_env(&[("SERV_LOG_FORMAT", "off")]);
    assert_eq!(c.log_format().unwrap(), LogFormat::Off);
}

#[test]
fn validate_log_format_refuses_bad_formats() {
    let root = tempfile::tempdir().unwrap();
    let fail = |format: &str| {
        let mut c = valid(&root);
        c.log_format = Some(format.to_string());
        err_of(&c)
    };

    let e = fail("$remote_addr $bogus");
    assert!(
        e.contains("--log-format") && e.contains("$bogus") && e.contains("$status"),
        "{e}"
    );
    let e = fail("commn");
    assert!(
        e.contains("--log-format") && e.contains("combined") && e.contains("$variable"),
        "{e}"
    );
    for name in ["authorization", "proxy_authorization", "cookie"] {
        let e = fail(&format!("$status $http_{name}"));
        assert!(e.contains("credentials"), "{name}: {e}");
    }

    let mut c = valid(&root);
    for ok in [
        "common", "combined", "json", "default", "off", "", "$status",
    ] {
        c.log_format = Some(ok.to_string());
        c.validate().unwrap_or_else(|e| panic!("{ok:?}: {e}"));
    }
}

#[test]
fn validate_log_file_inside_the_served_folder_is_refused() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("sub")).unwrap();
    std::fs::write(root.path().join("old.log"), "").unwrap();
    let fail = |file: PathBuf| {
        let mut c = valid(&root);
        c.log_file = Some(file);
        err_of(&c)
    };

    // A file that exists, one that doesn't yet, and one reached through `..`.
    for file in [
        root.path().join("old.log"),
        root.path().join("new.log"),
        root.path().join("sub/new.log"),
        root.path().join("sub/../new.log"),
    ] {
        let e = fail(file.clone());
        assert!(
            e.contains("--log-file") && e.contains("inside the served folder"),
            "{file:?}: {e}"
        );
        assert!(e.contains("outside the folder"), "{e}");
    }
    assert!(!root.path().join("new.log").exists());

    // `off` never opens the file, so where it would be doesn't matter.
    let mut c = valid(&root);
    c.log_file = Some(root.path().join("new.log"));
    c.log_format = Some("off".into());
    c.validate().unwrap();
}

/// `to` as a path relative to the folder `from` (both absolute): `../../x/y`.
#[cfg(unix)]
fn relative_from(from: &Path, to: &Path) -> PathBuf {
    let mut rel = PathBuf::new();
    for _ in from.components().skip(1) {
        rel.push("..");
    }
    rel.join(to.strip_prefix("/").unwrap())
}

/// Opening a dangling symlink creates its target, so the target is what must be outside.
#[cfg(unix)]
#[test]
fn validate_log_file_dangling_symlink_into_the_served_folder_is_refused() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let inside = root.path().join("new.log");

    // A link outside the folder to a target inside it, directly and through a chain.
    let direct = elsewhere.path().join("direct.log");
    symlink(&inside, &direct).unwrap();
    let hop = elsewhere.path().join("hop.log");
    symlink(&direct, &hop).unwrap();
    // A relative target, resolved from the link's own folder.
    let relative = elsewhere.path().join("relative.log");
    let up = relative_from(elsewhere.path(), &inside);
    symlink(up, &relative).unwrap();

    for link in [direct, hop, relative] {
        let mut c = valid(&root);
        c.log_file = Some(link.clone());
        let e = err_of(&c);
        assert!(e.contains("inside the served folder"), "{link:?}: {e}");
    }
    assert!(!inside.exists());

    // A dangling link whose target is outside the folder is fine.
    let ok = elsewhere.path().join("ok.log");
    symlink(elsewhere.path().join("target.log"), &ok).unwrap();
    let mut c = valid(&root);
    c.log_file = Some(ok);
    c.validate().unwrap();

    // A loop can't be resolved, so the open reports it rather than the check hanging.
    let a = elsewhere.path().join("a.log");
    let b = elsewhere.path().join("b.log");
    symlink(&b, &a).unwrap();
    symlink(&a, &b).unwrap();
    let mut c = valid(&root);
    c.log_file = Some(a);
    c.validate().unwrap();
}

#[test]
fn validate_log_file_outside_the_folder_is_accepted_and_not_created() {
    let root = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let file = elsewhere.path().join("access.log");
    let mut c = valid(&root);
    c.log_file = Some(file.clone());
    c.validate().unwrap();
    c.validate().unwrap();
    assert!(!file.exists(), "validate must not create the log file");

    // A folder that doesn't exist is left for the open to report.
    c.log_file = Some(elsewhere.path().join("missing/access.log"));
    c.validate().unwrap();
}

/// A link in the served folder serves the log once links are followed, so a log file path that
/// goes through one is refused, wherever it ends up. The error names the path a visitor would
/// fetch.
#[cfg(unix)]
#[test]
fn validate_log_file_through_a_link_in_the_served_folder_is_refused() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let served = root.path().canonicalize().unwrap();
    let outside = elsewhere.path().canonicalize().unwrap();
    std::fs::write(outside.join("old.log"), "").unwrap();
    std::fs::create_dir(outside.join("logs")).unwrap();
    std::fs::write(outside.join("logs/old.log"), "").unwrap();

    symlink(outside.join("old.log"), served.join("final.log")).unwrap();
    symlink(outside.join("missing.log"), served.join("dangling.log")).unwrap();
    let up = relative_from(&served, &outside.join("old.log"));
    symlink(up, served.join("relative.log")).unwrap();
    // A link outside, to the link in the root, to a file outside.
    symlink(served.join("final.log"), outside.join("chain.log")).unwrap();
    symlink(outside.join("logs"), served.join("logs")).unwrap();

    // The path given to the flag, and the name it is served under.
    for (file, name) in [
        (served.join("final.log"), "final.log"),
        (served.join("dangling.log"), "dangling.log"),
        (served.join("relative.log"), "relative.log"),
        (outside.join("chain.log"), "final.log"),
        (served.join("logs/old.log"), "logs/old.log"),
        (served.join("logs/new.log"), "logs/new.log"),
    ] {
        let mut c = valid(&root);
        c.log_file = Some(file.clone());
        c.validate().unwrap();

        c.follow_external_symlinks = true;
        let e = err_of(&c);
        let found = format!(
            "is {}, inside the served folder",
            served.join(name).display()
        );
        assert!(
            e.contains("--log-file") && e.contains(&found),
            "{file:?}: {e}"
        );
    }
    assert!(!outside.join("missing.log").exists());
    assert!(!outside.join("logs/new.log").exists());
}

/// Following links changes nothing for a path that goes through no link in the served folder.
#[cfg(unix)]
#[test]
fn validate_log_file_through_links_outside_the_served_folder_is_accepted() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let outside = elsewhere.path();
    std::fs::write(outside.join("old.log"), "").unwrap();
    symlink(outside.join("old.log"), outside.join("link.log")).unwrap();
    symlink(outside.join("missing.log"), outside.join("dangling.log")).unwrap();
    std::fs::create_dir(outside.join("logs")).unwrap();
    symlink(outside.join("logs"), outside.join("folder")).unwrap();
    symlink(root.path(), outside.join("root")).unwrap();
    // Leaves the served folder with `..`. The two temp folders are siblings.
    let dotdot = root
        .path()
        .join("..")
        .join(outside.file_name().unwrap())
        .join("a.log");

    for file in [
        outside.join("old.log"),
        outside.join("link.log"),
        outside.join("dangling.log"),
        outside.join("folder/a.log"),
        dotdot,
    ] {
        let mut c = valid(&root);
        c.follow_external_symlinks = true;
        c.log_file = Some(file.clone());
        c.validate().unwrap_or_else(|e| panic!("{file:?}: {e}"));
    }

    // The served folder itself given through a link to it.
    let mut c = Config::for_root(outside.join("root"));
    c.follow_external_symlinks = true;
    c.log_file = Some(outside.join("old.log"));
    c.validate().unwrap();
}

/// `off` never opens the file, so a link to it doesn't matter.
#[cfg(unix)]
#[test]
fn validate_log_file_link_is_ignored_when_logging_is_off() {
    let root = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let link = root.path().join("access.log");
    std::os::unix::fs::symlink(elsewhere.path().join("access.log"), &link).unwrap();
    let mut c = valid(&root);
    c.follow_external_symlinks = true;
    c.log_file = Some(link);
    c.log_format = Some("off".into());
    c.validate().unwrap();
}

/// A single served file holds nothing but itself, so a link beside it isn't served.
#[cfg(unix)]
#[test]
fn validate_log_file_link_beside_a_single_served_file_is_accepted() {
    let dir = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let served = dir.path().join("report.pdf");
    std::fs::write(&served, "x").unwrap();
    let link = dir.path().join("access.log");
    std::os::unix::fs::symlink(elsewhere.path().join("access.log"), &link).unwrap();
    let mut c = Config::for_root(&served);
    c.follow_external_symlinks = true;
    c.log_file = Some(link);
    c.validate().unwrap();

    c.log_file = Some(served);
    let e = err_of(&c);
    assert!(e.contains("inside the served folder"), "{e}");
}

/// A relative path is walked from where serv starts, so a folder link on the way is found.
#[cfg(unix)]
#[test]
fn binary_refuses_a_relative_log_file_through_a_link_in_the_served_folder() {
    let root = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(elsewhere.path(), root.path().join("logs")).unwrap();
    let mut cmd = serv_bin();
    cmd.current_dir(root.path())
        .args([
            "--follow-external-symlinks",
            "--log-file",
            "logs/access.log",
        ])
        .args(["-a", "127.0.0.1", "-p", "0", "--no-qr", "."]);

    let done = run_with_deadline(cmd, b"");
    assert!(!done.status.success(), "{}", done.stdout);
    assert!(
        done.stderr.contains("inside the served folder"),
        "{}",
        done.stderr
    );
    assert!(!elsewhere.path().join("access.log").exists());
}

/// Makes the junction `link` to the folder `target`. Unlike a symlink it needs no privilege.
#[cfg(windows)]
fn junction(link: &std::path::Path, target: &std::path::Path) {
    let done = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .unwrap();
    assert!(done.status.success(), "{done:?}");
}

/// Windows reads the bare `C:` that starts an absolute path as the current folder on that drive.
/// The check must still walk the whole path when that folder is a junction.
#[cfg(windows)]
#[test]
fn binary_refuses_a_log_file_when_the_current_folder_is_a_junction() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    let outside = dir.path().join("outside");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("old.log"), "").unwrap();
    let here = dir.path().join("here");
    junction(&here, &root);
    junction(&root.join("logs"), &outside);

    // A file not there yet in the served folder, and one reached through a junction in it.
    for args in [
        &["--log-file", "access.log"][..],
        &["--follow-external-symlinks", "--log-file", r"logs\old.log"],
    ] {
        let mut cmd = serv_bin();
        cmd.current_dir(&here)
            .args(args)
            .args(["-a", "127.0.0.1", "-p", "0", "--no-qr", "."]);

        let done = run_with_deadline(cmd, b"");
        assert!(!done.status.success(), "{args:?}: {}", done.stdout);
        assert!(
            done.stderr.contains("inside the served folder"),
            "{args:?}: {}",
            done.stderr
        );
    }
    assert!(!root.join("access.log").exists());
}

#[test]
fn help_lists_the_log_format_and_log_file_flags() {
    let out = serv_bin().arg("--help").output().unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("--log-format <FORMAT>"), "{stdout}");
    assert!(stdout.contains("SERV_LOG_FORMAT"), "{stdout}");
    assert!(stdout.contains("--log-file <FILE>"), "{stdout}");
    assert!(stdout.contains("SERV_LOG_FILE"), "{stdout}");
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
fn path_prefix_flag_and_env() {
    assert_eq!(
        parse(&["--path-prefix", "/files"]).path_prefix.as_str(),
        "/files"
    );
    assert_eq!(
        parse(&["--path-prefix=files/"]).path_prefix.as_str(),
        "/files"
    );
    assert_eq!(
        parse(&["--path-prefix", "/a/b/"]).path_prefix.as_str(),
        "/a/b"
    );
    let c = try_parse_env(&[], &[("SERV_PATH_PREFIX", "files/")]).unwrap();
    assert_eq!(c.path_prefix.as_str(), "/files");
    // The flag wins over the env.
    let c = try_parse_env(&["--path-prefix", "/flag"], &[("SERV_PATH_PREFIX", "/env")]).unwrap();
    assert_eq!(c.path_prefix.as_str(), "/flag");
}

#[test]
fn path_prefix_root_and_empty_mean_none() {
    assert!(parse(&["--path-prefix", "/"]).path_prefix.is_empty());
    assert!(parse(&["--path-prefix", ""]).path_prefix.is_empty());
    let c = try_parse_env(&[], &[("SERV_PATH_PREFIX", "")]).unwrap();
    assert!(c.path_prefix.is_empty());
    let c = try_parse_env(&[], &[("SERV_PATH_PREFIX", "/")]).unwrap();
    assert!(c.path_prefix.is_empty());
}

#[test]
fn path_prefix_bad_value_is_an_error() {
    for bad in ["/a//b", "/a/../b", "/a b", "/a?x", "/a/./b"] {
        let e = parse_err(&["--path-prefix", bad]);
        assert_eq!(e.kind(), clap::error::ErrorKind::ValueValidation, "{bad}");
    }
    let e = try_parse_env(&[], &[("SERV_PATH_PREFIX", "/a//b")]).unwrap_err();
    assert_eq!(e.kind(), clap::error::ErrorKind::ValueValidation);
}

#[test]
fn help_lists_path_prefix() {
    let help = parse_err(&["--help"]).to_string();
    assert!(help.contains("--path-prefix <PREFIX>"), "{help}");
}

#[test]
fn random_route_flag_and_env() {
    // Parsing never makes the segment: `serv::run` does.
    let c = parse(&["--random-route"]);
    assert!(c.random_route);
    assert!(c.path_prefix.is_empty());
    let c = parse(&["--random-route", "--path-prefix", "/files"]);
    assert!(c.random_route);
    assert_eq!(c.path_prefix.as_str(), "/files");
    assert!(!parse(&[]).random_route);

    let env_on = try_parse_env(&[], &[("SERV_RANDOM_ROUTE", "1")]).unwrap();
    assert!(env_on.random_route);
    let env_off = try_parse_env(&[], &[("SERV_RANDOM_ROUTE", "false")]).unwrap();
    assert!(!env_off.random_route);
    // The flag wins over the env.
    let c = try_parse_env(&["--random-route"], &[("SERV_RANDOM_ROUTE", "false")]).unwrap();
    assert!(c.random_route);
}

#[test]
fn help_lists_random_route() {
    let help = parse_err(&["--help"]).to_string();
    assert!(help.contains("--random-route"), "{help}");
}

#[test]
fn random_route_with_silent_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().to_str().unwrap();
    let e = parse(&["--random-route", "-s", dir])
        .check_random_route()
        .expect_err("--random-route with --silent")
        .to_string();
    assert!(
        e.contains("--random-route") && e.contains("--silent"),
        "{e}"
    );
    parse(&["--random-route", dir])
        .check_random_route()
        .unwrap();
    // `validate` doesn't refuse it: `serve` and `serve_all` ignore `random_route`.
    parse(&["--random-route", "-s", dir]).validate().unwrap();
}

#[test]
fn random_route_is_not_a_login() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().to_str().unwrap();
    let c = parse(&["--random-route", "--write", "-a", "0.0.0.0", dir]);
    assert!(!c.has_auth());
    let e = c.validate().expect_err("open write").to_string();
    assert!(e.contains("--unsafe-open-write"), "{e}");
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

#[test]
fn durations_parse() {
    let secs = |s: &str| parse_duration(s).map(|d| d.as_secs());
    assert_eq!(secs("0"), Some(0));
    assert_eq!(secs("90"), Some(90));
    assert_eq!(secs("30s"), Some(30));
    assert_eq!(secs("15m"), Some(900));
    assert_eq!(secs("24h"), Some(86_400));
    assert_eq!(secs("7d"), Some(604_800));
    assert_eq!(secs("2H"), Some(7_200));
    assert_eq!(secs("7D"), Some(604_800));
    assert_eq!(secs(" 5m "), Some(300));
    for bad in [
        "",
        "h",
        "soon",
        "1.5h",
        "-1h",
        "5x",
        "5 m",
        "5min",
        "1h30m",
        "99999999999999999999",
        "99999999999999999d",
    ] {
        assert_eq!(parse_duration(bad), None, "{bad:?}");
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
    assert!(c.address.iter().all(|a| a.is_loopback()));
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
fn validate_auth_users() {
    let root = tempfile::tempdir().unwrap();
    let mut c = valid(&root);
    c.username = Some("u".into());
    c.password = Some("p".into());
    c.auth = vec!["a:1".into(), "b:2:3".into()];
    c.validate().unwrap();
    let users = c.users().unwrap();
    assert_eq!(users.len(), 3);
    assert_eq!(users.names().collect::<Vec<_>>(), ["u", "a", "b"]);

    // Same names, different case, are different users; an empty password is allowed.
    c.username = None;
    c.password = None;
    c.auth = vec!["Anyone:pw".into(), "a:".into()];
    c.validate().unwrap();
}

#[test]
fn validate_auth_rejects_bad_users() {
    let root = tempfile::tempdir().unwrap();
    let fail = |setup: &dyn Fn(&mut Config)| {
        let mut c = valid(&root);
        setup(&mut c);
        err_of(&c)
    };

    let e = fail(&|c| c.auth = vec!["a:1".into(), "a:1".into()]);
    assert!(e.contains("\"a\"") && e.contains("more than once"), "{e}");
    assert!(
        e.contains("--auth value 1") && e.contains("--auth value 2"),
        "{e}"
    );
    let e = fail(&|c| {
        c.username = Some("a".into());
        c.password = Some("p".into());
        c.auth = vec!["a:2".into()];
    });
    assert!(e.contains("\"a\"") && e.contains("more than once"), "{e}");
    assert!(
        e.contains("--username") && e.contains("--auth value 1"),
        "{e}"
    );
    let e = fail(&|c| c.auth = vec![":pw".into()]);
    assert!(e.contains("--auth value 1") && e.contains("empty"), "{e}");
    let e = fail(&|c| c.auth = vec!["ok:1".into(), "alice".into()]);
    assert!(
        e.contains("--auth value 2") && e.contains("USER:PASS"),
        "{e}"
    );
    assert!(!e.contains("alice"), "{e}");
    for name in ["anyone", "users"] {
        let e = fail(&|c| c.auth = vec![format!("{name}:pw")]);
        assert!(e.contains(name) && e.contains("reserved"), "{e}");
        let e = fail(&|c| {
            c.username = Some(name.into());
            c.password = Some("p".into());
        });
        assert!(e.contains("--username") && e.contains("reserved"), "{e}");
    }
    // `--auth sha256:<hex>` is a hash with the `USER:` part missing, not the user `sha256`.
    for name in ["sha256", "sha512", "SHA256", "Sha512"] {
        let e = fail(&|c| c.auth = vec![format!("{name}:{HASH_A}")]);
        assert!(
            e.contains("--auth value 1") && e.contains("USER:") && e.contains("missing"),
            "{e}"
        );
        assert!(!e.contains(HASH_A), "{e}");
        let e = fail(&|c| {
            c.username = Some(name.into());
            c.password = Some("p".into());
        });
        assert!(e.contains("--username") && e.contains("missing"), "{e}");
    }
    let e = fail(&|c| {
        c.username = Some(String::new());
        c.password = Some("p".into());
    });
    assert!(e.contains("--username") && e.contains("empty"), "{e}");
    let e = fail(&|c| {
        c.username = Some("a:b".into());
        c.password = Some("p".into());
    });
    assert!(e.contains("--username") && e.contains("':'"), "{e}");
    assert!(!e.contains("\"p\""), "{e}");
    // The value may come from the environment, so the error names both ways to set it.
    assert!(e.contains("SERV_USERNAME"), "{e}");
}

const HASH_A: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

#[test]
fn validate_hashed_passwords() {
    let root = tempfile::tempdir().unwrap();
    let mut c = valid(&root);
    c.auth = vec![format!("a:sha256:{HASH_A}")];
    c.validate().unwrap();
    assert!(c.users().unwrap().verify(b"a", b"abc").is_some());

    c.auth.clear();
    c.username = Some("u".into());
    c.password = Some(Scheme::Sha512.hash(b"abc"));
    c.validate().unwrap();
    assert!(c.users().unwrap().verify(b"u", b"abc").is_some());

    let c = try_parse_env(
        &[],
        &[(
            "SERV_AUTH",
            &format!("a:sha256:{HASH_A}\nb:{}\n", Scheme::Sha512.hash(b"xyz")),
        )],
    )
    .unwrap();
    let users = c.users().unwrap();
    assert!(users.verify(b"a", b"abc").is_some());
    assert!(users.verify(b"b", b"xyz").is_some());
}

#[test]
fn validate_rejects_malformed_hashes_naming_the_source() {
    let root = tempfile::tempdir().unwrap();
    let bad = "sha256:deadbeef";
    let secret = "deadbeef";

    let mut c = valid(&root);
    c.auth = vec!["ok:1".into(), format!("b:{bad}")];
    let e = err_of(&c);
    assert!(e.contains("--auth value 2") && e.contains("sha256"), "{e}");
    assert!(!e.contains(secret), "{e}");

    let mut c = valid(&root);
    c.username = Some("u".into());
    c.password = Some(bad.into());
    let e = err_of(&c);
    assert!(e.contains("--password") && e.contains("64"), "{e}");
    assert!(!e.contains(secret), "{e}");

    let c = try_parse_env(
        &[],
        &[("SERV_USERNAME", "u"), ("SERV_PASSWORD", "sha512:abcd")],
    )
    .unwrap();
    let e = c.users().unwrap_err().to_string();
    assert!(e.contains("SERV_PASSWORD") && e.contains("128"), "{e}");
    assert!(!e.contains("abcd"), "{e}");

    let c = try_parse_env(&[], &[("SERV_AUTH", &format!("a:1\nb:{bad}"))]).unwrap();
    let e = c.users().unwrap_err().to_string();
    assert!(e.contains("--auth value 2"), "{e}");
    assert!(!e.contains(secret), "{e}");
}

/// `--username alice:s3cret` is a password typed in the wrong flag, so the error must not
/// print it, from `Config::users` (via `validate`) or from the name check itself.
#[test]
fn bad_username_errors_do_not_echo_the_value() {
    let root = tempfile::tempdir().unwrap();
    let mut c = valid(&root);
    c.username = Some("alice:s3cret".into());
    c.password = Some("x".into());
    for e in [err_of(&c), c.users().unwrap_err().to_string()] {
        assert!(e.contains("--username") && e.contains("':'"), "{e}");
        assert!(!e.contains("s3cret") && !e.contains("alice"), "{e}");
    }
    c.username = None;
    c.password = None;
    c.auth = vec!["alice:s3cret:more".into()];
    c.validate().unwrap();
    c.auth = vec!["bo\nb:pw".into()];
    let e = err_of(&c);
    assert!(e.contains("--auth value 1") && e.contains("control"), "{e}");
    assert!(!e.contains("bo"), "{e}");
}

#[test]
fn validate_tls_refuses_a_key_inside_the_served_folder() {
    let root = tempfile::tempdir().unwrap();
    let key = root.path().join("key.pem");
    let cert = root.path().join("cert.pem");
    std::fs::write(&key, "test key").unwrap();
    std::fs::write(&cert, "test certificate").unwrap();
    let c = parse(&[
        "--tls",
        "-K",
        key.to_str().unwrap(),
        "--cert",
        cert.to_str().unwrap(),
        root.path().to_str().unwrap(),
    ]);
    let e = err_of(&c);
    assert!(e.contains("--key") && e.contains("SERV_KEY"), "{e}");
    assert!(e.contains("inside the served folder"), "{e}");
}

#[test]
fn validate_tls_refuses_the_key_as_the_single_served_file() {
    let root = tempfile::tempdir().unwrap();
    let mut c = valid(&root);
    c.tls = true;
    c.key = root.path().join("key.pem");
    c.cert = root.path().join("cert.pem");
    c.root = c.key.clone();
    std::fs::write(&c.key, "test key").unwrap();
    std::fs::write(&c.cert, "test certificate").unwrap();
    let e = err_of(&c);
    assert!(
        e.contains("--key") && e.contains("is the served file"),
        "{e}"
    );
}

#[cfg(any(unix, windows))]
#[test]
fn validate_tls_refuses_a_hard_link_to_the_single_served_file() {
    let root = tempfile::tempdir().unwrap();
    let mut c = valid(&root);
    c.tls = true;
    c.key = root.path().join("key.pem");
    c.cert = root.path().join("cert.pem");
    c.root = root.path().join("served.txt");
    std::fs::write(&c.key, "test key").unwrap();
    std::fs::write(&c.cert, "test certificate").unwrap();
    std::fs::write(&c.root, "test key").unwrap();
    c.validate().unwrap();

    std::fs::remove_file(&c.root).unwrap();
    std::fs::hard_link(&c.key, &c.root).unwrap();
    let e = err_of(&c);
    assert!(
        e.contains("--key") && e.contains("is the served file"),
        "{e}"
    );
}

#[cfg(unix)]
#[test]
fn validate_tls_refuses_a_symlink_to_a_key_inside_the_served_folder() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let key = root.path().join("key.pem");
    let mut c = valid(&root);
    c.tls = true;
    c.key = outside.path().join("link.pem");
    c.cert = outside.path().join("cert.pem");
    std::fs::write(&key, "test key").unwrap();
    std::fs::write(&c.cert, "test certificate").unwrap();
    std::os::unix::fs::symlink(&key, &c.key).unwrap();
    let e = err_of(&c);
    assert!(
        e.contains("--key") && e.contains("inside the served folder"),
        "{e}"
    );
}

/// A link in the served folder serves the key once links are followed, whether `--key` names the
/// link or only goes through it.
#[cfg(unix)]
#[test]
fn validate_tls_refuses_a_key_reached_through_a_link_in_the_served_folder() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let real = outside.path().join("key.pem");
    let cert = outside.path().join("cert.pem");
    std::fs::write(&real, "test key").unwrap();
    std::fs::write(&cert, "test certificate").unwrap();
    // A link in the root to the key, and a link outside to that link.
    let link = root.path().join("key.pem");
    symlink(&real, &link).unwrap();
    let chain = outside.path().join("chain.pem");
    symlink(&link, &chain).unwrap();
    // A folder link in the root, on the way to the key.
    let folder = root.path().join("conf");
    symlink(outside.path(), &folder).unwrap();

    let mut c = valid(&root);
    c.tls = true;
    c.cert = cert;
    for key in [link, chain, folder.join("key.pem")] {
        c.key = key.clone();
        c.follow_external_symlinks = false;
        c.validate().unwrap();

        c.follow_external_symlinks = true;
        let e = err_of(&c);
        assert!(
            e.contains("--key") && e.contains("inside the served folder"),
            "{key:?}: {e}"
        );
    }

    // The real key outside the folder is still fine.
    c.key = real;
    c.validate().unwrap();
}

#[tokio::test]
async fn tls_starts_with_a_key_outside_the_served_folder() {
    let outside = tempfile::tempdir().unwrap();
    let tls = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    let cert = tls.cert.pem();
    let key = outside.path().join("key.pem");
    std::fs::write(&key, tls.signing_key.serialize_pem()).unwrap();
    let server = common::spawn(|c| {
        c.tls = true;
        c.key = key;
        c.cert = c.root.join("cert.pem");
        std::fs::write(&c.cert, &cert).unwrap();
    })
    .await;
    let client = reqwest::Client::builder()
        .tls_certs_only([reqwest::Certificate::from_pem(cert.as_bytes()).unwrap()])
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let res = client.get(server.at("/cert.pem")).send().await.unwrap();
    assert_eq!(res.status(), reqwest::StatusCode::OK);
    assert_eq!(res.text().await.unwrap(), cert);
}

#[test]
fn validate_tls_files() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let mut c = valid(&root);
    c.tls = true;
    c.cert = root.path().join("cert.pem");
    c.key = outside.path().join("key.pem");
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

#[cfg(unix)]
#[test]
fn validate_tls_refuses_a_unix_socket() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let mut c = valid(&root);
    c.tls = true;
    c.cert = root.path().join("cert.pem");
    c.key = outside.path().join("key.pem");
    std::fs::write(&c.cert, "x").unwrap();
    std::fs::write(&c.key, "x").unwrap();
    c.address = vec![v4("127.0.0.1"), sock("unix:/tmp/s.sock")];
    let e = err_of(&c);
    assert!(e.contains("--tls") && e.contains("unix:/tmp/s.sock"), "{e}");
    // Without a socket the same config is fine, and so is a socket without --tls.
    c.address = vec![v4("127.0.0.1")];
    c.validate().unwrap();
    c.address = vec![sock("unix:/tmp/s.sock")];
    c.tls = false;
    c.validate().unwrap();
}

#[test]
fn upload_expiry_flag_and_env() {
    let secs = |c: Config| c.upload_expiry().as_secs();
    let c = parse(&["--upload-expiry", "12h"]);
    assert_eq!(c.upload_expiry.as_deref(), Some("12h"));
    assert_eq!(secs(c), 12 * 3600);
    assert_eq!(secs(parse(&["--upload-expiry", "90"])), 90);
    let c = try_parse_env(&[], &[("SERV_UPLOAD_EXPIRY", "7d")]).unwrap();
    assert_eq!(secs(c), 7 * 86_400);
    let c = try_parse_env(&["--upload-expiry", "1h"], &[("SERV_UPLOAD_EXPIRY", "7d")]).unwrap();
    assert_eq!(secs(c), 3600);
    let c = try_parse_env(&[], &[("SERV_UPLOAD_EXPIRY", "")]).unwrap();
    assert_eq!(c.upload_expiry, None);
}

#[test]
fn validate_upload_expiry() {
    let root = tempfile::tempdir().unwrap();
    let mut c = valid(&root);
    for bad in ["soon", "1.5h", "5x", ""] {
        c.upload_expiry = Some(bad.into());
        let e = err_of(&c);
        assert!(e.contains("--upload-expiry") && e.contains(bad), "{e}");
    }
    for zero in ["0", "0s", "0d"] {
        c.upload_expiry = Some(zero.into());
        let e = err_of(&c);
        assert!(e.contains("--upload-expiry") && e.contains('0'), "{e}");
    }
    c.upload_expiry = Some("15m".into());
    c.validate().unwrap();
    assert_eq!(c.upload_expiry(), Duration::from_secs(900));
}

#[test]
fn trash_flag_and_env() {
    let days = |n: u64| Some(Duration::from_secs(n * 86_400));
    let c = parse(&["--trash"]);
    assert!(c.trash);
    assert_eq!(c.trash(), days(30));
    assert_eq!(parse(&["--trash", "--trash-expiry", "7d"]).trash(), days(7));
    let c = parse(&["--trash-expiry", "90"]);
    assert_eq!(c.trash_expiry.as_deref(), Some("90"));
    assert_eq!(c.trash_expiry(), Duration::from_secs(90));
    assert_eq!(c.trash(), None);
    let env = [("SERV_TRASH", "true"), ("SERV_TRASH_EXPIRY", "7d")];
    assert_eq!(try_parse_env(&[], &env).unwrap().trash(), days(7));
    let c = try_parse_env(&["--trash-expiry", "1d"], &env).unwrap();
    assert_eq!(c.trash(), days(1));
    let env = [("SERV_TRASH", ""), ("SERV_TRASH_EXPIRY", "")];
    let c = try_parse_env(&[], &env).unwrap();
    assert!(!c.trash);
    assert_eq!(c.trash_expiry, None);
}

#[test]
fn validate_trash_expiry() {
    let root = tempfile::tempdir().unwrap();
    let mut c = valid(&root);
    // Checked whether or not `--trash` is set.
    for trash in [false, cfg!(unix)] {
        c.trash = trash;
        for bad in ["soon", "1.5h", "5x", ""] {
            c.trash_expiry = Some(bad.into());
            let e = err_of(&c);
            assert!(e.contains("--trash-expiry") && e.contains(bad), "{e}");
        }
        for zero in ["0", "0s", "0d"] {
            c.trash_expiry = Some(zero.into());
            let e = err_of(&c);
            assert!(e.contains("--trash-expiry") && e.contains('0'), "{e}");
        }
        c.trash_expiry = Some("12h".into());
        c.validate().unwrap();
        assert_eq!(c.trash_expiry(), Duration::from_secs(12 * 3600));
    }
}

#[cfg(not(unix))]
#[test]
fn trash_is_refused_off_unix() {
    let root = tempfile::tempdir().unwrap();
    let mut c = valid(&root);
    c.trash = true;
    let e = err_of(&c);
    assert!(e.contains("--trash") && e.contains("Unix"), "{e}");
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
fn upload_mode_flag_and_env() {
    assert_eq!(parse(&[]).upload_mode, None);
    let bits = |c: Config| c.upload_mode.map(|m| m.bits());
    assert_eq!(bits(parse(&["--upload-mode", "644"])), Some(0o644));
    assert_eq!(bits(parse(&["--upload-mode", "0644"])), Some(0o644));
    let c = try_parse_env(&[], &[("SERV_UPLOAD_MODE", "600")]).unwrap();
    assert_eq!(bits(c), Some(0o600));
    let c = try_parse_env(&["--upload-mode", "640"], &[("SERV_UPLOAD_MODE", "600")]).unwrap();
    assert_eq!(bits(c), Some(0o640));
    let c = try_parse_env(&[], &[("SERV_UPLOAD_MODE", "")]).unwrap();
    assert_eq!(c.upload_mode, None);
}

#[test]
fn bad_upload_modes_fail() {
    for bad in ["abc", "888", "64", "1777", "0o644"] {
        let e = parse_err(&["--upload-mode", bad]).to_string();
        assert!(e.contains("--upload-mode") && e.contains(bad), "{e}");
    }
    let e = parse_err(&["--upload-mode", "1777"]).to_string();
    assert!(e.contains("setuid"), "{e}");
    assert!(try_parse_env(&[], &[("SERV_UPLOAD_MODE", "999")]).is_err());
}

#[cfg(unix)]
#[test]
fn validate_accepts_upload_mode_on_unix() {
    let root = tempfile::tempdir().unwrap();
    let mut c = valid(&root);
    c.upload_mode = Some(serv::write::UploadMode::parse("644").unwrap());
    c.validate().unwrap();
}

#[cfg(not(unix))]
#[test]
fn validate_refuses_upload_mode_off_unix() {
    let root = tempfile::tempdir().unwrap();
    let mut c = valid(&root);
    c.upload_mode = Some(serv::write::UploadMode::parse("644").unwrap());
    let e = err_of(&c);
    assert!(e.contains("--upload-mode") && e.contains("Unix"), "{e}");
}

#[test]
fn validate_title() {
    let root = tempfile::tempdir().unwrap();
    let mut c = valid(&root);
    for empty in ["", "   ", "\u{200B}", " \u{200C}\u{200D}\u{2060}\u{FEFF} "] {
        c.title = Some(empty.into());
        let e = err_of(&c);
        assert!(e.contains("--title") && e.contains("empty"), "{e}");
    }
    for bad in [
        "a\nb",
        "a\tb",
        "a\x1b[31m",
        "a\u{2028}b",
        "a\u{2029}b",
        "a\u{202E}b",
        "a\u{202A}b",
        "a\u{2066}b",
        "a\u{2069}b",
    ] {
        c.title = Some(bad.into());
        let e = err_of(&c);
        assert!(
            e.contains("--title") && e.contains("control characters"),
            "{e}"
        );
    }
    for good in ["Family photos", "日本語 <b>&", "a\u{200B}b", "\u{200B}x"] {
        c.title = Some(good.into());
        c.validate().unwrap();
    }
}

#[test]
fn an_empty_title_flag_fails_validation() {
    let root = tempfile::tempdir().unwrap();
    let c = parse(&["--title", "", root.path().to_str().unwrap()]);
    let e = c
        .validate()
        .expect_err("an empty title should fail")
        .to_string();
    assert!(e.contains("--title") && e.contains("empty"), "{e}");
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
fn has_auth_counts_auth_values() {
    let root = tempfile::tempdir().unwrap();
    let mut c = valid(&root);
    assert!(!c.has_auth());
    c.auth = vec!["a:1".into()];
    assert!(c.has_auth());
    c.auth.clear();
    c.username = Some("u".into());
    c.password = Some("p".into());
    assert!(c.has_auth());
}

#[test]
fn validate_open_write_with_auth_values() {
    let root = tempfile::tempdir().unwrap();
    let mut c = valid(&root);
    c.write = true;
    c.address = vec![Ipv4Addr::UNSPECIFIED.into()];
    let e = err_of(&c);
    assert!(e.contains("--auth"), "{e}");
    c.auth = vec!["a:1".into()];
    c.validate().unwrap();
}

#[test]
fn validate_open_write() {
    let root = tempfile::tempdir().unwrap();
    let mut c = valid(&root);
    c.write = true;
    c.validate().unwrap(); // loopback is fine

    c.address = vec![Ipv4Addr::UNSPECIFIED.into()];
    let e = err_of(&c);
    assert!(e.contains("--username") && e.contains("--password"), "{e}");
    assert!(
        e.contains("--auth") && e.contains("--unsafe-open-write"),
        "{e}"
    );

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

#[test]
fn validate_open_write_checks_every_address() {
    let root = tempfile::tempdir().unwrap();
    let mut c = valid(&root);
    c.write = true;
    c.address = vec![v4("127.0.0.1"), v6("::1")];
    c.validate().unwrap();

    c.address = vec![v4("127.0.0.1"), v4("192.168.1.5")];
    let e = err_of(&c);
    assert!(e.contains("--write on 192.168.1.5 would"), "{e}");

    c.address = vec![v4("0.0.0.0"), v6("::")];
    assert!(err_of(&c).contains("0.0.0.0 and ::"));
}

#[cfg(unix)]
#[test]
fn validate_open_write_treats_a_socket_as_local() {
    let root = tempfile::tempdir().unwrap();
    let mut c = valid(&root);
    c.write = true;
    c.address = vec![sock("unix:/tmp/s.sock")];
    c.validate().unwrap();

    c.address = vec![sock("unix:/tmp/s.sock"), v4("192.168.1.5")];
    let e = err_of(&c);
    assert!(e.contains("--write on 192.168.1.5 would"), "{e}");
    assert!(!e.contains("unix:"), "{e}");
}

// ---- binding ----

/// Whether this host can bind `[::1]`; IPv6 tests return early when it can't.
fn ipv6_available() -> bool {
    let ok = std::net::TcpListener::bind("[::1]:0").is_ok();
    if !ok {
        eprintln!("skipping: [::1] can't be bound on this host");
    }
    ok
}

#[tokio::test]
async fn port_zero_is_ephemeral() {
    let root = tempfile::tempdir().unwrap();
    let mut c = valid(&root);
    c.port = Some(0);
    let ls = serv::server::bind(&c).await.unwrap();
    assert_ne!(ls[0].local_addr().unwrap().port(), 0);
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
    let ls = serv::server::bind_first_free(&c, start, end).await.unwrap();
    let got = ls[0].local_addr().unwrap().port();
    assert!(got > start && got <= end, "{got} not in ({start}, {end}]");

    // A fully busy range fails.
    let err = serv::server::bind_first_free(&c, start, start)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::AddrInUse);
}

#[tokio::test]
async fn auto_port_skips_a_port_busy_on_one_of_two_addresses() {
    if !ipv6_available() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    // Busy on `::1` only: `127.0.0.1` is free on the same port.
    let busy = std::net::TcpListener::bind("[::1]:0").unwrap();
    let start = busy.local_addr().unwrap().port();
    let mut c = valid(&root);
    c.address = vec![v4("127.0.0.1"), v6("::1")];
    let ls = serv::server::bind_first_free(&c, start, start.saturating_add(20))
        .await
        .unwrap();
    assert_eq!(ls.len(), 2);
    let port = ls[0].local_addr().unwrap().port();
    assert!(port > start, "{port} should be past {start}");
    assert_eq!(ls[1].local_addr().unwrap().port(), port);
}

#[tokio::test]
async fn binding_the_default_gives_the_ipv4_listener_on_one_port() {
    let root = tempfile::tempdir().unwrap();
    let mut c = valid(&root);
    c.address = serv::bind::BindAddr::defaults();
    c.address_is_default = true;
    let ls = serv::server::bind(&c).await.unwrap();
    assert!(matches!(ls.len(), 1 | 2), "{} listeners", ls.len());
    let first = ls[0].local_addr().unwrap();
    assert!(first.is_ipv4());
    for l in &ls {
        assert_eq!(l.local_addr().unwrap().port(), first.port());
    }
}

#[tokio::test]
async fn one_server_answers_on_two_addresses() {
    if !ipv6_available() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let mut c = valid(&root);
    c.cache_dir = root.path().join("cache");
    c.address = vec![v4("127.0.0.1"), v6("::1")];
    let ls = serv::server::bind(&c).await.unwrap();
    assert_eq!(ls.len(), 2);
    let port = ls[0].local_addr().unwrap().port();
    let task = tokio::spawn(serv::serve_all(ls, c));
    let client = reqwest::Client::new();
    for host in ["127.0.0.1", "[::1]"] {
        let url = format!("http://{host}:{port}/__serv/health");
        let res = client.get(&url).send().await.unwrap();
        assert!(res.status().is_success(), "{url}: {}", res.status());
    }
    task.abort();
}

#[test]
fn package_is_named_serv_cli() {
    assert_eq!(env!("CARGO_PKG_NAME"), "serv-cli");
}

#[test]
fn binary_prints_version() {
    let out = serv_bin().arg("--version").output().unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).unwrap();
    let line = stdout.lines().next().unwrap();
    assert!(line.starts_with("serv "), "{line}");
    assert!(line.contains(env!("CARGO_PKG_VERSION")), "{line}");
}

const ALL_ON: [&str; 6] = ["true", "1", "yes", "on", "TRUE", "Yes"];
const ALL_OFF: [&str; 5] = ["false", "0", "no", "off", "FALSE"];

fn parse_env(env: &[(&str, &str)]) -> Config {
    try_parse_env(&[], env).unwrap_or_else(|e| panic!("{env:?}: {e}"))
}

#[test]
fn every_arg_has_its_env_var() {
    for arg in raw_command().get_arguments() {
        let id = arg.get_id().as_str();
        if id == "version" || id == "help" {
            continue;
        }
        if ["hash_password", "completions", "manpage"].contains(&id) {
            // A one-shot action: a variable would make every start print and exit.
            assert!(arg.get_env().is_none(), "--{id} must have no env var");
            continue;
        }
        let want = format!("SERV_{}", id.to_uppercase());
        let got = arg.get_env().map(|v| v.to_string_lossy().into_owned());
        assert_eq!(got.as_deref(), Some(want.as_str()), "arg `{id}`");
    }
}

#[test]
fn env_vars_set_every_kind_of_value() {
    let c = parse_env(&[
        ("SERV_PATH", "/srv/www"),
        ("SERV_PORT", "3000"),
        ("SERV_ADDRESS", "127.0.0.1"),
        ("SERV_EXT", "htm"),
        ("SERV_CACHE", "-1"),
        ("SERV_PROXY", "http://upstream.test"),
        ("SERV_CERT", "my-cert.pem"),
        ("SERV_KEY", "my-key.pem"),
        ("SERV_MIMETYPES", "my.types"),
        ("SERV_MAX_UPLOAD", "2G"),
        ("SERV_UPLOAD_EXPIRY", "12h"),
        ("SERV_TRASH_EXPIRY", "7d"),
        ("SERV_SHOW_DIR", "false"),
        ("SERV_INDEX", "false"),
    ]);
    assert_eq!(c.root, PathBuf::from("/srv/www"));
    assert_eq!(c.port, Some(3000));
    assert_eq!(c.address, vec![Ipv4Addr::LOCALHOST.into()]);
    assert_eq!(c.ext, "htm");
    assert_eq!(c.cache, Some(-1));
    assert_eq!(c.proxy.as_deref(), Some("http://upstream.test"));
    assert_eq!(c.cert, PathBuf::from("my-cert.pem"));
    assert_eq!(c.key, PathBuf::from("my-key.pem"));
    assert_eq!(c.mimetypes, Some(PathBuf::from("my.types")));
    assert_eq!(c.max_upload.as_deref(), Some("2G"));
    assert_eq!(c.upload_expiry.as_deref(), Some("12h"));
    assert_eq!(c.trash_expiry.as_deref(), Some("7d"));
    assert!(!c.show_dir && !c.index);
}

#[test]
fn env_vars_turn_every_switch_on() {
    let c = parse_env(&[
        ("SERV_GZIP", "true"),
        ("SERV_BROTLI", "true"),
        ("SERV_NO_COMPRESS", "true"),
        ("SERV_SILENT", "true"),
        ("SERV_UTC", "true"),
        ("SERV_LOG_IP", "true"),
        ("SERV_TLS", "true"),
        ("SERV_NO_DOTFILES", "true"),
        ("SERV_LIVE_RELOAD", "true"),
        ("SERV_WRITE", "true"),
        ("SERV_WEBDAV", "true"),
        ("SERV_TRASH", "true"),
        ("SERV_UNSAFE_OPEN_WRITE", "true"),
        ("SERV_FOLLOW_EXTERNAL_SYMLINKS", "true"),
        ("SERV_NO_THUMBS", "true"),
        ("SERV_NO_README", "true"),
        ("SERV_NO_QR", "true"),
        ("SERV_RANDOM_ROUTE", "true"),
    ]);
    assert!(c.random_route);
    assert!(c.gzip && c.brotli && !c.compress && c.silent && c.utc && c.log_ip && c.tls);
    assert!(!c.dotfiles && c.live_reload && c.write && c.webdav && c.unsafe_open_write);
    assert!(c.trash);
    assert!(c.follow_external_symlinks && !c.thumbs && !c.readme && !c.qr);
}

#[test]
fn env_vars_set_optional_value_flags() {
    let c = parse_env(&[
        ("SERV_CORS", "X-Foo"),
        ("SERV_OPEN", "/docs"),
        ("SERV_SPA", "app.html"),
        ("SERV_ROBOTS", "User-agent: *"),
        ("SERV_ANONYMOUS", "pub"),
    ]);
    assert_eq!(c.anonymous_dir.as_deref(), Some("pub"));
    assert_eq!(c.cors, Some(vec!["X-Foo".to_string()]));
    assert_eq!(c.open.as_deref(), Some("/docs"));
    assert_eq!(c.spa.as_deref(), Some("app.html"));
    assert_eq!(c.robots.as_deref(), Some("User-agent: *"));
}

#[test]
fn booleans_accept_the_usual_words() {
    for word in ALL_ON {
        assert!(
            parse_env(&[("SERV_WRITE", word)]).write,
            "SERV_WRITE={word}"
        );
        assert!(
            parse_env(&[("SERV_SHOW_DIR", word)]).show_dir,
            "SERV_SHOW_DIR={word}"
        );
    }
    for word in ALL_OFF {
        assert!(
            !parse_env(&[("SERV_WRITE", word)]).write,
            "SERV_WRITE={word}"
        );
        assert!(
            !parse_env(&[("SERV_SHOW_DIR", word)]).show_dir,
            "SERV_SHOW_DIR={word}"
        );
    }
    try_parse_env(&[], &[("SERV_WRITE", "maybe")]).unwrap_err();
    try_parse_env(&[], &[("SERV_SHOW_DIR", "maybe")]).unwrap_err();
}

#[test]
fn negative_switch_variable_turns_the_feature_off() {
    assert!(!parse_env(&[("SERV_NO_THUMBS", "true")]).thumbs);
    assert!(parse_env(&[("SERV_NO_THUMBS", "false")]).thumbs);
    assert!(!parse_env(&[("SERV_NO_README", "true")]).readme);
    assert!(parse_env(&[("SERV_NO_README", "false")]).readme);
}

#[test]
fn flags_win_over_env_vars() {
    let c = try_parse_env(&["-p", "2"], &[("SERV_PORT", "1")]).unwrap();
    assert_eq!(c.port, Some(2));
    let c = try_parse_env(&["--write"], &[("SERV_WRITE", "false")]).unwrap();
    assert!(c.write);
    let c = try_parse_env(&["-d", "true"], &[("SERV_SHOW_DIR", "false")]).unwrap();
    assert!(c.show_dir);
    let c = try_parse_env(&["dist"], &[("SERV_PATH", "/srv")]).unwrap();
    assert_eq!(c.root, PathBuf::from("dist"));
}

#[test]
fn empty_env_vars_count_as_unset() {
    let empty = [
        ("SERV_PORT", ""),
        ("SERV_GZIP", ""),
        ("SERV_CORS", ""),
        ("SERV_SPA", ""),
        ("SERV_SHOW_DIR", ""),
        ("SERV_PATH", ""),
    ];
    let got = parse_env(&empty);
    let want = parse(&[]);
    assert_eq!(got.port, want.port);
    assert_eq!(got.gzip, want.gzip);
    assert_eq!(got.cors, want.cors);
    assert_eq!(got.spa, want.spa);
    assert_eq!(got.show_dir, want.show_dir);
    assert_eq!(got.root, want.root);
}

#[test]
fn empty_credential_variables_fail() {
    for var in ["SERV_USERNAME", "SERV_PASSWORD", "SERV_AUTH"] {
        let err = try_parse_env(&[], &[(var, "")]).unwrap_err().to_string();
        assert!(
            err.contains(&format!(
                "{var} is set but empty; unset it or give it a value"
            )),
            "{err}"
        );
    }
    // The flag on the command line wins over an empty variable.
    try_parse_env(
        &["--username", "me", "--password", "pw"],
        &[("SERV_USERNAME", ""), ("SERV_PASSWORD", "")],
    )
    .unwrap();
}

#[test]
fn invalid_env_values_fail() {
    try_parse_env(&[], &[("SERV_PORT", "abc")]).unwrap_err();
}

#[test]
fn help_lists_variable_names_but_not_values() {
    let _g = lock();
    let names = env_vars();
    assert!(names.len() > 3);
    // SAFETY: every env access in this test binary happens while holding `ENV`.
    unsafe {
        std::env::set_var("SERV_PASSWORD", "hunter2");
        std::env::set_var("SERV_PROXY", "http://secret.test");
    }
    let err = Cli::try_parse_from(["serv", "--help"]);
    unsafe {
        std::env::remove_var("SERV_PASSWORD");
        std::env::remove_var("SERV_PROXY");
    }
    let text = err.unwrap_err().render().to_string();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    for name in names {
        assert!(text.contains(&format!("[env: {name}]")), "{name} missing");
    }
    assert!(!text.contains("hunter2") && !text.contains("secret.test"));
}

const BOOL_WORDS_ON: [&str; 9] = ["true", "TRUE", "1", "yes", "on", "y", "t", "On", "YES"];
const BOOL_WORDS_OFF: [&str; 9] = ["false", "FALSE", "0", "no", "off", "n", "f", "Off", "NO"];

#[test]
fn bare_optional_flag_equals_its_variable_set_to_true() {
    let mut cmd = raw_command();
    cmd.build();
    let optional: Vec<_> = cmd
        .get_arguments()
        .filter(|a| a.get_action().takes_values())
        .filter(|a| a.get_num_args().is_some_and(|n| n.min_values() == 0))
        .filter_map(|a| {
            let flag = match (a.get_long(), a.get_short()) {
                (Some(long), _) => format!("--{long}"),
                (None, Some(short)) => format!("-{short}"),
                _ => return None,
            };
            Some((flag, a.get_env()?.to_string_lossy().into_owned()))
        })
        .collect();
    assert!(optional.len() >= 4, "{optional:?}");
    for (flag, var) in optional {
        let bare = try_parse_env(&[&flag], &[]).unwrap();
        let from_env = try_parse_env(&[], &[(&var, "true")]).unwrap();
        assert_eq!(
            format!("{bare:?}"),
            format!("{from_env:?}"),
            "{flag} / {var}"
        );
    }
}

#[test]
fn optional_value_variables() {
    assert_eq!(parse_env(&[("SERV_CORS", "true")]).cors, Some(vec![]));
    let c = parse_env(&[("SERV_CORS", "X-Foo, X-Bar")]);
    assert_eq!(c.cors, Some(vec!["X-Foo".to_string(), "X-Bar".to_string()]));
    assert_eq!(
        parse_env(&[("SERV_SPA", "app.html")]).spa.as_deref(),
        Some("app.html")
    );
    assert_eq!(
        parse_env(&[("SERV_SPA", "true")]).spa.as_deref(),
        Some("index.html")
    );
    assert_eq!(
        parse_env(&[("SERV_OPEN", "/docs/")]).open.as_deref(),
        Some("/docs/")
    );
    assert_eq!(
        parse_env(&[("SERV_OPEN", "true")]).open.as_deref(),
        Some("/")
    );
    assert_eq!(
        parse_env(&[("SERV_ROBOTS", "true")]).robots.as_deref(),
        Some(DEFAULT_ROBOTS)
    );
    let c = parse_env(&[("SERV_ANONYMOUS", "true")]);
    assert!(c.anonymous && c.anonymous_dir.is_none());
    let c = parse_env(&[("SERV_ANONYMOUS", "inbox")]);
    assert!(!c.anonymous);
    assert_eq!(c.anonymous_dir.as_deref(), Some("inbox"));
    assert_eq!(
        parse_env(&[("SERV_ROBOTS", "User-agent: bot\nDisallow: /x")])
            .robots
            .as_deref(),
        Some("User-agent: bot\nDisallow: /x")
    );
}

#[test]
fn false_turns_optional_value_flags_off() {
    let c = parse_env(&[
        ("SERV_CORS", "false"),
        ("SERV_OPEN", "false"),
        ("SERV_SPA", "false"),
        ("SERV_ROBOTS", "false"),
        ("SERV_ANONYMOUS", "false"),
    ]);
    assert!(!c.anonymous && c.anonymous_dir.is_none());
    assert_eq!(c.cors, None);
    assert_eq!(c.open, None);
    assert_eq!(c.spa, None);
    assert_eq!(c.robots, None);
    assert_eq!(parse(&["--spa=false"]).spa, None);
    assert_eq!(parse(&["--spa=true"]).spa.as_deref(), Some("index.html"));
}

#[test]
fn optional_values_read_the_same_words_as_switches() {
    for word in BOOL_WORDS_ON {
        assert!(parse_env(&[("SERV_GZIP", word)]).gzip, "SERV_GZIP={word}");
        assert_eq!(
            parse_env(&[("SERV_SPA", word)]).spa.as_deref(),
            Some("index.html"),
            "SERV_SPA={word}"
        );
        let c = parse_env(&[("SERV_ANONYMOUS", word)]);
        assert!(c.anonymous, "SERV_ANONYMOUS={word}");
        assert_eq!(c.anonymous_dir, None, "SERV_ANONYMOUS={word}");
    }
    for word in BOOL_WORDS_OFF {
        assert!(!parse_env(&[("SERV_GZIP", word)]).gzip, "SERV_GZIP={word}");
        assert_eq!(
            parse_env(&[("SERV_SPA", word)]).spa,
            None,
            "SERV_SPA={word}"
        );
        let c = parse_env(&[("SERV_ANONYMOUS", word)]);
        assert!(!c.anonymous, "SERV_ANONYMOUS={word}");
        assert_eq!(c.anonymous_dir, None, "SERV_ANONYMOUS={word}");
    }
}

// ---- --allow-* switches ----

mod allow_switches {
    use super::*;
    use serv::access::{Caller, Op, Ops};

    const FLAGS: [(&str, &str); 5] = [
        ("--allow-upload", "SERV_ALLOW_UPLOAD"),
        ("--allow-mkdir", "SERV_ALLOW_MKDIR"),
        ("--allow-rename", "SERV_ALLOW_RENAME"),
        ("--allow-delete", "SERV_ALLOW_DELETE"),
        ("--allow-edit", "SERV_ALLOW_EDIT"),
    ];

    fn fields(c: &Config) -> [bool; 5] {
        [
            c.allow_upload,
            c.allow_mkdir,
            c.allow_rename,
            c.allow_delete,
            c.allow_edit,
        ]
    }

    fn ops_of(flags: &[&str]) -> Ops {
        parse(flags).write_ops()
    }

    #[test]
    fn defaults_are_off() {
        let c = parse(&[]);
        assert_eq!(fields(&c), [false; 5]);
        assert!(c.write_ops().is_empty());
    }

    #[test]
    fn each_flag_sets_only_its_field() {
        for (i, (flag, _)) in FLAGS.iter().enumerate() {
            let c = parse(&[flag]);
            let mut want = [false; 5];
            want[i] = true;
            assert_eq!(fields(&c), want, "{flag}");
            assert!(!c.write, "{flag}");
        }
    }

    #[test]
    fn write_leaves_the_fields_false_but_means_all_five() {
        let c = parse(&["--write"]);
        assert_eq!(fields(&c), [false; 5]);
        assert_eq!(c.write_ops(), Ops::WRITE);
    }

    #[test]
    fn write_ops_table() {
        assert!(ops_of(&[]).is_empty());
        assert_eq!(ops_of(&["--allow-upload"]), Ops::NONE.with(Op::Upload));
        assert_eq!(ops_of(&["--allow-mkdir"]), Ops::NONE.with(Op::Mkdir));
        assert_eq!(ops_of(&["--allow-rename"]), Ops::NONE.with(Op::Rename));
        assert_eq!(ops_of(&["--allow-delete"]), Ops::NONE.with(Op::Delete));
        assert_eq!(ops_of(&["--allow-edit"]), Ops::NONE.with(Op::Edit));
        assert_eq!(
            ops_of(&["--allow-upload", "--allow-delete"]),
            Ops::NONE.with(Op::Upload).with(Op::Delete)
        );
        assert_eq!(ops_of(&["--write", "--allow-rename"]), Ops::WRITE);
        assert_eq!(
            ops_of(&[
                "--allow-upload",
                "--allow-mkdir",
                "--allow-rename",
                "--allow-delete",
                "--allow-edit"
            ]),
            Ops::WRITE
        );
    }

    #[test]
    fn env_vars_turn_a_switch_on_or_leave_it_off() {
        for (i, (_, var)) in FLAGS.iter().enumerate() {
            let on = try_parse_env(&[], &[(var, "true")]).unwrap();
            let mut want = [false; 5];
            want[i] = true;
            assert_eq!(fields(&on), want, "{var}=true");
            let off = try_parse_env(&[], &[(var, "false")]).unwrap();
            assert_eq!(fields(&off), [false; 5], "{var}=false");
        }
    }

    #[test]
    fn a_value_with_equals_is_a_folder() {
        let c = parse(&["--allow-upload=inbox"]);
        assert_eq!(c.root, default_root_in(std::path::Path::new(".")));
        assert_eq!(fields(&c), [false; 5]);
        assert_eq!(c.allow_dirs, vec![(Op::Upload, "inbox".to_string())]);
        assert!(c.write_ops().is_empty());
    }

    #[test]
    fn each_flag_and_variable_takes_a_folder() {
        for (i, (flag, var)) in FLAGS.iter().enumerate() {
            let op = Op::WRITE[i];
            let c = parse(&[&format!("{flag}=inbox")]);
            assert_eq!(c.allow_dirs, vec![(op, "inbox".to_string())], "{flag}");
            assert_eq!(fields(&c), [false; 5], "{flag}");
            let c = try_parse_env(&[], &[(var, "inbox")]).unwrap();
            assert_eq!(c.allow_dirs, vec![(op, "inbox".to_string())], "{var}");
            assert_eq!(fields(&c), [false; 5], "{var}");
        }
    }

    #[test]
    fn boolean_words_are_the_bare_flag_or_off() {
        for (i, (flag, _)) in FLAGS.iter().enumerate() {
            let mut want = [false; 5];
            want[i] = true;
            for word in ["true", "1", "yes"] {
                let c = parse(&[&format!("{flag}={word}")]);
                assert_eq!(fields(&c), want, "{flag}={word}");
                assert!(c.allow_dirs.is_empty(), "{flag}={word}");
            }
            let c = parse(&[&format!("{flag}=false")]);
            assert_eq!(fields(&c), [false; 5]);
            assert!(c.allow_dirs.is_empty());
        }
    }

    #[test]
    fn a_folder_named_like_a_boolean_is_written_with_a_dot() {
        let c = parse(&["--allow-upload=./true"]);
        assert_eq!(c.allow_dirs, vec![(Op::Upload, "./true".to_string())]);
        assert!(!c.allow_upload);
    }

    #[test]
    fn a_flag_given_twice_is_a_parse_error() {
        parse_err(&["--allow-upload=a", "--allow-upload=b"]);
        parse_err(&["--allow-upload", "--allow-upload=b"]);
    }

    /// A served folder holding `inbox`, `trash` and `a/b`, and a file.
    fn site() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        for d in ["inbox", "trash", "a/b"] {
            std::fs::create_dir_all(root.path().join(d)).unwrap();
        }
        std::fs::write(root.path().join("file.txt"), "x").unwrap();
        root
    }

    fn with_root(root: &tempfile::TempDir, flags: &[&str]) -> Config {
        let mut c = parse(flags);
        c.root = root.path().to_path_buf();
        c.address = vec![Ipv4Addr::LOCALHOST.into()];
        c
    }

    fn folder_ops(a: &serv::access::Access, caller: &Caller, dir: &str) -> Ops {
        a.ops(caller, std::path::Path::new(dir))
    }

    #[test]
    fn a_boolean_word_that_names_a_folder_stops_serv() {
        let root = site();
        for word in ["true", "t", "y", "yes", "on", "1"] {
            std::fs::create_dir(root.path().join(word)).unwrap();
            let c = with_root(&root, &[&format!("--allow-upload={word}")]);
            let msg = c.validate().unwrap_err().to_string();
            assert!(
                msg.contains(&format!("--allow-upload=./{word}")),
                "{word}: {msg}"
            );
            assert!(msg.contains("--allow-upload"), "{word}: {msg}");
            // The dot form names the folder, and goes through.
            let c = with_root(&root, &[&format!("--allow-upload=./{word}")]);
            c.validate().unwrap();
        }
    }

    #[test]
    fn a_boolean_word_without_such_a_folder_is_the_bare_flag() {
        let root = site();
        // `off` and `false` read as off, even with a folder of that name.
        std::fs::create_dir(root.path().join("false")).unwrap();
        for word in ["true", "yes", "1", "false"] {
            let c = with_root(&root, &[&format!("--allow-delete={word}")]);
            c.validate().unwrap();
        }
    }

    #[test]
    fn access_gives_a_folder_its_own_rule() {
        let root = site();
        let anon = Caller::Anonymous;
        let c = with_root(&root, &["--allow-upload=inbox"]);
        c.validate().unwrap();
        let a = c.access().unwrap();
        assert_eq!(folder_ops(&a, &anon, ""), Ops::READ);
        assert_eq!(folder_ops(&a, &anon, "inbox"), Ops::READ.with(Op::Upload));
        assert_eq!(
            folder_ops(&a, &anon, "inbox/deeper"),
            Ops::READ.with(Op::Upload)
        );
        assert_eq!(folder_ops(&a, &anon, "trash"), Ops::READ);
    }

    #[test]
    fn allow_edit_with_a_folder_builds_its_own_rule() {
        let root = site();
        let anon = Caller::Anonymous;
        let c = with_root(&root, &["--allow-edit=inbox"]);
        c.validate().unwrap();
        let a = c.access().unwrap();
        assert_eq!(folder_ops(&a, &anon, ""), Ops::READ);
        assert_eq!(folder_ops(&a, &anon, "inbox"), Ops::READ.with(Op::Edit));
        assert_eq!(c.write_ops(), Ops::NONE);
    }

    #[test]
    fn a_folder_adds_to_the_bare_flags_above_it() {
        let root = site();
        let anon = Caller::Anonymous;
        let c = with_root(&root, &["--allow-upload", "--allow-delete=trash"]);
        let a = c.access().unwrap();
        assert_eq!(folder_ops(&a, &anon, ""), Ops::READ.with(Op::Upload));
        assert_eq!(
            folder_ops(&a, &anon, "trash"),
            Ops::READ.with(Op::Upload).with(Op::Delete)
        );
    }

    #[test]
    fn two_flags_on_one_folder_make_one_rule() {
        let root = site();
        let anon = Caller::Anonymous;
        let c = with_root(&root, &["--allow-upload=inbox", "--allow-delete=inbox/"]);
        let a = c.access().unwrap();
        assert_eq!(a.rules().count(), 2);
        assert_eq!(
            folder_ops(&a, &anon, "inbox"),
            Ops::READ.with(Op::Upload).with(Op::Delete)
        );
    }

    #[test]
    fn spellings_of_one_folder_are_the_same_rule() {
        let root = site();
        for dir in ["/inbox", "inbox/", "./inbox", "inbox"] {
            let c = with_root(&root, &[&format!("--allow-upload={dir}")]);
            let a = c.access().unwrap();
            let folders: Vec<String> = a.rules().map(|r| r.to_string()).collect();
            assert_eq!(folders, ["/", "/inbox"], "{dir}");
        }
    }

    #[test]
    fn a_root_folder_is_the_bare_flag() {
        let root = site();
        let anon = Caller::Anonymous;
        let c = with_root(&root, &["--allow-upload=/"]);
        let a = c.access().unwrap();
        assert_eq!(a.rules().count(), 1);
        assert_eq!(folder_ops(&a, &anon, "x"), Ops::READ.with(Op::Upload));
    }

    #[test]
    fn with_users_a_folder_grants_go_to_users() {
        let root = site();
        let anon = Caller::Anonymous;
        let alice = Caller::User("alice".into());
        let c = with_root(&root, &["--allow-upload=inbox", "--auth", "alice:pw"]);
        let a = c.access().unwrap();
        assert!(folder_ops(&a, &anon, "inbox").is_empty());
        assert_eq!(folder_ops(&a, &alice, "inbox"), Ops::READ.with(Op::Upload));
        assert_eq!(folder_ops(&a, &alice, ""), Ops::READ);
    }

    #[test]
    fn validate_refuses_a_bad_folder_and_names_the_flag() {
        let root = site();
        for (flag, _) in FLAGS {
            for (dir, why) in [
                ("missing", "does not exist"),
                ("file.txt", "not a folder"),
                ("a/../b", "'..'"),
                ("", "empty"),
            ] {
                let c = with_root(&root, &[&format!("{flag}={dir}")]);
                let e = err_of(&c);
                assert!(e.contains(flag), "{flag}={dir}: {e}");
                assert!(e.contains(why), "{flag}={dir}: {e}");
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_absolute_folder_is_read_from_the_served_folder() {
        let root = site();
        let inbox = root.path().join("inbox");
        // The absolute path of an existing folder isn't found below the root, and the message
        // says what was looked up and that a folder is relative to the served folder.
        let c = with_root(&root, &[&format!("--allow-upload={}", inbox.display())]);
        let e = err_of(&c);
        assert!(e.contains("does not exist"), "{e}");
        assert!(e.contains("relative to the served folder"), "{e}");
        let looked_up = root.path().join(inbox.strip_prefix("/").unwrap());
        assert!(e.contains(&looked_up.display().to_string()), "{e}");
    }

    #[cfg(unix)]
    #[test]
    fn validate_refuses_a_symlinked_folder_or_one_below_a_link() {
        let root = site();
        std::os::unix::fs::symlink("inbox", root.path().join("link")).unwrap();
        std::os::unix::fs::symlink("a", root.path().join("alink")).unwrap();
        for dir in ["link", "alink/b"] {
            let c = with_root(&root, &[&format!("--allow-upload={dir}")]);
            let e = err_of(&c);
            assert!(e.contains("--allow-upload"), "{dir}: {e}");
            assert!(e.contains("symlink"), "{dir}: {e}");
        }
    }

    #[test]
    fn open_write_check_names_a_folder_flag() {
        let root = site();
        let mut c = with_root(&root, &["--allow-upload=inbox"]);
        c.validate().unwrap();
        c.address = vec![Ipv4Addr::UNSPECIFIED.into()];
        let e = err_of(&c);
        assert!(e.contains("--allow-upload=inbox"), "{e}");
        c.unsafe_open_write = true;
        c.validate().unwrap();
        c.unsafe_open_write = false;
        c.auth = vec!["a:1".into()];
        c.validate().unwrap();
    }

    #[test]
    fn a_value_after_a_space_is_the_root() {
        let c = parse(&["--allow-upload", "inbox"]);
        assert_eq!(c.root, PathBuf::from("inbox"));
        assert!(c.allow_upload);
        assert!(!c.allow_mkdir && !c.allow_rename && !c.allow_delete);
    }

    #[test]
    fn access_follows_the_flags_and_the_users() {
        let anon = Caller::Anonymous;
        let c = parse(&["--allow-upload"]);
        let a = c.access().unwrap();
        let root = std::path::Path::new("");
        assert!(a.can(&anon, root, Op::Read) && a.can(&anon, root, Op::Upload));
        assert!(!a.can(&anon, root, Op::Delete));

        let c = parse(&["--allow-upload", "--auth", "alice:pw"]);
        let a = c.access().unwrap();
        let alice = Caller::User("alice".into());
        assert!(a.can(&alice, root, Op::Read) && a.can(&alice, root, Op::Upload));
        assert!(!a.can(&alice, root, Op::Mkdir));
        assert!(a.ops(&anon, root).is_empty());
    }

    #[test]
    fn open_write_check_names_each_flag() {
        let root = tempfile::tempdir().unwrap();
        for (flag, _) in FLAGS {
            let mut c = parse(&[flag]);
            c.root = root.path().to_path_buf();
            c.address = vec![Ipv4Addr::LOCALHOST.into()];
            c.validate().unwrap();

            c.address = vec![Ipv4Addr::UNSPECIFIED.into()];
            let e = err_of(&c);
            assert!(e.contains(flag), "{flag}: {e}");
            assert!(e.contains("--unsafe-open-write"), "{flag}: {e}");
            assert!(e.contains("--auth USER:PASS"), "{flag}: {e}");

            c.unsafe_open_write = true;
            c.validate().unwrap();
            c.unsafe_open_write = false;

            c.auth = vec!["a:1".into()];
            c.validate().unwrap();
        }
    }

    #[test]
    fn open_write_check_names_write_when_given() {
        let root = tempfile::tempdir().unwrap();
        let mut c = valid(&root);
        c.write = true;
        c.address = vec![Ipv4Addr::UNSPECIFIED.into()];
        assert!(err_of(&c).starts_with("--write on"));
    }
}

// ---- --anonymous[=DIR] ----

mod anonymous {
    use super::*;
    use serv::access::{Access, Caller, Op, Ops};
    use std::path::Path;

    fn site() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        for d in ["pub", "a/b", "yes"] {
            std::fs::create_dir_all(root.path().join(d)).unwrap();
        }
        std::fs::write(root.path().join("file.txt"), "x").unwrap();
        root
    }

    fn with_root(root: &tempfile::TempDir, flags: &[&str]) -> Config {
        let mut c = parse(flags);
        c.root = root.path().to_path_buf();
        c.address = vec![Ipv4Addr::LOCALHOST.into()];
        c
    }

    fn err_of(c: &Config) -> String {
        c.validate().unwrap_err().to_string()
    }

    /// The table as `(folder, anyone, users)`, shallowest first.
    fn table(a: &Access) -> Vec<(String, Ops, Ops)> {
        a.rules()
            .map(|r| (r.to_string(), r.grants.anyone, r.grants.users))
            .collect()
    }

    fn row(folder: &str, anyone: Ops, users: Ops) -> (String, Ops, Ops) {
        (folder.to_string(), anyone, users)
    }

    #[test]
    fn off_by_default() {
        let c = parse(&[]);
        assert!(!c.anonymous);
        assert_eq!(c.anonymous_dir, None);
        assert_eq!(c.anonymous_word, None);
    }

    #[test]
    fn the_bare_flag_and_the_folder_form() {
        let c = parse(&["--anonymous"]);
        assert!(c.anonymous);
        assert_eq!(c.anonymous_dir, None);
        let c = parse(&["--anonymous=pub"]);
        assert!(!c.anonymous);
        assert_eq!(c.anonymous_dir.as_deref(), Some("pub"));
        assert_eq!(c.anonymous_word, None);
    }

    #[test]
    fn the_variable_reads_true_a_folder_or_false() {
        let c = try_parse_env(&[], &[("SERV_ANONYMOUS", "true")]).unwrap();
        assert!(c.anonymous && c.anonymous_dir.is_none());
        let c = try_parse_env(&[], &[("SERV_ANONYMOUS", "inbox")]).unwrap();
        assert!(!c.anonymous);
        assert_eq!(c.anonymous_dir.as_deref(), Some("inbox"));
        let c = try_parse_env(&[], &[("SERV_ANONYMOUS", "false")]).unwrap();
        assert!(!c.anonymous && c.anonymous_dir.is_none());
    }

    #[test]
    fn every_boolean_word_is_the_bare_flag_or_off() {
        for word in BOOL_WORDS_ON {
            let c = parse(&[&format!("--anonymous={word}")]);
            assert!(c.anonymous, "{word}");
            assert_eq!(c.anonymous_dir, None, "{word}");
            assert_eq!(c.anonymous_word.as_deref(), Some(word), "{word}");
        }
        for word in BOOL_WORDS_OFF {
            let c = parse(&[&format!("--anonymous={word}")]);
            assert!(!c.anonymous, "{word}");
            assert_eq!(c.anonymous_dir, None, "{word}");
            assert_eq!(c.anonymous_word, None, "{word}");
        }
    }

    #[test]
    fn a_flag_given_twice_is_a_parse_error() {
        parse_err(&["--anonymous=a", "--anonymous=b"]);
        parse_err(&["--anonymous", "--anonymous=b"]);
    }

    #[test]
    fn a_value_after_a_space_is_the_root() {
        let c = parse(&["--anonymous", "pub"]);
        assert_eq!(c.root, PathBuf::from("pub"));
        assert!(c.anonymous);
        assert_eq!(c.anonymous_dir, None);
    }

    #[test]
    fn an_empty_value_stops_validate() {
        let root = site();
        let c = with_root(&root, &["--auth", "me:pw", "--anonymous="]);
        let e = err_of(&c);
        assert!(e.contains("--anonymous"), "{e}");
        assert!(e.contains("empty"), "{e}");
    }

    #[test]
    fn the_bare_flag_opens_read_and_keeps_the_users_rights() {
        let root = site();
        let c = with_root(&root, &["--auth", "me:pw", "--write", "--anonymous"]);
        c.validate().unwrap();
        let a = c.access().unwrap();
        assert_eq!(table(&a), [row("/", Ops::READ, Ops::ALL)]);
    }

    #[test]
    fn a_folder_opens_read_there_and_keeps_the_rest_for_users() {
        let root = site();
        let c = with_root(&root, &["--auth", "me:pw", "--anonymous=pub"]);
        c.validate().unwrap();
        let a = c.access().unwrap();
        assert_eq!(
            table(&a),
            [
                row("/", Ops::NONE, Ops::READ),
                row("/pub", Ops::READ, Ops::READ)
            ]
        );
        assert!(!a.can(&Caller::Anonymous, Path::new(""), Op::Read));
        assert!(a.can(&Caller::Anonymous, Path::new("pub/x"), Op::Read));
    }

    #[test]
    fn a_folder_copies_the_allow_rule_above_it() {
        let root = site();
        let c = with_root(
            &root,
            &["--auth", "me:pw", "--allow-upload=a", "--anonymous=a/b"],
        );
        c.validate().unwrap();
        let a = c.access().unwrap();
        let upload = Ops::READ.with(Op::Upload);
        assert_eq!(
            table(&a),
            [
                row("/", Ops::NONE, Ops::READ),
                row("/a", Ops::NONE, upload),
                row("/a/b", Ops::READ, upload),
            ]
        );
    }

    #[test]
    fn the_flag_needs_a_user() {
        let root = site();
        for flags in [&["--anonymous"][..], &["--anonymous=pub"][..]] {
            let c = with_root(&root, flags);
            let e = err_of(&c);
            assert!(e.contains("--anonymous needs at least one user"), "{e}");
            assert!(e.contains("--auth USER:PASS"), "{e}");
        }
        // With a user it goes through, and `--anonymous=false` needs none.
        with_root(&root, &["--anonymous", "--auth", "me:pw"])
            .validate()
            .unwrap();
        with_root(&root, &["--anonymous=false"]).validate().unwrap();
    }

    #[test]
    fn a_missing_folder_names_the_flag() {
        let root = site();
        let c = with_root(&root, &["--auth", "me:pw", "--anonymous=nope"]);
        let e = err_of(&c);
        assert!(e.contains("--anonymous"), "{e}");
        assert!(e.contains("does not exist"), "{e}");
        let c = with_root(&root, &["--auth", "me:pw", "--anonymous=file.txt"]);
        let e = err_of(&c);
        assert!(e.contains("not a folder"), "{e}");
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_folder_is_refused() {
        let root = site();
        std::os::unix::fs::symlink("pub", root.path().join("link")).unwrap();
        for dir in ["link", "link/x"] {
            let c = with_root(&root, &["--auth", "me:pw", &format!("--anonymous={dir}")]);
            let e = err_of(&c);
            assert!(e.contains("--anonymous"), "{dir}: {e}");
        }
        let c = with_root(&root, &["--auth", "me:pw", "--anonymous=link"]);
        assert!(err_of(&c).contains("symlink"));
    }

    #[test]
    fn a_boolean_word_that_names_a_folder_stops_serv() {
        let root = site();
        for word in ["true", "t", "y", "yes", "on", "1"] {
            std::fs::create_dir_all(root.path().join(word)).unwrap();
            let c = with_root(&root, &["--auth", "me:pw", &format!("--anonymous={word}")]);
            let e = err_of(&c);
            assert!(e.contains(&format!("--anonymous=./{word}")), "{word}: {e}");
            // The dot form names the folder, and goes through.
            let c = with_root(
                &root,
                &["--auth", "me:pw", &format!("--anonymous=./{word}")],
            );
            c.validate().unwrap();
        }
    }

    #[test]
    fn single_file_mode_allows_the_bare_flag_only() {
        let root = site();
        let file = root.path().join("file.txt");
        let file = file.to_str().unwrap();
        let mut c = parse(&["--auth", "me:pw", "--anonymous"]);
        c.root = PathBuf::from(file);
        c.address = vec![Ipv4Addr::LOCALHOST.into()];
        c.validate().unwrap();

        let mut c = parse(&["--auth", "me:pw", "--anonymous=pub"]);
        c.root = PathBuf::from(file);
        c.address = vec![Ipv4Addr::LOCALHOST.into()];
        let e = err_of(&c);
        assert!(e.contains("--anonymous"), "{e}");
        assert!(e.contains("PATH is a file"), "{e}");
    }
}
