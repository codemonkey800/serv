//! `--config FILE` / `SERV_CONFIG`: the config file's keys and where it sits in the precedence.

use std::collections::BTreeSet;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use clap::error::ErrorKind;
use serv::cli::Cli;
use serv::config::Config;
use serv::config_file::FLAG_KEYS;
use serv::layers::log::LogFormat;
use serv::sort::{SortKey, SortOrder};

/// Clap reads SERV_* env vars, so every parse holds this lock and env changes happen under it.
static ENV: Mutex<()> = Mutex::new(());

fn lock() -> MutexGuard<'static, ()> {
    ENV.lock().unwrap_or_else(|e| e.into_inner())
}

/// The derived command, without `Cli::command`'s env rules (which read the environment).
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

fn try_parse_env(args: &[&str], env: &[(&str, &str)]) -> Result<Config, clap::Error> {
    try_parse_cli(args, env).map(Config::from_args)
}

fn try_parse_cli(args: &[&str], env: &[(&str, &str)]) -> Result<Cli, clap::Error> {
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
    res
}

/// A temp folder holding `serv.toml` with `text`.
fn config(text: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("serv.toml");
    std::fs::write(&file, text).unwrap();
    (dir, file)
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// Parses with the file at `file` as `--config`, plus `args` and `env`.
fn with_config(
    text: &str,
    args: &[&str],
    env: &[(&str, &str)],
) -> (tempfile::TempDir, Result<Config, clap::Error>) {
    let (dir, file) = config(text);
    let mut all = vec!["--config", s(&file)];
    all.extend_from_slice(args);
    let res = try_parse_env(&all, env);
    (dir, res)
}

fn load_ok(text: &str, args: &[&str], env: &[(&str, &str)]) -> Config {
    let (_dir, res) = with_config(text, args, env);
    res.unwrap_or_else(|e| panic!("{text:?} {args:?} {env:?}: {e}"))
}

#[test]
fn allowed_hosts_accepts_comma_delimited_cli_and_env_values() {
    let cli = try_parse_env(&["--allowed-hosts", "files.example,*.files.example"], &[]).unwrap();
    assert_eq!(
        cli.allowed_hosts.unwrap(),
        ["files.example", "*.files.example"]
    );

    let env = try_parse_env(
        &[],
        &[("SERV_ALLOWED_HOSTS", "files.example,*.files.example")],
    )
    .unwrap();
    assert_eq!(
        env.allowed_hosts.unwrap(),
        ["files.example", "*.files.example"]
    );

    let file = load_ok("allowed-hosts = []", &[], &[]);
    assert_eq!(file.allowed_hosts, Some(vec![]));
}

#[test]
fn every_arg_has_its_config_key() {
    let args: BTreeSet<String> = raw_command()
        .get_arguments()
        .map(|a| a.get_id().to_string())
        .filter(|id| {
            ![
                "version",
                "help",
                "config",
                "hash_password",
                "completions",
                "manpage",
            ]
            .contains(&id.as_str())
        })
        .collect();
    let keys: BTreeSet<String> = FLAG_KEYS.iter().map(|k| k.to_string()).collect();
    let missing: Vec<_> = args.difference(&keys).collect();
    let stale: Vec<_> = keys.difference(&args).collect();
    assert!(
        missing.is_empty() && stale.is_empty(),
        "add a line to `keys!` in src/config_file.rs for {missing:?}; remove {stale:?}"
    );
}

/// One value per key, written under the key's kebab-case name. Checks that the names the file
/// accepts are the arg ids with `-`, and that every key's type works end to end.
#[test]
fn every_key_works_under_its_kebab_case_name() {
    let values: &[(&str, &str)] = &[
        ("path", "\"site\""),
        ("port", "9000"),
        ("address", "\"127.0.0.1\""),
        ("show_dir", "false"),
        ("index", "false"),
        ("trusted_static_site", "true"),
        ("gzip", "true"),
        ("brotli", "true"),
        ("no_compress", "true"),
        ("ext", "\"htm\""),
        ("silent", "true"),
        ("cors", "\"X-One,X-Two\""),
        ("allowed_hosts", "[\"files.example\", \"*.files.example\"]"),
        ("header", "[\"X-A: 1\", \"X-B: 2\"]"),
        ("open", "\"/docs\""),
        ("cache", "-1"),
        ("utc", "true"),
        ("log_ip", "true"),
        ("log_format", "\"combined\""),
        ("log_file", "\"access.log\""),
        ("proxy", "\"http://upstream.test\""),
        ("spa", "\"app.html\""),
        ("path_prefix", "\"/files\""),
        ("random_route", "true"),
        ("username", "\"alice\""),
        ("password", "\"pw\""),
        ("auth", "[\"bob:pw\", \"carol:pw\"]"),
        ("auth_file", "\"users.txt\""),
        ("auth_header", "\"X-Forwarded-User\""),
        ("trusted_proxy", "[\"127.0.0.1\", \"10.0.0.0/8\"]"),
        ("tls", "true"),
        ("cert", "\"c.pem\""),
        ("key", "\"k.pem\""),
        ("robots", "\"User-agent: x\""),
        ("no_dotfiles", "true"),
        ("hide", "[\"*.log\", \"node_modules\"]"),
        ("mimetypes", "\"m.types\""),
        ("live_reload", "true"),
        ("write", "true"),
        ("allow_upload", "true"),
        ("allow_mkdir", "true"),
        ("allow_rename", "true"),
        ("allow_delete", "true"),
        ("allow_edit", "true"),
        ("anonymous", "true"),
        ("webdav", "true"),
        ("unsafe_open_write", "true"),
        ("max_upload", "\"2G\""),
        ("upload_mode", "\"640\""),
        ("upload_expiry", "\"12h\""),
        ("trash", "true"),
        ("trash_expiry", "\"7d\""),
        ("follow_external_symlinks", "true"),
        ("cache_dir", "\"cache\""),
        ("no_thumbs", "true"),
        ("no_readme", "true"),
        ("title", "\"Family photos\""),
        ("sort", "\"date\""),
        ("order", "\"asc\""),
        ("no_qr", "true"),
    ];
    let named: BTreeSet<&str> = values.iter().map(|(k, _)| *k).collect();
    let listed: BTreeSet<&str> = FLAG_KEYS.iter().copied().collect();
    assert_eq!(named, listed, "this test needs a value for every key");

    let text: String = values
        .iter()
        .map(|(k, v)| format!("{} = {v}\n", k.replace('_', "-")))
        .collect();
    // The auth file is read while parsing, so it has to exist next to the config file.
    let (dir, file) = config(&text);
    std::fs::write(dir.path().join("users.txt"), "dave:pw\n").unwrap();
    let c = try_parse_env(&["--config", s(&file)], &[]).unwrap_or_else(|e| panic!("{e}"));
    let d = dir.path();

    assert_eq!(c.root, d.join("site"));
    assert_eq!(c.port, Some(9000));
    assert_eq!(c.address, vec![Ipv4Addr::LOCALHOST.into()]);
    assert!(!c.show_dir && !c.index);
    assert!(c.gzip && c.brotli && !c.compress);
    assert_eq!(c.ext, "htm");
    assert!(c.silent);
    assert_eq!(c.cors, Some(vec!["X-One".to_string(), "X-Two".to_string()]));
    assert_eq!(
        c.allowed_hosts.as_deref().unwrap(),
        ["files.example", "*.files.example"]
    );
    assert_eq!(c.header, ["X-A: 1", "X-B: 2"]);
    assert_eq!(c.open.as_deref(), Some("/docs"));
    assert_eq!(c.cache, Some(-1));
    assert!(c.utc && c.log_ip);
    assert_eq!(c.log_format.as_deref(), Some("combined"));
    assert_eq!(c.log_file, Some(d.join("access.log")));
    assert_eq!(c.proxy.as_deref(), Some("http://upstream.test"));
    assert_eq!(c.spa.as_deref(), Some("app.html"));
    assert_eq!(c.path_prefix.as_str(), "/files");
    assert!(c.random_route);
    assert_eq!(c.username.as_deref(), Some("alice"));
    assert_eq!(c.password.as_deref(), Some("pw"));
    assert_eq!(c.auth, ["bob:pw", "carol:pw"]);
    assert_eq!(
        c.auth_file.as_ref().map(|f| f.path.clone()),
        Some(d.join("users.txt"))
    );
    assert_eq!(c.auth_header.as_deref(), Some("X-Forwarded-User"));
    assert_eq!(trusted(&c), ["127.0.0.1", "10.0.0.0/8"]);
    assert!(c.tls);
    assert_eq!(c.cert, d.join("c.pem"));
    assert_eq!(c.key, d.join("k.pem"));
    assert_eq!(c.robots.as_deref(), Some("User-agent: x"));
    assert!(!c.dotfiles);
    assert_eq!(patterns(&c), ["*.log", "node_modules"]);
    assert_eq!(c.mimetypes, Some(d.join("m.types")));
    assert!(c.live_reload && c.write && c.webdav && c.unsafe_open_write);
    assert!(c.allow_upload && c.allow_mkdir && c.allow_rename && c.allow_delete && c.allow_edit);
    assert!(c.anonymous && c.anonymous_dir.is_none());
    assert_eq!(c.max_upload.as_deref(), Some("2G"));
    assert_eq!(c.upload_mode.map(|m| m.bits()), Some(0o640));
    assert_eq!(c.upload_expiry.as_deref(), Some("12h"));
    assert!(c.trash);
    assert_eq!(c.trash_expiry.as_deref(), Some("7d"));
    assert!(c.follow_external_symlinks);
    assert_eq!(c.cache_dir, d.join("cache"));
    assert!(!c.thumbs && !c.readme && !c.qr);
    assert_eq!(c.title.as_deref(), Some("Family photos"));
    assert_eq!((c.sort.key, c.sort.order), (SortKey::Date, SortOrder::Asc));
}

fn patterns(c: &Config) -> Vec<String> {
    c.hide.iter().map(|p| p.to_string()).collect()
}

#[test]
fn hide_takes_a_string_and_the_flag_overrides_it() {
    let c = load_ok("hide = \"a,b\"\n", &[], &[]);
    assert_eq!(patterns(&c), ["a", "b"]);
    let c = load_ok("hide = \"a,b\"\n", &["--hide", "x"], &[]);
    assert_eq!(patterns(&c), ["x"]);
    let (_dir, res) = with_config("hide = [\"a/b\"]\n", &[], &[]);
    let e = res.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidValue);
    let msg = e.to_string();
    assert!(msg.contains("serv.toml:1:"), "{msg}");
}

#[test]
fn upload_mode_takes_a_string_and_the_flag_overrides_it() {
    let bits = |c: Config| c.upload_mode.map(|m| m.bits());
    let c = load_ok("upload-mode = \"644\"\n", &[], &[]);
    assert_eq!(bits(c), Some(0o644));
    let c = load_ok("upload-mode = \"644\"\n", &["--upload-mode", "600"], &[]);
    assert_eq!(bits(c), Some(0o600));
    let c = load_ok(
        "upload-mode = \"644\"\n",
        &[],
        &[("SERV_UPLOAD_MODE", "640")],
    );
    assert_eq!(bits(c), Some(0o640));

    let (_dir, res) = with_config("upload-mode = 644\n", &[], &[]);
    let e = res.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidValue);
    let msg = e.to_string();
    assert!(msg.contains("serv.toml:1:"), "{msg}");
    assert!(msg.contains("write the mode as a string"), "{msg}");

    let (_dir, res) = with_config("upload-mode = \"999\"\n", &[], &[]);
    let msg = res.unwrap_err().to_string();
    assert!(msg.contains("serv.toml:1:"), "{msg}");
}

#[test]
fn upload_expiry_takes_a_string_and_the_flag_overrides_it() {
    let secs = |c: Config| c.upload_expiry().as_secs();
    let c = load_ok("upload-expiry = \"12h\"\n", &[], &[]);
    assert_eq!(secs(c), 12 * 3600);
    let c = load_ok(
        "upload-expiry = \"12h\"\n",
        &["--upload-expiry", "30m"],
        &[],
    );
    assert_eq!(secs(c), 1800);
    let c = load_ok(
        "upload-expiry = \"12h\"\n",
        &[],
        &[("SERV_UPLOAD_EXPIRY", "7d")],
    );
    assert_eq!(secs(c), 7 * 86_400);

    // A bare number is a type error: the key is a string.
    let (_dir, res) = with_config("upload-expiry = 3600\n", &[], &[]);
    let msg = res.unwrap_err().to_string();
    assert!(msg.contains("serv.toml:1:"), "{msg}");

    // A bad value is refused by validate, naming the key.
    let c = load_ok("upload-expiry = \"soon\"\n", &[], &[]);
    let e = c.validate().unwrap_err().to_string();
    assert!(e.contains("`upload-expiry`") && e.contains("soon"), "{e}");
}

#[test]
fn trash_expiry_takes_a_string_and_the_flag_overrides_it() {
    let secs = |c: Config| c.trash_expiry().as_secs();
    let c = load_ok("trash-expiry = \"12h\"\n", &[], &[]);
    assert_eq!(secs(c), 12 * 3600);
    let c = load_ok("trash-expiry = \"12h\"\n", &["--trash-expiry", "30m"], &[]);
    assert_eq!(secs(c), 1800);
    let c = load_ok(
        "trash-expiry = \"12h\"\n",
        &[],
        &[("SERV_TRASH_EXPIRY", "7d")],
    );
    assert_eq!(secs(c), 7 * 86_400);

    // A bare number is a type error: the key is a string.
    let (_dir, res) = with_config("trash-expiry = 3600\n", &[], &[]);
    let msg = res.unwrap_err().to_string();
    assert!(msg.contains("serv.toml:1:"), "{msg}");

    // A bad value is refused by validate, naming the key.
    let c = load_ok("trash-expiry = \"soon\"\n", &[], &[]);
    let e = c.validate().unwrap_err().to_string();
    assert!(e.contains("`trash-expiry`") && e.contains("soon"), "{e}");
}

#[test]
fn header_is_a_list_and_the_flag_or_the_variable_replaces_it() {
    let text = "header = [\"X-A: 1\", \"X-B: 2\"]\n";
    assert_eq!(load_ok(text, &[], &[]).header, ["X-A: 1", "X-B: 2"]);
    let c = load_ok(text, &["--header", "X-C: 3"], &[]);
    assert_eq!(c.header, ["X-C: 3"]);
    let c = load_ok(text, &[], &[("SERV_HEADER", "X-D: 4\nX-E: 5")]);
    assert_eq!(c.header, ["X-D: 4", "X-E: 5"]);

    let (_dir, res) = with_config("header = \"X-A: 1\"\n", &[], &[]);
    let e = res.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidValue);
    let msg = e.to_string();
    assert!(msg.contains("serv.toml:1:"), "{msg}");
}

#[test]
fn a_file_header_error_names_the_key_and_the_file() {
    let (_d, res) = with_config("header = [\"X-A: 1\", \"nocolon\"]\n", &[], &[]);
    let msg = res.unwrap().validate().expect_err("bad header").to_string();
    assert!(msg.contains("`header` value 2 in serv.toml"), "{msg}");
    assert!(!msg.contains("--header"), "{msg}");

    // A flag replaces the file's list, so the file's mistake is gone.
    let (_d, res) = with_config("header = [\"nocolon\"]\n", &["--header", "X-A: 1"], &[]);
    res.unwrap().validate().unwrap();
}

#[test]
fn optional_value_keys_take_true_false_or_a_string() {
    let c = load_ok(
        "cors = true\nopen = true\nspa = true\nrobots = true\n",
        &[],
        &[],
    );
    assert_eq!(c.cors, Some(vec![]));
    assert_eq!(c.open.as_deref(), Some("/"));
    assert_eq!(c.spa.as_deref(), Some("index.html"));
    assert_eq!(c.robots.as_deref(), Some(serv::config::DEFAULT_ROBOTS));

    let c = load_ok(
        "cors = false\nopen = false\nspa = false\nrobots = false\n",
        &[],
        &[],
    );
    assert!(c.cors.is_none() && c.open.is_none() && c.spa.is_none() && c.robots.is_none());

    let c = load_ok("spa = \"app.html\"\nrobots = \"hi\"\n", &[], &[]);
    assert_eq!(c.spa.as_deref(), Some("app.html"));
    assert_eq!(c.robots.as_deref(), Some("hi"));
}

#[test]
fn empty_file_changes_nothing() {
    let c = load_ok("", &[], &[]);
    assert_eq!(c.port, None);
    assert!(c.show_dir && c.index && !c.write);
}

#[test]
fn file_beats_the_defaults() {
    // Absolute on every OS: `/abs/c.pem` has no drive on Windows, so it is not absolute there.
    let cert = std::env::temp_dir().join("c.pem");
    let c = load_ok(
        &format!(
            "port = 9000\nshow-dir = false\nwrite = true\next = \"htm\"\ncert = '{}'\n",
            cert.display()
        ),
        &[],
        &[],
    );
    assert_eq!(c.port, Some(9000));
    assert!(!c.show_dir);
    assert!(c.write);
    assert_eq!(c.ext, "htm");
    assert_eq!(c.cert, cert);
}

#[test]
fn env_beats_the_file() {
    let c = load_ok(
        "port = 9000\nshow-dir = false\nwrite = true\n",
        &[],
        &[
            ("SERV_PORT", "3000"),
            ("SERV_SHOW_DIR", "true"),
            ("SERV_PATH", "/srv/www"),
        ],
    );
    assert_eq!(c.port, Some(3000));
    assert!(c.show_dir);
    assert!(c.write, "an unrelated key still comes from the file");
    assert_eq!(c.root, PathBuf::from("/srv/www"));
}

#[test]
fn flag_beats_env_beats_file() {
    let text = "port = 9000\nshow-dir = false\n";
    let c = load_ok(
        text,
        &["-p", "1111", "-d", "true"],
        &[("SERV_PORT", "3000")],
    );
    assert_eq!(c.port, Some(1111));
    assert!(c.show_dir);

    let c = load_ok(text, &["-p", "1111"], &[("SERV_PORT", "3000")]);
    assert_eq!(c.port, Some(1111), "the flag beats the variable");

    let c = load_ok(text, &["/srv/flag"], &[("SERV_PATH", "/srv/env")]);
    assert_eq!(c.root, PathBuf::from("/srv/flag"));
}

#[test]
fn title_key_and_its_precedence() {
    assert_eq!(
        load_ok("title = \"A\"\n", &[], &[]).title.as_deref(),
        Some("A")
    );
    let c = load_ok("title = \"A\"\n", &["--title", "B"], &[]);
    assert_eq!(c.title.as_deref(), Some("B"));
    let c = load_ok("title = \"A\"\n", &[], &[("SERV_TITLE", "C")]);
    assert_eq!(c.title.as_deref(), Some("C"));

    let c = load_ok("title = \"\"\n", &[], &[]);
    let e = c
        .validate()
        .expect_err("an empty title should fail")
        .to_string();
    assert!(e.contains("`title` in serv.toml"), "{e}");

    let (_dir, res) = with_config("title = 5\n", &[], &[]);
    let msg = res.unwrap_err().to_string();
    assert!(msg.contains("serv.toml:1:"), "{msg}");
}

#[test]
fn log_format_and_log_file_keys_and_their_precedence() {
    let c = load_ok("log-format = \"json\"\n", &[], &[]);
    assert_eq!(c.log_format().unwrap(), LogFormat::Json);
    let c = load_ok("log-format = \"json\"\n", &["--log-format", "default"], &[]);
    assert_eq!(c.log_format().unwrap(), LogFormat::Default);
    let c = load_ok(
        "log-format = \"json\"\n",
        &[],
        &[("SERV_LOG_FORMAT", "off")],
    );
    assert_eq!(c.log_format().unwrap(), LogFormat::Off);

    // An empty value turns the log off, as the flag does.
    let c = load_ok("log-format = \"\"\n", &[], &[]);
    assert_eq!(c.log_format().unwrap(), LogFormat::Off);

    // A bad template names the key and the file.
    let c = load_ok("log-format = \"$nope\"\n", &[], &[]);
    let e = c.log_format().unwrap_err().to_string();
    assert!(e.contains("`log-format` in serv.toml"), "{e}");
    assert!(e.contains("$nope"), "{e}");

    // `log-file` is a file path: relative to the file's folder, never empty, beaten by the flag.
    let (dir, res) = with_config("log-file = \"logs/a.log\"\n", &[], &[]);
    assert_eq!(res.unwrap().log_file, Some(dir.path().join("logs/a.log")));
    let c = load_ok("log-file = \"a.log\"\n", &["--log-file", "mine.log"], &[]);
    assert_eq!(c.log_file, Some(PathBuf::from("mine.log")));
    let (_dir, res) = with_config("log-file = \"\"\n", &[], &[]);
    let msg = res.unwrap_err().to_string();
    assert!(
        msg.contains("serv.toml:1:") && msg.contains("can't be empty"),
        "{msg}"
    );
}

#[test]
fn sort_and_order_keys_and_their_precedence() {
    let c = load_ok("sort = \"size\"\n", &[], &[]);
    assert_eq!((c.sort.key, c.sort.order), (SortKey::Size, SortOrder::Desc));
    let c = load_ok("sort = \"size\"\norder = \"asc\"\n", &[], &[]);
    assert_eq!((c.sort.key, c.sort.order), (SortKey::Size, SortOrder::Asc));

    let text = "sort = \"size\"\norder = \"asc\"\n";
    let c = load_ok(text, &[], &[("SERV_SORT", "kind"), ("SERV_ORDER", "desc")]);
    assert_eq!((c.sort.key, c.sort.order), (SortKey::Kind, SortOrder::Desc));
    let c = load_ok(
        text,
        &["--sort", "date", "--order", "desc"],
        &[("SERV_SORT", "kind"), ("SERV_ORDER", "asc")],
    );
    assert_eq!((c.sort.key, c.sort.order), (SortKey::Date, SortOrder::Desc));

    for bad in [
        "sort = \"bogus\"\n",
        "sort = 5\n",
        "order = \"up\"\n",
        "order = true\n",
    ] {
        let (_dir, res) = with_config(bad, &[], &[]);
        let msg = res.unwrap_err().to_string();
        assert!(msg.contains("serv.toml:1:"), "{bad:?}: {msg}");
    }
}

#[test]
fn flag_beats_a_file_path() {
    let c = load_ok("path = \"site\"\n", &["/srv/flag"], &[]);
    assert_eq!(c.root, PathBuf::from("/srv/flag"));
}

#[test]
fn env_var_set_to_false_turns_off_a_switch_the_file_turned_on() {
    let c = load_ok("write = true\n", &[], &[("SERV_WRITE", "false")]);
    assert!(!c.write);
    let c = load_ok("write = true\n", &[], &[]);
    assert!(c.write);
}

#[test]
fn empty_env_var_falls_through_to_the_file() {
    let c = load_ok(
        "port = 9000\nwrite = true\n",
        &[],
        &[("SERV_PORT", ""), ("SERV_WRITE", "")],
    );
    assert_eq!(c.port, Some(9000));
    assert!(c.write);
}

#[test]
fn serv_config_loads_the_file_and_the_flag_beats_it() {
    let (_d1, one) = config("port = 1111\n");
    let (_d2, two) = config("port = 2222\n");

    let c = try_parse_env(&[], &[("SERV_CONFIG", s(&one))]).unwrap();
    assert_eq!(c.port, Some(1111));

    let c = try_parse_env(&["--config", s(&two)], &[("SERV_CONFIG", s(&one))]).unwrap();
    assert_eq!(c.port, Some(2222));
}

#[test]
fn empty_serv_config_is_unset() {
    let c = try_parse_env(&[], &[("SERV_CONFIG", "")]).unwrap();
    assert_eq!(c.port, None);
}

#[test]
fn missing_file_is_an_io_error_naming_the_path() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("nope.toml");
    let e = try_parse_env(&["--config", s(&missing)], &[]).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Io);
    let msg = e.to_string();
    assert!(msg.contains("nope.toml"), "{msg}");
}

#[test]
fn bad_file_is_an_invalid_value_error_with_its_location() {
    let (_dir, res) = with_config("port = 1\nbogus = 2\n", &[], &[]);
    let e = res.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidValue);
    let msg = e.to_string();
    assert!(msg.contains("serv.toml:2:1"), "{msg}");
    assert!(msg.contains("unknown field `bogus`"), "{msg}");
    assert!(!msg.contains("bogus = 2"), "{msg}");
}

#[test]
fn bad_file_errors_do_not_echo_a_password() {
    let (_dir, res) = with_config("auth = \"alice:s3cret\"\n", &[], &[]);
    let msg = res.unwrap_err().to_string();
    assert!(!msg.contains("s3cret"), "{msg}");
}

#[test]
fn relative_paths_resolve_against_the_files_folder() {
    let (dir, res) = with_config(
        "path = \"site\"\ncert = \"certs/c.pem\"\nkey = \"k.pem\"\nlog-file = \"logs/a.log\"\n",
        &[],
        &[],
    );
    let c = res.unwrap();
    assert_eq!(c.root, dir.path().join("site"));
    assert_eq!(c.cert, dir.path().join("certs/c.pem"));
    assert_eq!(c.key, dir.path().join("k.pem"));
    assert_eq!(c.log_file, Some(dir.path().join("logs/a.log")));
}

#[test]
fn flag_paths_stay_relative_to_the_current_folder() {
    let c = load_ok("path = \"site\"\n", &["--cert", "mine.pem"], &[]);
    assert_eq!(c.cert, PathBuf::from("mine.pem"));
}

/// The binary: a bad config file stops serv with the path in the message. If the check
/// regressed, serv would start and serve forever, so the run has a deadline.
#[test]
fn binary_refuses_a_bad_config_file() {
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    /// Kills the child when the test ends, however it ends.
    struct KillOnDrop(std::process::Child);
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let bad = dir.path().join("bad.toml");
    std::fs::write(&bad, "bogus = 1\n").unwrap();
    let missing = dir.path().join("missing.toml");
    let root = tempfile::tempdir().unwrap();

    for (file, name) in [(&bad, "bad.toml"), (&missing, "missing.toml")] {
        let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_serv"));
        for var in env_vars() {
            cmd.env_remove(var);
        }
        let child = cmd
            .args(["-a", "127.0.0.1", "-p", "0", "--no-qr", "--config"])
            .arg(file)
            .arg(root.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut child = KillOnDrop(child);
        let deadline = Instant::now() + Duration::from_secs(20);
        let status = loop {
            if let Some(status) = child.0.try_wait().unwrap() {
                break status;
            }
            assert!(
                Instant::now() < deadline,
                "{name}: serv kept running instead of refusing to start"
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(!status.success(), "{name} should not start");
        let mut stderr = String::new();
        std::io::Read::read_to_string(child.0.stderr.as_mut().unwrap(), &mut stderr).unwrap();
        assert!(stderr.contains(name), "{name}: {stderr}");
    }
}

const ALICE: &str = "[[user]]\nname = \"alice\"\npassword = \"a-pw\"\n";
const BOB: &str = "[[user]]\nname = \"bob\"\npassword = \"b-pw\"\n";

fn names(c: &Config) -> Vec<String> {
    c.users()
        .unwrap()
        .names()
        .map(str::to_owned)
        .collect::<Vec<_>>()
}

#[test]
fn file_users_alone_turn_auth_on() {
    let c = load_ok(&format!("{ALICE}{BOB}"), &[], &[]);
    assert!(c.has_auth());
    let users = c.users().unwrap();
    assert!(users.verify(b"alice", b"a-pw").is_some());
    assert!(users.verify(b"bob", b"b-pw").is_some());
    assert!(users.verify(b"alice", b"b-pw").is_none());
    assert!(!load_ok("", &[], &[]).has_auth());
}

#[test]
fn file_users_follow_the_flag_users_in_order() {
    let c = load_ok(
        &format!("{ALICE}{BOB}"),
        &[
            "--username",
            "carol",
            "--password",
            "c-pw",
            "--auth",
            "dave:d-pw",
        ],
        &[],
    );
    assert_eq!(names(&c), ["carol", "dave", "alice", "bob"]);
}

#[test]
fn file_users_combine_with_auth_from_the_env() {
    let c = load_ok(ALICE, &[], &[("SERV_AUTH", "dave:d-pw\nerin:e-pw\n")]);
    assert_eq!(names(&c), ["dave", "erin", "alice"]);
}

#[test]
fn a_name_in_the_file_and_in_a_flag_is_an_error_naming_both_sources() {
    let c = load_ok(ALICE, &["--auth", "alice:other"], &[]);
    let msg = c.users().expect_err("duplicate name").to_string();
    assert!(msg.contains("\"alice\""), "{msg}");
    assert!(msg.contains("--auth value 1"), "{msg}");
    assert!(msg.contains("[[user]] entry 1 in serv.toml"), "{msg}");
    assert!(!msg.contains("a-pw") && !msg.contains("other"), "{msg}");

    let c = load_ok(ALICE, &["--username", "alice", "--password", "x"], &[]);
    let msg = c.users().expect_err("duplicate name").to_string();
    assert!(msg.contains("--username"), "{msg}");
    assert!(msg.contains("[[user]] entry 1 in serv.toml"), "{msg}");
}

#[test]
fn a_name_defined_twice_in_the_file_is_an_error() {
    let c = load_ok(&format!("{ALICE}{ALICE}"), &[], &[]);
    let msg = c.users().expect_err("duplicate name").to_string();
    assert!(msg.contains("entry 1") && msg.contains("entry 2"), "{msg}");
}

const HASH_A: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

#[test]
fn file_users_may_have_hashed_passwords() {
    let text = format!("[[user]]\nname = \"alice\"\npassword = \"sha256:{HASH_A}\"\n{BOB}");
    let c = load_ok(&text, &[], &[]);
    assert_eq!(names(&c), ["alice", "bob"]);
    let users = c.users().unwrap();
    assert!(users.verify(b"alice", b"abc").is_some());
    assert!(
        users
            .verify(b"alice", format!("sha256:{HASH_A}").as_bytes())
            .is_none()
    );
    assert!(users.verify(b"bob", b"b-pw").is_some());

    let text = format!(
        "username = \"u\"\npassword = \"sha256:{HASH_A}\"\nauth = [\"a:SHA256:{HASH_A}\"]\n"
    );
    let users = load_ok(&text, &[], &[]).users().unwrap();
    assert!(users.verify(b"u", b"abc").is_some());
    assert!(users.verify(b"a", b"abc").is_some());
}

#[test]
fn malformed_hashes_in_the_file_name_their_source_without_echoing_the_value() {
    let bad = "sha256:cafe0123";
    for (text, source) in [
        (
            format!("{ALICE}[[user]]\nname = \"x\"\npassword = \"{bad}\"\n"),
            "[[user]] entry 2 in serv.toml",
        ),
        (
            format!("[[user]]\nname = \"x\"\npassword = \"{bad}\"\n"),
            "[[user]] entry 1 in serv.toml",
        ),
        (
            format!("username = \"u\"\npassword = \"{bad}\"\n"),
            "`password` in serv.toml",
        ),
        (
            format!("auth = [\"a:{bad}\"]\n"),
            "`auth` value 1 in serv.toml",
        ),
    ] {
        let c = load_ok(&text, &[], &[]);
        let msg = c.users().expect_err(source).to_string();
        assert!(msg.contains(source), "{msg}");
        assert!(msg.contains("sha256") && msg.contains("64"), "{msg}");
        assert!(!msg.contains("cafe0123"), "{msg}");
    }
}

#[test]
fn bad_file_user_names_are_refused_without_echoing_a_password() {
    for name in ["", "anyone", "users", "a:b"] {
        let text = format!("{BOB}[[user]]\nname = \"{name}\"\npassword = \"hunter2\"\n");
        let c = load_ok(&text, &[], &[]);
        let msg = c.users().expect_err(name).to_string();
        assert!(msg.contains("[[user]] entry 2 in serv.toml"), "{msg}");
        assert!(!msg.contains("hunter2"), "{msg}");
    }
}

#[test]
fn an_unknown_key_in_a_user_entry_fails() {
    let (_dir, res) = with_config(
        "[[user]]\nname = \"alice\"\npassword = \"p\"\nrole = \"admin\"\n",
        &[],
        &[],
    );
    let e = res.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidValue);
    let msg = e.to_string();
    assert!(msg.contains("serv.toml:4:1"), "{msg}");
    assert!(msg.contains("unknown field `role`"), "{msg}");
}

#[test]
fn a_user_entry_needs_a_name() {
    let (_dir, res) = with_config("[[user]]\npassword = \"p\"\n", &[], &[]);
    let msg = res.unwrap_err().to_string();
    assert!(msg.contains("missing field `name`"), "{msg}");
}

#[test]
fn a_top_level_key_after_a_user_header_fails() {
    let (_dir, res) = with_config(&format!("{ALICE}port = 9000\n"), &[], &[]);
    let msg = res.unwrap_err().to_string();
    assert!(msg.contains("unknown field `port`"), "{msg}");
}

#[test]
fn a_user_password_of_the_wrong_type_does_not_echo_it() {
    let (_dir, res) = with_config("[[user]]\nname = \"alice\"\npassword = 12345\n", &[], &[]);
    let msg = res.unwrap_err().to_string();
    assert!(msg.contains("expected a string"), "{msg}");
    assert!(!msg.contains("12345"), "{msg}");
}

#[test]
fn auth_flag_replaces_the_files_auth_key_but_not_its_users() {
    // Top-level keys go before the first `[[user]]`.
    let text = format!("auth = [\"erin:e-pw\"]\n{ALICE}");
    let c = load_ok(&text, &[], &[]);
    assert_eq!(names(&c), ["erin", "alice"]);

    let c = load_ok(&text, &["--auth", "dave:d-pw"], &[]);
    assert_eq!(names(&c), ["dave", "alice"]);

    let c = load_ok(&text, &[], &[("SERV_AUTH", "frank:f-pw")]);
    assert_eq!(names(&c), ["frank", "alice"]);
}

#[test]
fn write_on_all_interfaces_passes_validate_with_only_file_users() {
    let root = tempfile::tempdir().unwrap();
    let text = format!("write = true\naddress = \"0.0.0.0\"\n{ALICE}");
    let c = load_ok(&text, &[s(root.path())], &[]);
    assert!(c.write && c.address.iter().any(|a| !a.is_loopback()));
    c.validate().unwrap();

    // Without the user the same file is refused.
    let c = load_ok(
        "write = true\naddress = \"0.0.0.0\"\n",
        &[s(root.path())],
        &[],
    );
    assert!(c.validate().is_err());
}

#[test]
fn random_route_key_and_its_overrides() {
    let c = load_ok("random-route = true\n", &[], &[]);
    assert!(c.random_route);
    assert!(
        c.path_prefix.is_empty(),
        "the file holds the wish, not the route"
    );
    let c = load_ok(
        "random-route = true\n",
        &[],
        &[("SERV_RANDOM_ROUTE", "false")],
    );
    assert!(!c.random_route);

    let root = tempfile::tempdir().unwrap();
    let c = load_ok(
        "random-route = true\nsilent = true\n",
        &[s(root.path())],
        &[],
    );
    c.validate().unwrap();
    let msg = c
        .check_random_route()
        .expect_err("random-route with silent")
        .to_string();
    assert!(msg.contains("`random-route` in serv.toml"), "{msg}");
    assert!(msg.contains("`silent` in serv.toml"), "{msg}");
}

fn validate_config_in(root: &Path, file: &Path) -> anyhow::Result<()> {
    let c = try_parse_env(&["--config", s(file), s(root)], &[]).unwrap();
    c.validate()
}

#[test]
fn a_config_file_with_users_inside_the_root_is_refused() {
    let (dir, file) = config(ALICE);
    let err = validate_config_in(dir.path(), &file).expect_err("served passwords");
    let msg = err.to_string();
    assert!(msg.contains("serv.toml"), "{msg}");
    assert!(msg.contains("inside the served folder"), "{msg}");
    assert!(msg.contains("SERV_AUTH"), "{msg}");
    assert!(msg.contains("--auth-file"), "{msg}");
    assert!(!msg.contains("a-pw"), "{msg}");
}

#[test]
fn a_config_file_with_auth_or_password_inside_the_root_is_refused() {
    for text in [
        "auth = [\"carol:c-pw\"]\n",
        "username = \"c\"\npassword = \"c-pw\"\n",
    ] {
        let (dir, file) = config(text);
        assert!(validate_config_in(dir.path(), &file).is_err(), "{text}");
    }
}

#[test]
fn a_flag_that_overrides_the_files_passwords_does_not_lift_the_refusal() {
    let (dir, file) = config("auth = [\"carol:c-pw\"]\n");
    let c = try_parse_env(
        &["--config", s(&file), "--auth", "dave:d-pw", s(dir.path())],
        &[],
    )
    .unwrap();
    assert!(c.validate().is_err());
}

#[test]
fn a_config_file_without_passwords_inside_the_root_starts() {
    let (dir, file) = config("port = 9000\n");
    validate_config_in(dir.path(), &file).unwrap();
}

#[test]
fn a_config_file_with_users_outside_the_root_starts() {
    let (_cfg_dir, file) = config(ALICE);
    let root = tempfile::tempdir().unwrap();
    validate_config_in(root.path(), &file).unwrap();
}

#[test]
fn a_config_file_in_a_subfolder_of_the_root_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let sub = root.path().join("conf").join("deep");
    std::fs::create_dir_all(&sub).unwrap();
    let file = sub.join("serv.toml");
    std::fs::write(&file, ALICE).unwrap();
    assert!(validate_config_in(root.path(), &file).is_err());
}

#[cfg(unix)]
#[test]
fn a_symlinked_root_or_dotdot_path_does_not_hide_the_file() {
    let (dir, file) = config(ALICE);
    let link_parent = tempfile::tempdir().unwrap();
    let link = link_parent.path().join("link");
    std::os::unix::fs::symlink(dir.path(), &link).unwrap();
    // Root reached through a symlink, file through its real path.
    assert!(validate_config_in(&link, &file).is_err());
    // File reached through `..`.
    let sub = dir.path().join("sub");
    std::fs::create_dir(&sub).unwrap();
    let dotdot = sub.join("..").join("serv.toml");
    assert!(validate_config_in(dir.path(), &dotdot).is_err());
}

#[cfg(unix)]
#[test]
fn a_symlinked_config_file_is_refused_when_symlinks_are_followed() {
    let root = tempfile::tempdir().unwrap();
    let (_outside, real) = config(ALICE);
    let link = root.path().join("serv.toml");
    std::os::unix::fs::symlink(&real, &link).unwrap();

    // With the default, `/serv.toml` is a 404 because the link leaves the folder.
    validate_config_in(root.path(), &link).unwrap();

    let c = try_parse_env(
        &[
            "--config",
            s(&link),
            "--follow-external-symlinks",
            s(root.path()),
        ],
        &[],
    )
    .unwrap();
    let msg = c
        .validate()
        .expect_err("the link would be served")
        .to_string();
    assert!(msg.contains("inside the served folder"), "{msg}");
    assert!(!msg.contains("a-pw"), "{msg}");

    // The real file outside the folder is still fine.
    let c = try_parse_env(
        &[
            "--config",
            s(&real),
            "--follow-external-symlinks",
            s(root.path()),
        ],
        &[],
    )
    .unwrap();
    c.validate().unwrap();
}

/// A link in the served folder serves what it leads to once links are followed, even when the
/// path given to `--config` only goes through it.
#[cfg(unix)]
#[test]
fn a_config_file_reached_through_a_link_in_the_served_folder_is_refused() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    let (outside, real) = config(ALICE);
    // A link outside, to a link in the root, to the file.
    let middle = root.path().join("serv.toml");
    symlink(&real, &middle).unwrap();
    let chain = outside.path().join("chain.toml");
    symlink(&middle, &chain).unwrap();
    // A folder link in the root, on the way to the file.
    let folder = root.path().join("conf");
    symlink(outside.path(), &folder).unwrap();

    let validate = |file: &Path, extra: &[&str]| {
        let mut args = vec!["--config", s(file)];
        args.extend_from_slice(extra);
        args.push(s(root.path()));
        try_parse_env(&args, &[]).unwrap().validate()
    };

    for file in [chain, folder.join("serv.toml")] {
        validate(&file, &[]).unwrap();

        let msg = validate(&file, &["--follow-external-symlinks"])
            .expect_err("the link would be served")
            .to_string();
        assert!(msg.contains("inside the served folder"), "{file:?}: {msg}");
        assert!(!msg.contains("a-pw"), "{msg}");
    }

    // The real file outside the folder is still fine.
    validate(&real, &["--follow-external-symlinks"]).unwrap();
}

/// `--config <(...)` names a pipe: it is there, but no path leads to it, so no served folder
/// holds it, not even `/`. Linux only, where `/dev/fd/N` is a link to a name that doesn't exist.
/// macOS resolves `/dev/fd/N` to itself, a path inside `/`.
#[cfg(target_os = "linux")]
#[test]
fn a_config_file_from_a_pipe_is_accepted_when_everything_is_served() {
    use std::io::Write;
    use std::os::fd::AsRawFd;

    let (reader, mut writer) = std::io::pipe().unwrap();
    writer.write_all(ALICE.as_bytes()).unwrap();
    drop(writer);
    let file = format!("/dev/fd/{}", reader.as_raw_fd());

    let mut c = try_parse_env(&["--config", &file, "/"], &[]).unwrap();
    c.validate().unwrap();

    // `/dev/fd` is itself a link in the served folder, so following links still refuses it.
    c.follow_external_symlinks = true;
    let msg = c.validate().expect_err("a served link").to_string();
    assert!(msg.contains("inside the served folder"), "{msg}");
}

#[test]
fn a_file_user_error_names_the_key_and_the_file() {
    let (_d, res) = with_config("auth = [\"nocolon\"]\n", &[], &[]);
    let msg = res.unwrap().users().expect_err("bad auth").to_string();
    assert!(msg.contains("`auth` value 1 in serv.toml"), "{msg}");
    assert!(!msg.contains("--auth"), "{msg}");

    let (_d, res) = with_config("username = \"alice\"\n", &[], &[]);
    let msg = res
        .unwrap()
        .validate()
        .expect_err("no password")
        .to_string();
    assert!(msg.contains("`username` in serv.toml"), "{msg}");
    assert!(msg.contains("--password"), "{msg}");

    let (_d, res) = with_config("password = \"pw\"\n", &["--username", "bob"], &[]);
    let c = res.unwrap();
    assert!(c.users().is_ok());

    let (_d, res) = with_config("password = \"pw\"\n", &[], &[]);
    let msg = res
        .unwrap()
        .validate()
        .expect_err("no username")
        .to_string();
    assert!(msg.contains("`password` in serv.toml"), "{msg}");
    assert!(msg.contains("--username"), "{msg}");

    // The same values given as flags still name the flags.
    let c = try_parse_env(&["--auth", "nocolon"], &[]).unwrap();
    let msg = c.users().expect_err("bad auth").to_string();
    assert!(msg.contains("--auth value 1"), "{msg}");
}

#[test]
fn max_upload_takes_an_integer_in_the_file() {
    let c = load_ok("max-upload = 1048576\n", &[], &[]);
    assert_eq!(c.max_upload_bytes(), Some(1_048_576));
    let c = load_ok("max-upload = \"2M\"\n", &[], &[]);
    assert_eq!(c.max_upload_bytes(), Some(2 << 20));
}

#[test]
fn a_user_value_of_the_wrong_shape_never_prints_the_password() {
    for text in ["user = [\"alice:s3cret\"]\n", "user = \"alice:s3cret\"\n"] {
        let (_d, res) = with_config(text, &[], &[]);
        let msg = res.expect_err("bad shape").to_string();
        assert!(msg.contains("`[[user]]` tables"), "{msg}");
        assert!(!msg.contains("s3cret"), "{msg}");
    }
}

#[test]
fn an_empty_path_key_is_an_error() {
    let (_d, res) = with_config("port = 1\ncache-dir = \"\"\n", &[], &[]);
    let msg = res.expect_err("empty path").to_string();
    assert!(msg.contains("serv.toml:2:"), "{msg}");
    assert!(msg.contains("can't be empty"), "{msg}");
}

#[test]
fn file_keys_apply_unless_a_flag_or_variable_gave_the_value() {
    let (_d, file) =
        config("port = 9000\nwrite = true\nshow-dir = false\ncors = true\nauth = [\"a:b\"]\n");
    let cli = try_parse_cli(&["--config", s(&file), "--port", "1111"], &[]).unwrap();
    assert_eq!(cli.port, Some(1111), "an explicit flag is not overridden");
    assert!(cli.write);
    assert!(!cli.show_dir);
    assert_eq!(cli.cors.as_deref(), Some("true"));
    assert_eq!(cli.auth, ["a:b"]);
    assert!(!cli.file_keys.contains(&"port"));
    assert!(cli.file_keys.contains(&"write"));
}

#[test]
fn file_users_are_added_even_when_auth_is_given() {
    let (_d, file) = config(ALICE);
    let cli = try_parse_cli(&["--config", s(&file), "--auth", "bob:pw"], &[]).unwrap();
    assert_eq!(cli.file_users.len(), 1);
    assert_eq!(cli.file_users[0].name, "alice");
}

#[test]
fn address_takes_a_string_or_a_list() {
    let c = load_ok("address = \"::1\"\n", &[], &[]);
    assert_eq!(c.address, vec![Ipv6Addr::LOCALHOST.into()]);
    let c = load_ok("address = [\"127.0.0.1\", \"::1\"]\n", &[], &[]);
    assert_eq!(
        c.address,
        vec![Ipv4Addr::LOCALHOST.into(), Ipv6Addr::LOCALHOST.into()]
    );
}

#[test]
fn a_bad_address_list_is_an_error_with_the_file_location() {
    for text in ["address = []\n", "address = [1]\n"] {
        let (_d, res) = with_config(&format!("port = 1\n{text}"), &[], &[]);
        let msg = res.expect_err(text).to_string();
        assert!(msg.contains("serv.toml:2:"), "{text}: {msg}");
    }
    let (_d, res) = with_config("address = []\n", &[], &[]);
    let msg = res.unwrap_err().to_string();
    assert!(msg.contains("at least one address"), "{msg}");
}

#[test]
fn a_flag_and_a_variable_each_replace_the_files_address_list() {
    let text = "address = [\"127.0.0.1\", \"::1\"]\n";
    let c = load_ok(text, &["-a", "192.168.1.5"], &[]);
    assert_eq!(c.address, vec!["192.168.1.5".parse().unwrap()]);
    let c = load_ok(text, &[], &[("SERV_ADDRESS", "0.0.0.0")]);
    assert_eq!(c.address, vec![Ipv4Addr::UNSPECIFIED.into()]);
    assert!(!c.address_is_default);
}

#[test]
fn an_address_key_clears_address_is_default() {
    let c = load_ok("address = \"::1\"\n", &[], &[]);
    assert!(!c.address_is_default);
    let c = load_ok("port = 9000\n", &[], &[]);
    assert!(c.address_is_default);
}

#[test]
fn allow_keys_take_a_folder_or_a_boolean() {
    use serv::access::Op;
    let c = load_ok("allow-upload = \"inbox\"\n", &[], &[]);
    assert_eq!(c.allow_dirs, vec![(Op::Upload, "inbox".to_string())]);
    assert!(!c.allow_upload);
    let c = load_ok("allow-upload = true\n", &[], &[]);
    assert!(c.allow_upload && c.allow_dirs.is_empty());
    let c = load_ok("allow-upload = false\n", &[], &[]);
    assert!(!c.allow_upload && c.allow_dirs.is_empty());
}

#[test]
fn an_allow_folder_is_relative_to_the_served_root_not_the_file() {
    let (dir, file) = config("path = \"site\"\nallow-upload = \"inbox\"\n");
    std::fs::create_dir_all(dir.path().join("site/inbox")).unwrap();
    let c = try_parse_env(&["--config", s(&file)], &[]).unwrap();
    assert_eq!(c.allow_dirs[0].1, "inbox");
    c.access().unwrap();
    // `inbox` beside the file would not do: the rule looks under the served root.
    let (dir, file) = config("path = \"site\"\nallow-upload = \"other\"\n");
    std::fs::create_dir_all(dir.path().join("site")).unwrap();
    std::fs::create_dir_all(dir.path().join("other")).unwrap();
    let c = try_parse_env(&["--config", s(&file)], &[]).unwrap();
    assert!(c.access().is_err());
}

#[test]
fn a_flag_and_a_variable_each_beat_the_files_folder() {
    use serv::access::Op;
    let c = load_ok("allow-upload = \"a\"\n", &["--allow-upload=b"], &[]);
    assert_eq!(c.allow_dirs, vec![(Op::Upload, "b".to_string())]);
    let c = load_ok("allow-upload = \"a\"\n", &[], &[("SERV_ALLOW_UPLOAD", "c")]);
    assert_eq!(c.allow_dirs, vec![(Op::Upload, "c".to_string())]);
}

#[test]
fn a_bad_allow_folder_from_the_file_names_the_key_and_the_file() {
    let (dir, file) = config("allow-upload = \"missing\"\n");
    let mut c = try_parse_env(&["--config", s(&file), s(dir.path())], &[]).unwrap();
    c.address = vec![Ipv4Addr::LOCALHOST.into()];
    let e = c.validate().unwrap_err().to_string();
    assert!(e.contains("`allow-upload`"), "{e}");
    assert!(e.contains("serv.toml"), "{e}");
}

#[test]
fn the_anonymous_key_takes_a_folder_or_a_boolean() {
    let c = load_ok("anonymous = \"pub\"\n", &[], &[]);
    assert_eq!(c.anonymous_dir.as_deref(), Some("pub"));
    assert!(!c.anonymous);
    let c = load_ok("anonymous = true\n", &[], &[]);
    assert!(c.anonymous && c.anonymous_dir.is_none());
    let c = load_ok("anonymous = false\n", &[], &[]);
    assert!(!c.anonymous && c.anonymous_dir.is_none());
}

#[test]
fn a_flag_and_a_variable_each_beat_the_files_anonymous() {
    let c = load_ok("anonymous = \"a\"\n", &["--anonymous=b"], &[]);
    assert_eq!(c.anonymous_dir.as_deref(), Some("b"));
    let c = load_ok("anonymous = \"a\"\n", &[], &[("SERV_ANONYMOUS", "c")]);
    assert_eq!(c.anonymous_dir.as_deref(), Some("c"));
    let c = load_ok("anonymous = \"a\"\n", &["--anonymous=false"], &[]);
    assert!(!c.anonymous && c.anonymous_dir.is_none());
}

#[test]
fn an_anonymous_error_from_the_file_names_the_key_and_the_file() {
    let (dir, file) = config("anonymous = \"missing\"\n");
    let mut c = try_parse_env(
        &["--config", s(&file), "--auth", "me:pw", s(dir.path())],
        &[],
    )
    .unwrap();
    c.address = vec![Ipv4Addr::LOCALHOST.into()];
    let e = c.validate().unwrap_err().to_string();
    assert!(e.contains("`anonymous`"), "{e}");
    assert!(e.contains("serv.toml"), "{e}");

    // The same key without a user.
    let (dir, file) = config("anonymous = true\n");
    let mut c = try_parse_env(&["--config", s(&file), s(dir.path())], &[]).unwrap();
    c.address = vec![Ipv4Addr::LOCALHOST.into()];
    let e = c.validate().unwrap_err().to_string();
    assert!(
        e.contains("`anonymous` in serv.toml needs at least one user"),
        "{e}"
    );
}

/// `[[access]]` rules. The config file sits in its own folder, so its passwords are not served.
mod access_rules {
    use super::*;
    use serv::access::{Caller, Ops};

    const USERS: &str = "[[user]]\nname = \"alice\"\npassword = \"pw-a\"\n\
                         [[user]]\nname = \"bob\"\npassword = \"pw-b\"\n";

    /// A config file and a served folder (made by `setup`), parsed with `args` after them.
    fn parsed(
        text: &str,
        args: &[&str],
        setup: impl FnOnce(&Path),
    ) -> (tempfile::TempDir, tempfile::TempDir, Config) {
        let (cfg, file) = config(text);
        let root = tempfile::tempdir().unwrap();
        setup(root.path());
        let mut all = vec!["--config", s(&file)];
        all.extend_from_slice(args);
        all.push(s(root.path()));
        let mut c = try_parse_env(&all, &[]).unwrap_or_else(|e| panic!("{e}"));
        c.address = vec![Ipv4Addr::LOCALHOST.into()];
        (cfg, root, c)
    }

    fn dirs(names: &'static [&str]) -> impl FnOnce(&Path) {
        move |root| {
            for n in names {
                std::fs::create_dir_all(root.join(n)).unwrap();
            }
        }
    }

    /// The message `validate` refuses with.
    fn refused(text: &str, args: &[&str], setup: impl FnOnce(&Path)) -> String {
        let (_cfg, _root, c) = parsed(text, args, setup);
        c.validate().expect_err("should be refused").to_string()
    }

    /// The rules as `(folder, anyone, users, names)` text, shallowest first.
    type Row = (String, Ops, Ops, Vec<(String, Ops)>);

    fn table(c: &Config) -> Vec<Row> {
        let mut rows: Vec<_> = c
            .access()
            .unwrap()
            .rules()
            .map(|r| {
                (
                    r.to_string(),
                    r.grants.anyone,
                    r.grants.users,
                    r.grants.names.clone(),
                )
            })
            .collect();
        rows.sort_by(|a, b| a.0.cmp(&b.0));
        rows
    }

    fn with_users(access: &str) -> String {
        format!("{access}\n{USERS}")
    }

    #[test]
    fn the_specs_example_file_builds_its_table() {
        let text = format!(
            "{USERS}\n\
             [[access]]\npath = \"/\"\nallow = {{ anyone = \"read\", alice = \"all\" }}\n\n\
             [[access]]\npath = \"/people/bob\"\nallow = {{ bob = \"all\", alice = \"all\" }}\n\n\
             [[access]]\npath = \"/drop\"\nallow = {{ anyone = \"upload\", alice = \"all\" }}\n"
        );
        let (_cfg, _root, c) = parsed(&text, &[], dirs(&["people/bob", "drop"]));
        c.validate().unwrap();
        assert_eq!(
            table(&c),
            [
                (
                    "/".to_string(),
                    Ops::READ,
                    Ops::NONE,
                    vec![("alice".to_string(), Ops::ALL)]
                ),
                (
                    "/drop".to_string(),
                    Ops::of(serv::access::Op::Upload),
                    Ops::NONE,
                    vec![("alice".to_string(), Ops::ALL)]
                ),
                (
                    "/people/bob".to_string(),
                    Ops::NONE,
                    Ops::NONE,
                    vec![
                        ("alice".to_string(), Ops::ALL),
                        ("bob".to_string(), Ops::ALL)
                    ]
                ),
            ]
        );
        // The closest rule replaces whole: nobody inherits `anyone = read` in `/people/bob`.
        let access = c.access().unwrap();
        let path = Path::new("people/bob/x");
        assert_eq!(access.ops(&Caller::Anonymous, path), Ops::NONE);
        assert_eq!(access.ops(&Caller::User("bob".into()), path), Ops::ALL);
    }

    #[test]
    fn a_grant_is_a_word_a_list_write_all_or_empty() {
        // Keys after a `[[user]]` header belong to it, so the rules go first.
        let text = format!(
            "[[access]]\npath = \"/\"\nallow = {{ anyone = \"read\", alice = [\"upload\", \"mkdir\"], bob = \"write\" }}\n\n\
             [[access]]\npath = \"/a\"\nallow = {{ anyone = [], users = \"all\" }}\n\n{USERS}"
        );
        let (_cfg, _root, c) = parsed(&text, &[], dirs(&["a"]));
        c.validate().unwrap();
        let rows = table(&c);
        assert_eq!(rows[0].0, "/");
        assert_eq!(rows[0].1, Ops::READ);
        assert_eq!(
            rows[0].3,
            [
                (
                    "alice".to_string(),
                    Ops::of(serv::access::Op::Upload).with(serv::access::Op::Mkdir)
                ),
                ("bob".to_string(), Ops::WRITE)
            ]
        );
        assert_eq!(rows[1].0, "/a");
        assert_eq!((rows[1].1, rows[1].2), (Ops::NONE, Ops::ALL));
    }

    /// The load error for `text`.
    fn parse_error(text: &str) -> String {
        let (_d, res) = with_config(text, &[], &[]);
        let e = res.unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidValue);
        e.to_string()
    }

    #[test]
    fn parse_errors_carry_the_file_and_line() {
        let m = parse_error("[[access]]\npath = \"/\"\nallow = { anyone = \"move\" }\n");
        assert!(m.contains("serv.toml:3:"), "{m}");
        assert!(m.contains("unknown operation \"move\""), "{m}");
        assert!(
            m.contains("read, upload, mkdir, rename, delete, edit, write, all"),
            "{m}"
        );

        let m = parse_error("[[access]]\npath = \"/\"\nallow = {}\nrole = \"x\"\n");
        assert!(m.contains("serv.toml:4:"), "{m}");
        assert!(m.contains("unknown field `role`"), "{m}");

        let m = parse_error("[[access]]\nallow = {}\n");
        assert!(m.contains("serv.toml:1:"), "{m}");
        assert!(m.contains("missing field `path`"), "{m}");

        let m = parse_error("[[access]]\npath = \"/\"\n");
        assert!(m.contains("missing field `allow`"), "{m}");

        let m = parse_error("access = [\"/\"]\n");
        assert!(m.contains("serv.toml:1:"), "{m}");

        // TOML reads a top-level key after an `[[access]]` header as part of the rule.
        let m = parse_error("[[access]]\npath = \"/\"\nallow = {}\nport = 9000\n");
        assert!(m.contains("unknown field `port`"), "{m}");
    }

    #[test]
    fn a_missing_folder_names_the_entry_and_the_file() {
        let text = with_users("");
        let text = format!(
            "[[access]]\npath = \"/\"\nallow = {{ anyone = \"read\" }}\n\n\
             [[access]]\npath = \"/nope\"\nallow = {{ alice = \"all\" }}\n\n{text}"
        );
        let m = refused(&text, &[], |_| {});
        assert!(m.contains("[[access]] entry 2 in serv.toml"), "{m}");
        assert!(m.contains("/nope"), "{m}");
        assert!(m.contains("does not exist"), "{m}");
    }

    fn one_rule(path: &str, allow: &str) -> String {
        format!(
            "[[access]]\npath = \"/\"\nallow = {{ anyone = \"read\" }}\n\n\
             [[access]]\npath = \"{path}\"\nallow = {{ {allow} }}\n\n{USERS}"
        )
    }

    #[test]
    fn a_file_as_the_folder_is_refused() {
        let m = refused(&one_rule("/f.txt", "alice = \"all\""), &[], |root| {
            std::fs::write(root.join("f.txt"), "x").unwrap();
        });
        assert!(m.contains("[[access]] entry 2 in serv.toml"), "{m}");
        assert!(m.contains("not a folder"), "{m}");
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_component_is_refused() {
        let m = refused(&one_rule("/link/sub", "alice = \"all\""), &[], |root| {
            std::fs::create_dir_all(root.join("real/sub")).unwrap();
            std::os::unix::fs::symlink(root.join("real"), root.join("link")).unwrap();
        });
        assert!(m.contains("[[access]] entry 2 in serv.toml"), "{m}");
        assert!(m.contains("symlink"), "{m}");
    }

    #[test]
    fn a_dotdot_path_is_refused() {
        let m = refused(
            &one_rule("/a/../b", "alice = \"all\""),
            &[],
            dirs(&["a", "b"]),
        );
        assert!(m.contains("[[access]] entry 2 in serv.toml"), "{m}");
        assert!(m.contains(".."), "{m}");
    }

    #[test]
    fn an_undefined_user_is_refused() {
        let m = refused(&one_rule("/a", "carol = \"all\""), &[], dirs(&["a"]));
        assert!(
            m.contains("[[access]] entry 2 in serv.toml: \"carol\" is not a defined user"),
            "{m}"
        );
    }

    #[test]
    fn two_rules_on_one_folder_are_refused() {
        let text = format!(
            "[[access]]\npath = \"/\"\nallow = {{ anyone = \"read\" }}\n\n\
             [[access]]\npath = \"/a\"\nallow = {{ alice = \"all\" }}\n\n\
             [[access]]\npath = \"a/\"\nallow = {{ bob = \"all\" }}\n\n{USERS}"
        );
        let m = refused(&text, &[], dirs(&["a"]));
        assert!(m.contains("[[access]] entry 3 in serv.toml"), "{m}");
        assert!(m.contains("[[access]] entry 2 in serv.toml"), "{m}");
        assert!(m.contains("one rule per folder"), "{m}");
    }

    #[test]
    fn a_root_flag_with_a_root_rule_is_refused() {
        let text = format!(
            "[[access]]\npath = \"/\"\nallow = {{ anyone = \"read\", alice = \"all\" }}\n\n{USERS}"
        );
        for flag in ["--write", "--allow-upload", "--anonymous"] {
            let m = refused(&text, &[flag], |_| {});
            assert!(m.contains(flag), "{flag}: {m}");
            assert!(m.contains("[[access]] entry 1 in serv.toml"), "{flag}: {m}");
        }
    }

    #[test]
    fn a_flag_with_a_folder_and_any_rule_is_refused() {
        let text = one_rule("/a", "alice = \"all\"");
        for flag in ["--allow-upload=x", "--anonymous=x", "--allow-delete=x"] {
            let m = refused(&text, &[flag], dirs(&["a", "x"]));
            assert!(m.contains(flag), "{flag}: {m}");
            assert!(m.contains("[[access]] rules in serv.toml"), "{flag}: {m}");
        }
    }

    #[test]
    fn nobody_could_get_in_is_refused() {
        let text = "[[access]]\npath = \"/\"\nallow = { users = \"read\" }\n";
        let m = refused(text, &[], |_| {});
        assert!(m.contains("nobody could get in"), "{m}");
        assert!(m.contains("serv.toml"), "{m}");
        // A rule that grants anyone something is enough, with no users.
        let (_cfg, _root, c) = parsed(
            "[[access]]\npath = \"/\"\nallow = { anyone = \"read\" }\n",
            &[],
            |_| {},
        );
        c.validate().unwrap();
    }

    #[test]
    fn open_write_on_all_interfaces_needs_the_unsafe_flag() {
        let text = one_rule("/drop", "anyone = \"upload\", alice = \"all\"");
        let (_cfg, _root, mut c) = parsed(&text, &[], dirs(&["drop"]));
        c.address = vec![Ipv4Addr::UNSPECIFIED.into()];
        let m = c.validate().unwrap_err().to_string();
        assert!(m.contains("[[access]] rule in serv.toml"), "{m}");
        assert!(m.contains("grants anyone a write operation"), "{m}");
        assert!(m.contains("--unsafe-open-write"), "{m}");
        assert!(!m.contains("--write"), "{m}");

        let (_cfg, _root, mut c) = parsed(&text, &["--unsafe-open-write"], dirs(&["drop"]));
        c.address = vec![Ipv4Addr::UNSPECIFIED.into()];
        c.validate().unwrap();
    }

    #[test]
    fn bare_flags_build_the_root_rule_when_the_file_has_none() {
        let text =
            format!("[[access]]\npath = \"/drop\"\nallow = {{ alice = \"all\" }}\n\n{USERS}");
        let (_cfg, _root, c) = parsed(&text, &["--write", "--anonymous"], dirs(&["drop"]));
        c.validate().unwrap();
        let rows = table(&c);
        assert_eq!(rows[0], ("/".to_string(), Ops::READ, Ops::ALL, vec![]));
        assert_eq!(rows[1].0, "/drop");
        assert_eq!((rows[1].1, rows[1].2), (Ops::NONE, Ops::NONE));
    }

    #[test]
    fn without_a_root_rule_or_flags_the_default_group_reads() {
        let text =
            format!("[[access]]\npath = \"/drop\"\nallow = {{ alice = \"all\" }}\n\n{USERS}");
        let (_cfg, _root, c) = parsed(&text, &[], dirs(&["drop"]));
        c.validate().unwrap();
        // With users, the default group is `users`: a visitor reads nothing at `/`.
        assert_eq!(
            table(&c)[0],
            ("/".to_string(), Ops::NONE, Ops::READ, vec![])
        );
    }

    #[test]
    fn single_file_mode_allows_only_a_read_rule_for_the_root() {
        let file_root = |root: &Path| std::fs::write(root.join("f.txt"), "x").unwrap();
        let (cfg, file) = config(&format!(
            "[[access]]\npath = \"/\"\nallow = {{ anyone = \"read\" }}\n\n{USERS}"
        ));
        let root = tempfile::tempdir().unwrap();
        file_root(root.path());
        let target = root.path().join("f.txt");
        let mut c = try_parse_env(&["--config", s(&file), s(&target)], &[]).unwrap();
        c.address = vec![Ipv4Addr::LOCALHOST.into()];
        c.validate().unwrap();
        drop(cfg);

        let rule = |path: &str, who: &str| {
            format!(
                "[[access]]\npath = \"/\"\nallow = {{ anyone = \"read\" }}\n\n\
                 [[access]]\npath = \"{path}\"\nallow = {{ {who} }}\n\n{USERS}"
            )
        };
        let check = |text: String| {
            let (_cfg, file) = config(&text);
            let mut c = try_parse_env(&["--config", s(&file), s(&target)], &[]).unwrap();
            c.address = vec![Ipv4Addr::LOCALHOST.into()];
            c.validate().expect_err("refused").to_string()
        };
        let m = check(rule("/x", "alice = \"read\""));
        assert!(m.contains("[[access]] entry 2 in serv.toml"), "{m}");
        assert!(m.contains("is the file"), "{m}");
        let text = format!(
            "[[access]]\npath = \"/\"\nallow = {{ anyone = \"read\", alice = \"upload\" }}\n\n{USERS}"
        );
        let m = check(text);
        assert!(m.contains("grants a write operation"), "{m}");
    }
}

fn trusted(c: &Config) -> Vec<String> {
    c.trusted_proxy.iter().map(ToString::to_string).collect()
}

const HEADER_KEYS: &str = "auth-header = \"X-Forwarded-User\"\ntrusted-proxy = \"127.0.0.1\"\n";

#[test]
fn trusted_proxy_takes_a_string_or_a_list() {
    let c = load_ok("trusted-proxy = \"127.0.0.1\"\n", &[], &[]);
    assert_eq!(trusted(&c), ["127.0.0.1"]);
    let c = load_ok("trusted-proxy = [\"::1\", \"10.0.0.0/8\"]\n", &[], &[]);
    assert_eq!(trusted(&c), ["::1", "10.0.0.0/8"]);
    #[cfg(unix)]
    {
        let c = load_ok("trusted-proxy = [\"127.0.0.1\", \"unix\"]\n", &[], &[]);
        assert_eq!(trusted(&c), ["127.0.0.1", "unix"]);
    }
}

#[test]
fn a_bad_auth_header_or_trusted_proxy_value_is_an_error_with_the_file_location() {
    for (line, reason) in [
        ("trusted-proxy = []", "at least one entry"),
        ("trusted-proxy = 1", "a proxy address or a list of them"),
        ("trusted-proxy = [1]", "a proxy address"),
        ("trusted-proxy = \"traefik\"", "hostnames are not looked up"),
        (
            "trusted-proxy = [\"127.0.0.1\", \"10.0.0.5/8\"]",
            "write 10.0.0.0/8",
        ),
        ("auth-header = 1", "expected a string"),
    ] {
        let (_d, res) = with_config(&format!("port = 1\n{line}\n"), &[], &[]);
        let e = res.expect_err(line);
        assert_eq!(e.kind(), ErrorKind::InvalidValue, "{line}");
        let msg = e.to_string();
        assert!(
            msg.contains("serv.toml:2:") && msg.contains(reason),
            "{line}: {msg}"
        );
    }
}

#[test]
fn a_flag_and_a_variable_each_beat_the_files_auth_header_keys() {
    let env = [
        ("SERV_AUTH_HEADER", "Remote-User"),
        ("SERV_TRUSTED_PROXY", "10.0.0.1"),
    ];
    let c = load_ok(HEADER_KEYS, &[], &[]);
    assert_eq!(c.auth_header.as_deref(), Some("X-Forwarded-User"));
    assert_eq!(trusted(&c), ["127.0.0.1"]);

    let c = load_ok(HEADER_KEYS, &[], &env);
    assert_eq!(c.auth_header.as_deref(), Some("Remote-User"));
    assert_eq!(trusted(&c), ["10.0.0.1"]);

    let args = ["--auth-header", "X-Remote-User", "--trusted-proxy", "::1"];
    let c = load_ok(HEADER_KEYS, &args, &env);
    assert_eq!(c.auth_header.as_deref(), Some("X-Remote-User"));
    assert_eq!(trusted(&c), ["::1"]);
}

#[test]
fn a_file_user_may_have_no_password_when_the_header_is_on() {
    let user = "[[user]]\nname = \"bob\"\n";
    let c = load_ok(&format!("{HEADER_KEYS}{user}"), &[], &[]);
    assert_eq!(c.file_users[0].password, None);
    assert!(c.has_auth() && !c.has_passwords());
    assert_eq!(names(&c), ["bob"]);

    // An empty password is a password, not the lack of one.
    let c = load_ok(&format!("{HEADER_KEYS}{user}password = \"\"\n"), &[], &[]);
    assert!(c.has_passwords());

    let c = load_ok(user, &[], &[]);
    let msg = c.users().expect_err("no auth-header").to_string();
    assert!(msg.contains("[[user]] entry 1 in serv.toml"), "{msg}");
    assert!(msg.contains("needs `auth-header`"), "{msg}");
}

#[test]
fn a_user_entry_without_a_password_still_refuses_an_unknown_key() {
    let text = format!("{HEADER_KEYS}[[user]]\nname = \"bob\"\nrole = \"admin\"\n");
    let (_d, res) = with_config(&text, &[], &[]);
    let msg = res.unwrap_err().to_string();
    assert!(msg.contains("unknown field `role`"), "{msg}");
}

#[test]
fn an_auth_header_error_from_the_file_names_the_key_and_the_file() {
    for (text, key) in [
        ("auth-header = \"X-Forwarded-User\"\n", "`auth-header`"),
        ("trusted-proxy = \"127.0.0.1\"\n", "`trusted-proxy`"),
        (
            "auth-header = \"Cookie\"\ntrusted-proxy = \"127.0.0.1\"\n",
            "`auth-header`",
        ),
    ] {
        let (_d, res) = with_config(text, &[], &[]);
        let msg = res.unwrap().validate().expect_err(text).to_string();
        assert!(
            msg.contains(&format!("{key} in serv.toml")),
            "{text}: {msg}"
        );
    }
}
