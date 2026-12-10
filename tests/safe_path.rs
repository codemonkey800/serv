use std::fs;

use serv::safe_path::{PathError, ResolveOpts, Root, resolve, resolve_new, validate_name};
use tempfile::TempDir;

const DEFAULT: ResolveOpts = ResolveOpts {
    allow_dotfiles: false,
    follow_external_symlinks: false,
};
const DOTS: ResolveOpts = ResolveOpts {
    allow_dotfiles: true,
    follow_external_symlinks: false,
};
const FOLLOW: ResolveOpts = ResolveOpts {
    allow_dotfiles: false,
    follow_external_symlinks: true,
};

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
        let r = resolve(&root, p, &DEFAULT).unwrap();
        assert_eq!(r.rel, "/");
        assert!(r.is_dir());
        assert_eq!(r.fs_path, root.canon);
    }
}

#[test]
fn normal_file() {
    let (_d, root) = fixture();
    let r = resolve(&root, "/a.txt", &DEFAULT).unwrap();
    assert_eq!(r.rel, "/a.txt");
    assert!(!r.is_dir());
    assert!(!r.is_symlink);
    assert_eq!(r.fs_path, root.canon.join("a.txt"));
}

#[test]
fn nested_paths_and_folders() {
    let (_d, root) = fixture();
    let r = resolve(&root, "/sub/deep/b.txt", &DEFAULT).unwrap();
    assert_eq!(r.rel, "/sub/deep/b.txt");
    let r = resolve(&root, "/sub/deep", &DEFAULT).unwrap();
    assert!(r.is_dir());
    assert_eq!(r.rel, "/sub/deep/");
    let r = resolve(&root, "/sub/deep/", &DEFAULT).unwrap();
    assert_eq!(r.rel, "/sub/deep/");
}

#[test]
fn unicode_and_spaces() {
    let (_d, root) = fixture();
    let r = resolve(&root, "/h%C3%A9llo%20w%C3%B6rld.txt", &DEFAULT).unwrap();
    assert_eq!(r.rel, "/héllo wörld.txt");
    let r = resolve(&root, "/héllo wörld.txt", &DEFAULT).unwrap();
    assert_eq!(r.rel, "/héllo wörld.txt");
}

#[test]
fn double_slashes_and_dots_collapse() {
    let (_d, root) = fixture();
    let r = resolve(&root, "//sub//./deep///b.txt", &DEFAULT).unwrap();
    assert_eq!(r.rel, "/sub/deep/b.txt");
    let r = resolve(&root, "sub/deep/b.txt", &DEFAULT).unwrap();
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
        assert_eq!(err(&root, p, &DEFAULT), PathError::BadRequest, "{p}");
        assert_eq!(err(&root, p, &FOLLOW), PathError::BadRequest, "{p}");
    }
}

#[test]
fn double_encoding_decodes_once() {
    let (_d, root) = fixture();
    let r = resolve(&root, "/%252e%252e", &DEFAULT).unwrap();
    assert_eq!(r.rel, "/%2e%2e");
    assert_eq!(fs::read_to_string(&r.fs_path).unwrap(), "literal");
    let r = resolve(&root, "/%252e", &DEFAULT).unwrap();
    assert_eq!(r.rel, "/%2e");
    assert_eq!(
        err(&root, "/%252e%252e/a.txt", &DEFAULT),
        PathError::NotFound
    );
}

#[test]
fn nul_and_invalid_utf8() {
    let (_d, root) = fixture();
    assert_eq!(err(&root, "/a.txt%00", &DEFAULT), PathError::BadRequest);
    assert_eq!(err(&root, "/%00", &DEFAULT), PathError::BadRequest);
    assert_eq!(err(&root, "/%ff%fe", &DEFAULT), PathError::BadRequest);
}

#[test]
fn trailing_slash_on_file() {
    let (_d, root) = fixture();
    assert_eq!(err(&root, "/a.txt/", &DEFAULT), PathError::NotFound);
    assert_eq!(err(&root, "/a.txt%2f", &DEFAULT), PathError::NotFound);
}

#[test]
fn missing_paths() {
    let (_d, root) = fixture();
    assert_eq!(err(&root, "/nope", &DEFAULT), PathError::NotFound);
    assert_eq!(err(&root, "/sub/nope/x", &DEFAULT), PathError::NotFound);
    assert_eq!(err(&root, "/a.txt/x", &DEFAULT), PathError::NotFound);
}

#[test]
fn dotfiles_off() {
    let (_d, root) = fixture();
    assert_eq!(err(&root, "/.env", &DEFAULT), PathError::NotFound);
    assert_eq!(err(&root, "/.git/config", &DEFAULT), PathError::NotFound);
    assert_eq!(err(&root, "/%2egit/config", &DEFAULT), PathError::NotFound);
    assert_eq!(err(&root, "/.missing", &DEFAULT), PathError::NotFound);
}

#[test]
fn dotfiles_on() {
    let (_d, root) = fixture();
    assert_eq!(resolve(&root, "/.env", &DOTS).unwrap().rel, "/.env");
    assert_eq!(
        resolve(&root, "/.git/config", &DOTS).unwrap().rel,
        "/.git/config"
    );
    assert_eq!(resolve(&root, "/.git", &DOTS).unwrap().rel, "/.git/");
    // `..` is never a dotfile.
    assert_eq!(err(&root, "/..", &DOTS), PathError::BadRequest);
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
        for opts in [DEFAULT, FOLLOW] {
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
        assert_eq!(err(&root, "/out.txt", &DEFAULT), PathError::Forbidden);
        let r = resolve(&root, "/out.txt", &FOLLOW).unwrap();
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
        assert_eq!(err(&root, "/outdir", &DEFAULT), PathError::Forbidden);
        assert_eq!(err(&root, "/outdir/", &DEFAULT), PathError::Forbidden);
        assert_eq!(
            err(&root, "/outdir/secret.txt", &DEFAULT),
            PathError::Forbidden
        );
        let r = resolve(&root, "/outdir", &FOLLOW).unwrap();
        assert!(r.is_dir());
        assert!(r.is_symlink);
        assert_eq!(r.rel, "/outdir/");
        let r = resolve(&root, "/outdir/secret.txt", &FOLLOW).unwrap();
        assert!(!r.is_symlink);
        assert_eq!(r.rel, "/outdir/secret.txt");
    }

    #[test]
    fn symlink_loop_and_dangling() {
        let (_d, _o, root) = linked();
        for opts in [DEFAULT, FOLLOW] {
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
        assert!(resolve(&root, "/outdir", &FOLLOW).is_ok());
        assert_eq!(
            resolve_new(&root, "/outdir", "x.txt"),
            Err(PathError::Forbidden)
        );
    }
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
    for opts in [DEFAULT, DOTS, FOLLOW] {
        check_file_root(&root, &opts);
    }
    let both = ResolveOpts {
        allow_dotfiles: true,
        follow_external_symlinks: true,
    };
    check_file_root(&root, &both);
}

#[test]
fn file_root_with_a_dotfile_name_resolves_without_dotfiles() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(".secret"), "s").unwrap();
    fs::write(dir.path().join("other"), "o").unwrap();
    let root = Root::new(dir.path().join(".secret")).unwrap();
    assert_eq!(root.file.as_deref(), Some(".secret"));
    for p in ["/", "/.secret"] {
        let r = resolve(&root, p, &DEFAULT).unwrap();
        assert_eq!(r.rel, "/.secret");
        assert_eq!(r.fs_path, root.canon);
    }
    assert_eq!(err(&root, "/other", &DEFAULT), PathError::NotFound);
}

#[test]
fn file_root_name_with_special_characters() {
    let (_d, root) = file_root("héllo wörld #1%.txt");
    let r = resolve(&root, "/h%C3%A9llo%20w%C3%B6rld%20%231%25.txt", &DEFAULT).unwrap();
    assert_eq!(r.rel, "/héllo wörld #1%.txt");
    assert_eq!(err(&root, "/h%25C3%25A9llo", &DEFAULT), PathError::NotFound);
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
        let r = resolve(&root, p, &DEFAULT).unwrap();
        assert_eq!(r.rel, "/link.txt");
        assert_eq!(
            r.fs_path,
            fs::canonicalize(dir.path().join("real.txt")).unwrap()
        );
        assert!(!r.is_symlink);
    }
    for p in ["/real.txt", "/other.txt"] {
        assert_eq!(err(&root, p, &FOLLOW), PathError::NotFound, "{p:?}");
    }
}

#[test]
fn file_root_gone_after_startup_is_not_found() {
    let (dir, root) = file_root("name");
    fs::remove_file(dir.path().join("name")).unwrap();
    assert_eq!(err(&root, "/", &DEFAULT), PathError::NotFound);
    assert_eq!(err(&root, "/name", &DEFAULT), PathError::NotFound);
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
