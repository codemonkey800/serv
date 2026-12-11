//! `--sort` and `--order`: the shell tells the web UI the order to start in, and `?raw` and
//! `?simple` list in it. The JSON `list` and the info API are not affected.

mod common;

use common::TestServer;
use serde_json::Value;
use serv::sort::{Sort, SortKey, SortOrder};
use std::time::{Duration, UNIX_EPOCH};

async fn sorted(key: Option<SortKey>, order: Option<SortOrder>) -> TestServer {
    common::spawn(|c| c.sort = Sort::new(key, order)).await
}

async fn shell(s: &TestServer) -> String {
    let res = s.get("/?browse").await;
    assert_eq!(res.status(), 200);
    res.text().await.unwrap()
}

#[tokio::test]
async fn shell_has_no_sort_tag_by_default() {
    let s = common::spawn(|_| {}).await;
    assert!(!shell(&s).await.contains("serv-sort"));
}

#[tokio::test]
async fn shell_has_no_sort_tag_for_an_explicit_name_asc() {
    for (key, order) in [
        (Some(SortKey::Name), None),
        (Some(SortKey::Name), Some(SortOrder::Asc)),
        (None, Some(SortOrder::Asc)),
    ] {
        let s = sorted(key, order).await;
        assert!(!shell(&s).await.contains("serv-sort"));
    }
}

#[tokio::test]
async fn shell_carries_the_resolved_sort() {
    let s = sorted(Some(SortKey::Date), None).await;
    let html = shell(&s).await;
    assert!(
        html.contains("<meta name=\"serv-sort\" content=\"date desc\" />"),
        "{html}"
    );
    assert_eq!(html.matches("serv-sort").count(), 1);

    let s = sorted(Some(SortKey::Size), Some(SortOrder::Asc)).await;
    let html = shell(&s).await;
    assert!(
        html.contains("<meta name=\"serv-sort\" content=\"size asc\" />"),
        "{html}"
    );

    let s = sorted(None, Some(SortOrder::Desc)).await;
    let html = shell(&s).await;
    assert!(
        html.contains("<meta name=\"serv-sort\" content=\"name desc\" />"),
        "{html}"
    );
}

#[tokio::test]
async fn sort_tag_comes_after_the_prefix_tag_and_before_the_first_script() {
    let s = sorted(Some(SortKey::Kind), Some(SortOrder::Desc)).await;
    let html = shell(&s).await;
    let prefix = html.find("serv-path-prefix").expect(&html);
    let sort = html.find("serv-sort").expect(&html);
    assert!(prefix < sort, "{html}");
    assert!(sort < html.find("<script").expect(&html), "{html}");
}

#[tokio::test]
async fn sort_tag_is_present_under_a_prefix_and_on_a_view_url() {
    let s = common::spawn(|c| {
        c.sort = Sort::new(Some(SortKey::Date), None);
        c.path_prefix = serv::prefix::PathPrefix::parse("/files").unwrap();
    })
    .await;
    s.write("a.txt", b"hello");
    let tag = "<meta name=\"serv-sort\" content=\"date desc\" />";

    let html = s
        .client
        .get(s.at("/files/"))
        .header("accept", "text/html")
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(html.contains(tag), "{html}");

    let res = s
        .client
        .get(s.at("/files/a.txt?view"))
        .header("accept", "text/html")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let html = res.text().await.unwrap();
    assert!(html.contains(tag), "{html}");
    assert!(
        html.contains("<meta name=\"serv-path-prefix\" content=\"/files\""),
        "{html}"
    );
}

#[tokio::test]
async fn info_and_list_ignore_the_flags() {
    let plain = common::spawn(|_| {}).await;
    let s = sorted(Some(SortKey::Date), Some(SortOrder::Desc)).await;
    for srv in [&plain, &s] {
        srv.write("b.txt", b"bbbbbb");
        srv.write("a.txt", b"a");
        srv.write("c.txt", b"cc");
        srv.mkdir("z-dir");
        srv.mkdir("m-dir");
    }

    let list: Value = s.get("/__serv/api/list").await.json().await.unwrap();
    let names: Vec<&str> = list["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["m-dir", "z-dir", "a.txt", "b.txt", "c.txt"]);

    let info: Value = s.get("/__serv/api/info").await.json().await.unwrap();
    let base: Value = plain.get("/__serv/api/info").await.json().await.unwrap();
    assert!(
        info.get("sort").is_none() && info.get("order").is_none(),
        "{info}"
    );
    let keys = |v: &Value| {
        let mut k: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
        k.sort();
        k
    };
    assert_eq!(keys(&info), keys(&base));
}

// ---------- ?simple and ?raw ----------

/// Sets the modified time of `rel` to `n` thousand seconds after a fixed point, so the order
/// does not depend on when the files were written.
fn touch(s: &TestServer, rel: &str, n: u64) {
    let when = UNIX_EPOCH + Duration::from_secs(1_700_000_000 + n * 1000);
    let path = s.path(rel);
    let mut options = std::fs::File::options();
    // Windows wants write access to set a time, and opens a folder only with the
    // backup-semantics flag (`FILE_FLAG_BACKUP_SEMANTICS`). Elsewhere a folder opens
    // read-only, and a file is opened for writing like the other tests do.
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.write(true);
        if path.is_dir() {
            options.custom_flags(0x0200_0000);
        }
    }
    #[cfg(not(windows))]
    {
        if path.is_dir() {
            options.read(true);
        } else {
            options.write(true);
        }
    }
    options.open(path).unwrap().set_modified(when).unwrap();
}

/// Two folders and four files that order differently under every key. Sizes, dates and kinds:
///
/// | name    | size | date | kind label  |
/// |---------|------|------|-------------|
/// | x-dir   | -    | 0    | Folder      |
/// | y-dir   | -    | 6    | Folder      |
/// | a.txt   | 30   | 1    | Plain text  |
/// | b.png   | 10   | 3    | PNG image   |
/// | c.mp3   | 20   | 2    | MP3 audio   |
/// | d.md    | 5    | 4    | Markdown    |
///
/// Files are written first and every time is set last, since writing into a folder moves its own.
async fn filled(key: Option<SortKey>, order: Option<SortOrder>) -> TestServer {
    let s = sorted(key, order).await;
    s.mkdir("x-dir");
    s.mkdir("y-dir");
    s.write("a.txt", &[b'a'; 30]);
    s.write("b.png", &[b'b'; 10]);
    s.write("c.mp3", &[b'c'; 20]);
    s.write("d.md", &[b'd'; 5]);
    s.write(".hidden", &[b'h'; 99]);
    for (rel, n) in [
        ("x-dir", 0),
        ("y-dir", 6),
        ("a.txt", 1),
        ("b.png", 3),
        ("c.mp3", 2),
        ("d.md", 4),
        (".hidden", 7),
    ] {
        touch(&s, rel, n);
    }
    s
}

/// The names of a `?simple` listing, in order, folders with their `/`.
async fn simple(s: &TestServer, path: &str) -> Vec<String> {
    let res = s.get(path).await;
    assert_eq!(res.status(), 200);
    res.text()
        .await
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect()
}

/// The names of a `?raw` listing, in row order, folders with their `/`. The `../` row is left out.
async fn raw(s: &TestServer, path: &str) -> Vec<String> {
    let res = s.get(path).await;
    assert_eq!(res.status(), 200);
    let html = res.text().await.unwrap();
    html.lines()
        .filter_map(|l| l.strip_prefix("<tr><td><a href=\""))
        .filter_map(|l| {
            let (_, rest) = l.split_once("\">")?;
            Some(rest.split_once("</a>")?.0.to_string())
        })
        .filter(|n| n != "../")
        .collect()
}

/// Checks `?simple` and `?raw` list `want`, for a server started with `key` and `order`.
async fn assert_listed(key: Option<SortKey>, order: Option<SortOrder>, want: &[&str]) {
    let s = filled(key, order).await;
    assert_eq!(simple(&s, "/?simple").await, want, "?simple");
    assert_eq!(raw(&s, "/?raw").await, want, "?raw");
}

#[tokio::test]
async fn plain_listings_are_in_name_order_without_the_flags() {
    assert_listed(
        None,
        None,
        &["x-dir/", "y-dir/", "a.txt", "b.png", "c.mp3", "d.md"],
    )
    .await;
    assert_listed(
        Some(SortKey::Name),
        Some(SortOrder::Asc),
        &["x-dir/", "y-dir/", "a.txt", "b.png", "c.mp3", "d.md"],
    )
    .await;
}

#[tokio::test]
async fn date_alone_lists_newest_first() {
    assert_listed(
        Some(SortKey::Date),
        None,
        &["y-dir/", "x-dir/", "d.md", "b.png", "c.mp3", "a.txt"],
    )
    .await;
}

#[tokio::test]
async fn date_ascending_lists_oldest_first() {
    assert_listed(
        Some(SortKey::Date),
        Some(SortOrder::Asc),
        &["x-dir/", "y-dir/", "a.txt", "c.mp3", "b.png", "d.md"],
    )
    .await;
}

#[tokio::test]
async fn size_alone_lists_largest_first_and_ties_keep_name_order() {
    // The folders are the same size, so they stay in name order.
    assert_listed(
        Some(SortKey::Size),
        None,
        &["x-dir/", "y-dir/", "a.txt", "c.mp3", "b.png", "d.md"],
    )
    .await;
    assert_listed(
        Some(SortKey::Size),
        Some(SortOrder::Asc),
        &["x-dir/", "y-dir/", "d.md", "b.png", "c.mp3", "a.txt"],
    )
    .await;
}

#[tokio::test]
async fn name_descending_lists_folders_first_then_backwards() {
    assert_listed(
        Some(SortKey::Name),
        Some(SortOrder::Desc),
        &["y-dir/", "x-dir/", "d.md", "c.mp3", "b.png", "a.txt"],
    )
    .await;
    // `--order` alone applies to name.
    assert_listed(
        None,
        Some(SortOrder::Desc),
        &["y-dir/", "x-dir/", "d.md", "c.mp3", "b.png", "a.txt"],
    )
    .await;
}

#[tokio::test]
async fn kind_orders_by_the_browsers_kind_label() {
    // Markdown, MP3 audio, Plain text, PNG image: folders first.
    assert_listed(
        Some(SortKey::Kind),
        None,
        &["x-dir/", "y-dir/", "d.md", "c.mp3", "a.txt", "b.png"],
    )
    .await;
    assert_listed(
        Some(SortKey::Kind),
        Some(SortOrder::Desc),
        &["x-dir/", "y-dir/", "b.png", "a.txt", "c.mp3", "d.md"],
    )
    .await;
}

#[tokio::test]
async fn hidden_entries_are_sorted_in_when_asked_for() {
    let s = filled(Some(SortKey::Date), None).await;
    let shown = ["y-dir/", "x-dir/", "d.md", "b.png", "c.mp3", "a.txt"];
    assert_eq!(simple(&s, "/?simple").await, shown);
    assert_eq!(raw(&s, "/?raw").await, shown);

    // `.hidden` is the newest and the largest file.
    let all = [
        "y-dir/", "x-dir/", ".hidden", "d.md", "b.png", "c.mp3", "a.txt",
    ];
    assert_eq!(simple(&s, "/?simple&hidden=1").await, all);
    assert_eq!(raw(&s, "/?raw&hidden=1").await, all);

    let s = filled(Some(SortKey::Size), None).await;
    let all = [
        "x-dir/", "y-dir/", ".hidden", "a.txt", "c.mp3", "b.png", "d.md",
    ];
    assert_eq!(simple(&s, "/?simple&hidden=1").await, all);
    assert_eq!(raw(&s, "/?raw&hidden=1").await, all);
}

#[tokio::test]
async fn the_default_applies_inside_subfolders() {
    let s = sorted(Some(SortKey::Size), None).await;
    s.write("sub/small.txt", b"x");
    s.write("sub/big.txt", &[b'x'; 50]);
    s.write("sub/mid.txt", &[b'x'; 5]);
    assert_eq!(
        simple(&s, "/sub/?simple").await,
        ["big.txt", "mid.txt", "small.txt"]
    );
    assert_eq!(
        raw(&s, "/sub/?raw").await,
        ["big.txt", "mid.txt", "small.txt"]
    );
}
