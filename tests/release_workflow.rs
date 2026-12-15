//! Guards against dist's invalid `uses: $/.github/...` output in release.yml, and checks that
//! every publish job in `dist-workspace.toml` is wired into release.yml by hand (it is patched
//! with `allow-dirty = ["ci"]`, so a listed job can otherwise be silently missing).

#[test]
fn release_workflow_local_jobs_use_valid_paths() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/.github/workflows/release.yml");
    let text = std::fs::read_to_string(path).expect("read release.yml");
    for (i, line) in text.lines().enumerate() {
        if let Some(rest) = line.trim().strip_prefix("uses:") {
            let rest = rest.trim();
            assert!(
                !rest.starts_with('$'),
                "release.yml:{}: invalid `uses: {rest}` (re-patch after `dist generate`)",
                i + 1
            );
        }
    }
}

/// `(scope, level)` pairs such as `("contents", "read")` found in `permissions:` blocks.
fn requested_permissions(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut base_indent: Option<usize> = None;
    for line in text.lines() {
        let indent = line.len() - line.trim_start().len();
        let t = line.trim();
        if let Some(base) = base_indent {
            if t.is_empty() || t.starts_with('#') {
                continue;
            }
            if indent > base {
                if let Some((k, v)) = t.split_once(':') {
                    out.push((
                        k.trim_matches('"').to_string(),
                        v.trim().trim_matches('"').to_string(),
                    ));
                }
                continue;
            }
            base_indent = None;
        }
        if t == "permissions:" {
            base_indent = Some(indent);
        }
    }
    out
}

/// A called workflow may not request more than its caller job grants, or GitHub
/// rejects the whole run at startup.
#[test]
fn called_workflows_do_not_exceed_caller_permissions() {
    let root = env!("CARGO_MANIFEST_DIR");
    let release = std::fs::read_to_string(format!("{root}/.github/workflows/release.yml"))
        .expect("read release.yml");
    // Split into top-level job chunks (two-space indented keys).
    let top_level = release.split("\njobs:").next().unwrap_or("");
    let mut chunks: Vec<(String, String)> = Vec::new();
    for line in release.lines() {
        if line.starts_with("  ") && !line.starts_with("   ") && line.trim_end().ends_with(':') {
            chunks.push((line.trim().trim_end_matches(':').to_string(), String::new()));
        } else if let Some((_, body)) = chunks.last_mut() {
            body.push_str(line);
            body.push('\n');
        }
    }
    let mut checked = 0;
    for (job, body) in chunks {
        let Some(callee) = body.lines().find_map(|l| {
            l.trim()
                .strip_prefix("uses: ./.github/workflows/")
                .map(|s| s.trim().to_string())
        }) else {
            continue;
        };
        // A job without its own `permissions:` inherits the workflow's top-level ones.
        let granted = if body.contains("\n    permissions:") {
            requested_permissions(&body)
        } else {
            requested_permissions(top_level)
        };
        let callee_text = std::fs::read_to_string(format!("{root}/.github/workflows/{callee}"))
            .expect("read called workflow");
        for (scope, level) in requested_permissions(&callee_text) {
            if level == "none" || level.starts_with('{') {
                continue;
            }
            let ok = granted
                .iter()
                .any(|(s, l)| *s == scope && (l == "write" || l == &level));
            assert!(
                ok,
                "{callee} requests `{scope}: {level}` but release.yml job `{job}` does not grant it"
            );
        }
        checked += 1;
    }
    assert!(checked > 0, "no local reusable workflow calls found");
}

/// Every `publish-jobs` entry in `dist-workspace.toml` has a workflow file, a `custom-<name>` job
/// in release.yml that calls it, and a place in `announce` (its `needs` and its `if`).
#[test]
fn every_publish_job_is_wired_into_release_workflow() {
    let root = env!("CARGO_MANIFEST_DIR");
    let dist = std::fs::read_to_string(format!("{root}/dist-workspace.toml"))
        .expect("read dist-workspace.toml");
    // Normalise CRLF (Windows checkouts with autocrlf) so the `\n`-anchored searches below match.
    let release = std::fs::read_to_string(format!("{root}/.github/workflows/release.yml"))
        .expect("read release.yml")
        .replace("\r\n", "\n");

    let list = dist
        .lines()
        .find_map(|l| l.trim().strip_prefix("publish-jobs"))
        .expect("publish-jobs in dist-workspace.toml");
    let list = list
        .split_once('[')
        .and_then(|(_, rest)| rest.split_once(']'))
        .expect("publish-jobs is a one-line array")
        .0;
    let names: Vec<&str> = list
        .split(',')
        .map(|s| s.trim().trim_matches('"'))
        .filter(|s| !s.is_empty())
        .map(|s| s.strip_prefix("./").expect("publish job starts with ./"))
        .collect();
    assert!(!names.is_empty(), "no publish jobs found");

    // The `announce` job: from its key to the end of the file.
    let announce = release
        .split("\n  announce:\n")
        .nth(1)
        .expect("announce job in release.yml");
    let (needs, rest) = announce
        .split_once("\n    if:")
        .expect("announce has an `if`");
    let condition = rest.lines().next().unwrap_or("");

    for name in names {
        let file = format!("{root}/.github/workflows/{name}.yml");
        assert!(
            std::path::Path::new(&file).is_file(),
            "publish job `{name}` has no .github/workflows/{name}.yml"
        );
        let job = format!("custom-{name}");
        assert!(
            release.contains(&format!("\n  {job}:\n")),
            "release.yml has no `{job}` job"
        );
        assert!(
            release.contains(&format!("uses: ./.github/workflows/{name}.yml")),
            "release.yml `{job}` does not call {name}.yml"
        );
        assert!(
            needs.contains(&format!("- {job}\n")),
            "release.yml `announce` does not list `{job}` in `needs`"
        );
        assert!(
            condition.contains(&format!("needs.{job}.result")),
            "release.yml `announce` `if` does not check `{job}`"
        );
    }
}

#[test]
fn dependency_checks_gate_ci() {
    let root = env!("CARGO_MANIFEST_DIR");
    let ci = std::fs::read_to_string(format!("{root}/.github/workflows/ci.yml"))
        .expect("read ci.yml")
        .replace("\r\n", "\n");
    let (_, deny) = ci.split_once("\n  deny:\n").expect("deny job in CI");
    let action = deny
        .lines()
        .take_while(|line| !line.starts_with("  ") || line.starts_with("   "))
        .find_map(|line| {
            line.trim()
                .strip_prefix("- uses: EmbarkStudios/cargo-deny-action@")
        })
        .expect("cargo-deny action in deny job");
    let (sha, version) = action.split_once(" # v").expect("action version comment");
    assert!(sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()));
    assert!(!version.is_empty());

    let (_, ci_ok) = ci.split_once("\n  ci-ok:\n").expect("ci-ok job");
    let needs = ci_ok
        .lines()
        .find_map(|line| line.trim().strip_prefix("needs: ["))
        .expect("ci-ok needs");
    assert!(
        needs
            .trim_end_matches(']')
            .split(',')
            .any(|job| job.trim() == "deny")
    );
    assert!(std::path::Path::new(&format!("{root}/deny.toml")).is_file());
}

#[test]
fn dependabot_covers_each_package_ecosystem() {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/.github/dependabot.yml"
    ))
    .expect("read dependabot.yml");
    for (ecosystem, directory) in [
        ("cargo", "/"),
        ("npm", "/web"),
        ("github-actions", "/"),
        ("docker", "/packaging/docker"),
    ] {
        let entry = text
            .split("  - package-ecosystem: ")
            .find(|entry| entry.lines().next() == Some(&format!("\"{ecosystem}\"")))
            .unwrap_or_else(|| panic!("missing Dependabot entry for {ecosystem}"));
        assert!(entry.contains(&format!("directory: \"{directory}\"")));
        assert!(entry.contains("interval: \"weekly\""));
        assert!(entry.contains("groups:"));
    }
}
