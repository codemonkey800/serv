//! `Config::validate` with several or named PATHs: the checks on the roots, and the files that
//! must stay outside every one of them.

use std::fs;
use std::path::{Path, PathBuf};

use serv::access::{Access, AuthFile, Caller, FileRule, Op, Ops};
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

    // A folder link in the other root, on the way to the file.
    let folder = base.join("A").join("conf");
    std::os::unix::fs::symlink(base.join("outside"), &folder).unwrap();
    config.auth_file = Some(AuthFile::parse(&folder.join("users.txt"), "alice:a-pw\n"));
    assert_inside(&refusal(&config), &base.join("A"));
    config.follow_external_symlinks = false;
    config.validate().unwrap();
}

#[cfg(unix)]
#[test]
fn a_link_in_one_root_to_the_log_file_is_refused() {
    let (_tmp, base, mut config) = two();
    let real = base.join("outside").join("access.log");
    fs::write(&real, "").unwrap();
    let link = base.join("B").join("access.log");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    config.log_file = Some(link);
    // Not followed, so not served.
    config.validate().unwrap();

    config.follow_external_symlinks = true;
    assert_inside(&refusal(&config), &base.join("B"));
    config.log_file = Some(real);
    config.validate().unwrap();

    // A folder link in the other root, on the way to the file.
    let folder = base.join("A").join("logs");
    std::os::unix::fs::symlink(base.join("outside"), &folder).unwrap();
    config.log_file = Some(folder.join("access.log"));
    assert_inside(&refusal(&config), &base.join("A"));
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

/// Roots `A` and `B`, each with the folders `inbox` and `private`, and the user alice.
fn shares() -> (tempfile::TempDir, PathBuf, Config) {
    let (tmp, base) = tree(&["A/inbox", "A/private", "B/inbox", "B/private"]);
    let mut config = serving(&[&base.join("A"), &base.join("B")]);
    config.auth = vec!["alice:a-pw".into()];
    (tmp, base, config)
}

fn rule(path: &str, who: &str, grant: &str) -> FileRule {
    FileRule::new(path, &[(who, grant)])
}

/// The folders that have a rule, sorted, as the banner writes them.
fn rule_folders(access: &Access) -> Vec<String> {
    let mut folders: Vec<_> = access.rules().map(ToString::to_string).collect();
    folders.sort();
    folders
}

/// The rule's folder that covers the vrel `path`.
fn covering(access: &Access, path: &str) -> String {
    access.rule_for(Path::new(path)).to_string()
}

fn alice() -> Caller {
    Caller::User("alice".into())
}

#[test]
fn a_rule_path_starts_with_a_root_name() {
    let (_tmp, _base, mut config) = shares();
    config.file_access = vec![
        rule("A/inbox", "users", "all"),
        rule("/B/", "alice", "read"),
    ];
    config.validate().unwrap();
    let access = config.access().unwrap();
    assert_eq!(rule_folders(&access), ["/", "/A/inbox", "/B"]);
    assert_eq!(covering(&access, "A/inbox/x"), "/A/inbox");
    assert_eq!(covering(&access, "B/inbox/x"), "/B");
    assert_eq!(covering(&access, "A/private"), "/");

    // A name the operator gave is the one to write.
    let (_tmp, base) = tree(&["A/inbox"]);
    let mut named = Config::for_roots(&[(Some("photos"), &base.join("A"))]);
    named.file_access = vec![rule("/photos/inbox", "anyone", "read")];
    assert_eq!(
        rule_folders(&named.access().unwrap()),
        ["/", "/photos/inbox"]
    );
    named.file_access = vec![rule("A/inbox", "anyone", "read")];
    assert!(refusal(&named).contains("(\"photos\")"));
}

#[test]
fn a_rule_for_a_root_itself_is_allowed() {
    let (_tmp, _base, mut config) = shares();
    config.file_access = vec![rule("/A", "users", "write")];
    config.validate().unwrap();
    let access = config.access().unwrap();
    assert_eq!(rule_folders(&access), ["/", "/A"]);
    assert!(access.can(&alice(), Path::new("A/inbox"), Op::Upload));
    assert!(!access.can(&alice(), Path::new("B/inbox"), Op::Upload));
}

#[test]
fn a_rule_for_slash_covers_every_root() {
    let (_tmp, _base, mut config) = shares();
    config.file_access = vec![rule("/", "users", "all")];
    config.validate().unwrap();
    let access = config.access().unwrap();
    assert_eq!(rule_folders(&access), ["/"]);
    for path in ["", "A", "B/private/x"] {
        assert_eq!(access.ops(&alice(), Path::new(path)), Ops::ALL, "{path:?}");
    }
}

/// `config` is refused for a folder that starts with no root's name, in a message that begins
/// with `source`, shows the value and lists the names.
fn assert_unknown_root(config: &Config, source: &str, written: &str) {
    let msg = refusal(config);
    let expected = format!(
        "{source}: the folder {written:?} is in no served folder: with several or named PATHs, \
         a folder starts with the exact name of one of them (\"A\", \"B\")"
    );
    assert!(msg.ends_with(&expected), "{msg}");
}

/// [`shares`] with one `[[access]]` rule for `path` is refused as naming no root.
fn assert_rule_path_is_refused(path: &str) {
    let (_tmp, _base, mut config) = shares();
    config.file_access = vec![rule(path, "users", "read")];
    assert_unknown_root(&config, "[[access]] entry 1 in ", path);
}

#[test]
fn a_rule_naming_an_unknown_root_stops_startup() {
    assert_rule_path_is_refused("/C/inbox");

    let (_tmp, _base, mut config) = shares();
    config.allow_dirs = vec![(Op::Upload, "C".into())];
    assert_unknown_root(&config, "--allow-upload (or SERV_ALLOW_UPLOAD)", "C");

    config.allow_dirs.clear();
    config.anonymous_dir = Some("C/inbox".into());
    assert_unknown_root(&config, "--anonymous (or SERV_ANONYMOUS)", "C/inbox");
}

#[test]
fn a_rule_path_in_the_wrong_case_stops_startup() {
    assert_rule_path_is_refused("/a/inbox");
}

#[test]
fn a_bare_folder_name_without_its_root_stops_startup() {
    assert_rule_path_is_refused("inbox");
}

#[test]
fn a_missing_folder_in_a_root_names_the_virtual_path() {
    let (_tmp, base, mut config) = shares();
    config.allow_dirs = vec![(Op::Upload, "B/nope".into())];
    let msg = refusal(&config);
    assert!(msg.contains("the folder /B/nope does not exist"), "{msg}");
    let looked = base.join("B").join("nope");
    assert!(msg.contains(&looked.display().to_string()), "{msg}");
}

#[cfg(unix)]
#[test]
fn a_rule_folder_behind_a_symlink_is_refused_in_any_root() {
    let (_tmp, base, mut config) = shares();
    for root in ["A", "B"] {
        let link = base.join(root).join("link");
        std::os::unix::fs::symlink(base.join(root).join("inbox"), link).unwrap();
        config.file_access = vec![rule(&format!("{root}/link"), "users", "read")];
        let msg = refusal(&config);
        assert!(
            msg.contains(&format!("the folder /{root}/link goes through a symlink")),
            "{msg}"
        );
    }
}

#[test]
fn the_same_folder_twice_in_rules_is_refused() {
    let (_tmp, _base, mut config) = shares();
    config.file_access = vec![
        rule("A/inbox", "users", "read"),
        rule("/A/./inbox/", "alice", "all"),
    ];
    let msg = refusal(&config);
    assert!(msg.contains("is the same folder as"), "{msg}");
}

#[test]
fn anonymous_dir_and_allow_dirs_resolve_per_root() {
    let (_tmp, _base, mut config) = shares();
    config.allow_dirs = vec![(Op::Upload, "A/inbox".into()), (Op::Delete, "./B".into())];
    config.anonymous_dir = Some("/B/inbox".into());
    config.validate().unwrap();
    let access = config.access().unwrap();
    assert_eq!(rule_folders(&access), ["/", "/A/inbox", "/B", "/B/inbox"]);

    let read = Ops::of(Op::Read);
    let ops = |caller: &Caller, path: &str| access.ops(caller, Path::new(path));
    assert_eq!(ops(&alice(), "A/inbox"), read.with(Op::Upload));
    assert_eq!(ops(&alice(), "B/private"), read.with(Op::Delete));
    assert_eq!(ops(&alice(), "B/inbox"), read.with(Op::Delete));
    assert_eq!(ops(&alice(), "A/private"), read);
    assert_eq!(ops(&Caller::Anonymous, "B/inbox"), read);
    assert_eq!(ops(&Caller::Anonymous, "A/inbox"), Ops::NONE);
    assert_eq!(ops(&Caller::Anonymous, "B"), Ops::NONE);
}

#[test]
fn a_flag_with_a_folder_still_cannot_mix_with_access_rules() {
    let (_tmp, _base, mut config) = shares();
    config.file_access = vec![rule("A", "users", "read")];
    config.allow_dirs = vec![(Op::Upload, "A/inbox".into())];
    let msg = refusal(&config);
    assert!(
        msg.starts_with("--allow-upload=A/inbox can't be used"),
        "{msg}"
    );
}

#[test]
fn a_boolean_word_that_is_a_root_name_is_refused() {
    let (_tmp, base) = tree(&["A", "yes/on"]);
    let mut config = serving(&[&base.join("A"), &base.join("yes")]);
    config.allow_words = vec![(Op::Upload, "yes".into())];
    let msg = refusal(&config);
    assert!(msg.contains("a served folder is named \"yes\""), "{msg}");
    assert!(msg.contains("--allow-upload=./yes"), "{msg}");

    config.allow_words.clear();
    config.anonymous_word = Some("yes".into());
    assert!(refusal(&config).contains("--anonymous=./yes"));

    // Only a root's name counts: `on` is a folder inside one, and `Yes` is another word.
    config.anonymous_word = Some("on".into());
    config.allow_words = vec![(Op::Upload, "Yes".into())];
    config.auth = vec!["alice:a-pw".into()];
    config.access().unwrap();
}

#[test]
fn the_same_folder_name_in_two_roots_gets_two_rules() {
    let (_tmp, _base, mut config) = shares();
    config.file_access = vec![
        rule("A/private", "alice", "all"),
        rule("B/private", "alice", "read"),
    ];
    config.validate().unwrap();
    let access = config.access().unwrap();
    assert_eq!(rule_folders(&access), ["/", "/A/private", "/B/private"]);
    assert_eq!(access.ops(&alice(), Path::new("A/private/x")), Ops::ALL);
    assert_eq!(
        access.ops(&alice(), Path::new("B/private/x")),
        Ops::of(Op::Read)
    );
}
