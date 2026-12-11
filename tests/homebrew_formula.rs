//! `packaging/homebrew/add-completions.sh` against the formula dist generated for v0.1.0
//! (`tests/fixtures/serv-cli.rb`, the release asset verbatim).
#![cfg(unix)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const ANCHOR: &str = "    install_binary_aliases!";
const COMPLETIONS: &str = r#"    generate_completions_from_executable(bin/"serv", "--completions", shells: [:bash, :zsh, :fish])"#;
const MANPAGE: &str = r#"    (man1/"serv.1").write Utils.safe_popen_read(bin/"serv", "--manpage")"#;

fn fixture() -> String {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/serv-cli.rb");
    fs::read_to_string(path).expect("read tests/fixtures/serv-cli.rb")
}

fn run_script(formula: &Path) -> Output {
    let script = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/packaging/homebrew/add-completions.sh"
    );
    Command::new("bash")
        .arg(script)
        .arg(formula)
        .output()
        .expect("run bash")
}

/// A formula with the given text in a fresh temp dir.
fn formula_with(text: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("serv-cli.rb");
    fs::write(&path, text).expect("write formula");
    (dir, path)
}

fn line_index(lines: &[&str], wanted: &str) -> usize {
    lines
        .iter()
        .position(|l| *l == wanted)
        .unwrap_or_else(|| panic!("no line {wanted:?}"))
}

#[test]
fn adds_both_lines_inside_install() {
    let original = fixture();
    let (_dir, path) = formula_with(&original);
    let out = run_script(&path);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let patched = fs::read_to_string(&path).unwrap();
    let lines: Vec<&str> = patched.lines().collect();
    let def_install = line_index(&lines, "  def install");
    let anchor = line_index(&lines, ANCHOR);
    let doc_files = lines
        .iter()
        .position(|l| l.trim_start().starts_with("doc_files ="))
        .expect("doc_files line");
    assert!(def_install < anchor);
    assert_eq!(lines[anchor + 1], COMPLETIONS);
    assert_eq!(lines[anchor + 2], MANPAGE);
    assert!(anchor + 2 < doc_files);

    // Removing the two added lines gives back the original, byte for byte.
    let restored: String = patched
        .split_inclusive('\n')
        .filter(|l| l.trim_end_matches('\n') != COMPLETIONS && l.trim_end_matches('\n') != MANPAGE)
        .collect();
    assert_eq!(restored, original);
}

#[test]
fn second_run_changes_nothing() {
    let (_dir, path) = formula_with(&fixture());
    assert!(run_script(&path).status.success());
    let once = fs::read_to_string(&path).unwrap();
    let out = run_script(&path);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), once);
}

#[test]
fn missing_anchor_fails_and_leaves_the_file() {
    let text = fixture().replace(&format!("{ANCHOR}\n"), "");
    let (_dir, path) = formula_with(&text);
    let out = run_script(&path);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("found 0"));
    assert_eq!(fs::read_to_string(&path).unwrap(), text);
}

#[test]
fn duplicate_anchor_fails_and_leaves_the_file() {
    let text = fixture().replace(&format!("{ANCHOR}\n"), &format!("{ANCHOR}\n{ANCHOR}\n"));
    let (_dir, path) = formula_with(&text);
    let out = run_script(&path);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("found 2"));
    assert_eq!(fs::read_to_string(&path).unwrap(), text);
}
