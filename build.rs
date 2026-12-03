//! Builds the web UI in `web/` into `web/dist`, which `src/ui.rs` embeds.
//!
//! Set `SERV_SKIP_WEB_BUILD=1` to skip the Vite build (for Rust-only iteration). A placeholder
//! `web/dist/index.html` is written when no build exists yet, so the embed still compiles.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const SKIP_VAR: &str = "SERV_SKIP_WEB_BUILD";

const PLACEHOLDER: &str = "<!doctype html>
<html lang=\"en\">
  <head>
    <meta charset=\"UTF-8\" />
    <title>serv</title>
  </head>
  <body>
    <h1>serv</h1>
    <p>The web UI wasn't built. This binary was compiled with SERV_SKIP_WEB_BUILD set.</p>
    <p>Rebuild without it, with pnpm on PATH, to get the UI.</p>
  </body>
</html>
";

fn main() {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let web = manifest.join("web");

    for rel in [
        "web/src",
        "web/index.html",
        "web/package.json",
        "web/pnpm-lock.yaml",
        "web/vite.config.ts",
        "web/tsconfig.json",
    ] {
        println!("cargo::rerun-if-changed={rel}");
    }
    // Public files are copied into dist; only watch the folder once it exists, since a
    // missing path would make cargo rerun this script on every build.
    if web.join("public").exists() {
        println!("cargo::rerun-if-changed=web/public");
    }
    println!("cargo::rerun-if-env-changed={SKIP_VAR}");

    if skip_requested() {
        ensure_placeholder(&web.join("dist"));
        return;
    }

    let Some(pnpm) = find_on_path("pnpm") else {
        panic!(
            "serv's web UI needs pnpm to build, and pnpm was not found on PATH. \
             Install pnpm (https://pnpm.io/installation), or set {SKIP_VAR}=1 to build \
             without the UI."
        );
    };

    if !web.join("node_modules").exists() {
        run(
            &pnpm,
            &["--dir", "web", "install", "--frozen-lockfile"],
            &manifest,
        );
    }
    run(&pnpm, &["--dir", "web", "run", "build"], &manifest);

    if !web.join("dist").join("index.html").exists() {
        panic!("the web build finished but web/dist/index.html is missing");
    }
}

fn skip_requested() -> bool {
    match env::var(SKIP_VAR) {
        Ok(v) => !matches!(v.trim(), "" | "0" | "false"),
        Err(_) => false,
    }
}

fn ensure_placeholder(dist: &Path) {
    let index = dist.join("index.html");
    if index.exists() {
        return;
    }
    fs::create_dir_all(dist).expect("create web/dist");
    fs::write(&index, PLACEHOLDER).expect("write placeholder web/dist/index.html");
}

fn run(program: &Path, args: &[&str], cwd: &Path) {
    let shown = format!("pnpm {}", args.join(" "));
    let out = Command::new(program)
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap_or_else(|e| panic!("could not run `{shown}`: {e}"));
    if !out.status.success() {
        panic!(
            "`{shown}` failed with {}.\n--- stdout ---\n{}\n--- stderr ---\n{}\n\
             Fix the web build, or set {SKIP_VAR}=1 to build without the UI.",
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
        );
    }
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    let exts: &[&str] = if cfg!(windows) {
        &[".cmd", ".exe", ".bat", ""]
    } else {
        &[""]
    };
    env::split_paths(&path).find_map(|dir| {
        exts.iter()
            .map(|ext| dir.join(format!("{name}{ext}")))
            .find(|p| p.is_file())
    })
}
