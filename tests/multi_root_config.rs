//! `Config::validate` with several or named PATHs: the checks on the roots, and the files that
//! must stay outside every one of them.

use std::fs;
use std::path::{Path, PathBuf};

use serv::access::AuthFile;
use serv::cli::Cli;
use serv::config::{Config, RootNames};

/// A temp folder holding the folders `dirs`.
fn tree(dirs: &[&str]) -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    for dir in dirs {
        fs::create_dir_all(base.join(dir)).unwrap();
    }
    (tmp, base)
}

/// A config serving `paths`, none of them named.
fn serving(paths: &[&Path]) -> Config {
    let roots: Vec<(Option<&str>, &Path)> = paths.iter().map(|p| (None, *p)).collect();
    Config::for_roots(&roots)
}

/// Roots `A` and `B`, beside a folder `outside` that isn't served.
fn two() -> (tempfile::TempDir, PathBuf, Config) {
    let (tmp, base) = tree(&["A", "B", "outside"]);
    let config = serving(&[&base.join("A"), &base.join("B")]);
    (tmp, base, config)
}

fn refusal(config: &Config) -> String {
    format!("{:#}", config.validate().expect_err("validate passed"))
}

/// `msg` is the refusal of a file served from the root `root`.
fn assert_inside(msg: &str, root: &Path) {
    let expected = format!("inside the served folder {}", root.display());
    assert!(msg.contains(&expected), "{msg}");
}

#[test]
fn two_folders_validate() {
    let (_tmp, _base, config) = two();
    config.validate().unwrap();
    let roots = config.roots().unwrap();
    assert!(roots.has_top());
    let names: Vec<_> = roots.mounts().iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, ["A", "B"]);
}

#[test]
fn one_named_folder_validates() {
    let (_tmp, base) = tree(&["A"]);
    let config = Config::for_roots(&[(Some("photos"), &base.join("A"))]);
    config.validate().unwrap();
    let roots = config.roots().unwrap();
    assert!(roots.has_top());
    assert_eq!(roots.mounts()[0].name, "photos");
}

#[test]
fn a_path_is_split_at_equals_only_when_it_came_from_the_command_line() {
    let (_tmp, base) = tree(&["A"]);
    let arg = format!("photos={}", base.join("A").display());
    let mut config = Config::for_root(&arg);
    assert!(refusal(&config).contains("does not exist"));
    config.root_names = RootNames::InPath;
    config.validate().unwrap();
    assert_eq!(config.roots().unwrap().mounts()[0].name, "photos");

    let mut cli = Cli::try_parse_from(["serv", &arg]).unwrap();
    assert_eq!(Config::from_args(cli.clone()).root_names, RootNames::InPath);
    cli.file_keys.push("path");
    assert_eq!(
        Config::from_args(cli).root_names,
        RootNames::Given(Vec::new())
    );
}

#[test]
fn a_missing_root_names_the_path() {
    let (_tmp, base) = tree(&["A"]);
    let gone = base.join("gone");
    let msg = refusal(&serving(&[&base.join("A"), &gone]));
    assert_eq!(msg, format!("{} does not exist", gone.display()));
}

#[test]
fn spa_is_refused_with_several_roots() {
    let (_tmp, base, mut config) = two();
    config.spa = Some("index.html".into());
    let msg = refusal(&config);
    assert!(msg.starts_with("--spa can't be used"), "{msg}");

    let mut named = Config::for_roots(&[(Some("one"), &base.join("A"))]);
    named.spa = Some("index.html".into());
    assert!(refusal(&named).starts_with("--spa can't be used"));

    named.config_file = Some(base.join("outside").join("serv.toml"));
    named.file_keys = vec!["spa"];
    let msg = refusal(&named);
    assert!(msg.starts_with("`spa` in serv.toml"), "{msg}");

    let mut single = Config::for_root(base.join("A"));
    single.spa = Some("index.html".into());
    single.validate().unwrap();
}

/// A root called `name` beside `A` is refused once `turn_on` has run, not before, and serving it
/// under another name is allowed.
fn assert_route_name_is_refused(name: &str, turn_on: fn(&mut Config)) {
    let (_tmp, base) = tree(&["A", name]);
    let (a, taken) = (base.join("A"), base.join(name));
    let mut config = serving(&[&a, &taken]);
    config.validate().unwrap();
    turn_on(&mut config);
    let msg = refusal(&config);
    assert!(msg.contains(&format!("{name:?} can't name")), "{msg}");
    assert!(msg.contains("NAME=PATH"), "{msg}");

    let mut renamed = Config::for_roots(&[(None, &a), (Some("other"), &taken)]);
    turn_on(&mut renamed);
    renamed.validate().unwrap();
}

#[test]
fn webdav_refuses_a_root_named_dav() {
    assert_route_name_is_refused("dav", |c| c.webdav = true);
}

#[test]
fn robots_refuses_a_root_named_robots_txt() {
    assert_route_name_is_refused("robots.txt", |c| c.robots = Some("User-agent: *".into()));
}

#[test]
fn no_dotfiles_refuses_a_dot_named_root_and_suggests_a_name() {
    assert_route_name_is_refused(".config", |c| c.dotfiles = false);
}

#[test]
fn a_config_file_with_passwords_inside_the_second_root_is_refused() {
    let (_tmp, base, mut config) = two();
    let file = base.join("B").join("serv.toml");
    fs::write(&file, "").unwrap();
    config.config_file = Some(file);
    config.validate().unwrap();
    config.config_file_has_passwords = true;
    assert_inside(&refusal(&config), &base.join("B"));
}

#[test]
fn an_auth_file_inside_any_root_is_refused() {
    let (_tmp, base, mut config) = two();
    for folder in ["A", "B"] {
        let file = base.join(folder).join("users.txt");
        fs::write(&file, "alice:a-pw\n").unwrap();
        config.auth_file = Some(AuthFile::parse(&file, "alice:a-pw\n"));
        let msg = refusal(&config);
        assert_inside(&msg, &base.join(folder));
        assert!(!msg.contains("a-pw"), "{msg}");
    }
    let outside = base.join("outside").join("users.txt");
    fs::write(&outside, "alice:a-pw\n").unwrap();
    config.auth_file = Some(AuthFile::parse(&outside, "alice:a-pw\n"));
    config.validate().unwrap();
}

#[test]
fn a_tls_key_inside_any_root_is_refused() {
    let (_tmp, base, mut config) = two();
    let outside = base.join("outside");
    config.tls = true;
    config.cert = outside.join("cert.pem");
    fs::write(&config.cert, "test certificate").unwrap();
    for folder in ["A", "B"] {
        config.key = base.join(folder).join("key.pem");
        fs::write(&config.key, "test key").unwrap();
        assert_inside(&refusal(&config), &base.join(folder));
    }
    config.key = outside.join("key.pem");
    fs::write(&config.key, "test key").unwrap();
    config.validate().unwrap();
}

#[test]
fn a_log_file_inside_any_root_is_refused() {
    let (_tmp, base, mut config) = two();
    for folder in ["A", "B"] {
        config.log_file = Some(base.join(folder).join("serv.log"));
        let msg = refusal(&config);
        assert!(msg.starts_with("--log-file"), "{msg}");
        assert_inside(&msg, &base.join(folder));
    }
    config.log_file = Some(base.join("outside").join("serv.log"));
    config.validate().unwrap();
}

#[cfg(unix)]
#[test]
fn a_link_in_one_root_to_the_auth_file_is_refused() {
    let (_tmp, base, mut config) = two();
    let real = base.join("outside").join("users.txt");
    fs::write(&real, "alice:a-pw\n").unwrap();
    let link = base.join("B").join("users.txt");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    config.auth_file = Some(AuthFile::parse(&link, "alice:a-pw\n"));
    // Not followed, so not served.
    config.validate().unwrap();

    config.follow_external_symlinks = true;
    assert_inside(&refusal(&config), &base.join("B"));
    config.auth_file = Some(AuthFile::parse(&real, "alice:a-pw\n"));
    config.validate().unwrap();
}

#[test]
fn single_root_messages_are_unchanged() {
    let (_tmp, base) = tree(&["A"]);
    let gone = base.join("gone");
    assert_eq!(
        refusal(&Config::for_root(&gone)),
        format!("{} does not exist", gone.display())
    );

    let file = base.join("report.pdf");
    fs::write(&file, "x").unwrap();
    let mut config = Config::for_root(&file);
    config.validate().unwrap();
    config.write = true;
    assert_eq!(
        refusal(&config),
        format!(
            "--write can't be used when PATH is a file ({}): there is no folder to write to. \
             Serve the folder, or drop the flag",
            file.display()
        )
    );

    #[cfg(unix)]
    {
        let fifo = base.join("fifo");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status();
        assert!(made.unwrap().success());
        assert_eq!(
            refusal(&Config::for_root(&fifo)),
            format!("{} is not a folder or a regular file", fifo.display())
        );
    }
}
