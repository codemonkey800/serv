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
