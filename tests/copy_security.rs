//! `POST /__serv/api/fs/copy` treated as an attack surface. Every server here serves
//! `<tmp>/root`, so `<tmp>` shows whether anything landed outside the root. Every case checks
//! the answer and what is on disk, and no answer may name `<tmp>` or hold the bytes of the file
//! beside the root. The per-folder rules are in `tests/rules/write.rs`, and the sweeps over all
//! write routes are in `security.rs`, `layers.rs`, `prefix.rs` and `single_file.rs`.

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use common::{TestServer, spawn};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use serv::access::Op;
use serv::config::Config;

const SENTINEL: &str = "SERV-SENTINEL-outside-the-root";
const URL: &str = "/__serv/api/fs/copy";
const TAKEN: &str = "the name is taken in the destination";
const ITSELF: &str = "can't copy a folder into itself";

struct Fx {
    ts: TestServer,
    /// The canonical temp folder that holds `root/` and `sentinel.txt`.
    outer: PathBuf,
    root: PathBuf,
}

/// A server on `<tmp>/root` with the config `f` leaves, and no write flag of its own.
async fn server(f: impl FnOnce(&mut Config)) -> Fx {
    let ts = spawn(|c| {
        let root = c.root.join("root");
        std::fs::create_dir(&root).expect("create root");
        c.root = root;
        f(c);
    })
    .await;
    let outer = std::fs::canonicalize(ts.root.path()).expect("canonical outer");
    std::fs::write(outer.join("sentinel.txt"), SENTINEL).expect("sentinel");
    let root = outer.join("root");
    Fx { ts, outer, root }
}

async fn writable() -> Fx {
    server(|c| c.write = true).await
}

impl Fx {
    fn write(&self, rel: &str, bytes: &str) {
        let path = self.root.join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("create parent");
        std::fs::write(path, bytes).expect("write");
    }

    fn mkdir(&self, rel: &str) {
        std::fs::create_dir_all(self.root.join(rel)).expect("mkdir");
    }

    #[cfg(unix)]
    fn link(&self, target: impl AsRef<Path>, rel: &str) {
        std::os::unix::fs::symlink(target, self.root.join(rel)).expect("symlink");
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.root.join(rel)).expect(rel)
    }

    /// Whether anything, a dangling link included, is at `rel`.
    fn has(&self, rel: &str) -> bool {
        std::fs::symlink_metadata(self.root.join(rel)).is_ok()
    }

    /// Everything under the temp folder, the root and what is beside it.
    fn tree(&self) -> Tree {
        tree(&self.outer)
    }

    fn request(&self) -> reqwest::RequestBuilder {
        self.ts
            .client
            .request(Method::POST, self.ts.at(URL))
            .header("X-Serv-Write", "1")
    }

    /// Sends `req`, and checks that the answer names nothing outside the root.
    async fn answer(&self, req: reqwest::RequestBuilder) -> (StatusCode, Value) {
        self.try_answer(req).await.expect("POST")
    }

    /// Like `answer`, for a body the server refuses without reading it all. The connection can
    /// then drop before the reply is read, which is not a failure: see `common::assert_refused`.
    async fn try_answer(
        &self,
        req: reqwest::RequestBuilder,
    ) -> reqwest::Result<(StatusCode, Value)> {
        let res = tokio::time::timeout(Duration::from_secs(30), req.send())
            .await
            .expect("the copy returns")?;
        let status = res.status();
        let text = res.text().await?;
        let outer = self.outer.to_string_lossy();
        assert!(!text.contains(outer.as_ref()), "a real path: {text}");
        assert!(!text.contains(SENTINEL), "outside bytes: {text}");
        let body = serde_json::from_str(&text).unwrap_or(Value::Null);
        Ok((status, body))
    }

    async fn copy(&self, body: Value) -> (StatusCode, Value) {
        self.answer(self.request().json(&body)).await
    }

    /// A copy that works, answered 200.
    async fn ok(&self, body: Value) -> Value {
        let (status, v) = self.copy(body.clone()).await;
        assert_eq!(status, StatusCode::OK, "{body}: {v}");
        v
    }

    /// A copy that is refused with `status` and changes nothing. Returns the message.
    async fn refused(&self, body: Value, status: StatusCode) -> String {
        let before = self.tree();
        let (got, v) = self.copy(body.clone()).await;
        assert_eq!(got, status, "{body}: {v}");
        assert_eq!(self.tree(), before, "{body} changed the disk");
        v["message"].as_str().unwrap_or_default().to_owned()
    }
}

/// What is at each path: its kind, its bytes (a link's target) and the time of the last change.
type Tree = BTreeMap<PathBuf, (&'static str, Vec<u8>, Option<SystemTime>)>;

/// Like `common::snapshot`, but a link is the link itself, so a dangling one can be in the tree.
fn tree(dir: &Path) -> Tree {
    let mut out = BTreeMap::new();
    let mut paths = vec![dir.to_path_buf()];
    while let Some(path) = paths.pop() {
        let meta = std::fs::symlink_metadata(&path).expect("stat");
        let (kind, bytes) = if meta.is_symlink() {
            let target = std::fs::read_link(&path).expect("read link");
            ("link", target.to_string_lossy().into_owned().into_bytes())
        } else if meta.is_dir() {
            if let Ok(entries) = std::fs::read_dir(&path) {
                paths.extend(entries.map(|e| e.expect("entry").path()));
            }
            ("dir", Vec::new())
        } else if meta.is_file() {
            ("file", std::fs::read(&path).unwrap_or_default())
        } else {
            ("other", Vec::new())
        };
        out.insert(path, (kind, bytes, meta.modified().ok()));
    }
    out
}

/// The names below `dir`, relative to it, with `/` between the parts.
fn names_below(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = tree(dir)
        .into_keys()
        .filter_map(|p| {
            let rel = p.strip_prefix(dir).ok()?;
            let rel = rel.to_string_lossy().replace('\\', "/");
            (!rel.is_empty()).then_some(rel)
        })
        .collect();
    out.sort();
    out
}

// ---------------------------------------------------------------------------------------
// Path traversal
// ---------------------------------------------------------------------------------------

/// `path` and `dest` values that try to leave the root. They travel in the JSON body, so no
/// client tidies them up on the way.
fn traversal(outer: &Path) -> Vec<String> {
    let abs = outer.join("sentinel.txt").to_string_lossy().into_owned();
    let mut out: Vec<String> = [
        "..",
        "../",
        "../sentinel.txt",
        "/../sentinel.txt",
        "/../../sentinel.txt",
        "/d/../../sentinel.txt",
        "/%2e%2e/sentinel.txt",
        "/%2E%2E/",
        "/.%2e/sentinel.txt",
        "/%2e./sentinel.txt",
        "/..%2fsentinel.txt",
        "/..%2F",
        "/%2e%2e%2fsentinel.txt",
        "%2f..%2fsentinel.txt",
        "/..%5csentinel.txt",
        "/..%5C..%5Csentinel.txt",
        "/..\\sentinel.txt",
        "\\..\\sentinel.txt",
        "/a\0",
        "/a%00",
        "/a.txt%00.png",
        "/d/%00/..",
        "/%252e%252e/sentinel.txt",
        "/%252e%252e/",
        "/..%252fsentinel.txt",
        "//etc/passwd",
        "//..//sentinel.txt",
        "/%ff",
    ]
    .map(String::from)
    .to_vec();
    out.push(abs.clone());
    out.push(format!("/{abs}"));
    out.push(utf8_percent_encode(&abs, NON_ALPHANUMERIC).to_string());
    out
}

#[tokio::test]
async fn traversal_in_path_or_dest_copies_nothing() {
    let fx = writable().await;
    fx.write("a.txt", "a");
    fx.write("src/b.txt", "b");
    fx.mkdir("d");
    let before = fx.tree();
    for payload in traversal(&fx.outer) {
        for body in [
            json!({"path": payload, "dest": "/d"}),
            json!({"path": "/a.txt", "dest": payload}),
            json!({"path": "/src", "dest": payload}),
            json!({"path": "/src", "dest": payload, "onConflict": "rename"}),
        ] {
            let (status, v) = fx.copy(body.clone()).await;
            assert!(
                matches!(status.as_u16(), 400 | 403 | 404),
                "{body}: {status} {v}"
            );
        }
    }
    assert_eq!(fx.tree(), before);
    // The same shapes with honest values copy, so the refusals above are about the values.
    fx.ok(json!({"path": "//a.txt", "dest": "//d//"})).await;
    assert_eq!(fx.read("d/a.txt"), "a");
}

#[tokio::test]
async fn a_new_name_that_is_not_one_plain_name_is_400() {
    let fx = writable().await;
    fx.write("a.txt", "a");
    fx.write("src/b.txt", "b");
    fx.mkdir("d");
    let abs = fx.outer.join("planted").to_string_lossy().into_owned();
    let too_long = "a".repeat(256);
    let too_many_bytes = "é".repeat(128);
    for name in [
        "",
        ".",
        "..",
        "/",
        "x/y",
        "../x",
        "../sentinel.txt",
        "../src/x",
        "x/",
        "/x",
        "x\\y",
        "..\\x",
        "a\0b",
        "a\nb",
        "a\rb",
        "a\tb",
        "a\u{7f}",
        &abs,
        &too_long,
        &too_many_bytes,
    ] {
        for path in ["/a.txt", "/src"] {
            for on_conflict in ["fail", "rename"] {
                let body = json!({
                    "path": path, "dest": "/d", "newName": name, "onConflict": on_conflict,
                });
                fx.refused(body, StatusCode::BAD_REQUEST).await;
            }
        }
    }
    // 255 bytes is a name.
    let longest = "a".repeat(255);
    fx.ok(json!({"path": "/a.txt", "dest": "/d", "newName": longest}))
        .await;
    // Numbering it would pass the limit.
    let body = json!({
        "path": "/a.txt", "dest": "/d", "newName": longest, "onConflict": "rename",
    });
    fx.refused(body, StatusCode::BAD_REQUEST).await;
}

#[tokio::test]
async fn percent_text_in_a_new_name_is_a_literal_name() {
    let fx = writable().await;
    fx.write("src/sub/b.txt", "b");
    fx.mkdir("d");
    for name in ["%2e%2e", "%2E%2E%2F", "..%2f..%2fx", "a%00b", "%5c"] {
        let v = fx
            .ok(json!({"path": "/src", "dest": "/d", "newName": name}))
            .await;
        assert_eq!(v["entry"]["name"], name);
        assert_eq!(v["failed"], json!([]), "{name}");
        // The files below went into that folder, and nowhere a second decoding would lead.
        assert_eq!(fx.read(&format!("d/{name}/sub/b.txt")), "b", "{name}");
    }
    assert_eq!(
        names_below(&fx.outer)
            .iter()
            .filter(|p| !p.starts_with("root/"))
            .collect::<Vec<_>>(),
        ["root", "sentinel.txt"]
    );
}

// ---------------------------------------------------------------------------------------
// Reserved names
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn nothing_is_made_under_a_name_serv_reserves() {
    let fx = server(|c| {
        c.write = true;
        c.webdav = true;
    })
    .await;
    fx.write("a.txt", "a");
    fx.write("src/b.txt", "b");
    fx.mkdir("d");
    for path in ["/a.txt", "/src"] {
        for name in [
            "__serv",
            "__SERV",
            "dav",
            "DAV",
            ".serv-trash",
            ".Serv-Trash",
            ".serv-upload-x.part",
            ".SERV-UPLOAD-1.PART",
        ] {
            for on_conflict in ["fail", "rename"] {
                let body = json!({
                    "path": path, "dest": "/", "newName": name, "onConflict": on_conflict,
                });
                fx.refused(body, StatusCode::FORBIDDEN).await;
            }
        }
        // Trash and part names are reserved at any depth.
        for name in [".serv-trash", ".SERV-TRASH", ".serv-upload-x.part"] {
            let body = json!({"path": path, "dest": "/d", "newName": name});
            fx.refused(body, StatusCode::FORBIDDEN).await;
        }
    }
    // Folders of those names that are really there, as a destination.
    for folder in [
        "__serv",
        "dav",
        ".serv-trash",
        "d/.serv-trash",
        ".serv-upload-x.part",
    ] {
        fx.mkdir(folder);
    }
    for (dest, status) in [
        ("/__serv", StatusCode::FORBIDDEN),
        ("/__serv/", StatusCode::FORBIDDEN),
        ("/%5F%5Fserv", StatusCode::FORBIDDEN),
        ("/__SERV", StatusCode::NOT_FOUND),
        ("/dav", StatusCode::FORBIDDEN),
        ("/.serv-trash", StatusCode::NOT_FOUND),
        ("/.SERV-TRASH/", StatusCode::NOT_FOUND),
        ("/d/.serv-trash", StatusCode::NOT_FOUND),
        ("/.serv-upload-x.part/", StatusCode::NOT_FOUND),
    ] {
        for path in ["/a.txt", "/src"] {
            let before = fx.tree();
            let (got, v) = fx.copy(json!({"path": path, "dest": dest})).await;
            // `/__SERV` is another folder than `__serv` here, and it isn't there. A filesystem
            // that folds case would find the folder and refuse.
            let folds = dest == "/__SERV" && got == StatusCode::FORBIDDEN;
            assert!(got == status || folds, "{path} to {dest}: {got} {v}");
            assert_eq!(fx.tree(), before, "{path} to {dest}");
        }
    }
    // Only the first segment is a route.
    fx.ok(json!({"path": "/a.txt", "dest": "/d", "newName": "__serv"}))
        .await;
    fx.ok(json!({"path": "/a.txt", "dest": "/d", "newName": "dav"}))
        .await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_into_the_trash_is_neither_a_source_nor_a_destination() {
    let fx = writable().await;
    fx.write("a.txt", "a");
    fx.write(".serv-trash/kept/old.txt", "old");
    fx.link(".serv-trash/kept", "bin");
    for body in [
        json!({"path": "/bin/old.txt", "dest": "/"}),
        json!({"path": "/bin", "dest": "/", "newName": "x"}),
        json!({"path": "/a.txt", "dest": "/bin"}),
    ] {
        fx.refused(body, StatusCode::NOT_FOUND).await;
    }
}

// ---------------------------------------------------------------------------------------
// Into itself
// ---------------------------------------------------------------------------------------

#[cfg(unix)]
#[tokio::test]
async fn a_folder_is_not_copied_into_itself_through_any_link() {
    let fx = writable().await;
    fx.write("src/sub/deeper/a.txt", "a");
    fx.write("other/o.txt", "o");
    fx.link("src/sub", "into_sub");
    fx.link("src", "alias");
    fx.link(".", "self");
    fx.link("../other", "src/out_again");
    for (path, dest) in [
        ("/src", "/src"),
        ("/src", "/src/sub"),
        ("/src", "/src/sub/deeper"),
        // A link outside the source that resolves inside it.
        ("/src", "/into_sub"),
        ("/src", "/into_sub/deeper"),
        ("/src", "/alias"),
        ("/src", "/self/src/sub"),
        // The source asked through a link, the destination by its real place.
        ("/alias/sub", "/src/sub/deeper"),
        ("/self/src", "/src/sub"),
        // Through the source and out again.
        ("/src", "/src/out_again"),
    ] {
        for on_conflict in ["fail", "rename"] {
            let body = json!({"path": path, "dest": dest, "onConflict": on_conflict});
            let message = fx.refused(body, StatusCode::BAD_REQUEST).await;
            assert_eq!(message, ITSELF, "{path} to {dest}");
        }
        // Another name doesn't help.
        let body = json!({"path": path, "dest": dest, "newName": "other-name"});
        fx.refused(body, StatusCode::BAD_REQUEST).await;
    }
}

#[tokio::test]
async fn a_duplicate_beside_the_source_copies_it_once() {
    let fx = writable().await;
    fx.write("src/a.txt", "a");
    fx.write("src/sub/b.txt", "b");
    let inside = ["a.txt", "sub", "sub/b.txt"];
    let mut dests = vec!["/"];
    #[cfg(unix)]
    {
        fx.link(".", "self");
        dests.push("/self");
    }
    for (n, dest) in dests.into_iter().enumerate() {
        let v = fx
            .ok(json!({"path": "/src", "dest": dest, "onConflict": "rename"}))
            .await;
        let name = format!("src ({})", n + 1);
        assert_eq!(v["entry"]["name"], name);
        assert_eq!(v["copied"], json!({"files": 2, "folders": 2}));
        assert_eq!(names_below(&fx.root.join(name)), inside);
    }
    assert_eq!(names_below(&fx.root.join("src")), inside);
}

// ---------------------------------------------------------------------------------------
// Never replaces
// ---------------------------------------------------------------------------------------

#[cfg(unix)]
#[tokio::test]
async fn a_taken_name_of_any_kind_is_never_replaced() {
    // Every write operation, `delete` included, and then only what a copy needs.
    for delete in [true, false] {
        let fx = server(|c| {
            c.write = delete;
            c.allow_upload = !delete;
            c.allow_mkdir = !delete;
        })
        .await;
        fx.write("srcfile", "new");
        fx.write("srcdir/new.txt", "new");
        fx.write("other.txt", "other");
        fx.write("otherdir/keep.txt", "other");
        fx.write("d/file", "old");
        fx.write("d/folder/keep.txt", "old");
        fx.link("../other.txt", "d/to_file");
        fx.link("../otherdir", "d/to_folder");
        fx.link("nowhere", "d/dangling");
        fx.link(fx.outer.join("sentinel.txt"), "d/outward");
        let names = [
            "file",
            "folder",
            "to_file",
            "to_folder",
            "dangling",
            "outward",
        ];
        let before = fx.tree();

        for name in names {
            for path in ["/srcfile", "/srcdir"] {
                let body = json!({"path": path, "dest": "/d", "newName": name});
                let message = fx.refused(body, StatusCode::CONFLICT).await;
                assert_eq!(message, TAKEN, "{path} onto {name}");
            }
        }

        for name in names {
            for (path, is_dir) in [("/srcfile", false), ("/srcdir", true)] {
                let body = json!({
                    "path": path, "dest": "/d", "newName": name, "onConflict": "rename",
                });
                // A file numbers as an upload does, which refuses a name held by a link it
                // can't follow inside the root.
                if !is_dir && matches!(name, "dangling" | "outward") {
                    fx.refused(body, StatusCode::FORBIDDEN).await;
                    continue;
                }
                let v = fx.ok(body).await;
                let got = v["entry"]["name"].as_str().expect("name");
                assert!(got.starts_with(&format!("{name} (")), "{name}: {got}");
                assert!(v["entry"].get("linkTarget").is_none(), "{v}");
            }
        }
        // Everything that was there is as it was. Only `d`, which gained entries, has a new time.
        let after = fx.tree();
        for (path, was) in &before {
            if path != &fx.root.join("d") && path != &fx.root {
                assert_eq!(after.get(path), Some(was), "{}", path.display());
            }
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn numbered_names_step_around_links() {
    let fx = writable().await;
    fx.write("srcfile", "new");
    fx.write("srcdir/new.txt", "new");
    fx.write("d/f.txt", "old");
    fx.mkdir("d/g");
    fx.link("nowhere", "d/f (1).txt");
    fx.link(fx.outer.join("sentinel.txt"), "d/f (2).txt");
    fx.link("nowhere", "d/g (1)");
    fx.link(&fx.outer, "d/g (2)");
    for (path, name, got) in [
        ("/srcfile", "f.txt", "f (3).txt"),
        ("/srcdir", "g", "g (3)"),
    ] {
        let v = fx
            .ok(json!({"path": path, "dest": "/d", "newName": name, "onConflict": "rename"}))
            .await;
        assert_eq!(v["entry"]["name"], got);
    }
    assert!(!fx.has("d/nowhere"));
    assert_eq!(
        std::fs::read_to_string(fx.outer.join("sentinel.txt")).expect("sentinel"),
        SENTINEL
    );
    assert!(!fx.outer.join("new.txt").exists());
}

// ---------------------------------------------------------------------------------------
// The guard
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn without_a_write_flag_it_is_write_disabled() {
    let fx = server(|_| {}).await;
    fx.write("a.txt", "a");
    fx.mkdir("d");
    let before = fx.tree();
    let (status, v) = fx.copy(json!({"path": "/a.txt", "dest": "/d"})).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{v}");
    assert_eq!(v["error"], "write_disabled", "{v}");
    assert_eq!(fx.tree(), before);
}

#[tokio::test]
async fn rename_delete_or_edit_alone_are_refused_before_the_body_is_read() {
    for op in ["rename", "delete", "edit"] {
        let fx = server(|c| match op {
            "rename" => c.allow_rename = true,
            "delete" => c.allow_delete = true,
            _ => c.allow_edit = true,
        })
        .await;
        fx.write("a.txt", "a");
        fx.mkdir("d");
        let before = fx.tree();
        // Reading either body would be a 400.
        let small = fx.answer(fx.request().body("not json")).await;
        let large = fx.request().body("x".repeat(70 * 1024));
        let large = fx.try_answer(large).await.ok();
        for (status, v) in std::iter::once(small).chain(large) {
            assert_eq!(status, StatusCode::FORBIDDEN, "{op}: {v}");
            assert_eq!(v["error"], "forbidden", "{op}: {v}");
            let message = v["message"].as_str().expect("message");
            assert!(message.contains("--allow-upload"), "{op}: {message}");
        }
        let (status, v) = fx.copy(json!({"path": "/a.txt", "dest": "/d"})).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{op}: {v}");
        assert_eq!(fx.tree(), before, "{op}");
    }
}

#[tokio::test]
async fn upload_alone_copies_a_file_and_not_a_folder() {
    let fx = server(|c| c.allow_upload = true).await;
    fx.write("a.txt", "a");
    fx.write("src/b.txt", "b");
    fx.mkdir("empty");
    fx.mkdir("d");
    fx.ok(json!({"path": "/a.txt", "dest": "/d"})).await;
    for path in ["/src", "/empty"] {
        let body = json!({"path": path, "dest": "/d"});
        let message = fx.refused(body, StatusCode::FORBIDDEN).await;
        assert_eq!(message, "mkdir is not allowed in /d/", "{path}");
    }
}

#[tokio::test]
async fn mkdir_alone_copies_folders_and_no_file() {
    let fx = server(|c| c.allow_mkdir = true).await;
    fx.write("a.txt", "a");
    fx.write("src/b.txt", "b");
    fx.mkdir("empty");
    fx.mkdir("d");
    fx.ok(json!({"path": "/empty", "dest": "/d"})).await;
    let body = json!({"path": "/a.txt", "dest": "/d"});
    let message = fx.refused(body, StatusCode::FORBIDDEN).await;
    assert_eq!(message, "upload is not allowed in /d/");
    let (status, v) = fx.copy(json!({"path": "/src", "dest": "/d"})).await;
    assert_eq!(status, StatusCode::MULTI_STATUS, "{v}");
    assert_eq!(v["copied"], json!({"files": 0, "folders": 1}));
    assert_eq!(v["failed"][0]["path"], "/d/src/b.txt");
    assert_eq!(
        v["failed"][0]["message"],
        "upload is not allowed in /d/src/"
    );
    assert_eq!(names_below(&fx.root.join("d/src")), Vec::<String>::new());
}

#[tokio::test]
async fn an_upload_flag_for_one_folder_opens_that_folder_only() {
    let fx = server(|c| {
        std::fs::create_dir(c.root.join("inbox")).expect("mkdir inbox");
        c.allow_dirs = vec![(Op::Upload, "inbox".into())];
    })
    .await;
    fx.write("a.txt", "a");
    fx.write("src/b.txt", "b");
    fx.mkdir("d");
    fx.ok(json!({"path": "/a.txt", "dest": "/inbox/"})).await;
    assert_eq!(fx.read("inbox/a.txt"), "a");
    for (dest, folder) in [("/", "/"), ("/d", "/d/")] {
        let body = json!({"path": "/a.txt", "dest": dest, "newName": "new.txt"});
        let message = fx.refused(body, StatusCode::FORBIDDEN).await;
        assert_eq!(message, format!("upload is not allowed in {folder}"));
    }
    let body = json!({"path": "/src", "dest": "/inbox"});
    fx.refused(body, StatusCode::FORBIDDEN).await;
}

#[tokio::test]
async fn it_needs_the_header_and_a_same_origin() {
    let fx = writable().await;
    fx.write("a.txt", "a");
    fx.mkdir("d");
    let body = json!({"path": "/a.txt", "dest": "/d"});
    let bare = || fx.ts.client.post(fx.ts.at(URL)).json(&body);
    let before = fx.tree();
    for req in [
        bare(),
        bare().header("X-Serv-Write", "0"),
        bare().header("X-Serv-Write", "true"),
        fx.request()
            .header("Origin", "http://evil.example")
            .json(&body),
        fx.request().header("Origin", "null").json(&body),
        // The right host on another port.
        fx.request()
            .header("Origin", "http://127.0.0.1:1")
            .json(&body),
    ] {
        let (status, v) = fx.answer(req).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{v}");
        assert_eq!(v["error"], "write_disabled", "{v}");
    }
    assert_eq!(fx.tree(), before);
    let same = fx.request().header("Origin", &fx.ts.url).json(&body);
    let (status, v) = fx.answer(same).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(fx.read("d/a.txt"), "a");
}

#[tokio::test]
async fn with_users_and_no_grant_to_anyone_an_anonymous_copy_is_401() {
    let fx = server(|c| {
        c.write = true;
        c.auth = vec!["alice:pw-a".into()];
    })
    .await;
    fx.write("a.txt", "a");
    fx.mkdir("d");
    let body = json!({"path": "/a.txt", "dest": "/d"});
    let before = fx.tree();
    for req in [
        fx.request().json(&body),
        fx.request().basic_auth("alice", Some("wrong")).json(&body),
        fx.request().basic_auth("bob", Some("pw-a")).json(&body),
    ] {
        let (status, v) = fx.answer(req).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{v}");
    }
    assert_eq!(fx.tree(), before);
    let req = fx.request().basic_auth("alice", Some("pw-a")).json(&body);
    let (status, v) = fx.answer(req).await;
    assert_eq!(status, StatusCode::OK, "{v}");
}

// ---------------------------------------------------------------------------------------
// Symlinks
// ---------------------------------------------------------------------------------------

/// Links to a file, a folder, nothing, and out of the root to a file and a folder.
#[cfg(unix)]
fn plant_links(fx: &Fx) {
    fx.write("a.txt", "a");
    fx.write("folder/in.txt", "in");
    fx.mkdir("d");
    std::fs::create_dir(fx.outer.join("outside")).expect("mkdir outside");
    std::fs::write(fx.outer.join("outside/secret.txt"), SENTINEL).expect("secret");
    fx.link("a.txt", "to_file");
    fx.link("folder", "to_folder");
    fx.link("nowhere", "dangling");
    fx.link(fx.outer.join("sentinel.txt"), "out_file");
    fx.link(fx.outer.join("outside"), "out_folder");
}

#[cfg(unix)]
#[tokio::test]
async fn a_symlink_source_is_refused_whatever_it_points_at() {
    for follow in [false, true] {
        let fx = server(|c| {
            c.write = true;
            c.follow_external_symlinks = follow;
        })
        .await;
        plant_links(&fx);
        for path in [
            "/to_file",
            "/to_folder",
            "/to_folder/",
            "/to_folder/.",
            "/out_file",
            "/out_folder",
        ] {
            for on_conflict in ["fail", "rename"] {
                let body = json!({"path": path, "dest": "/d", "onConflict": on_conflict});
                fx.refused(body, StatusCode::FORBIDDEN).await;
            }
        }
        // A broken link reads as missing, as it does to every read.
        let body = json!({"path": "/dangling", "dest": "/d"});
        fx.refused(body, StatusCode::NOT_FOUND).await;
    }
}

#[cfg(unix)]
#[tokio::test]
async fn nothing_is_copied_from_or_to_outside_through_a_linked_folder() {
    for follow in [false, true] {
        let fx = server(|c| {
            c.write = true;
            c.follow_external_symlinks = follow;
        })
        .await;
        plant_links(&fx);
        // With the flag, reads follow the link out. A copy still doesn't.
        let body = json!({"path": "/out_folder/secret.txt", "dest": "/d"});
        fx.refused(body, StatusCode::FORBIDDEN).await;
        for dest in ["/out_folder", "/out_folder/"] {
            for path in ["/a.txt", "/folder"] {
                for on_conflict in ["fail", "rename"] {
                    let body = json!({"path": path, "dest": dest, "onConflict": on_conflict});
                    fx.refused(body, StatusCode::FORBIDDEN).await;
                }
            }
        }
        // A missing name past the link makes nothing either.
        let before = fx.tree();
        let (status, v) = fx
            .copy(json!({"path": "/a.txt", "dest": "/out_folder/new"}))
            .await;
        assert!(
            matches!(status.as_u16(), 403 | 404),
            "follow={follow}: {status} {v}"
        );
        assert_eq!(fx.tree(), before);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn links_in_the_tree_are_never_followed() {
    for follow in [false, true] {
        let fx = server(|c| {
            c.write = true;
            c.follow_external_symlinks = follow;
        })
        .await;
        plant_links(&fx);
        fx.write("secret.txt", "TARGET-BYTES");
        fx.write("src/keep.txt", "keep");
        fx.link("../secret.txt", "src/file");
        fx.link("../folder", "src/dir");
        fx.link("..", "src/up");
        fx.link(".", "src/loop");
        fx.link("nowhere", "src/broken");
        fx.link(fx.outer.join("sentinel.txt"), "src/out_file");
        fx.link(fx.outer.join("outside"), "src/out_dir");

        let (status, v) = fx.copy(json!({"path": "/src", "dest": "/d"})).await;
        assert_eq!(status, StatusCode::MULTI_STATUS, "{v}");
        assert_eq!(v["copied"], json!({"files": 1, "folders": 1}));
        assert!(v["entry"].get("linkTarget").is_none(), "{v}");
        let mut failed: Vec<&str> = v["failed"]
            .as_array()
            .expect("failed")
            .iter()
            .map(|f| {
                assert_eq!(f["status"], 403, "{f}");
                assert_eq!(f["message"], "symlinks are not copied", "{f}");
                f["path"].as_str().expect("path")
            })
            .collect();
        failed.sort_unstable();
        // A link out of the root is listed only with the flag, and a broken one never.
        let mut listed = vec!["/src/dir", "/src/file", "/src/loop", "/src/up"];
        if follow {
            listed.extend(["/src/out_dir", "/src/out_file"]);
            listed.sort_unstable();
        }
        assert_eq!(failed, listed, "follow={follow}");
        // No link, and none of what one points at.
        assert_eq!(names_below(&fx.root.join("d/src")), ["keep.txt"]);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_fifo_is_never_opened() {
    let fx = writable().await;
    fx.write("src/a.txt", "a");
    fx.mkdir("d");
    for rel in ["pipe", "src/pipe"] {
        let made = std::process::Command::new("mkfifo")
            .arg(fx.root.join(rel))
            .status()
            .expect("mkfifo");
        assert!(made.success());
    }
    // Opening either would block until a writer came, which `answer` would time out on.
    let (status, v) = fx.copy(json!({"path": "/pipe", "dest": "/d"})).await;
    assert!(status.is_client_error(), "{status} {v}");
    assert!(!fx.has("d/pipe"));
    fx.ok(json!({"path": "/src", "dest": "/d"})).await;
    assert_eq!(names_below(&fx.root.join("d/src")), ["a.txt"]);
}

// ---------------------------------------------------------------------------------------
// Hidden
// ---------------------------------------------------------------------------------------

async fn hiding() -> Fx {
    let fx = server(|c| {
        c.write = true;
        c.dotfiles = false;
        c.hide = vec!["*.key".parse().unwrap(), "vault".parse().unwrap()];
    })
    .await;
    fx.write("a.txt", "a");
    fx.write(".env", "HIDDEN-BYTES");
    fx.write("server.key", "HIDDEN-BYTES");
    fx.write("vault/v.txt", "HIDDEN-BYTES");
    fx.write(".cfg/c.txt", "HIDDEN-BYTES");
    fx.mkdir("vault/inner");
    fx.mkdir("d");
    fx
}

#[tokio::test]
async fn a_hidden_source_or_destination_reads_as_missing() {
    let fx = hiding().await;
    for path in [
        "/.env",
        "/server.key",
        "/SERVER.KEY",
        "/vault",
        "/vault/v.txt",
        "/.cfg",
        "/.cfg/c.txt",
        "/%2eenv",
    ] {
        let body = json!({"path": path, "dest": "/d"});
        fx.refused(body, StatusCode::NOT_FOUND).await;
    }
    for dest in ["/vault", "/vault/inner", "/.cfg", "/%2ecfg/"] {
        for path in ["/a.txt", "/d"] {
            let body = json!({"path": path, "dest": dest});
            fx.refused(body, StatusCode::NOT_FOUND).await;
        }
    }
    // Nor can the copy be given a hidden name.
    for name in [".new", "new.key", "vault"] {
        for path in ["/a.txt", "/d"] {
            let body = json!({"path": path, "dest": "/", "newName": name});
            fx.refused(body, StatusCode::FORBIDDEN).await;
        }
    }
}

/// `--hide` goes by name: a link with a visible name into a hidden folder is listed and served,
/// and only its target is withheld (`docs/api.md`). A copy reads the same and no more.
#[cfg(unix)]
#[tokio::test]
async fn a_link_into_a_hidden_folder_never_names_it() {
    let fx = hiding().await;
    fx.write("vault/shown.txt", "shown");
    fx.write("src/a.txt", "a");
    fx.link("../vault", "src/door");
    fx.link("../server.key", "src/pass");
    fx.link("vault", "door");
    let res = fx.ts.get("/door/shown.txt").await;
    assert_eq!(res.status(), StatusCode::OK);

    // The links themselves are never copied, and nothing says where they lead.
    for path in ["/door", "/src/door", "/src/pass"] {
        let body = json!({"path": path, "dest": "/d"});
        let message = fx.refused(body, StatusCode::FORBIDDEN).await;
        assert_eq!(message, "symlinks can't be copied");
    }
    let (status, v) = fx.copy(json!({"path": "/src", "dest": "/d"})).await;
    assert_eq!(status, StatusCode::MULTI_STATUS, "{v}");
    assert!(!v.to_string().contains("vault"), "{v}");
    assert!(!v.to_string().contains("server.key"), "{v}");
    assert_eq!(names_below(&fx.root.join("d/src")), ["a.txt"]);
    let v = fx
        .ok(json!({"path": "/door/shown.txt", "dest": "/d"}))
        .await;
    assert!(!v.to_string().contains("vault"), "{v}");
}

#[tokio::test]
async fn hidden_and_reserved_entries_in_a_tree_are_left_out_unreported() {
    let fx = hiding().await;
    for rel in [
        "src/a.txt",
        "src/sub/b.txt",
        "src/.env",
        "src/x.key",
        "src/vault/v.txt",
        "src/sub/.cfg/c.txt",
        "src/sub/vault/v.txt",
        "src/.serv-upload-1.part",
        "src/sub/.Serv-Upload-2.PART",
        "src/.serv-trash/old.txt",
        "src/sub/.SERV-TRASH/old.txt",
    ] {
        fx.write(rel, "x");
    }
    let v = fx.ok(json!({"path": "/src", "dest": "/d"})).await;
    assert_eq!(v["copied"], json!({"files": 2, "folders": 2}));
    assert_eq!(v["failed"], json!([]));
    assert_eq!(v["stopped"], false);
    assert_eq!(
        names_below(&fx.root.join("d/src")),
        ["a.txt", "sub", "sub/b.txt"]
    );
}

#[tokio::test]
async fn dotfiles_are_copied_when_they_are_served() {
    let fx = writable().await;
    let kept = ["src/.env", "src/.cfg/c.txt", "src/.DS_Store", "src/._a"];
    for rel in kept {
        fx.write(rel, "x");
    }
    // Serv's own names are left out whatever the flags say.
    fx.write("src/.serv-upload-1.part", "x");
    fx.write("src/.serv-trash/old.txt", "x");
    fx.mkdir("d");
    let v = fx.ok(json!({"path": "/src", "dest": "/d"})).await;
    assert_eq!(v["failed"], json!([]));
    assert_eq!(
        names_below(&fx.root.join("d/src")),
        [".DS_Store", "._a", ".cfg", ".cfg/c.txt", ".env"]
    );
}

#[tokio::test]
async fn the_thumbnail_cache_is_neither_copied_nor_written() {
    let fx = server(|c| {
        c.write = true;
        c.cache_dir = c.root.join("work/cache");
    })
    .await;
    fx.write("work/a.txt", "a");
    fx.write("work/cache/thumb.bin", "CACHED");
    fx.mkdir("d");
    for body in [
        json!({"path": "/work/cache", "dest": "/d"}),
        json!({"path": "/work/cache/thumb.bin", "dest": "/d"}),
        json!({"path": "/work/a.txt", "dest": "/work/cache"}),
        json!({"path": "/d", "dest": "/work/cache"}),
    ] {
        fx.refused(body, StatusCode::NOT_FOUND).await;
    }
    let v = fx.ok(json!({"path": "/work", "dest": "/d"})).await;
    assert_eq!(v["failed"], json!([]));
    assert_eq!(names_below(&fx.root.join("d/work")), ["a.txt"]);
}

// ---------------------------------------------------------------------------------------
// Unreadable
// ---------------------------------------------------------------------------------------

/// Takes every permission from `rel`. False when that doesn't stop this process (root).
#[cfg(unix)]
fn lock(fx: &Fx, rel: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let path = fx.root.join(rel);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).expect("chmod");
    let readable = if path.is_dir() {
        std::fs::read_dir(&path).is_ok()
    } else {
        std::fs::File::open(&path).is_ok()
    };
    !readable
}

/// Gives `rel` back, so the temp folder can be removed.
#[cfg(unix)]
fn unlock(fx: &Fx, rel: &str) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(fx.root.join(rel), std::fs::Permissions::from_mode(0o755));
}

#[cfg(unix)]
#[tokio::test]
async fn unreadable_entries_are_failed_and_the_rest_is_copied() {
    let fx = writable().await;
    fx.write("src/a.txt", "a");
    fx.write("src/shut.txt", "shut");
    fx.write("src/sub/b.txt", "b");
    fx.write("src/closed/c.txt", "c");
    fx.mkdir("d");
    if !lock(&fx, "src/shut.txt") {
        return;
    }
    assert!(lock(&fx, "src/closed"));
    let (status, v) = fx.copy(json!({"path": "/src", "dest": "/d"})).await;
    unlock(&fx, "src/shut.txt");
    unlock(&fx, "src/closed");
    assert_eq!(status, StatusCode::MULTI_STATUS, "{v}");
    assert_eq!(v["stopped"], false);
    let failed = v["failed"].as_array().expect("failed");
    let paths: Vec<&str> = failed.iter().filter_map(|f| f["path"].as_str()).collect();
    assert_eq!(failed.len(), 2, "{v}");
    assert!(paths.contains(&"/d/src/shut.txt"), "{v}");
    assert!(paths.contains(&"/src/closed"), "{v}");
    assert_eq!(fx.read("d/src/a.txt"), "a");
    assert_eq!(fx.read("d/src/sub/b.txt"), "b");
    // The closed folder is made, and nothing is in it. No file or part file for the other.
    assert_eq!(
        names_below(&fx.root.join("d/src")),
        ["a.txt", "closed", "sub", "sub/b.txt"]
    );
}

#[cfg(unix)]
#[tokio::test]
async fn an_unreadable_source_file_copies_nothing() {
    let fx = writable().await;
    fx.write("shut.txt", "shut");
    fx.mkdir("d");
    if !lock(&fx, "shut.txt") {
        return;
    }
    let (status, v) = fx.copy(json!({"path": "/shut.txt", "dest": "/d"})).await;
    unlock(&fx, "shut.txt");
    assert_eq!(status, StatusCode::FORBIDDEN, "{v}");
    assert_eq!(names_below(&fx.root.join("d")), Vec::<String>::new());
}

// ---------------------------------------------------------------------------------------
// Limits
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn a_file_over_max_upload_creates_nothing() {
    let fx = server(|c| {
        c.write = true;
        c.max_upload = Some("4".into());
    })
    .await;
    fx.write("big.txt", "123456");
    fx.mkdir("d");
    for on_conflict in ["fail", "rename"] {
        let body = json!({"path": "/big.txt", "dest": "/d", "onConflict": on_conflict});
        fx.refused(body, StatusCode::PAYLOAD_TOO_LARGE).await;
    }
}

#[tokio::test]
async fn a_body_over_64_kib_is_400() {
    let fx = writable().await;
    fx.write("a.txt", "a");
    fx.mkdir("d");
    let before = fx.tree();
    let body = json!({"path": "/a.txt", "dest": "/d", "pad": "x".repeat(64 * 1024)});
    if let Ok((status, v)) = fx.try_answer(fx.request().json(&body)).await {
        assert_eq!(status, StatusCode::BAD_REQUEST, "{v}");
        assert_eq!(v["message"], "unreadable or oversized body");
    }
    assert_eq!(fx.tree(), before);
}
