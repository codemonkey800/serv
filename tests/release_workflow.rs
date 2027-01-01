//! Guards against dist's invalid `uses: $/.github/...` output in release.yml, and checks that
//! every publish job in `dist-workspace.toml` is wired into release.yml by hand (it is patched
//! with `allow-dirty = ["ci"]`, so a listed job can otherwise be silently missing). It also
//! fails on any action that is not pinned to a full commit SHA with a `# vX.Y.Z` comment, and on
//! an action in release.yml that `[dist.github-action-commits]` doesn't cover.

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
    assert!(
        needs
            .trim_end_matches(']')
            .split(',')
            .any(|job| job.trim() == "audit")
    );
    let (_, audit) = ci.split_once("\n  audit:\n").expect("audit job in CI");
    let (audit, _) = audit.split_once("\n  web:\n").expect("web job in CI");
    assert!(audit.contains("fail-fast: false"));
    assert!(audit.contains("run: pnpm audit"));
    assert!(!audit.contains("ignore-registry-errors"));
    assert!(!audit.contains("continue-on-error"));
    assert!(ci.contains("\n  schedule:\n"));
    assert!(ci.contains("flag deny \"$scheduled\""));
    for (project, flag) in [("web", "WEB_LOCK"), ("site", "SITE_LOCK")] {
        assert!(ci.contains(&format!("'{project}/pnpm-lock.yaml'")));
        assert!(ci.contains(&format!("any \"$scheduled\" \"$CI_CHANGED\" \"${flag}\"")));
    }
    assert!(std::path::Path::new(&format!("{root}/deny.toml")).is_file());
}

#[test]
fn dist_verification_changes_select_workflow_tests() {
    let ci = include_str!("../.github/workflows/ci.yml").replace("\r\n", "\n");
    let (_, filters) = ci
        .split_once("\n            workflows:\n")
        .expect("workflows filter");
    let paths: Vec<_> = filters
        .lines()
        .map_while(|line| line.strip_prefix("              - "))
        .collect();
    for path in ["'scripts/install-dist.sh'", "'scripts/dist-*.sha256'"] {
        assert!(
            paths.contains(&path),
            "{path} must trigger the workflow tests"
        );
    }
    assert!(ci.contains("WORKFLOWS: ${{ steps.filter.outputs.workflows }}"));
    assert!(ci.contains("elif any \"$WEB\" \"$WORKFLOWS\"; then"));
    assert!(ci.contains("if: needs.changes.outputs.test-os != '[]'"));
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

/// The `uses:` references in a workflow or composite-action file, as
/// `(1-based line, value, trailing comment)`. The value has its surrounding quotes removed.
/// `str::lines` drops `\r`, so CRLF checkouts parse the same.
fn action_refs(text: &str) -> Vec<(usize, String, Option<String>)> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let t = line.trim();
        let t = t.strip_prefix("- ").unwrap_or(t).trim_start();
        let Some(rest) = ["uses:", "\"uses\":", "'uses':"]
            .iter()
            .find_map(|key| t.strip_prefix(key))
        else {
            continue;
        };
        let (value, comment) = match rest.split_once(" #") {
            Some((v, c)) => (v, Some(c.trim().to_string())),
            None => (rest, None),
        };
        let value = value.trim();
        let value = ['"', '\'']
            .iter()
            .find_map(|q| value.strip_prefix(*q).and_then(|v| v.strip_suffix(*q)))
            .unwrap_or(value);
        out.push((i + 1, value.to_string(), comment));
    }
    out
}

fn is_commit_sha(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Every non-local `uses:` is `owner/repo@<40-char SHA>` followed by a `# vX.Y.Z` comment, in
/// every workflow and in `.github/build-setup.yml` (dist copies its steps into release.yml).
#[test]
fn every_action_is_pinned_to_a_commit() {
    let root = env!("CARGO_MANIFEST_DIR");
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(format!("{root}/.github/workflows"))
        .expect("read .github/workflows")
        .map(|entry| entry.expect("read dir entry").path())
        .filter(|p| matches!(p.extension().and_then(|e| e.to_str()), Some("yml" | "yaml")))
        .collect();
    files.sort();
    files.push(format!("{root}/.github/build-setup.yml").into());

    let mut failures = Vec::new();
    let mut pinned_per_file = Vec::new();
    for path in files {
        let name = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {name}: {e}"));
        let mut pinned = 0;
        for (line, value, comment) in action_refs(&text) {
            if value.starts_with("./") {
                continue;
            }
            let ok = value.rsplit_once('@').is_some_and(|(action, rev)| {
                action.contains('/')
                    && is_commit_sha(rev)
                    && comment.as_deref().is_some_and(|c| {
                        c.strip_prefix('v')
                            .is_some_and(|v| v.starts_with(|ch: char| ch.is_ascii_digit()))
                    })
            });
            if ok {
                pinned += 1;
            } else {
                failures.push(format!(
                    "{name}:{line}: `uses: {value}` must be pinned as \
                     `owner/repo@<40-char commit SHA> # vX.Y.Z` (docs/releasing.md, \"Pinned actions\")"
                ));
            }
        }
        pinned_per_file.push((name, pinned));
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));

    // A helper that silently matches nothing must not pass.
    for file in [".github/workflows/release.yml", ".github/build-setup.yml"] {
        assert!(
            pinned_per_file.iter().any(|(n, c)| n == file && *c > 0),
            "found no pinned actions in {file}"
        );
    }
}

/// Every action release.yml uses is covered by `[dist.github-action-commits]` (or pinned in
/// build-setup.yml), so `dist generate` never writes a floating tag. Only coverage is checked,
/// not equal SHAs: Dependabot bumps release.yml but cannot edit the TOML or build-setup.yml, so
/// an equality check would fail every Dependabot actions PR.
#[test]
fn dist_config_pins_every_action_in_release_workflow() {
    let root = env!("CARGO_MANIFEST_DIR");
    let dist = std::fs::read_to_string(format!("{root}/dist-workspace.toml"))
        .expect("read dist-workspace.toml");
    let release = std::fs::read_to_string(format!("{root}/.github/workflows/release.yml"))
        .expect("read release.yml");
    let build_setup = std::fs::read_to_string(format!("{root}/.github/build-setup.yml"))
        .expect("read build-setup.yml");

    let mut in_table = false;
    let mut found_table = false;
    let mut entries: Vec<(String, String)> = Vec::new();
    for line in dist.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_table = t == "[dist.github-action-commits]";
            found_table |= in_table;
            continue;
        }
        if !in_table || t.is_empty() || t.starts_with('#') {
            continue;
        }
        let (key, value) = t
            .split_once('=')
            .unwrap_or_else(|| panic!("bad line in [dist.github-action-commits]: `{t}`"));
        let value = value.split_once(" #").map_or(value, |(v, _)| v);
        entries.push((
            key.trim().trim_matches('"').to_string(),
            value.trim().trim_matches('"').to_string(),
        ));
    }
    assert!(
        found_table,
        "dist-workspace.toml has no [dist.github-action-commits] table"
    );
    assert!(
        !entries.is_empty(),
        "[dist.github-action-commits] in dist-workspace.toml is empty"
    );
    for (name, sha) in &entries {
        assert_eq!(
            name,
            &name.to_lowercase(),
            "`{name}` in [dist.github-action-commits] must be lowercase: dist matches names exactly"
        );
        assert!(
            is_commit_sha(sha),
            "`{name}` in [dist.github-action-commits] must be a 40-char commit SHA, got `{sha}`"
        );
    }

    let action_name = |value: &str| {
        value
            .rsplit_once('@')
            .map_or(value, |(n, _)| n)
            .to_lowercase()
    };
    let setup_actions: Vec<String> = action_refs(&build_setup)
        .iter()
        .map(|(_, value, _)| action_name(value))
        .collect();
    let mut checked = 0;
    for (line, value, _) in action_refs(&release) {
        if value.starts_with("./") {
            continue;
        }
        let name = action_name(&value);
        assert!(
            entries.iter().any(|(key, _)| *key == name) || setup_actions.contains(&name),
            "release.yml:{line} uses `{name}` but dist-workspace.toml has no \
             `[dist.github-action-commits]` entry for it, so `dist generate` would write a floating tag"
        );
        checked += 1;
    }
    assert!(checked > 0, "no actions found in release.yml");
}

#[test]
fn every_dist_job_installs_the_reviewed_version_for_its_runner() {
    let root = env!("CARGO_MANIFEST_DIR");
    let read = |name: &str| {
        std::fs::read_to_string(format!("{root}/{name}"))
            .unwrap_or_else(|e| panic!("read {name}: {e}"))
            .replace("\r\n", "\n")
    };
    let config = read("dist-workspace.toml");
    let version = config
        .lines()
        .find_map(|l| l.strip_prefix("cargo-dist-version = "))
        .expect("pinned dist version")
        .trim_matches('"');
    let checksums = read(&format!("scripts/dist-{version}.sha256"));
    for asset in [
        "aarch64-apple-darwin.tar.xz",
        "aarch64-unknown-linux-musl.tar.xz",
        "x86_64-apple-darwin.tar.xz",
        "x86_64-pc-windows-msvc.zip",
        "x86_64-unknown-linux-musl.tar.xz",
    ] {
        let name = format!("*cargo-dist-{asset}");
        let matching: Vec<_> = checksums
            .lines()
            .filter_map(|l| l.strip_suffix(&name))
            .collect();
        assert_eq!(matching.len(), 1, "one reviewed digest for {asset}");
        let digest = matching[0].trim();
        assert_eq!(digest.len(), 64);
        assert!(digest.bytes().all(|b| b.is_ascii_hexdigit()));
    }
    let install = read("scripts/install-dist.sh");
    let verification = install
        .find("sha256sum --check")
        .expect("digest verification");
    assert!(verification < install.find("tar -xJf").expect("archive extraction"));
    assert!(
        verification
            < install
                .find("tar.exe\" -xf")
                .expect("Windows ZIP extraction")
    );
    let workflow = read(".github/workflows/release.yml");
    let (top, jobs) = workflow.split_once("\njobs:\n").unwrap();
    assert_eq!(
        requested_permissions(top),
        [("contents".into(), "read".into())]
    );
    assert!(!jobs.contains("secrets: inherit"));
    assert!(!jobs.contains("matrix.install_dist"));
    assert!(!jobs.contains("cargo-dist-cache"));
    for name in [
        "plan",
        "build-local-artifacts",
        "build-global-artifacts",
        "host",
    ] {
        let marker = format!("\n  {name}:\n");
        let body = jobs.split_once(&marker).expect("dist job").1;
        let end = body
            .match_indices("\n  ")
            .find(|(i, marker)| !body[i + marker.len()..].starts_with(' '))
            .map(|(i, _)| i);
        let body = &body[..end.unwrap_or(body.len())];
        assert!(body.contains("bash scripts/install-dist.sh"), "{name}");
        if name == "host" {
            assert_eq!(
                requested_permissions(body),
                [("contents".into(), "write".into())]
            );
            assert_eq!(body.matches("GH_TOKEN:").count(), 1);
        } else {
            assert!(!body.contains("GH_TOKEN:"), "{name}");
            assert!(!requested_permissions(body).contains(&("contents".into(), "write".into())));
        }
    }
}
