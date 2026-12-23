//! `--trash` and `--trash-expiry`: refused on a single-file root, and reported by
//! `/__serv/api/info`.

mod common;

use serv::config::Config;

#[test]
fn trash_is_refused_on_a_single_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("report.pdf");
    std::fs::write(&file, b"%PDF-1.4 fake").unwrap();
    let mut c = Config::for_root(&file);
    c.trash = true;
    let msg = format!("{:#}", c.validate().expect_err("should be refused"));
    assert!(msg.contains("--trash"), "{msg}");
    // Off Unix the flag is refused before the root is looked at.
    if cfg!(unix) {
        assert!(msg.contains(&file.display().to_string()), "{msg}");
        assert!(msg.contains("needs a folder"), "{msg}");
    }
}

#[cfg(unix)]
async fn trash_expiry_in_info(f: impl FnOnce(&mut Config)) -> serde_json::Value {
    let s = common::spawn(f).await;
    let info: serde_json::Value = s.get("/__serv/api/info").await.json().await.unwrap();
    info.as_object()
        .and_then(|o| o.get("trashExpiry"))
        .expect("trashExpiry is always present")
        .clone()
}

#[cfg(unix)]
#[tokio::test]
async fn info_reports_the_retention_only_with_trash() {
    assert!(trash_expiry_in_info(|_| {}).await.is_null());
    let only_expiry = trash_expiry_in_info(|c| c.trash_expiry = Some("7d".into())).await;
    assert!(only_expiry.is_null());
    let default = trash_expiry_in_info(|c| c.trash = true).await;
    assert_eq!(default, 2_592_000);
    let week = trash_expiry_in_info(|c| {
        c.trash = true;
        c.trash_expiry = Some("7d".into());
    })
    .await;
    assert_eq!(week, 604_800);
}
