//! `packaging/docker/tags.sh`: which image tags a release gets.
#![cfg(unix)]

use std::process::{Command, Output};

fn run_script(args: &[&str]) -> Output {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/packaging/docker/tags.sh");
    Command::new("bash")
        .arg(script)
        .args(args)
        .output()
        .expect("run bash")
}

/// The tags printed for `version` when `latest` is the repository's latest release.
fn tags(version: &str, latest: &str) -> Vec<String> {
    let out = run_script(&[version, latest]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn rejected(version: &str) {
    let out = run_script(&[version, "v1.2.3"]);
    assert_eq!(out.status.code(), Some(1), "{version:?} should be rejected");
    assert!(out.stdout.is_empty());
    assert!(!out.stderr.is_empty(), "no message for {version:?}");
}

#[test]
fn latest_release_moves_every_tag() {
    assert_eq!(tags("1.2.3", "v1.2.3"), ["1.2.3", "1.2", "1", "latest"]);
}

#[test]
fn zero_major_gets_the_major_tag_too() {
    assert_eq!(tags("0.2.0", "v0.2.0"), ["0.2.0", "0.2", "0", "latest"]);
}

#[test]
fn pre_release_gets_only_its_own_tag() {
    assert_eq!(tags("1.2.3-rc.1", "v1.2.3"), ["1.2.3-rc.1"]);
    assert_eq!(tags("1.2.3-rc.1", "v1.2.3-rc.1"), ["1.2.3-rc.1"]);
}

#[test]
fn older_release_never_moves_latest() {
    assert_eq!(tags("1.2.2", "v1.3.0"), ["1.2.2"]);
}

#[test]
fn rejects_versions_that_are_not_docker_safe() {
    rejected("1.2");
    rejected("v1.2.3");
    rejected("1.2.3+build.5");
    rejected("1.2.3-");
    rejected("latest");
    rejected("");
}

#[test]
fn base_image_is_pinned_by_digest() {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/packaging/docker/Dockerfile"
    ))
    .expect("read Dockerfile");
    let base = text
        .lines()
        .find_map(|line| line.strip_prefix("FROM alpine:"))
        .expect("Alpine base image");
    let (tag, digest) = base
        .split_once("@sha256:")
        .expect("Alpine base image must be pinned by digest");
    assert!(!tag.is_empty());
    assert!(digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()));
}
