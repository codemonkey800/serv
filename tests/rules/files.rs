//! Raw files: the read check on files and folder pages, files opened in place of the one asked
//! for (`index.html`, `-e`, `-g`), and `Cache-Control: private`.

#[cfg(unix)]
use std::os::unix::fs::symlink;

use reqwest::StatusCode;

use super::{ALICE, BOB, common, get_as, request_as, standard};

fn header<'a>(res: &'a reqwest::Response, name: &str) -> Option<&'a str> {
    res.headers().get(name).map(|v| v.to_str().unwrap())
}

#[tokio::test]
async fn a_file_in_a_closed_folder_is_refused_on_every_file_route() {
    let srv = standard(|_| {}).await;
    for path in [
        "/private/s.txt",
        "/private/s.txt?hash",
        "/private/s.txt?view",
        "/private/s.txt?download",
        "/private/",
        "/private/?browse",
        "/private/?raw",
        "/private/?simple",
    ] {
        let res = get_as(&srv, path, None).await;
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "anonymous {path}");
        let res = get_as(&srv, path, Some(BOB)).await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "bob {path}");
        let res = get_as(&srv, path, Some(ALICE)).await;
        assert_eq!(res.status(), StatusCode::OK, "alice {path}");
    }
}

#[tokio::test]
async fn head_on_a_closed_file_is_refused_too() {
    let srv = standard(|_| {}).await;
    let head = |who| request_as(&srv, reqwest::Method::HEAD, "/private/s.txt", who).send();
    assert_eq!(head(None).await.unwrap().status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        head(Some(BOB)).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(head(Some(ALICE)).await.unwrap().status(), StatusCode::OK);
}

#[tokio::test]
async fn the_refusal_names_the_path_as_asked() {
    let srv = standard(|_| {}).await;
    for (path, shown) in [
        ("/private/s.txt", "/private/s.txt"),
        ("/private/s.txt?hash", "/private/s.txt"),
        ("/private/", "/private"),
    ] {
        let res = get_as(&srv, path, Some(BOB)).await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "{path}");
        let body: serde_json::Value = res.json().await.unwrap();
        assert_eq!(body["error"], "forbidden", "{path}");
        assert_eq!(
            body["message"],
            format!("read is not allowed at {shown}"),
            "{path}"
        );
    }
}

#[tokio::test]
async fn open_folders_still_serve_anonymous_callers() {
    let srv = standard(|_| {}).await;
    for (path, want) in [("/a.txt", "a"), ("/pub/p.txt", "p")] {
        let res = get_as(&srv, path, None).await;
        assert_eq!(res.status(), StatusCode::OK, "{path}");
        assert_eq!(res.text().await.unwrap(), want, "{path}");
    }
    let res = get_as(&srv, "/people/bob/b.txt", Some(BOB)).await;
    assert_eq!(res.status(), StatusCode::OK);
    let res = get_as(&srv, "/people/bob/b.txt", None).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_401_on_a_navigation_carries_the_challenge_and_the_ui_does_not() {
    let srv = standard(|_| {}).await;
    let res = get_as(&srv, "/private/s.txt", None).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        header(&res, "www-authenticate"),
        Some("Basic realm=\"serv\"")
    );

    let res = request_as(&srv, reqwest::Method::GET, "/private/s.txt", None)
        .header("x-serv-ui", "1")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(header(&res, "www-authenticate"), None);

    let res = request_as(&srv, reqwest::Method::GET, "/private/s.txt", None)
        .header("sec-fetch-mode", "no-cors")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(header(&res, "www-authenticate"), None);
}

#[tokio::test]
async fn a_missing_file_in_a_closed_folder_is_refused_not_missing() {
    let srv = standard(|_| {}).await;
    let existing = get_as(&srv, "/private/s.txt", None).await;
    let missing = get_as(&srv, "/private/nope.txt", None).await;
    assert_eq!(missing.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(missing.status(), existing.status());
    assert_eq!(
        missing.text().await.unwrap(),
        existing.text().await.unwrap()
    );
    assert_eq!(
        get_as(&srv, "/private/nope.txt", Some(BOB)).await.status(),
        StatusCode::FORBIDDEN
    );
    // In an open folder a missing file is a 404, as ever.
    assert_eq!(
        get_as(&srv, "/pub/nope.txt", None).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        get_as(&srv, "/private/nope.txt", Some(ALICE))
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_into_a_closed_folder_is_refused_by_its_real_location() {
    let srv = standard(|_| {}).await;
    symlink(srv.path("private/s.txt"), srv.path("pub/link.txt")).unwrap();
    symlink(srv.path("private"), srv.path("pub/linkdir")).unwrap();
    assert_eq!(
        get_as(&srv, "/pub/link.txt", None).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        get_as(&srv, "/pub/link.txt", Some(BOB)).await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        get_as(&srv, "/pub/link.txt", Some(ALICE)).await.status(),
        StatusCode::OK
    );
    // A folder reached through the link, and a missing name under it.
    for path in ["/pub/linkdir/", "/pub/linkdir/s.txt", "/pub/linkdir/nope"] {
        assert_eq!(
            get_as(&srv, path, None).await.status(),
            StatusCode::UNAUTHORIZED,
            "{path}"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn an_index_html_the_caller_may_not_read_is_not_served() {
    let srv = standard(|c| c.index = true).await;
    srv.write("private/index.html", b"<p>secret</p>");
    srv.write("pub/index.html", b"<p>public</p>");
    let res = get_as(&srv, "/pub/", None).await;
    assert_eq!(res.text().await.unwrap(), "<p>public</p>");

    // Swap the public index for a link into the closed folder.
    std::fs::remove_file(srv.path("pub/index.html")).unwrap();
    symlink(srv.path("private/index.html"), srv.path("pub/index.html")).unwrap();
    let json = request_as(&srv, reqwest::Method::GET, "/pub/", None)
        .header("accept", "application/json")
        .send()
        .await
        .unwrap();
    assert_eq!(json.status(), StatusCode::OK);
    let body = json.text().await.unwrap();
    assert!(!body.contains("secret"), "{body}");
    let res = request_as(&srv, reqwest::Method::GET, "/pub/", Some(ALICE))
        .send()
        .await
        .unwrap();
    assert_eq!(res.text().await.unwrap(), "<p>secret</p>");

    // A folder reached through a link into the closed one is refused outright.
    symlink(srv.path("private"), srv.path("pub/linkdir")).unwrap();
    assert_eq!(
        get_as(&srv, "/pub/linkdir/", None).await.status(),
        StatusCode::UNAUTHORIZED
    );
}

#[cfg(unix)]
#[tokio::test]
async fn the_default_extension_file_is_checked_too() {
    let srv = standard(|c| c.ext = "html".into()).await;
    srv.write("private/page.html", b"<p>secret</p>");
    srv.write("pub/open.html", b"<p>open</p>");
    symlink(srv.path("private/page.html"), srv.path("pub/page.html")).unwrap();
    let res = get_as(&srv, "/pub/open", None).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await.unwrap(), "<p>open</p>");
    assert_eq!(
        get_as(&srv, "/pub/page", None).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        get_as(&srv, "/pub/page", Some(BOB)).await.status(),
        StatusCode::NOT_FOUND
    );
    let res = get_as(&srv, "/pub/page", Some(ALICE)).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await.unwrap(), "<p>secret</p>");
}

#[cfg(unix)]
#[tokio::test]
async fn a_precompressed_sibling_the_caller_may_not_read_is_skipped() {
    let srv = standard(|c| c.gzip = true).await;
    srv.write("private/p.gz", b"secret gzip bytes");
    symlink(srv.path("private/p.gz"), srv.path("pub/p.txt.gz")).unwrap();
    let ask = |who| {
        request_as(&srv, reqwest::Method::GET, "/pub/p.txt", who)
            .header("accept-encoding", "gzip")
            .send()
    };
    let res = ask(None).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(header(&res, "content-encoding"), None);
    assert_eq!(res.text().await.unwrap(), "p");

    let res = ask(Some(BOB)).await.unwrap();
    assert_eq!(header(&res, "content-encoding"), None);
    assert_eq!(res.text().await.unwrap(), "p");

    // Alice can read the link's target, so for her it is the sibling.
    let res = ask(Some(ALICE)).await.unwrap();
    assert_eq!(header(&res, "content-encoding"), Some("gzip"));
}

#[tokio::test]
async fn cache_control_is_private_for_a_signed_in_response() {
    let srv = standard(|c| c.cache = Some(3600)).await;
    let res = get_as(&srv, "/a.txt", None).await;
    assert_eq!(header(&res, "cache-control"), Some("max-age=3600"));
    let res = get_as(&srv, "/a.txt", Some(ALICE)).await;
    assert_eq!(header(&res, "cache-control"), Some("private, max-age=3600"));
}

#[tokio::test]
async fn private_only_goes_with_a_max_age() {
    for (cache, want) in [(None, "no-cache"), (Some(-1), "no-store")] {
        let srv = standard(|c| c.cache = cache).await;
        let res = get_as(&srv, "/a.txt", Some(ALICE)).await;
        assert_eq!(header(&res, "cache-control"), Some(want));
    }
}

#[tokio::test]
async fn with_no_rules_and_no_users_a_file_is_served_as_before() {
    let srv = common::spawn(|c| c.cache = Some(60)).await;
    srv.write("a.txt", b"hello");
    let res = srv.get("/a.txt").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(header(&res, "cache-control"), Some("max-age=60"));
    assert_eq!(header(&res, "x-content-type-options"), Some("nosniff"));
    assert_eq!(header(&res, "accept-ranges"), Some("bytes"));
    assert_eq!(res.text().await.unwrap(), "hello");
    assert_eq!(srv.get("/nope.txt").await.status(), StatusCode::NOT_FOUND);
}
