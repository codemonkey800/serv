//! `POST move {path, dest}`: an entry goes into another folder, keeping its name and never
//! replacing anything.

use std::fs;
use std::io;
use std::path::{Component, Path};

use percent_encoding::percent_decode_str;

use super::{Ctx, WriteError, WriteResult, locate, sync_dir};
use crate::access::Op;
use crate::api::list::Entry;
use crate::safe_path::{self, PathError};

const CLASH: &str = "the destination already has that name";
const INTO_ITSELF: &str = "a folder can't be moved into itself";
const THROUGH_ITSELF: &str = "dest can't be the entry being moved, or inside it";

/// The request path as decoded, non-empty segments. `.` and `..` stay, so they never match.
fn segments(url_path: &str) -> Option<Vec<String>> {
    url_path
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|s| {
            percent_decode_str(s)
                .decode_utf8()
                .ok()
                .map(|c| c.into_owned())
        })
        .collect()
}

/// Whether the folder at `dest` is `path` itself or somewhere below it, going by the requested
/// names alone. This catches a `dest` that reaches the source through the symlink being moved,
/// which would name a path that no longer exists once the link has moved.
fn dest_passes_through(path: &str, dest: &str) -> bool {
    match (segments(path), segments(dest)) {
        (Some(p), Some(d)) => !p.is_empty() && d.starts_with(&p),
        _ => false,
    }
}

/// Whether a relative link `target`, placed in the folder `dir` (a path below the canonical
/// root), would leave the root. Purely lexical: it counts `..` against the depth of `dir`
/// and ignores links met along the way. An absolute target isn't judged here.
fn escapes_root(root: &Path, dir: &Path, target: &Path) -> bool {
    let Ok(below) = dir.strip_prefix(root) else {
        return true;
    };
    let mut depth = below.components().count();
    for c in target.components() {
        match c {
            Component::ParentDir => match depth.checked_sub(1) {
                Some(d) => depth = d,
                None => return true,
            },
            Component::Normal(_) => depth += 1,
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
        }
    }
    false
}

/// Whether `dest` without its trailing slashes resolves to something that isn't a folder.
fn names_a_file(ctx: &Ctx, dest: &str) -> bool {
    let trimmed = dest.trim_end_matches('/');
    dest.ends_with('/')
        && !trimmed.is_empty()
        && safe_path::resolve(&ctx.root, trimmed, &ctx.opts()).is_ok_and(|d| !d.is_dir())
}

/// Moves `path` into the folder `dest`. Like [`super::rename`] it checks that the name is free
/// and then renames, so a clash is a conflict and nothing is overwritten. The source is found
/// without following its last component, so a symlink moves as the link itself; `dest` is
/// resolved with the follow flag off, so it can't lead out of the root.
pub fn move_entry(ctx: &Ctx, path: &str, dest: &str) -> WriteResult<Entry> {
    // `rename` must hold where the entry is and where it goes, as asked and for real, so a
    // folder limit can't be dodged by moving. A folder with its own rule stays put.
    let src = locate(ctx, Op::Rename, path)?;
    ctx.check_pinned(&src)?;
    let asked_dest = safe_path::asked(dest, &ctx.names)?;
    ctx.check_asked(Op::Rename, &asked_dest)?;
    let dir = match safe_path::resolve(&ctx.root, dest, &ctx.opts()) {
        Ok(d) => d,
        // `/file.txt/` is a file named as a folder: the same 400 as `/file.txt`.
        Err(PathError::NotFound) if names_a_file(ctx, dest) => {
            return Err(WriteError::BadRequest("dest must be a folder"));
        }
        Err(e) => return Err(e.into()),
    };
    if !dir.is_dir() {
        return Err(WriteError::BadRequest("dest must be a folder"));
    }
    ctx.check_real(Op::Rename, &asked_dest, &ctx.real_of(&dir)?)?;
    if dest_passes_through(path, dest) {
        return Err(WriteError::BadRequest(THROUGH_ITSELF));
    }
    // A relative link keeps its text when it moves, so it may now point somewhere else. Refuse a
    // move that would aim it out of the root. Links inside a moved folder aren't checked.
    if src.lmeta.file_type().is_symlink()
        && let Ok(link) = fs::read_link(&src.path)
        && link.is_relative()
        && escapes_root(&ctx.root.canon, &dir.fs_path, &link)
    {
        return Err(WriteError::Path(PathError::Forbidden));
    }
    // A real folder only: a link to a folder moves as a link and holds nothing.
    if src.lmeta.is_dir() {
        let canon = fs::canonicalize(&src.path)?;
        if dir.fs_path.starts_with(&canon) {
            return Err(WriteError::BadRequest(INTO_ITSELF));
        }
    }
    if dir.fs_path == src.parent.fs_path {
        return Err(WriteError::Conflict("already in that folder"));
    }
    let target = dir.fs_path.join(&src.name);
    match fs::symlink_metadata(&target) {
        Ok(_) => return Err(WriteError::Conflict(CLASH)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    fs::rename(&src.path, &target).map_err(|e| match e.kind() {
        io::ErrorKind::CrossesDevices => WriteError::BadRequest("can't move between filesystems"),
        // A folder that appeared at the target since the check above.
        io::ErrorKind::DirectoryNotEmpty => WriteError::Conflict(CLASH),
        // The kernel's own refusal of a folder into itself: a backstop for the check above.
        io::ErrorKind::InvalidInput => WriteError::BadRequest(INTO_ITSELF),
        _ => e.into(),
    })?;
    sync_dir(&target);
    sync_dir(&src.path);
    ctx.entry(&dir.rel, &src.name, &target)
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use super::*;
    use crate::access::{Access, Caller, Ops};
    use crate::names::NameFilter;
    use crate::safe_path::{PathError, Root};

    fn ctx_for(dir: &Path, dotfiles: bool, follow_external: bool) -> Ctx {
        Ctx {
            root: Arc::new(Root::new(dir).unwrap()),
            access: Arc::new(Access::from_flags(Ops::WRITE, &[], false)),
            caller: Caller::Anonymous,
            names: Arc::new(NameFilter::new(dotfiles, &[]).unwrap()),
            show_dir: true,
            follow_external,
            mimetypes: None,
            upload_mode: None,
            sibling_exts: Vec::new(),
            webdav: false,
        }
    }

    /// A temp root, with the usual policy.
    fn setup() -> (tempfile::TempDir, Ctx) {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = ctx_for(tmp.path(), true, false);
        (tmp, ctx)
    }

    fn mkdir(root: &Path, rel: &str) {
        fs::create_dir_all(root.join(rel)).unwrap();
    }

    fn write(root: &Path, rel: &str, body: &str) {
        fs::write(root.join(rel), body).unwrap();
    }

    fn read(root: &Path, rel: &str) -> String {
        fs::read_to_string(root.join(rel)).unwrap()
    }

    #[test]
    fn a_file_moves_into_a_folder() {
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "d");
        write(tmp.path(), "a.txt", "hello");
        let e = move_entry(&ctx, "/a.txt", "/d/").unwrap();
        assert_eq!(e.path, "/d/a.txt");
        assert_eq!(e.name, "a.txt");
        assert!(!e.is_dir);
        assert!(!tmp.path().join("a.txt").exists());
        assert_eq!(read(tmp.path(), "d/a.txt"), "hello");
    }

    #[test]
    fn a_folder_moves_with_its_children() {
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "src/inner");
        mkdir(tmp.path(), "dst");
        write(tmp.path(), "src/one.txt", "1");
        write(tmp.path(), "src/inner/two.txt", "2");
        let e = move_entry(&ctx, "/src/", "/dst/").unwrap();
        assert_eq!(e.path, "/dst/src/");
        assert!(e.is_dir);
        assert!(!tmp.path().join("src").exists());
        assert_eq!(read(tmp.path(), "dst/src/one.txt"), "1");
        assert_eq!(read(tmp.path(), "dst/src/inner/two.txt"), "2");
    }

    #[test]
    fn an_entry_moves_into_the_root() {
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "d");
        write(tmp.path(), "d/a.txt", "x");
        let e = move_entry(&ctx, "/d/a.txt", "/").unwrap();
        assert_eq!(e.path, "/a.txt");
        assert_eq!(read(tmp.path(), "a.txt"), "x");
        assert!(!tmp.path().join("d/a.txt").exists());
    }

    #[test]
    fn dest_works_with_and_without_a_trailing_slash() {
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "d");
        write(tmp.path(), "a.txt", "a");
        write(tmp.path(), "b.txt", "b");
        assert_eq!(move_entry(&ctx, "/a.txt", "/d").unwrap().path, "/d/a.txt");
        assert_eq!(move_entry(&ctx, "/b.txt", "/d/").unwrap().path, "/d/b.txt");
    }

    #[test]
    fn a_percent_encoded_name_with_a_space_moves() {
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "my dir");
        write(tmp.path(), "a b.txt", "x");
        let e = move_entry(&ctx, "/a%20b.txt", "/my%20dir/").unwrap();
        assert_eq!(e.name, "a b.txt");
        assert_eq!(e.path, "/my dir/a b.txt");
        assert_eq!(read(tmp.path(), "my dir/a b.txt"), "x");
    }

    #[test]
    fn a_clash_with_a_file_is_a_conflict() {
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "d");
        write(tmp.path(), "a.txt", "new");
        write(tmp.path(), "d/a.txt", "old");
        let err = move_entry(&ctx, "/a.txt", "/d/").unwrap_err();
        assert!(matches!(err, WriteError::Conflict(_)), "{err:?}");
        assert_eq!(read(tmp.path(), "a.txt"), "new");
        assert_eq!(read(tmp.path(), "d/a.txt"), "old");
    }

    #[test]
    fn a_clash_with_a_folder_is_a_conflict() {
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "d/x");
        mkdir(tmp.path(), "x");
        write(tmp.path(), "x/mine.txt", "m");
        write(tmp.path(), "d/x/theirs.txt", "t");
        // The same name for a folder (moved) and for a file (moving onto a folder).
        let err = move_entry(&ctx, "/x/", "/d/").unwrap_err();
        assert!(matches!(err, WriteError::Conflict(_)), "{err:?}");
        write(tmp.path(), "y", "file");
        mkdir(tmp.path(), "d/y");
        let err = move_entry(&ctx, "/y", "/d/").unwrap_err();
        assert!(matches!(err, WriteError::Conflict(_)), "{err:?}");
        assert_eq!(read(tmp.path(), "x/mine.txt"), "m");
        assert_eq!(read(tmp.path(), "d/x/theirs.txt"), "t");
        assert_eq!(read(tmp.path(), "y"), "file");
        assert!(tmp.path().join("d/y").is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn a_clash_with_a_symlink_is_a_conflict() {
        use std::os::unix::fs::symlink;
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "d");
        write(tmp.path(), "a.txt", "new");
        write(tmp.path(), "real", "real");
        symlink("../real", tmp.path().join("d/a.txt")).unwrap();
        // A broken link holds the name too.
        write(tmp.path(), "b.txt", "b");
        symlink("nowhere", tmp.path().join("d/b.txt")).unwrap();
        for p in ["/a.txt", "/b.txt"] {
            let err = move_entry(&ctx, p, "/d/").unwrap_err();
            assert!(matches!(err, WriteError::Conflict(_)), "{p}: {err:?}");
        }
        assert_eq!(read(tmp.path(), "a.txt"), "new");
        assert_eq!(read(tmp.path(), "b.txt"), "b");
        assert_eq!(read(tmp.path(), "real"), "real");
        assert!(
            fs::symlink_metadata(tmp.path().join("d/a.txt"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[test]
    fn the_same_folder_is_a_conflict() {
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "d/sub");
        write(tmp.path(), "d/a.txt", "a");
        write(tmp.path(), "top.txt", "t");
        for (p, dest) in [
            ("/d/a.txt", "/d/"),
            ("/d/a.txt", "/d"),
            ("/top.txt", "/"),
            ("/d/sub/", "/d/"),
        ] {
            let err = move_entry(&ctx, p, dest).unwrap_err();
            assert!(
                matches!(err, WriteError::Conflict(_)),
                "{p} {dest}: {err:?}"
            );
        }
        assert_eq!(read(tmp.path(), "d/a.txt"), "a");
        assert!(tmp.path().join("d/sub").is_dir());
    }

    #[test]
    fn a_folder_cannot_go_into_itself_or_its_subtree() {
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "a/b/c/d");
        write(tmp.path(), "a/b/c/d/f.txt", "f");
        for dest in ["/a/", "/a", "/a/b/", "/a/b/c/d/"] {
            let err = move_entry(&ctx, "/a/", dest).unwrap_err();
            assert!(matches!(err, WriteError::BadRequest(_)), "{dest}: {err:?}");
        }
        assert_eq!(read(tmp.path(), "a/b/c/d/f.txt"), "f");
        assert!(!tmp.path().join("a/a").exists());
    }

    #[test]
    fn a_folder_goes_into_a_sibling_that_shares_its_name_prefix() {
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "a");
        mkdir(tmp.path(), "ab");
        write(tmp.path(), "a/f.txt", "f");
        let e = move_entry(&ctx, "/a/", "/ab/").unwrap();
        assert_eq!(e.path, "/ab/a/");
        assert_eq!(read(tmp.path(), "ab/a/f.txt"), "f");
    }

    #[test]
    fn the_root_cannot_be_moved() {
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "d");
        for p in ["/", ""] {
            let err = move_entry(&ctx, p, "/d/").unwrap_err();
            assert!(matches!(err, WriteError::BadRequest(_)), "{p:?}: {err:?}");
        }
    }

    #[test]
    fn a_missing_source_or_dest_is_not_found() {
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "d");
        write(tmp.path(), "a.txt", "a");
        let err = move_entry(&ctx, "/nope.txt", "/d/").unwrap_err();
        assert!(
            matches!(err, WriteError::Path(PathError::NotFound)),
            "{err:?}"
        );
        let err = move_entry(&ctx, "/a.txt", "/nope/").unwrap_err();
        assert!(
            matches!(err, WriteError::Path(PathError::NotFound)),
            "{err:?}"
        );
        assert_eq!(read(tmp.path(), "a.txt"), "a");
    }

    #[test]
    fn a_file_as_dest_is_a_bad_request() {
        let (tmp, ctx) = setup();
        write(tmp.path(), "a.txt", "a");
        write(tmp.path(), "b.txt", "b");
        let err = move_entry(&ctx, "/a.txt", "/b.txt").unwrap_err();
        assert!(matches!(err, WriteError::BadRequest(_)), "{err:?}");
        assert_eq!(read(tmp.path(), "a.txt"), "a");
        assert_eq!(read(tmp.path(), "b.txt"), "b");
    }

    #[test]
    fn no_dotfiles_hides_dot_sources_and_dot_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = ctx_for(tmp.path(), false, false);
        mkdir(tmp.path(), "d");
        mkdir(tmp.path(), ".hidden");
        write(tmp.path(), ".secret", "s");
        write(tmp.path(), "a.txt", "a");
        let err = move_entry(&ctx, "/.secret", "/d/").unwrap_err();
        assert!(
            matches!(err, WriteError::Path(PathError::NotFound)),
            "{err:?}"
        );
        let err = move_entry(&ctx, "/a.txt", "/.hidden/").unwrap_err();
        assert!(
            matches!(err, WriteError::Path(PathError::NotFound)),
            "{err:?}"
        );
        assert_eq!(read(tmp.path(), ".secret"), "s");
        assert_eq!(read(tmp.path(), "a.txt"), "a");
        assert!(!tmp.path().join(".hidden/a.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_moves_as_the_link() {
        use std::os::unix::fs::symlink;
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "d");
        mkdir(tmp.path(), "real_dir");
        write(tmp.path(), "real.txt", "r");
        write(tmp.path(), "real_dir/in.txt", "i");
        symlink("real.txt", tmp.path().join("file_link")).unwrap();
        symlink("real_dir", tmp.path().join("dir_link")).unwrap();

        let e = move_entry(&ctx, "/file_link", "/d/").unwrap();
        assert!(e.is_symlink);
        assert_eq!(e.path, "/d/file_link");
        let e = move_entry(&ctx, "/dir_link/", "/d/").unwrap();
        assert!(e.is_symlink);

        for name in ["file_link", "dir_link"] {
            assert!(!tmp.path().join(name).exists());
            assert!(
                fs::symlink_metadata(tmp.path().join("d").join(name))
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
        }
        assert_eq!(read(tmp.path(), "real.txt"), "r");
        assert_eq!(read(tmp.path(), "real_dir/in.txt"), "i");
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_into_a_link_to_its_own_subtree_is_refused() {
        use std::os::unix::fs::symlink;
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "a/b");
        write(tmp.path(), "a/b/f.txt", "f");
        symlink("a/b", tmp.path().join("shortcut")).unwrap();
        let err = move_entry(&ctx, "/a/", "/shortcut/").unwrap_err();
        assert!(matches!(err, WriteError::BadRequest(_)), "{err:?}");
        assert_eq!(read(tmp.path(), "a/b/f.txt"), "f");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_folder_as_dest_lands_in_the_real_folder() {
        use std::os::unix::fs::symlink;
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "real");
        write(tmp.path(), "a.txt", "a");
        symlink("real", tmp.path().join("alias")).unwrap();
        let e = move_entry(&ctx, "/a.txt", "/alias/").unwrap();
        // The response names the path as requested, like mkdir and upload do.
        assert_eq!(e.path, "/alias/a.txt");
        assert_eq!(read(tmp.path(), "real/a.txt"), "a");
        assert!(!tmp.path().join("a.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn dest_through_a_link_out_of_the_root_is_forbidden() {
        use std::os::unix::fs::symlink;
        let outside = tempfile::tempdir().unwrap();
        write(outside.path(), "keep.txt", "k");
        let tmp = tempfile::tempdir().unwrap();
        write(tmp.path(), "a.txt", "a");
        symlink(outside.path(), tmp.path().join("out")).unwrap();
        for follow in [false, true] {
            let ctx = ctx_for(tmp.path(), true, follow);
            let err = move_entry(&ctx, "/a.txt", "/out/").unwrap_err();
            assert!(
                matches!(err, WriteError::Path(PathError::Forbidden)),
                "follow={follow}: {err:?}"
            );
            assert_eq!(read(tmp.path(), "a.txt"), "a");
            assert!(!outside.path().join("a.txt").exists());
            assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 1);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_relative_link_that_would_leave_the_root_is_forbidden() {
        use std::os::unix::fs::symlink;
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "a/b");
        mkdir(tmp.path(), "a/deep/er");
        // `up` reaches the root from `a/b`, but would reach past it from `/`.
        symlink("..", tmp.path().join("a/b/up")).unwrap();
        symlink("../..", tmp.path().join("a/b/top")).unwrap();
        let err = move_entry(&ctx, "/a/b/up", "/").unwrap_err();
        assert!(
            matches!(err, WriteError::Path(PathError::Forbidden)),
            "{err:?}"
        );
        // Still in place, and still moving where it stays inside.
        assert!(fs::symlink_metadata(tmp.path().join("a/b/up")).is_ok());
        assert!(!tmp.path().join("up").exists());
        let e = move_entry(&ctx, "/a/b/top", "/a/deep/er/").unwrap();
        assert_eq!(e.path, "/a/deep/er/top/");
        let e = move_entry(&ctx, "/a/b/up", "/a/deep/").unwrap();
        assert!(e.is_symlink);
    }

    #[test]
    fn escapes_root_counts_dots_against_the_depth() {
        let root = Path::new("/r");
        let at = |dir: &str, t: &str| escapes_root(root, Path::new(dir), Path::new(t));
        assert!(at("/r", ".."));
        assert!(at("/r/a", "../.."));
        assert!(at("/r/a", "b/../../.."));
        assert!(!at("/r/a", ".."));
        assert!(!at("/r/a/b", "../../x"));
        assert!(!at("/r", "x/../y"));
        assert!(!at("/r", "./a"));
    }

    #[cfg(unix)]
    #[test]
    fn dest_reached_through_the_moved_link_is_refused() {
        use std::os::unix::fs::symlink;
        let (tmp, ctx) = setup();
        mkdir(tmp.path(), "real/inner");
        symlink("real", tmp.path().join("link2")).unwrap();
        for dest in ["/link2/", "/link2", "/link2/inner/", "/link2/./inner"] {
            let err = move_entry(&ctx, "/link2", dest).unwrap_err();
            assert!(matches!(err, WriteError::BadRequest(_)), "{dest}: {err:?}");
        }
        assert!(fs::symlink_metadata(tmp.path().join("link2")).is_ok());
        assert!(!tmp.path().join("real/link2").exists());
    }

    #[test]
    fn a_file_named_as_a_folder_is_a_bad_request() {
        let (tmp, ctx) = setup();
        write(tmp.path(), "a.txt", "a");
        write(tmp.path(), "b.txt", "b");
        for dest in ["/b.txt", "/b.txt/"] {
            let err = move_entry(&ctx, "/a.txt", dest).unwrap_err();
            assert!(matches!(err, WriteError::BadRequest(_)), "{dest}: {err:?}");
        }
        // A name that doesn't exist is still not found.
        let err = move_entry(&ctx, "/a.txt", "/nope.txt/").unwrap_err();
        assert!(
            matches!(err, WriteError::Path(PathError::NotFound)),
            "{err:?}"
        );
    }
}
