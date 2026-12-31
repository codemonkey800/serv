//! Several PATHs from the command line, `SERV_PATH` and the config file, and the real binary
//! serving them.

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::Value;
use serv::cli::Cli;
use serv::config::{Config, default_root_in};

mod multi_root_common;

use multi_root_common::tree;

/// Clap reads SERV_* env vars, so every parse holds this lock and env changes happen under it.
static ENV: Mutex<()> = Mutex::new(());

fn lock() -> MutexGuard<'static, ()> {
    ENV.lock().unwrap_or_else(|e| e.into_inner())
}

/// Every variable the command declares.
fn env_vars() -> Vec<OsString> {
    <Cli as clap::CommandFactory>::command()
        .get_arguments()
        .filter_map(|a| a.get_env().map(OsString::from))
        .collect()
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

fn parse_env(args: &[&str], env: &[(&str, &str)]) -> Config {
    try_parse_env(args, env).unwrap_or_else(|e| panic!("{args:?} {env:?}: {e}"))
}

fn parse(args: &[&str]) -> Config {
    parse_env(args, &[])
}

/// The PATHs as given, in order.
fn paths(c: &Config) -> Vec<PathBuf> {
    std::iter::once(&c.root)
        .chain(&c.more_roots)
        .cloned()
        .collect()
}

/// Each served folder's name and canonical path. A single root served at `/` has no name.
fn served(c: &Config) -> Vec<(String, PathBuf)> {
    c.roots()
        .unwrap_or_else(|e| panic!("{e:#}"))
        .mounts()
        .iter()
        .map(|m| (m.name.clone(), m.root.canon.clone()))
        .collect()
}

fn named(base: &Path, roots: &[(&str, &str)]) -> Vec<(String, PathBuf)> {
    roots
        .iter()
        .map(|(name, dir)| (name.to_string(), base.join(dir)))
        .collect()
}

fn s(path: &Path) -> &str {
    path.to_str().expect("a UTF-8 temp path")
}

/// Writes `serv.toml` in `dir` and returns its path.
fn config_file(dir: &Path, text: &str) -> PathBuf {
    let file = dir.join("serv.toml");
    std::fs::write(&file, text).unwrap();
    file
}

#[test]
fn several_paths_parse_in_order() {
    let c = parse(&["b", "a", "c"]);
    assert_eq!(paths(&c), ["b", "a", "c"].map(PathBuf::from));
    // Flags between the PATHs don't end the list.
    let c = parse(&["b", "-s", "a", "-p", "0", "c"]);
    assert_eq!(paths(&c), ["b", "a", "c"].map(PathBuf::from));
    let c = parse(&["b", "--", "-a"]);
    assert_eq!(paths(&c), ["b", "-a"].map(PathBuf::from));
}

const FOLDER_FLAGS: [&str; 6] = [
    "--allow-upload",
    "--allow-mkdir",
    "--allow-rename",
    "--allow-delete",
    "--allow-edit",
    "--anonymous",
];

/// The refusal of the bare `flag` right before `path`, naming both and both ways out.
fn assert_refused(args: &[&str], flag: &str, path: &str) {
    let err = try_parse_env(args, &[]).expect_err(&format!("{args:?} must be refused"));
    assert_eq!(err.kind(), clap::error::ErrorKind::ArgumentConflict);
    let message = err.to_string();
    for part in [
        format!("`{flag} {path}`"),
        format!("write {flag}=DIR"),
        format!("put {flag} after the last PATH"),
    ] {
        assert!(message.contains(&part), "{args:?}: {message}");
    }
}

#[test]
fn a_bare_folder_flag_before_one_of_several_paths_is_refused() {
    for flag in FOLDER_FLAGS {
        // In front of the PATHs, and between them.
        assert_refused(&[flag, "site", "pub"], flag, "site");
        assert_refused(&["site", flag, "pub"], flag, "pub");
        assert_refused(&["site", flag, "pub", "--auth", "alice:pw"], flag, "pub");
        assert_refused(&["-s", "a", "b", flag, "c"], flag, "c");
        assert_refused(&[flag, "one=site", "two=pub"], flag, "one=site");
        assert_refused(&["one=site", flag, "two=pub"], flag, "two=pub");
    }
}

#[test]
fn a_folder_flag_that_reads_one_way_is_accepted() {
    for flag in FOLDER_FLAGS {
        let scoped = format!("{flag}=pub");
        for args in [
            // After the last PATH.
            &["site", "pub", flag][..],
            &["site", "pub", flag, "--auth", "alice:pw"],
            // Before another option.
            &["site", flag, "--auth", "alice:pw", "pub"],
            &[flag, "-s", "site", "pub"],
            // With its folder.
            &[&scoped, "site", "pub"],
            &["site", &scoped, "pub"],
            // `--` says where the PATHs start.
            &[flag, "--", "site", "pub"],
            &["site", flag, "--", "pub"],
        ] {
            let c = try_parse_env(args, &[]).unwrap_or_else(|e| panic!("{args:?}: {e}"));
            assert_eq!(paths(&c), ["site", "pub"].map(PathBuf::from), "{args:?}");
        }
        // After `--` it is a PATH, not a flag.
        let c = parse(&["--", "site", flag, "pub"]);
        assert_eq!(paths(&c), ["site", flag, "pub"].map(PathBuf::from));
    }
    // `--write` takes no folder, so there is nothing to mistake.
    let c = parse(&["site", "--write", "pub"]);
    assert!(c.write);
    assert_eq!(paths(&c), ["site", "pub"].map(PathBuf::from));
}

#[test]
fn a_bare_folder_flag_before_the_only_path_is_accepted() {
    for flag in FOLDER_FLAGS {
        for args in [
            &[flag, "inbox"][..],
            &[flag, "name=inbox"],
            &["-s", flag, "inbox"],
        ] {
            let c = try_parse_env(args, &[]).unwrap_or_else(|e| panic!("{args:?}: {e}"));
            assert_eq!(paths(&c), [PathBuf::from(args[args.len() - 1])], "{args:?}");
        }
        // PATHs that don't come from the command line don't count.
        let c = try_parse_env(&[flag], &[("SERV_PATH", "site\npub")])
            .unwrap_or_else(|e| panic!("{flag}: {e}"));
        assert_eq!(paths(&c), ["site", "pub"].map(PathBuf::from));
        let c = try_parse_env(&[flag, "inbox"], &[("SERV_PATH", "site\npub")])
            .unwrap_or_else(|e| panic!("{flag}: {e}"));
        assert_eq!(paths(&c), [PathBuf::from("inbox")]);
    }
}

#[test]
fn one_path_parses_exactly_as_before() {
    let (_tmp, base) = tree(&["A"]);
    let c = parse(&[s(&base.join("A"))]);
    assert_eq!(c.root, base.join("A"));
    assert!(c.more_roots.is_empty());
    assert!(!c.roots().unwrap().has_top());
    assert_eq!(served(&c), named(&base, &[("", "A")]));
}

#[test]
fn no_path_still_defaults_to_public_or_dot() {
    let c = parse(&[]);
    assert_eq!(c.root, default_root_in(Path::new(".")));
    assert!(c.more_roots.is_empty());
    assert!(!c.roots().unwrap().has_top());
}

#[test]
fn name_equals_path_on_the_command_line() {
    let (_tmp, base) = tree(&["A", "B"]);
    let photos = format!("photos={}", s(&base.join("A")));
    let c = parse(&[&photos, s(&base.join("B"))]);
    assert_eq!(served(&c), named(&base, &[("photos", "A"), ("B", "B")]));
    c.validate().unwrap();

    let c = parse(&[&photos]);
    assert!(c.roots().unwrap().has_top());
    assert_eq!(served(&c), named(&base, &[("photos", "A")]));
}

#[test]
fn serv_path_takes_one_path_per_line() {
    let (_tmp, base) = tree(&["A", "B"]);
    let (a, b) = (
        s(&base.join("A")).to_string(),
        s(&base.join("B")).to_string(),
    );
    for value in [
        format!("{a}\n{b}"),
        format!("{a}\r\n{b}\r\n"),
        format!("\n{a}\n\n   \n{b}\n"),
    ] {
        let c = parse_env(&[], &[("SERV_PATH", &value)]);
        assert_eq!(paths(&c), [base.join("A"), base.join("B")], "{value:?}");
    }
    // Each line reads like a command-line argument.
    let c = parse_env(&[], &[("SERV_PATH", &format!("photos={a}\n{b}"))]);
    assert_eq!(served(&c), named(&base, &[("photos", "A"), ("B", "B")]));
}

#[test]
fn a_one_line_serv_path_is_unchanged() {
    for value in ["some/dir", "a,b:c d", " spaced ", "ends\r"] {
        let c = parse_env(&[], &[("SERV_PATH", value)]);
        assert_eq!(paths(&c), [PathBuf::from(value)], "{value:?}");
    }
    let c = parse_env(&[], &[("SERV_PATH", "some/dir\n")]);
    assert_eq!(paths(&c), [PathBuf::from("some/dir")]);
    let c = parse_env(&[], &[("SERV_PATH", "")]);
    assert_eq!(c.root, default_root_in(Path::new(".")));
}

/// Only line breaks is a broken value, not an unset one: it must not serve the current folder.
#[test]
fn a_blank_serv_path_does_not_serve_the_default_folder() {
    let c = parse_env(&[], &[("SERV_PATH", "\n\n")]);
    assert_eq!(c.root, PathBuf::from("\n\n"));
    let msg = format!("{:#}", c.validate().unwrap_err());
    assert!(msg.contains("does not exist"), "{msg}");
}

#[test]
fn command_line_paths_replace_serv_path() {
    let c = parse_env(&["c"], &[("SERV_PATH", "a\nb")]);
    assert_eq!(paths(&c), [PathBuf::from("c")]);
    // And aren't split at line breaks.
    let c = parse_env(&["c\nd", "e"], &[("SERV_PATH", "a")]);
    assert_eq!(paths(&c), ["c\nd", "e"].map(PathBuf::from));
}

#[test]
fn serv_path_replaces_the_files_list() {
    let (_tmp, base) = tree(&["A", "B", "C"]);
    let file = config_file(
        &base,
        "path = [{ name = \"photos\", path = \"A\" }, \"B\"]\n",
    );
    let flags = ["--config", s(&file)];
    let c = parse_env(&flags, &[("SERV_PATH", s(&base.join("C")))]);
    assert_eq!(paths(&c), [base.join("C")]);
    assert_eq!(served(&c), named(&base, &[("", "C")]));

    let c = parse(&["--config", s(&file), s(&base.join("C"))]);
    assert_eq!(served(&c), named(&base, &[("", "C")]));
}

#[test]
fn the_config_file_takes_a_list_and_tables() {
    let (_tmp, base) = tree(&["A", "B", "C"]);
    for text in [
        "path = [\"A\", { name = \"photos\", path = \"B\" }, \"C\"]\n",
        "path = [\n  \"A\",\n  { path = \"B\", name = \"photos\" },\n  \"C\",\n]\n",
    ] {
        let file = config_file(&base, text);
        let c = parse(&["--config", s(&file)]);
        let expected = named(&base, &[("A", "A"), ("photos", "B"), ("C", "C")]);
        assert_eq!(served(&c), expected, "{text}");
        c.validate().unwrap();
    }
    let file = config_file(
        &base,
        "[[path]]\nname = \"one\"\npath = \"A\"\n[[path]]\nname = \"two\"\npath = \"B\"\n",
    );
    let c = parse(&["--config", s(&file)]);
    assert_eq!(served(&c), named(&base, &[("one", "A"), ("two", "B")]));

    // One unnamed entry is a single root, in a list or not.
    for text in ["path = \"A\"\n", "path = [\"A\"]\n"] {
        let file = config_file(&base, text);
        let c = parse(&["--config", s(&file)]);
        assert_eq!(served(&c), named(&base, &[("", "A")]), "{text}");
    }
}

#[test]
fn a_string_in_the_config_file_is_never_split_at_equals() {
    let (_tmp, base) = tree(&["a=b", "c=d", "b"]);
    let file = config_file(&base, "path = \"a=b\"\n");
    let c = parse(&["--config", s(&file)]);
    assert_eq!(served(&c), named(&base, &[("", "a=b")]));

    let file = config_file(&base, "path = [\"a=b\", \"c=d\"]\n");
    let c = parse(&["--config", s(&file)]);
    assert_eq!(served(&c), named(&base, &[("a=b", "a=b"), ("c=d", "c=d")]));
}

#[test]
fn relative_paths_in_the_list_resolve_against_the_file() {
    let (_tmp, base) = tree(&["conf", "A", "conf/B"]);
    let file = config_file(
        &base.join("conf"),
        "path = [\"../A\", { name = \"b\", path = \"B\" }]\n",
    );
    let c = parse(&["--config", s(&file)]);
    assert_eq!(
        paths(&c),
        [base.join("conf/../A"), base.join("conf").join("B")]
    );
    assert_eq!(served(&c), named(&base, &[("A", "A"), ("b", "conf/B")]));
}

#[test]
fn a_bad_path_entry_reports_file_line_and_column() {
    let (_tmp, base) = tree(&[]);
    let shape = "expected a path, or a list of paths and `{ name, path }` tables";
    // Text, where the error is, and what it says.
    let cases = [
        ("port = 1\npath = 12345\n", "2:8", shape),
        ("path = true\n", "1:8", shape),
        ("path = { name = \"n\", path = \"s3cret\" }\n", "1:8", shape),
        ("path = [\"A\", 12345]\n", "1:14", shape),
        ("path = [[\"s3cret\"]]\n", "1:9", shape),
        ("path = []\n", "1:8", "a list of paths can't be empty"),
        ("path = \"\"\n", "1:8", "a path can't be empty"),
        ("path = [\"A\", \"\"]\n", "1:14", "a path can't be empty"),
        (
            "path = [{ name = \"n\", path = \"\" }]\n",
            "1:",
            "a path can't be empty",
        ),
        ("path = [{ name = \"n\" }]\n", "1:", "missing field `path`"),
        ("path = [{ path = \"A\" }]\n", "1:", "missing field `name`"),
        (
            "path = [{ name = 12345, path = \"A\" }]\n",
            "1:",
            "expected a string",
        ),
        (
            "path = [{ name = \"n\", path = 12345 }]\n",
            "1:",
            "expected a string",
        ),
        (
            "path = [{ name = \"n\", path = \"A\", mode = \"s3cret\" }]\n",
            "1:",
            "unknown field `mode`",
        ),
    ];
    for (text, at, why) in cases {
        let file = config_file(&base, text);
        let msg = try_parse_env(&["--config", s(&file)], &[])
            .expect_err(text)
            .to_string();
        let located = format!("serv.toml:{at}");
        assert!(msg.contains(&located), "{text:?}: {msg}");
        assert!(msg.contains(why), "{text:?}: {msg}");
        for value in ["12345", "s3cret"] {
            assert!(!msg.contains(value), "{text:?} shows a value: {msg}");
        }
    }
}

#[test]
fn optional_value_flags_never_swallow_a_path_with_several_paths() {
    let two = ["dist", "other"].map(PathBuf::from);
    // The flags with an optional `=DIR` are refused here instead: see the tests above.
    for flag in ["--cors", "--spa", "--robots", "-r", "-o"] {
        for args in [[flag, "dist", "other"], ["dist", flag, "other"]] {
            let c = parse(&args);
            assert_eq!(paths(&c), two, "{args:?}");
        }
    }
    // A space-separated `-o` value has to start with `/`.
    let c = parse(&["-o", "/x", "dist", "other"]);
    assert_eq!(c.open.as_deref(), Some("/x"));
    assert_eq!(paths(&c), two);
    let c = parse(&["dist", "-o", "/x", "other"]);
    assert_eq!(c.open.as_deref(), Some("/x"));
    assert_eq!(paths(&c), two);
}

/// `serv` with no `SERV_*` variable of this process.
fn serv_bin() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_serv"));
    for var in env_vars() {
        cmd.env_remove(var);
    }
    cmd
}

/// A running server that is killed when the test ends, however it ends.
struct Serving {
    child: Child,
    /// Without a trailing slash.
    url: String,
}

impl Drop for Serving {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Starts `cmd` on a free port and waits for the end of its banner.
fn start(mut cmd: Command) -> Serving {
    let child = cmd
        .args(["-a", "127.0.0.1", "-p", "0", "--no-qr"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn serv");
    let mut server = Serving {
        child,
        url: String::new(),
    };
    let stdout = server.child.stdout.take().unwrap();
    let (send, receive) = std::sync::mpsc::channel();
    // Reads to the end, so serv is never blocked on a full pipe.
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let _ = send.send(line);
        }
    });
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let line = receive
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("serv prints its banner");
        if let Some(url) = line.trim().strip_prefix("Local:") {
            server.url = url.trim().trim_end_matches('/').to_string();
        }
        if line.contains("Ctrl-C") {
            break;
        }
    }
    assert!(!server.url.is_empty(), "no Local: line");
    server
}

async fn json(server: &Serving, path: &str) -> Value {
    let url = format!("{}{path}", server.url);
    let response = reqwest::get(url).await.expect("GET");
    assert_eq!(response.status(), 200, "{path}");
    response.json().await.expect("JSON")
}

fn names(listing: &Value) -> Vec<&str> {
    listing["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .map(|e| e["name"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn the_binary_serves_two_folders() {
    let (_tmp, base) = tree(&["A", "B"]);
    std::fs::write(base.join("A/a.txt"), "in A").unwrap();
    std::fs::write(base.join("B/b.txt"), "in B").unwrap();
    let mut cmd = serv_bin();
    cmd.args(["A", "B"]).current_dir(&base);
    let server = start(cmd);

    for path in ["/", "/A/", "/B/"] {
        let url = format!("{}{path}", server.url);
        let response = reqwest::get(url).await.expect("GET");
        assert_eq!(response.status(), 200, "{path}");
    }
    let top = json(&server, "/__serv/api/list?path=/").await;
    assert_eq!(names(&top), ["A", "B"]);
    let a = json(&server, "/__serv/api/list?path=/A").await;
    assert_eq!(names(&a), ["a.txt"]);
    let b = json(&server, "/__serv/api/list?path=/B").await;
    assert_eq!(names(&b), ["b.txt"]);
    assert_eq!(json(&server, "/__serv/api/info").await["multiRoot"], true);
}

#[tokio::test]
async fn an_existing_folder_with_an_equals_sign_is_served_as_today() {
    let (_tmp, base) = tree(&["a=b"]);
    std::fs::write(base.join("a=b/inside.txt"), "x").unwrap();
    let mut cmd = serv_bin();
    cmd.arg("a=b").current_dir(&base);
    let server = start(cmd);

    let top = json(&server, "/__serv/api/list?path=/").await;
    assert_eq!(names(&top), ["inside.txt"]);
    let info = json(&server, "/__serv/api/info").await;
    assert_eq!(info.get("multiRoot"), None, "{info}");
    assert_eq!(info["rootName"], "a=b");
}

/// Runs serv to its exit and returns whether it succeeded and what it wrote to stderr. A server
/// that starts instead is killed, and fails the test.
fn refused(dir: &Path, args: &[&str]) -> (bool, String) {
    let child = serv_bin()
        .args(args)
        .args(["-a", "127.0.0.1", "-p", "0", "--no-qr"])
        .current_dir(dir)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn serv");
    let mut server = Serving {
        child,
        url: String::new(),
    };
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(status) = server.child.try_wait().unwrap() {
            break status;
        }
        assert!(Instant::now() < deadline, "{args:?} should not start");
        std::thread::sleep(Duration::from_millis(20));
    };
    let mut stderr = String::new();
    server
        .child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut stderr)
        .unwrap();
    (status.success(), stderr)
}

#[test]
fn the_binary_refuses_overlap_clash_and_a_file() {
    let (_tmp, base) = tree(&["A/sub", "other/A"]);
    std::fs::write(base.join("f.txt"), "x").unwrap();
    let cases: [(&[&str], &str); 4] = [
        (&["A", "A/sub"], "A/sub is inside A"),
        (&["A", "again=./A"], "are the same folder"),
        (&["A", "other/A"], "clients can't tell apart"),
        (&["A", "f.txt"], "f.txt is a file"),
    ];
    for (args, why) in cases {
        let (ok, stderr) = refused(&base, args);
        assert!(!ok, "{args:?}");
        assert!(stderr.contains(why), "{args:?}: {stderr}");
    }
}

#[test]
fn help_shows_several_paths_and_serv_path() {
    let out = serv_bin().arg("--help").output().unwrap();
    assert!(out.status.success());
    let help = String::from_utf8_lossy(&out.stdout);
    for part in ["[PATH]...", "[env: SERV_PATH]", "NAME=PATH"] {
        assert!(help.contains(part), "{part}: {help}");
    }
    let out = serv_bin().arg("--manpage").output().unwrap();
    assert!(out.status.success());
    // Neither line may speak of one folder.
    assert!(!help.contains("Serve the folder"), "{help}");
    let man = String::from_utf8_lossy(&out.stdout);
    assert!(man.contains("NAME=PATH"), "{man}");
    let synopsis = man.lines().skip_while(|l| *l != ".SH SYNOPSIS").nth(1);
    let synopsis = synopsis.expect("a synopsis line").trim_end();
    assert!(synopsis.ends_with(r"[\fIPATH...\fR]"), "{synopsis}");
}
