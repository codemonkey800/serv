//! Guards against dist's invalid `uses: $/.github/...` output in release.yml.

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
