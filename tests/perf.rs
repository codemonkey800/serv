//! Large folders take the parallel listing path (stat, sort and serialize in chunks). These
//! check that it gives the same answer as the small-folder path would.

mod common;

use serde_json::Value;

const FILES: usize = 5000;
const DIRS: usize = 300;

#[tokio::test]
#[cfg_attr(
    windows,
    ignore = "the test file `<b>&.txt` is an invalid file name on Windows (os error 123)"
)]
async fn big_folder_listing_is_complete_ordered_and_filtered() {
    let srv = common::spawn(|_| {}).await;
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.txt"), b"x").unwrap();
    // Shuffled creation order, so the directory stream isn't already sorted.
    srv.mkdir("big");
    for i in (1..FILES).rev().step_by(2).chain((0..FILES).step_by(2)) {
        srv.write(&format!("big/f{i}.txt"), b"");
    }
    for i in 0..DIRS {
        srv.mkdir(&format!("big/D{i}"));
    }
    srv.write("big/<b>&.txt", b"12");
    srv.write("big/.hidden", b"");
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(srv.path("big/f1.txt"), srv.path("big/link-in")).unwrap();
        symlink(outside.path().join("secret.txt"), srv.path("big/link-out")).unwrap();
        symlink(srv.path("big/missing"), srv.path("big/link-broken")).unwrap();
    }

    let res = srv.get("/__serv/api/list?path=/big/").await;
    assert_eq!(res.status(), 200);
    let text = res.text().await.unwrap();
    // `<`, `>` and `&` are escaped in the spliced entries too.
    let bs = '\\';
    let escaped = format!(r#""name":"{bs}u003cb{bs}u003e{bs}u0026.txt""#);
    assert!(text.contains(&escaped), "HTML-safe escaping");
    assert!(!text.contains('<') && !text.contains('&'));
    let body: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(body["path"], "/big/");
    assert_eq!(body["parent"], "/");
    let names: Vec<&str> = body["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap())
        .collect();

    let mut expected: Vec<String> = (0..DIRS).map(|i| format!("D{i}")).collect();
    expected.push("<b>&.txt".into());
    expected.extend((0..FILES).map(|i| format!("f{i}.txt")));
    #[cfg(unix)]
    expected.push("link-in".into());
    assert_eq!(names, expected);

    let e = &body["entries"][DIRS];
    assert_eq!(e["size"], 2);
    assert_eq!(e["mime"], "text/plain");
    assert_eq!(e["kind"], "text");
    assert_eq!(body["entries"][0]["mime"], "inode/directory");
    assert_eq!(body["entries"][0]["path"], "/big/D0/");

    let with_hidden: Value = srv
        .get("/__serv/api/list?path=/big/&hidden=1")
        .await
        .json()
        .await
        .unwrap();
    let n = with_hidden["entries"].as_array().unwrap().len();
    assert_eq!(n, expected.len() + 1);
    assert_eq!(with_hidden["entries"][DIRS]["name"], ".hidden");
}
