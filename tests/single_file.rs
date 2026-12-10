//! Serving one file: `PATH` may be a regular file, and the flags that need a folder refuse it.

use std::path::PathBuf;

use serv::config::Config;
use tempfile::TempDir;

/// A flag's name and what sets it on a `Config`.
type Case = (&'static str, fn(&mut Config));

/// A temp folder holding `report.pdf`, plus the path to that file.
fn file_root() -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("report.pdf");
    std::fs::write(&file, b"%PDF-1.4 fake").unwrap();
    (dir, file)
}

fn err_of(c: &Config) -> String {
    format!("{:#}", c.validate().expect_err("should be refused"))
}

#[test]
fn a_file_validates() {
    let (_d, file) = file_root();
    Config::for_root(&file).validate().unwrap();
}

#[test]
fn flags_about_folders_are_accepted_on_a_file() {
    let (_d, file) = file_root();
    let cases: [Case; 8] = [
        ("-i", |c| c.index = true),
        ("-d false", |c| c.show_dir = false),
        ("--no-dotfiles", |c| c.dotfiles = false),
        ("-g", |c| c.gzip = true),
        ("-b", |c| c.brotli = true),
        ("-e", |c| c.ext = "html".into()),
        ("--live-reload", |c| c.live_reload = true),
        ("-P", |c| c.proxy = Some("http://127.0.0.1:1".into())),
    ];
    for (flag, set) in cases {
        let mut c = Config::for_root(&file);
        set(&mut c);
        c.validate()
            .unwrap_or_else(|e| panic!("{flag} should validate on a file: {e:#}"));
    }
}

#[test]
fn flags_that_need_a_folder_are_refused_on_a_file() {
    let (_d, file) = file_root();
    let cases: [Case; 7] = [
        ("--write", |c| c.write = true),
        ("--allow-upload", |c| c.allow_upload = true),
        ("--allow-mkdir", |c| c.allow_mkdir = true),
        ("--allow-rename", |c| c.allow_rename = true),
        ("--allow-delete", |c| c.allow_delete = true),
        ("--webdav", |c| c.webdav = true),
        ("--spa", |c| c.spa = Some("index.html".into())),
    ];
    for (flag, set) in cases {
        let mut c = Config::for_root(&file);
        set(&mut c);
        let msg = err_of(&c);
        assert!(msg.contains(flag), "{flag}: {msg}");
        assert!(msg.contains(&file.display().to_string()), "{flag}: {msg}");
        assert!(msg.contains("file"), "{flag}: {msg}");
    }
}

#[test]
fn write_flags_are_all_named_together() {
    let (_d, file) = file_root();
    let mut c = Config::for_root(&file);
    c.allow_upload = true;
    c.allow_delete = true;
    let msg = err_of(&c);
    assert!(msg.contains("--allow-upload --allow-delete"), "{msg}");
}

#[test]
fn write_is_refused_before_webdav_and_webdav_before_spa() {
    let (_d, file) = file_root();
    let mut c = Config::for_root(&file);
    c.write = true;
    c.webdav = true;
    c.spa = Some("index.html".into());
    assert!(err_of(&c).contains("--write"));
    c.write = false;
    assert!(err_of(&c).contains("--webdav"));
    c.webdav = false;
    assert!(err_of(&c).contains("--spa"));
}

#[test]
fn a_flag_from_the_config_file_is_named_by_its_key() {
    let (_d, file) = file_root();
    let mut c = Config::for_root(&file);
    c.spa = Some("index.html".into());
    c.file_keys = vec!["spa"];
    c.config_file = Some(PathBuf::from("/etc/serv.toml"));
    let msg = err_of(&c);
    assert!(msg.contains("`spa` in serv.toml"), "{msg}");
}

#[test]
fn a_folder_still_accepts_every_flag() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = Config::for_root(dir.path());
    c.write = true;
    c.webdav = true;
    c.spa = Some("index.html".into());
    c.validate().unwrap();
}

#[test]
fn a_missing_path_does_not_exist() {
    let dir = tempfile::tempdir().unwrap();
    let c = Config::for_root(dir.path().join("nope.pdf"));
    assert!(err_of(&c).contains("does not exist"));
}

#[cfg(unix)]
#[test]
fn a_fifo_or_socket_is_neither_folder_nor_file() {
    let dir = tempfile::tempdir().unwrap();

    let fifo = dir.path().join("pipe");
    let made = std::process::Command::new("mkfifo").arg(&fifo).status();
    if matches!(made, Ok(s) if s.success()) {
        let msg = err_of(&Config::for_root(&fifo));
        assert!(msg.contains("not a folder or a regular file"), "{msg}");
    }

    let sock = dir.path().join("sock");
    let _listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
    let msg = err_of(&Config::for_root(&sock));
    assert!(msg.contains("not a folder or a regular file"), "{msg}");
}
