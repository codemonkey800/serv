//! The startup banner with several folders, and with one.

use std::fs;
use std::net::Ipv4Addr;
use std::path::Path;

use serv::banner::{render, render_roots, urls_for};
use serv::config::Config;

fn on_loopback(mut config: Config) -> Config {
    config.address = vec![Ipv4Addr::LOCALHOST.into()];
    config
}

#[test]
fn the_banner_lists_every_root_with_its_name() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    // A `dav` folder inside a root keeps its URL, `/Videos/dav/`, with `--webdav`.
    fs::create_dir_all(base.join("Videos/dav")).unwrap();
    fs::create_dir(base.join("pictures")).unwrap();
    let videos = base.join("Videos");
    let pictures = base.join("pictures");
    let mut config = on_loopback(Config::for_roots(&[
        (None, &videos),
        (Some("photos"), &pictures),
    ]));
    config.webdav = true;
    let roots = config.roots().unwrap();
    let urls = urls_for(&config, 8080, &[]);
    let out = render_roots(&config, roots.mounts(), &urls, false);
    let block = format!(
        "  Roots:\n    Videos -> {}\n    photos -> {}\n  Local:",
        videos.display(),
        pictures.display()
    );
    assert!(out.contains(&block), "{out}");
    assert!(!out.contains("Root:"), "{out}");
    assert!(!out.contains("File:"), "{out}");
    assert!(!out.contains("Viewer:"), "{out}");
    assert!(out.contains("http://127.0.0.1:8080/dav/"), "{out}");
    assert!(!out.contains('!'), "{out}");
}

#[test]
fn one_path_still_prints_root() {
    let config = on_loopback(Config::for_root("."));
    let urls = urls_for(&config, 8080, &[]);
    let out = render(&config, Path::new("/srv/site"), &urls, false);
    assert!(out.contains("  Root:     /srv/site\n"), "{out}");
    assert!(!out.contains("Roots:"), "{out}");
}
