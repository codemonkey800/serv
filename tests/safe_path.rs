use std::fs;
use std::sync::Arc;

use serv::names::{NameFilter, Pattern};
use serv::safe_path::{
    PathError, ResolveOpts, Root, RuleFolderError, resolve, resolve_new, rule_folder, validate_name,
};
use tempfile::TempDir;

fn opts(dotfiles: bool, follow_external_symlinks: bool) -> ResolveOpts {
    ResolveOpts {
        names: Arc::new(NameFilter::new(dotfiles, &[]).unwrap()),
        follow_external_symlinks,
    }
}

fn default() -> ResolveOpts {
    opts(false, false)
}

fn dots() -> ResolveOpts {
    opts(true, false)
}

fn follow() -> ResolveOpts {
    opts(false, true)
}

/// Dotfiles allowed, `--hide '*.log,node_modules'`.
fn hiding() -> ResolveOpts {
    let hide: Vec<Pattern> = vec!["*.log".parse().unwrap(), "node_modules".parse().unwrap()];
    ResolveOpts {
        names: Arc::new(NameFilter::new(true, &hide).unwrap()),
        follow_external_symlinks: false,
    }
}

fn fixture() -> (TempDir, Root) {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    fs::write(p.join("a.txt"), "a").unwrap();
    fs::create_dir_all(p.join("sub/deep")).unwrap();
    fs::write(p.join("sub/deep/b.txt"), "b").unwrap();
    fs::write(p.join("héllo wörld.txt"), "u").unwrap();
    fs::write(p.join("%2e"), "literal").unwrap();
    fs::write(p.join("%2e%2e"), "literal").unwrap();
    fs::write(p.join(".env"), "secret").unwrap();
    fs::create_dir(p.join(".git")).unwrap();
    fs::write(p.join(".git/config"), "x").unwrap();
    let root = Root::new(p).unwrap();
    (dir, root)
}

fn err(root: &Root, path: &str, opts: &ResolveOpts) -> PathError {
    resolve(root, path, opts).unwrap_err()
}

#[test]
fn root_new_canonicalizes() {
    let (dir, root) = fixture();
    assert_eq!(root.canon, fs::canonicalize(dir.path()).unwrap());
    assert!(Root::new(dir.path().join("missing")).is_err());
}

#[test]
fn resolves_root() {
    let (_d, root) = fixture();
    for p in ["/", "", "//", "/./"] {
        let r = resolve(&root, p, &default()).unwrap();
        assert_eq!(r.rel, "/");
        assert!(r.is_dir());
        assert_eq!(r.fs_path, root.canon);
    }
}

#[test]
fn normal_file() {
    let (_d, root) = fixture();
    let r = resolve(&root, "/a.txt", &default()).unwrap();
    assert_eq!(r.rel, "/a.txt");
    assert!(!r.is_dir());
    assert!(!r.is_symlink);
    assert_eq!(r.fs_path, root.canon.join("a.txt"));
}

#[test]
fn nested_paths_and_folders() {
    let (_d, root) = fixture();
    let r = resolve(&root, "/sub/deep/b.txt", &default()).unwrap();
    assert_eq!(r.rel, "/sub/deep/b.txt");
    let r = resolve(&root, "/sub/deep", &default()).unwrap();
    assert!(r.is_dir());
    assert_eq!(r.rel, "/sub/deep/");
    let r = resolve(&root, "/sub/deep/", &default()).unwrap();
    assert_eq!(r.rel, "/sub/deep/");
}

#[test]
fn unicode_and_spaces() {
    let (_d, root) = fixture();
    let r = resolve(&root, "/h%C3%A9llo%20w%C3%B6rld.txt", &default()).unwrap();
    assert_eq!(r.rel, "/héllo wörld.txt");
    let r = resolve(&root, "/héllo wörld.txt", &default()).unwrap();
    assert_eq!(r.rel, "/héllo wörld.txt");
}

#[test]
fn double_slashes_and_dots_collapse() {
    let (_d, root) = fixture();
    let r = resolve(&root, "//sub//./deep///b.txt", &default()).unwrap();
    assert_eq!(r.rel, "/sub/deep/b.txt");
    let r = resolve(&root, "sub/deep/b.txt", &default()).unwrap();
    assert_eq!(r.rel, "/sub/deep/b.txt");
}

#[test]
fn dotdot_is_rejected_in_every_form() {
    let (_d, root) = fixture();
    for p in [
        "/..",
        "/../etc/passwd",
        "/sub/../a.txt",
        "/sub/..",
        "/%2e%2e",
        "/%2e%2e/etc/passwd",
        "/%2E%2e%2Fetc",
        "/sub/%2E%2e%2Fa.txt",
        "/..%2fetc",
        "/sub/..%2f..%2f",
    ] {
        assert_eq!(err(&root, p, &default()), PathError::BadRequest, "{p}");
        assert_eq!(err(&root, p, &follow()), PathError::BadRequest, "{p}");
    }
}

#[test]
fn double_encoding_decodes_once() {
    let (_d, root) = fixture();
    let r = resolve(&root, "/%252e%252e", &default()).unwrap();
    assert_eq!(r.rel, "/%2e%2e");
    assert_eq!(fs::read_to_string(&r.fs_path).unwrap(), "literal");
    let r = resolve(&root, "/%252e", &default()).unwrap();
    assert_eq!(r.rel, "/%2e");
    assert_eq!(
        err(&root, "/%252e%252e/a.txt", &default()),
        PathError::NotFound
    );
}

#[test]
fn nul_and_invalid_utf8() {
    let (_d, root) = fixture();
    assert_eq!(err(&root, "/a.txt%00", &default()), PathError::BadRequest);
    assert_eq!(err(&root, "/%00", &default()), PathError::BadRequest);
    assert_eq!(err(&root, "/%ff%fe", &default()), PathError::BadRequest);
}

#[test]
fn trailing_slash_on_file() {
    let (_d, root) = fixture();
    assert_eq!(err(&root, "/a.txt/", &default()), PathError::NotFound);
    assert_eq!(err(&root, "/a.txt%2f", &default()), PathError::NotFound);
}

#[test]
fn missing_paths() {
    let (_d, root) = fixture();
    assert_eq!(err(&root, "/nope", &default()), PathError::NotFound);
    assert_eq!(err(&root, "/sub/nope/x", &default()), PathError::NotFound);
    assert_eq!(err(&root, "/a.txt/x", &default()), PathError::NotFound);
}

#[test]
fn dotfiles_off() {
    let (_d, root) = fixture();
    assert_eq!(err(&root, "/.env", &default()), PathError::NotFound);
    assert_eq!(err(&root, "/.git/config", &default()), PathError::NotFound);
    assert_eq!(
        err(&root, "/%2egit/config", &default()),
        PathError::NotFound
    );
    assert_eq!(err(&root, "/.missing", &default()), PathError::NotFound);
}

#[test]
fn dotfiles_on() {
    let (_d, root) = fixture();
    assert_eq!(resolve(&root, "/.env", &dots()).unwrap().rel, "/.env");
    assert_eq!(
        resolve(&root, "/.git/config", &dots()).unwrap().rel,
        "/.git/config"
    );
    assert_eq!(resolve(&root, "/.git", &dots()).unwrap().rel, "/.git/");
    // `..` is never a dotfile.
    assert_eq!(err(&root, "/..", &dots()), PathError::BadRequest);
}

#[test]
fn validate_name_cases() {
    for ok in [
        "a.txt",
        ".env",
        "héllo wörld",
        "a..b",
        "...",
        &"x".repeat(255),
    ] {
        assert_eq!(validate_name(ok), Ok(()), "{ok}");
    }
    let long = "x".repeat(256);
    let long_multibyte = "é".repeat(128); // 256 bytes
    for bad in [
        "",
        ".",
        "..",
        "a/b",
        "/",
        "a\\b",
        "a\0b",
        "a\nb",
        "tab\there",
        "\u{7f}",
        "\u{1b}[31m",
        long.as_str(),
        long_multibyte.as_str(),
    ] {
        assert_eq!(validate_name(bad), Err(PathError::BadRequest), "{bad:?}");
    }
}

#[test]
fn resolve_new_basic() {
    let (_d, root) = fixture();
    assert_eq!(
        resolve_new(&root, "/", "new.txt").unwrap(),
        root.canon.join("new.txt")
    );
    assert_eq!(
        resolve_new(&root, "/sub/", "deep/b.txt").unwrap(),
        root.canon.join("sub/deep/b.txt")
    );
    assert_eq!(
        resolve_new(&root, "/sub", "x/y/z.txt").unwrap(),
        root.canon.join("sub/x/y/z.txt")
    );
    assert_eq!(
        resolve_new(&root, "/h%C3%A9llo%20dir", "a").unwrap_err(),
        PathError::NotFound
    );
}

#[test]
fn resolve_new_rejects_bad_segments() {
    let (_d, root) = fixture();
    for name in [
        "", ".", "..", "a/../b", "../x", "a//b", "/abs", "a/", "a\\b", "a\0b", "a\nb",
    ] {
        assert_eq!(
            resolve_new(&root, "/", name),
            Err(PathError::BadRequest),
            "{name:?}"
        );
    }
    let long = format!("ok/{}", "x".repeat(256));
    assert_eq!(resolve_new(&root, "/", &long), Err(PathError::BadRequest));
}

#[test]
fn resolve_new_rejects_bad_parents() {
    let (_d, root) = fixture();
    assert_eq!(resolve_new(&root, "/..", "x"), Err(PathError::BadRequest));
    assert_eq!(
        resolve_new(&root, "/%2e%2e", "x"),
        Err(PathError::BadRequest)
    );
    assert_eq!(resolve_new(&root, "/nope", "x"), Err(PathError::NotFound));
    // Parent is a file.
    assert_eq!(
        resolve_new(&root, "/a.txt", "x"),
        Err(PathError::BadRequest)
    );
    // An existing file used as an intermediate folder.
    assert_eq!(
        resolve_new(&root, "/", "a.txt/x"),
        Err(PathError::BadRequest)
    );
}

#[cfg(unix)]
mod symlinks {
    use super::*;
    use std::os::unix::fs::symlink;

    /// Root plus an outside folder holding `secret.txt`, with links:
    /// `in.txt -> a.txt`, `indir -> sub`, `out.txt -> outside/secret.txt`,
    /// `outdir -> outside`, `loop1 <-> loop2`, `dangling -> outside/none`.
    fn linked() -> (TempDir, TempDir, Root) {
        let (dir, root) = fixture();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("secret.txt"), "s").unwrap();
        let p = dir.path();
        symlink(p.join("a.txt"), p.join("in.txt")).unwrap();
        symlink("sub", p.join("indir")).unwrap();
        symlink(outside.path().join("secret.txt"), p.join("out.txt")).unwrap();
        symlink(outside.path(), p.join("outdir")).unwrap();
        symlink(p.join("loop2"), p.join("loop1")).unwrap();
        symlink(p.join("loop1"), p.join("loop2")).unwrap();
        symlink(outside.path().join("none"), p.join("dangling")).unwrap();
        (dir, outside, root)
    }

    #[test]
    fn symlink_inside_root() {
        let (_d, _o, root) = linked();
        for opts in [default(), follow()] {
            let r = resolve(&root, "/in.txt", &opts).unwrap();
            assert!(r.is_symlink);
            assert_eq!(r.rel, "/in.txt");
            assert_eq!(r.fs_path, root.canon.join("a.txt"));

            let r = resolve(&root, "/indir", &opts).unwrap();
            assert!(r.is_symlink);
            assert!(r.is_dir());
            assert_eq!(r.rel, "/indir/");

            let r = resolve(&root, "/indir/deep/b.txt", &opts).unwrap();
            assert!(!r.is_symlink);
            assert_eq!(r.rel, "/indir/deep/b.txt");
            assert_eq!(r.fs_path, root.canon.join("sub/deep/b.txt"));
        }
    }

    #[test]
    fn symlink_file_outside_root() {
        let (_d, o, root) = linked();
        assert_eq!(err(&root, "/out.txt", &default()), PathError::Forbidden);
        let r = resolve(&root, "/out.txt", &follow()).unwrap();
        assert!(r.is_symlink);
        assert_eq!(r.rel, "/out.txt");
        assert_eq!(
            r.fs_path,
            fs::canonicalize(o.path().join("secret.txt")).unwrap()
        );
    }

    #[test]
    fn symlinked_folder_outside_root() {
        let (_d, _o, root) = linked();
        assert_eq!(err(&root, "/outdir", &default()), PathError::Forbidden);
        assert_eq!(err(&root, "/outdir/", &default()), PathError::Forbidden);
        assert_eq!(
            err(&root, "/outdir/secret.txt", &default()),
            PathError::Forbidden
        );
        let r = resolve(&root, "/outdir", &follow()).unwrap();
        assert!(r.is_dir());
        assert!(r.is_symlink);
        assert_eq!(r.rel, "/outdir/");
        let r = resolve(&root, "/outdir/secret.txt", &follow()).unwrap();
        assert!(!r.is_symlink);
        assert_eq!(r.rel, "/outdir/secret.txt");
    }

    #[test]
    fn symlink_loop_and_dangling() {
        let (_d, _o, root) = linked();
        for opts in [default(), follow()] {
            assert_eq!(err(&root, "/loop1", &opts), PathError::NotFound);
            assert_eq!(err(&root, "/loop1/x", &opts), PathError::NotFound);
            assert_eq!(err(&root, "/dangling", &opts), PathError::NotFound);
        }
    }

    #[test]
    fn resolve_new_through_links() {
        let (_d, _o, root) = linked();
        // Links inside the root are fine as parent or intermediate.
        assert_eq!(
            resolve_new(&root, "/indir", "new.txt").unwrap(),
            root.canon.join("sub/new.txt")
        );
        assert_eq!(
            resolve_new(&root, "/", "indir/deep/new.txt").unwrap(),
            root.canon.join("indir/deep/new.txt")
        );
        // Escaping parents are refused; resolve_new ignores the follow flag entirely.
        assert_eq!(
            resolve_new(&root, "/outdir", "x.txt"),
            Err(PathError::Forbidden)
        );
        assert_eq!(
            resolve_new(&root, "/outdir/", "x.txt"),
            Err(PathError::Forbidden)
        );
        // Escaping intermediates and targets are refused too.
        assert_eq!(
            resolve_new(&root, "/", "outdir/x.txt"),
            Err(PathError::Forbidden)
        );
        assert_eq!(
            resolve_new(&root, "/", "out.txt"),
            Err(PathError::Forbidden)
        );
        assert_eq!(
            resolve_new(&root, "/", "dangling"),
            Err(PathError::Forbidden)
        );
        assert_eq!(resolve_new(&root, "/", "loop1"), Err(PathError::Forbidden));
        // And the follow flag on reads does not leak into writes.
        assert!(resolve(&root, "/outdir", &follow()).is_ok());
        assert_eq!(
            resolve_new(&root, "/outdir", "x.txt"),
            Err(PathError::Forbidden)
        );
    }
}

#[test]
fn hide_patterns_read_as_not_found() {
    let (d, root) = fixture();
    let p = d.path();
    fs::write(p.join("a.log"), "x").unwrap();
    fs::write(p.join("sub/deep/a.log"), "x").unwrap();
    fs::create_dir(p.join("node_modules")).unwrap();
    fs::write(p.join("node_modules/x"), "x").unwrap();
    let o = hiding();
    assert_eq!(err(&root, "/a.log", &o), PathError::NotFound);
    assert_eq!(err(&root, "/sub/deep/a.log", &o), PathError::NotFound);
    assert_eq!(err(&root, "/node_modules/x", &o), PathError::NotFound);
    assert_eq!(err(&root, "/node_modules", &o), PathError::NotFound);
    // A visible path still resolves, and so does a dotfile the filter allows.
    assert_eq!(resolve(&root, "/a.txt", &o).unwrap().rel, "/a.txt");
    assert_eq!(resolve(&root, "/.env", &o).unwrap().rel, "/.env");
}

// ---- a root that is one file ----

/// A file root named `name` next to decoys. Returns the dir and the root.
fn file_root(name: &str) -> (TempDir, Root) {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    fs::write(p.join(name), "the file").unwrap();
    fs::write(p.join("secret.txt"), "secret").unwrap();
    fs::create_dir(p.join("sub")).unwrap();
    fs::write(p.join("sub/x"), "x").unwrap();
    fs::write(p.join(".env"), "env").unwrap();
    let root = Root::new(p.join(name)).unwrap();
    (dir, root)
}

const ALLOWED_FILE_PATHS: [&str; 8] = ["/", "", "//", "/.", "/%2e", "/name", "/%6eame", "/./name"];
const REFUSED_FILE_PATHS: [&str; 8] = [
    "/secret.txt",
    "/sub/x",
    "/sub",
    "/name/",
    "/name/x",
    "/.env",
    "/NAME",
    "/name/secret.txt",
];

fn check_file_root(root: &Root, opts: &ResolveOpts) {
    for p in ALLOWED_FILE_PATHS {
        let r = resolve(root, p, opts).unwrap_or_else(|e| panic!("{p:?}: {e:?}"));
        assert_eq!(r.rel, "/name", "{p:?}");
        assert_eq!(r.fs_path, root.canon, "{p:?}");
        assert!(!r.is_dir());
        assert!(!r.is_symlink);
    }
    for p in REFUSED_FILE_PATHS {
        assert_eq!(err(root, p, opts), PathError::NotFound, "{p:?}");
    }
    for p in [
        "/name/../secret.txt",
        "/sub/../name",
        "/../secret.txt",
        "/%2e%2e/secret.txt",
        "/%ff",
        "/name%00",
    ] {
        assert_eq!(err(root, p, opts), PathError::BadRequest, "{p:?}");
    }
}

#[test]
fn file_root_new_records_the_name() {
    let (dir, root) = file_root("name");
    assert_eq!(root.file.as_deref(), Some("name"));
    assert_eq!(
        root.canon,
        fs::canonicalize(dir.path().join("name")).unwrap()
    );
    let (_d, folder) = fixture();
    assert_eq!(folder.file, None);
}

#[test]
fn file_root_serves_only_the_file() {
    let (_d, root) = file_root("name");
    for opts in [default(), dots(), follow(), hiding()] {
        check_file_root(&root, &opts);
    }
    check_file_root(&root, &opts(true, true));
}

#[test]
fn file_root_with_a_dotfile_name_resolves_without_dotfiles() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(".secret"), "s").unwrap();
    fs::write(dir.path().join("other"), "o").unwrap();
    let root = Root::new(dir.path().join(".secret")).unwrap();
    assert_eq!(root.file.as_deref(), Some(".secret"));
    for p in ["/", "/.secret"] {
        let r = resolve(&root, p, &default()).unwrap();
        assert_eq!(r.rel, "/.secret");
        assert_eq!(r.fs_path, root.canon);
    }
    assert_eq!(err(&root, "/other", &default()), PathError::NotFound);
}

#[test]
fn file_root_name_with_special_characters() {
    let (_d, root) = file_root("héllo wörld #1%.txt");
    let r = resolve(&root, "/h%C3%A9llo%20w%C3%B6rld%20%231%25.txt", &default()).unwrap();
    assert_eq!(r.rel, "/héllo wörld #1%.txt");
    assert_eq!(
        err(&root, "/h%25C3%25A9llo", &default()),
        PathError::NotFound
    );
}

#[cfg(unix)]
#[test]
fn file_root_symlink_is_served_under_the_link_name() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("real.txt"), "r").unwrap();
    fs::write(dir.path().join("other.txt"), "o").unwrap();
    std::os::unix::fs::symlink("real.txt", dir.path().join("link.txt")).unwrap();
    let root = Root::new(dir.path().join("link.txt")).unwrap();
    assert_eq!(root.file.as_deref(), Some("link.txt"));
    for p in ["/", "/link.txt"] {
        let r = resolve(&root, p, &default()).unwrap();
        assert_eq!(r.rel, "/link.txt");
        assert_eq!(
            r.fs_path,
            fs::canonicalize(dir.path().join("real.txt")).unwrap()
        );
        assert!(!r.is_symlink);
    }
    for p in ["/real.txt", "/other.txt"] {
        assert_eq!(err(&root, p, &follow()), PathError::NotFound, "{p:?}");
    }
}

#[test]
fn file_root_gone_after_startup_is_not_found() {
    let (dir, root) = file_root("name");
    fs::remove_file(dir.path().join("name")).unwrap();
    assert_eq!(err(&root, "/", &default()), PathError::NotFound);
    assert_eq!(err(&root, "/name", &default()), PathError::NotFound);
}

#[test]
fn file_root_refuses_writes() {
    let (_d, root) = file_root("name");
    for (parent, name) in [("/", "new.txt"), ("/", "name"), ("/sub", "y"), ("", "a/b")] {
        assert_eq!(
            resolve_new(&root, parent, name).unwrap_err(),
            PathError::Forbidden,
            "{parent:?} {name:?}"
        );
    }
}

#[test]
fn rel_of_strips_the_root() {
    let (dir, root) = fixture();
    let inside = root.canon.join("sub");
    assert_eq!(root.rel_of(&inside), Some(std::path::Path::new("sub")));
    assert_eq!(root.rel_of(&root.canon), Some(std::path::Path::new("")));
    let outside = std::fs::canonicalize(dir.path().parent().unwrap()).unwrap();
    assert_eq!(root.rel_of(&outside), None);
}

#[test]
fn rule_folder_outcomes() {
    use std::path::Path;
    let dir = TempDir::new().unwrap();
    fs::create_dir_all(dir.path().join("a/b")).unwrap();
    fs::write(dir.path().join("f.txt"), "x").unwrap();
    let root = Root::new(dir.path()).unwrap();

    assert_eq!(rule_folder(&root, Path::new("")).unwrap(), Path::new(""));
    assert_eq!(
        rule_folder(&root, Path::new("a/b")).unwrap(),
        Path::new("a/b")
    );
    assert!(matches!(
        rule_folder(&root, Path::new("nope")),
        Err(RuleFolderError::Missing(..))
    ));
    assert!(matches!(
        rule_folder(&root, Path::new("a/nope/b")),
        Err(RuleFolderError::Missing(..))
    ));
    assert!(matches!(
        rule_folder(&root, Path::new("f.txt")),
        Err(RuleFolderError::NotFolder(_))
    ));
}

/// The folder is named like a URL path, with `/` on every platform. The path that was looked up
/// is a real one and keeps the platform's separators.
#[test]
fn rule_folder_names_a_nested_folder_with_slashes() {
    use serv::access::parse_dir;
    let dir = TempDir::new().unwrap();
    fs::create_dir_all(dir.path().join("a")).unwrap();
    fs::write(dir.path().join("a").join("f.txt"), "x").unwrap();
    let root = Root::new(dir.path()).unwrap();

    // `parse_dir` pushes one segment at a time, as startup does, so on Windows the path holds
    // `a\nope`. `Path::new("a/nope")` would keep its `/` there and hide the difference.
    let missing = rule_folder(&root, &parse_dir("a/nope").unwrap()).unwrap_err();
    let looked = root.canon.join("a").join("nope");
    assert_eq!(
        missing.to_string(),
        format!(
            "the folder /a/nope does not exist: a folder is relative to the served folder, so \
             {} was looked up",
            looked.display()
        )
    );
    let file = rule_folder(&root, &parse_dir("a/f.txt").unwrap()).unwrap_err();
    assert_eq!(file.to_string(), "/a/f.txt is not a folder");

    // The served root itself is `/`.
    let (_d, one_file) = file_root("name");
    let top = rule_folder(&one_file, &parse_dir("/").unwrap()).unwrap_err();
    assert_eq!(top.to_string(), "/ is not a folder");
}

#[cfg(unix)]
#[test]
fn rule_folder_refuses_symlinks_but_allows_a_root_behind_one() {
    use std::os::unix::fs::symlink;
    use std::path::Path;
    let dir = TempDir::new().unwrap();
    let real = dir.path().join("real");
    fs::create_dir_all(real.join("a/b")).unwrap();
    symlink(real.join("a"), real.join("link")).unwrap();
    symlink("/", real.join("out")).unwrap();

    // The root itself is reached through a link, which is fine.
    let via = dir.path().join("rootlink");
    symlink(&real, &via).unwrap();
    let root = Root::new(&via).unwrap();
    assert_eq!(
        rule_folder(&root, Path::new("a/b")).unwrap(),
        Path::new("a/b")
    );
    for p in ["link", "link/b", "out"] {
        assert!(
            matches!(
                rule_folder(&root, Path::new(p)),
                Err(RuleFolderError::Symlink(_))
            ),
            "{p}"
        );
    }
}

#[test]
fn asked_file_joins_the_decoded_segments() {
    use serv::safe_path::asked_file;
    for (url, want) in [
        ("/a/b.txt", "a/b.txt"),
        ("/a//b.txt", "a/b.txt"),
        ("/a/./b.txt", "a/b.txt"),
        ("/a%2Fb.txt", "a/b.txt"),
        ("/n%20m%C3%A9.txt", "n mé.txt"),
        (".hidden", ".hidden"),
    ] {
        assert_eq!(asked_file(url).as_deref(), Ok(want), "{url}");
    }
    for url in [
        "/",
        "/dir/",
        "",
        "/a/..",
        "/%2e%2e/x",
        "/a/%2e%2e/x",
        "/%00",
        "/%ff",
    ] {
        assert_eq!(asked_file(url), Err(PathError::BadRequest), "{url}");
    }
}
