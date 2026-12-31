//! `--auth-file FILE` / `SERV_AUTH_FILE` / the `auth-file` key: users read from a file.

mod common;

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use clap::error::ErrorKind;
use serv::access::{AuthFile, Scheme};
use serv::cli::Cli;
use serv::config::Config;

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

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// A temp folder holding `users.txt` with `text`.
fn users_file(text: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("users.txt");
    std::fs::write(&file, text).unwrap();
    (dir, file)
}

fn names(c: &Config) -> Vec<String> {
    c.users().unwrap().names().map(str::to_owned).collect()
}

/// The error of `c.users()` as text.
fn users_err(c: &Config) -> String {
    format!("{:#}", c.users().expect_err("users() should fail"))
}

fn loaded_path(c: &Config) -> Option<PathBuf> {
    c.auth_file.as_ref().map(|f| f.path.clone())
}

#[test]
fn the_flag_loads_the_file() {
    let (_d, file) = users_file("alice:a-pw\n");
    let c = try_parse_env(&["--auth-file", s(&file)], &[]).unwrap();
    assert_eq!(loaded_path(&c), Some(file));
    assert_eq!(names(&c), ["alice"]);
}

#[test]
fn the_variable_loads_the_file() {
    let (_d, file) = users_file("alice:a-pw\n");
    let c = try_parse_env(&[], &[("SERV_AUTH_FILE", s(&file))]).unwrap();
    assert_eq!(loaded_path(&c), Some(file));
    assert_eq!(names(&c), ["alice"]);
}

#[test]
fn the_config_key_loads_the_file_relative_to_the_config_file() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("serv.toml");
    std::fs::write(&config, "auth-file = \"users.txt\"\n").unwrap();
    std::fs::write(dir.path().join("users.txt"), "alice:a-pw\n").unwrap();
    let c = try_parse_env(&["--config", s(&config)], &[]).unwrap();
    assert_eq!(loaded_path(&c), Some(dir.path().join("users.txt")));
    assert_eq!(names(&c), ["alice"]);
}

#[test]
fn flag_beats_variable_beats_key() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("serv.toml");
    std::fs::write(&config, "auth-file = \"key.txt\"\n").unwrap();
    for name in ["key.txt", "env.txt", "flag.txt"] {
        let who = name.trim_end_matches(".txt");
        std::fs::write(dir.path().join(name), format!("{who}:pw\n")).unwrap();
    }
    let env = dir.path().join("env.txt");
    let flag = dir.path().join("flag.txt");

    let c = try_parse_env(&["--config", s(&config)], &[]).unwrap();
    assert_eq!(names(&c), ["key"]);
    let c = try_parse_env(&["--config", s(&config)], &[("SERV_AUTH_FILE", s(&env))]).unwrap();
    assert_eq!(names(&c), ["env"]);
    let c = try_parse_env(
        &["--config", s(&config), "--auth-file", s(&flag)],
        &[("SERV_AUTH_FILE", s(&env))],
    )
    .unwrap();
    assert_eq!(names(&c), ["flag"]);
}

#[test]
fn file_users_sign_in() {
    let hashed = Scheme::Sha256.hash(b"b-pw");
    let (_d, file) = users_file(&format!("alice:a-pw\nbob:{hashed}\n"));
    let c = try_parse_env(&["--auth-file", s(&file)], &[]).unwrap();
    let users = c.users().unwrap();
    assert!(users.verify(b"alice", b"a-pw").is_some());
    assert!(users.verify(b"bob", b"b-pw").is_some());
    assert!(users.verify(b"alice", b"wrong").is_none());
    assert!(users.verify(b"bob", b"wrong").is_none());
}

#[test]
fn users_come_in_source_order() {
    let (_d, file) = users_file("# the file\nf1:pw\n\nf2:pw\n");
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("serv.toml");
    std::fs::write(
        &config,
        "[[user]]\nname = \"t1\"\npassword = \"pw\"\n[[user]]\nname = \"t2\"\npassword = \"pw\"\n",
    )
    .unwrap();
    let c = try_parse_env(
        &[
            "--config",
            s(&config),
            "--username",
            "u",
            "--password",
            "pw",
            "--auth",
            "a:pw",
            "--auth-file",
            s(&file),
        ],
        &[],
    )
    .unwrap();
    assert_eq!(names(&c), ["u", "a", "f1", "f2", "t1", "t2"]);
}

#[test]
fn the_file_alone_turns_auth_on() {
    let (_d, file) = users_file("alice:a-pw\n");
    let c = try_parse_env(&["--auth-file", s(&file)], &[]).unwrap();
    assert!(c.has_auth());
    let c = try_parse_env(&[], &[]).unwrap();
    assert!(!c.has_auth());
}

#[test]
fn write_on_a_public_address_passes_with_only_file_users() {
    let (_d, file) = users_file("alice:a-pw\n");
    let root = tempfile::tempdir().unwrap();
    let c = try_parse_env(
        &[
            "--write",
            "-a",
            "0.0.0.0",
            "--auth-file",
            s(&file),
            s(root.path()),
        ],
        &[],
    )
    .unwrap();
    c.validate().unwrap();
}

#[test]
fn a_bad_line_names_the_file_and_line_and_shows_neither_line_nor_password() {
    let hash = Scheme::Sha256.hash(b"secret-pw");
    let cases: &[&str] = &[
        "no colon here secret-pw",
        ":secret-pw",
        "anyone:secret-pw",
        &hash,
        "b:sha256:deadbeef",
        "bo\u{7}b:secret-pw",
    ];
    for bad in cases {
        let (_d, file) = users_file(&format!("# a comment\nalice:fine-pw\n{bad}\n"));
        let c = try_parse_env(&["--auth-file", s(&file)], &[]).unwrap();
        let e = users_err(&c);
        assert!(e.contains("auth file"), "{bad:?}: {e}");
        assert!(e.contains("users.txt:3"), "{bad:?}: {e}");
        assert!(!e.contains("secret-pw"), "{bad:?}: {e}");
        assert!(!e.contains("fine-pw"), "{bad:?}: {e}");
        assert!(!e.contains(bad), "{bad:?}: {e}");
    }
}

#[test]
fn a_name_twice_in_the_file_names_both_lines() {
    let (_d, file) = users_file("alice:one\n# x\nalice:two\n");
    let c = try_parse_env(&["--auth-file", s(&file)], &[]).unwrap();
    let e = users_err(&c);
    assert!(e.contains("\"alice\" is defined more than once"), "{e}");
    assert!(
        e.contains("users.txt:1") && e.contains("users.txt:3"),
        "{e}"
    );
}

#[test]
fn a_name_in_auth_and_in_the_file_names_both_places() {
    let (_d, file) = users_file("# x\nalice:two\n");
    let c = try_parse_env(&["--auth", "alice:one", "--auth-file", s(&file)], &[]).unwrap();
    let e = users_err(&c);
    assert!(e.contains("\"alice\" is defined more than once"), "{e}");
    assert!(e.contains("--auth value 1"), "{e}");
    assert!(e.contains("users.txt:2"), "{e}");
}

#[test]
fn a_name_in_a_user_table_and_in_the_file_names_both_places() {
    let (dir, file) = users_file("# x\nalice:two\n");
    let config = dir.path().join("serv.toml");
    std::fs::write(&config, "[[user]]\nname = \"alice\"\npassword = \"one\"\n").unwrap();
    let c = try_parse_env(&["--config", s(&config), "--auth-file", s(&file)], &[]).unwrap();
    let e = users_err(&c);
    assert!(e.contains("\"alice\" is defined more than once"), "{e}");
    assert!(e.contains("users.txt:2"), "{e}");
    assert!(e.contains("[[user]] entry 1"), "{e}");
}

#[test]
fn a_missing_file_and_a_folder_are_io_errors_naming_the_path() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("nope.txt");
    for path in [missing.as_path(), dir.path()] {
        let e = try_parse_env(&["--auth-file", s(path)], &[]).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Io, "{path:?}");
        let text = e.to_string();
        assert!(text.contains("cannot read auth file"), "{text}");
        assert!(text.contains(s(path)), "{text}");
    }
}

#[test]
fn a_file_with_no_entries_stops_validation() {
    for text in ["", "\n\n", "# only a comment\n   # and another\n"] {
        let (_d, file) = users_file(text);
        let c = try_parse_env(&["--auth-file", s(&file)], &[]).unwrap();
        assert!(!c.has_auth());
        let e = format!("{:#}", c.validate().unwrap_err());
        assert!(e.contains("defines no users"), "{text:?}: {e}");
        assert!(e.contains("users.txt"), "{text:?}: {e}");
        assert!(e.contains("--auth-file"), "{text:?}: {e}");
    }
}

#[test]
fn an_empty_variable_is_refused_unless_the_flag_is_given() {
    let e = try_parse_env(&[], &[("SERV_AUTH_FILE", "")]).unwrap_err();
    assert!(
        e.to_string().contains("SERV_AUTH_FILE is set but empty"),
        "{e}"
    );

    let (_d, file) = users_file("alice:a-pw\n");
    let c = try_parse_env(&["--auth-file", s(&file)], &[("SERV_AUTH_FILE", "")]).unwrap();
    assert_eq!(names(&c), ["alice"]);
}

#[test]
fn hash_password_does_not_read_the_file() {
    let cli = try_parse_cli(&["--hash-password", "--auth-file", "/does/not/exist"], &[]).unwrap();
    assert!(cli.hash_password.is_some());
    assert!(cli.auth_file_loaded.is_none());
}

#[test]
fn help_lists_the_flag_and_its_variable() {
    // Through the locked helper, which also clears the variables: an empty `SERV_AUTH_FILE`
    // drops the variable from the help, and another test here sets one.
    let help = try_parse_cli(&["--help"], &[]).unwrap_err().to_string();
    assert!(help.contains("--auth-file"), "{help}");
    assert!(help.contains("SERV_AUTH_FILE"), "{help}");
}

#[tokio::test]
async fn a_real_server_checks_file_users_and_reads_the_file_once() {
    let (_d, file) = users_file("alice:a-pw\n");
    let server = common::spawn(|c| {
        c.auth_file = Some(AuthFile::load(&file).unwrap());
    })
    .await;
    let get = |user: Option<(&str, &str)>| {
        let mut req = server.client.get(server.at("/"));
        if let Some((name, pw)) = user {
            req = req.basic_auth(name, Some(pw));
        }
        async move { req.send().await.unwrap().status().as_u16() }
    };
    assert_eq!(get(None).await, 401);
    assert_eq!(get(Some(("alice", "a-pw"))).await, 200);
    assert_eq!(get(Some(("alice", "wrong"))).await, 401);

    std::fs::write(&file, "alice:a-pw\nbob:b-pw\n").unwrap();
    assert_eq!(get(Some(("bob", "b-pw"))).await, 401);
    assert_eq!(get(Some(("alice", "a-pw"))).await, 200);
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
    stderr: String,
}

/// The binary with every variable the command declares removed, so neither a developer's own
/// settings nor a value another test has set right now can leak in.
fn serv_bin() -> std::process::Command {
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_serv"));
    for k in env_vars() {
        cmd.env_remove(k);
    }
    cmd
}

/// Runs `cmd` and waits for it to exit. A run that doesn't exit within the deadline fails the
/// test and is killed, so a regression that starts the server can't hang it.
fn run_with_deadline(mut cmd: std::process::Command) -> Finished {
    use std::io::Read;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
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
            "{cmd:?}: serv kept running instead of exiting"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    let mut stderr = String::new();
    child
        .0
        .stderr
        .as_mut()
        .unwrap()
        .read_to_string(&mut stderr)
        .unwrap();
    Finished { status, stderr }
}

#[test]
fn binary_refuses_a_bad_line_and_names_the_file_and_line() {
    let (_d, file) = users_file("alice:fine-pw\nbad line secret-pw\n");
    let root = tempfile::tempdir().unwrap();
    let mut cmd = serv_bin();
    cmd.args(["-a", "127.0.0.1", "-p", "0", "--no-qr"])
        .args(["--auth-file", s(&file)])
        .arg(root.path());
    let out = run_with_deadline(cmd);
    assert!(!out.status.success(), "should not start");
    assert!(
        out.stderr.contains(&format!("{}:2", file.display())),
        "{}",
        out.stderr
    );
    assert!(!out.stderr.contains("secret-pw"), "{}", out.stderr);
    assert!(!out.stderr.contains("fine-pw"), "{}", out.stderr);
}

/// A folder to serve, and `users.txt` in `dir` with `text`, given `mode`.
#[cfg(unix)]
fn users_file_with_mode(text: &str, mode: u32) -> (tempfile::TempDir, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let (dir, file) = users_file(text);
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
    (dir, file)
}

fn validate_in(root: &Path, file: &Path, extra: &[&str]) -> anyhow::Result<()> {
    let mut args = vec!["--auth-file", s(file)];
    args.extend_from_slice(extra);
    args.push(s(root));
    try_parse_env(&args, &[]).unwrap().validate()
}

#[test]
fn an_auth_file_inside_the_served_folder_is_refused() {
    let (dir, file) = users_file("alice:a-pw\n");
    let msg = validate_in(dir.path(), &file, &[])
        .expect_err("served passwords")
        .to_string();
    assert!(msg.contains("users.txt"), "{msg}");
    assert!(msg.contains("inside the served folder"), "{msg}");
    assert!(!msg.contains("a-pw"), "{msg}");
}

#[test]
fn a_hashed_auth_file_inside_the_served_folder_is_refused_too() {
    let hex = "a".repeat(64);
    let (dir, file) = users_file(&format!("alice:sha256:{hex}\n"));
    assert!(validate_in(dir.path(), &file, &[]).is_err());
}

#[test]
fn an_auth_file_in_a_subfolder_of_the_root_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let sub = root.path().join("conf").join("deep");
    std::fs::create_dir_all(&sub).unwrap();
    let file = sub.join("users.txt");
    std::fs::write(&file, "alice:a-pw\n").unwrap();
    let msg = validate_in(root.path(), &file, &[])
        .expect_err("served passwords")
        .to_string();
    assert!(msg.contains("inside the served folder"), "{msg}");
    assert!(!msg.contains("a-pw"), "{msg}");
}

#[test]
fn an_auth_file_outside_the_served_folder_starts() {
    let (_d, file) = users_file("alice:a-pw\n");
    let root = tempfile::tempdir().unwrap();
    validate_in(root.path(), &file, &[]).unwrap();
}

#[cfg(unix)]
#[test]
fn a_symlinked_root_or_dotdot_path_does_not_hide_the_auth_file() {
    let (dir, file) = users_file("alice:a-pw\n");
    let link_parent = tempfile::tempdir().unwrap();
    let link = link_parent.path().join("link");
    std::os::unix::fs::symlink(dir.path(), &link).unwrap();
    // Root reached through a symlink, file through its real path.
    assert!(validate_in(&link, &file, &[]).is_err());
    // File reached through `..`.
    let sub = dir.path().join("sub");
    std::fs::create_dir(&sub).unwrap();
    let dotdot = sub.join("..").join("users.txt");
    assert!(validate_in(dir.path(), &dotdot, &[]).is_err());
}

#[cfg(unix)]
#[test]
fn a_symlinked_auth_file_is_refused_when_symlinks_are_followed() {
    let root = tempfile::tempdir().unwrap();
    let (_outside, real) = users_file("alice:a-pw\n");
    let link = root.path().join("users.txt");
    std::os::unix::fs::symlink(&real, &link).unwrap();

    // By default `/users.txt` is a 404 because the link leaves the folder.
    validate_in(root.path(), &link, &[]).unwrap();

    let msg = validate_in(root.path(), &link, &["--follow-external-symlinks"])
        .expect_err("the link would be served")
        .to_string();
    assert!(msg.contains("inside the served folder"), "{msg}");
    assert!(!msg.contains("a-pw"), "{msg}");

    // The real file outside the folder is still fine.
    validate_in(root.path(), &real, &["--follow-external-symlinks"]).unwrap();
}

/// A link in the served folder serves what it leads to once links are followed, even when the
/// path given to `--auth-file` only goes through it.
#[cfg(unix)]
#[test]
fn an_auth_file_reached_through_a_link_in_the_served_folder_is_refused() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    let (outside, real) = users_file("alice:a-pw\n");
    // A link outside, to a link in the root, to the file.
    let middle = root.path().join("users.txt");
    symlink(&real, &middle).unwrap();
    let chain = outside.path().join("chain.txt");
    symlink(&middle, &chain).unwrap();
    // A folder link in the root, on the way to the file.
    let folder = root.path().join("conf");
    symlink(outside.path(), &folder).unwrap();

    for file in [chain, folder.join("users.txt")] {
        validate_in(root.path(), &file, &[]).unwrap();

        let msg = validate_in(root.path(), &file, &["--follow-external-symlinks"])
            .expect_err("the link would be served")
            .to_string();
        assert!(msg.contains("inside the served folder"), "{file:?}: {msg}");
        assert!(!msg.contains("a-pw"), "{msg}");
    }

    // The real file outside the folder is still fine.
    validate_in(root.path(), &real, &["--follow-external-symlinks"]).unwrap();
}

/// `--auth-file <(...)` names a pipe: it is there, but no path leads to it, so no served folder
/// holds it, not even `/`. Linux only, where `/dev/fd/N` is a link to a name that doesn't exist.
/// macOS resolves `/dev/fd/N` to itself, a path inside `/`.
#[cfg(target_os = "linux")]
#[test]
fn an_auth_file_from_a_pipe_is_accepted_when_everything_is_served() {
    use std::io::Write;
    use std::os::fd::AsRawFd;

    let (reader, mut writer) = std::io::pipe().unwrap();
    writer.write_all(b"alice:a-pw\n").unwrap();
    drop(writer);
    let file = PathBuf::from(format!("/dev/fd/{}", reader.as_raw_fd()));

    validate_in(Path::new("/"), &file, &[]).unwrap();
}

#[cfg(unix)]
#[test]
fn loose_permissions_warn_and_do_not_refuse() {
    let root = tempfile::tempdir().unwrap();
    for mode in [0o644, 0o640] {
        let (_d, file) = users_file_with_mode("alice:a-pw\n", mode);
        let c = try_parse_env(&["--auth-file", s(&file), s(root.path())], &[]).unwrap();
        c.validate().unwrap();
        let w = c.auth_file_warning().expect("a warning");
        assert!(w.contains(s(&file)), "{w}");
        assert!(w.contains(&format!("{mode:04o}")), "{w}");
        assert!(w.contains("chmod 600"), "{w}");
        assert!(w.contains("group or others"), "{w}");
        assert!(!w.contains("can read or change"), "{w}");
        assert!(!w.contains("a-pw"), "{w}");
        assert!(!w.contains('\n'), "{w}");
    }
    let (_d, file) = users_file_with_mode("alice:a-pw\n", 0o600);
    let c = try_parse_env(&["--auth-file", s(&file), s(root.path())], &[]).unwrap();
    c.validate().unwrap();
    assert_eq!(c.auth_file_warning(), None);
}

#[cfg(unix)]
#[test]
fn the_warning_quotes_an_unusual_path_in_the_chmod_command() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("my 'users'.txt");
    std::fs::write(&file, "alice:a-pw\n").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    let root = tempfile::tempdir().unwrap();
    let c = try_parse_env(&["--auth-file", s(&file), s(root.path())], &[]).unwrap();
    let w = c.auth_file_warning().expect("a warning");
    let quoted = format!("'{}'", s(&file).replace('\'', "'\\''"));
    assert!(w.contains(&format!("chmod 600 {quoted}")), "{w}");
}

/// Starts serv on a port that is already taken, so it exits after the startup warning.
#[cfg(unix)]
fn busy_port_run(file: &Path) -> Finished {
    let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = held.local_addr().unwrap().port().to_string();
    let root = tempfile::tempdir().unwrap();
    let mut cmd = serv_bin();
    cmd.args(["-a", "127.0.0.1", "-p", &port, "--no-qr"])
        .args(["--auth-file", s(file)])
        .arg(root.path());
    let out = run_with_deadline(cmd);
    drop(held);
    out
}

#[cfg(unix)]
#[test]
fn binary_warns_once_about_a_loose_auth_file() {
    let (_d, file) = users_file_with_mode("alice:secret-pw\n", 0o644);
    let out = busy_port_run(&file);
    assert!(!out.status.success(), "the port is busy: {}", out.stderr);
    assert_eq!(out.stderr.matches("chmod 600").count(), 1, "{}", out.stderr);
    assert!(out.stderr.contains(s(&file)), "{}", out.stderr);
    assert!(out.stderr.contains("0644"), "{}", out.stderr);
    assert!(!out.stderr.contains("secret-pw"), "{}", out.stderr);
}

#[cfg(unix)]
#[test]
fn binary_does_not_warn_about_a_private_auth_file() {
    let (_d, file) = users_file_with_mode("alice:secret-pw\n", 0o600);
    let out = busy_port_run(&file);
    assert!(!out.status.success(), "the port is busy: {}", out.stderr);
    assert!(!out.stderr.contains("chmod"), "{}", out.stderr);
}

#[test]
fn a_carriage_return_in_an_entry_is_refused_without_echoing_it() {
    // A last line with no newline, and CR-only line endings.
    for text in ["alice:a-pw\nbob:b-pw\r", "alice:a-pw\rbob:b-pw\r"] {
        let (_d, file) = users_file(text);
        let root = tempfile::tempdir().unwrap();
        let msg = validate_in(root.path(), &file, &[])
            .expect_err("a stray CR")
            .to_string();
        assert!(msg.contains(s(&file)), "{msg}");
        assert!(msg.contains("carriage return"), "{msg}");
        assert!(!msg.contains("a-pw") && !msg.contains("b-pw"), "{msg}");
    }
    let (_d, file) = users_file("alice:a-pw\nbob:b-pw\r");
    let root = tempfile::tempdir().unwrap();
    let msg = validate_in(root.path(), &file, &[])
        .unwrap_err()
        .to_string();
    assert!(msg.contains(":2"), "{msg}");
}

#[test]
fn crlf_line_endings_still_work() {
    let (_d, file) = users_file("alice:a-pw\r\nbob:b-pw\r\n");
    let root = tempfile::tempdir().unwrap();
    validate_in(root.path(), &file, &[]).unwrap();
}

#[tokio::test]
async fn argon2id_user_signs_in() {
    use argon2::PasswordHasher;
    let hash = argon2::Argon2::default()
        .hash_password_with_salt(b"a-pw", b"known-test-salt!")
        .unwrap();
    let (_dir, file) = users_file(&format!("alice:{hash}\n"));
    let server = common::spawn(|c| c.auth_file = Some(AuthFile::load(&file).unwrap())).await;
    server.write("argon2.txt", b"ok");
    for (name, password, status) in [
        ("alice", "a-pw", 200),
        ("alice", "wrong", 401),
        ("unknown", "a-pw", 401),
    ] {
        let response = server
            .client
            .get(server.at("/argon2.txt"))
            .basic_auth(name, Some(password))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), status);
    }
}
