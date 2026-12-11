//! `--title`: the label in the info API, the shell's `<title>` and the plain listing. It is a
//! label only: download names and the WebDAV display name stay the folder's name.

mod common;

use common::TestServer;
use reqwest::Method;
use serde_json::Value;

/// A title with every character that needs HTML escaping.
const TITLE: &str = "Family <photos> & \"more\"";
const ESCAPED: &str = "Family &lt;photos&gt; &amp; &quot;more&quot;";

async fn titled() -> TestServer {
    common::spawn(|c| c.title = Some(TITLE.into())).await
}

fn root_name(s: &TestServer) -> String {
    s.root_path()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

async fn info(s: &TestServer) -> Value {
    s.get("/__serv/api/info").await.json().await.unwrap()
}

async fn text(res: reqwest::Response) -> String {
    assert_eq!(res.status(), 200);
    res.text().await.unwrap()
}

#[tokio::test]
async fn info_has_no_title_by_default() {
    let s = common::spawn(|_| {}).await;
    let body = info(&s).await;
    assert!(body.get("title").is_none(), "{body}");
}

#[tokio::test]
async fn info_carries_the_title_and_keeps_root_name() {
    let s = titled().await;
    let body = info(&s).await;
    assert_eq!(body["title"], TITLE);
    assert_eq!(body["rootName"], root_name(&s));
}

#[tokio::test]
async fn shell_title_is_the_escaped_title() {
    let s = titled().await;
    let html = text(s.get("/?browse").await).await;
    assert!(
        html.contains(&format!("<title>{ESCAPED}</title>")),
        "{html}"
    );
    assert!(!html.contains("<title>serv</title>"), "{html}");

    let plain = common::spawn(|_| {}).await;
    let html = text(plain.get("/?browse").await).await;
    assert!(html.contains("<title>serv</title>"), "{html}");
}

#[tokio::test]
async fn shell_title_under_a_prefix_and_on_a_view_url() {
    let s = common::spawn(|c| {
        c.title = Some(TITLE.into());
        c.path_prefix = serv::prefix::PathPrefix::parse("/files").unwrap();
    })
    .await;
    s.write("a.txt", b"hello");
    let res = s
        .client
        .get(s.at("/files/a.txt?view"))
        .header("accept", "text/html")
        .send()
        .await
        .unwrap();
    let html = text(res).await;
    assert!(
        html.contains(&format!("<title>{ESCAPED}</title>")),
        "{html}"
    );
    assert!(
        html.contains("<meta name=\"serv-path-prefix\" content=\"/files\""),
        "{html}"
    );
}

#[tokio::test]
async fn single_file_shell_has_the_title() {
    let s = common::spawn(|c| {
        std::fs::write(c.root.join("report.pdf"), b"%PDF-1.4 fake").unwrap();
        c.root = c.root.join("report.pdf");
        c.title = Some(TITLE.into());
    })
    .await;
    let res = s
        .client
        .get(s.at("/report.pdf?view"))
        .header("accept", "text/html")
        .send()
        .await
        .unwrap();
    let html = text(res).await;
    assert!(
        html.contains(&format!("<title>{ESCAPED}</title>")),
        "{html}"
    );
    assert!(html.contains("serv-single-file"), "{html}");
}

#[tokio::test]
async fn raw_listing_shows_the_title() {
    let s = titled().await;
    s.write("sub/a.txt", b"a");
    let html = text(s.get("/sub/?raw").await).await;
    let heading = format!("{ESCAPED} - Index of /sub/");
    assert!(
        html.contains(&format!("<title>{heading}</title>")),
        "{html}"
    );
    assert!(html.contains(&format!("<h1>{heading}</h1>")), "{html}");

    let plain = common::spawn(|_| {}).await;
    plain.write("sub/a.txt", b"a");
    let html = text(plain.get("/sub/?raw").await).await;
    assert!(html.contains("<title>Index of /sub/</title>"), "{html}");
    assert!(html.contains("<h1>Index of /sub/</h1>"), "{html}");
}

#[tokio::test]
async fn simple_listing_has_no_title() {
    let s = titled().await;
    s.write("a.txt", b"a");
    s.mkdir("sub");
    let mut lines: Vec<String> = text(s.get("/?simple").await)
        .await
        .lines()
        .map(str::to_string)
        .collect();
    lines.sort();
    assert_eq!(lines, ["a.txt", "sub/"]);
}

#[tokio::test]
async fn download_name_ignores_the_title() {
    let s = titled().await;
    s.write("a.txt", b"a");
    let res = s.get("/__serv/download?path=/").await;
    assert_eq!(res.status(), 200);
    assert_eq!(
        res.headers()["content-disposition"].to_str().unwrap(),
        format!("attachment; filename=\"{}.zip\"", root_name(&s))
    );
}

#[tokio::test]
async fn webdav_display_name_ignores_the_title() {
    let s = common::spawn(|c| {
        c.title = Some("Family photos".into());
        c.webdav = true;
    })
    .await;
    let res = s
        .client
        .request(Method::from_bytes(b"PROPFIND").unwrap(), s.at("/dav/"))
        .header("Depth", "0")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 207);
    let body = res.text().await.unwrap();
    assert!(body.contains(&root_name(&s)), "{body}");
    assert!(!body.contains("Family photos"), "{body}");
}
