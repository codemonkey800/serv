use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};

use serv::access::{FileRule, Op};
use serv::banner::{Urls, primary_url, qr_code, render, urls, urls_for};
use serv::bind::BindAddr;
use serv::config::Config;
use serv::prefix::PathPrefix;

fn cfg() -> Config {
    let mut c = Config::for_root(".");
    c.address = vec![Ipv4Addr::UNSPECIFIED.into()];
    c
}

const LAN: [IpAddr; 2] = [
    IpAddr::V4(Ipv4Addr::new(192, 168, 1, 5)),
    IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2)),
];

#[test]
fn urls_for_unspecified_lists_loopback_and_lan() {
    let u = urls_for(&cfg(), 8080, &LAN);
    assert_eq!(u.local, vec!["http://127.0.0.1:8080"]);
    assert_eq!(
        u.lan,
        vec!["http://192.168.1.5:8080", "http://10.0.0.2:8080"]
    );
}

#[test]
fn urls_for_loopback_has_no_lan() {
    let mut c = cfg();
    c.address = vec![Ipv4Addr::LOCALHOST.into()];
    let u = urls_for(&c, 9000, &LAN);
    assert_eq!(u.local, vec!["http://127.0.0.1:9000"]);
    assert!(u.lan.is_empty());
}

#[test]
fn urls_for_specific_address_and_tls() {
    let mut c = cfg();
    c.address = vec![Ipv4Addr::new(192, 168, 1, 5).into()];
    c.tls = true;
    let u = urls_for(&c, 443, &LAN);
    assert!(u.local.is_empty());
    assert_eq!(u.lan, vec!["https://192.168.1.5:443"]);
    c.address = vec!["::1".parse().unwrap()];
    assert_eq!(urls_for(&c, 8443, &[]).local, vec!["https://[::1]:8443"]);
}

#[test]
fn interface_ips_skip_loopback_and_link_local() {
    let ips = serv::banner::interface_ips();
    for ip in &ips {
        match ip {
            IpAddr::V4(v4) => assert!(!v4.is_loopback() && !v4.is_link_local(), "{ip}"),
            IpAddr::V6(v6) => assert!(!v6.is_loopback() && !v6.is_unicast_link_local(), "{ip}"),
        }
    }
    let mut sorted = ips.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(ips, sorted, "sorted, IPv4 first, no repeats");
}

#[test]
fn render_shows_name_root_and_urls() {
    let c = cfg();
    let urls = urls_for(&c, 8080, &LAN);
    let out = render(&c, Path::new("/srv/site"), &urls, false);
    assert!(out.contains(&format!("serv v{}", env!("CARGO_PKG_VERSION"))));
    assert!(out.contains("/srv/site"));
    assert!(out.contains("http://127.0.0.1:8080"));
    assert!(out.contains("http://192.168.1.5:8080"));
    assert!(out.contains("http://10.0.0.2:8080"));
    assert!(!out.contains('!'), "no warnings by default:\n{out}");
    assert!(!out.contains('█'), "no QR when disabled");
}

#[test]
fn render_warnings() {
    let mut c = cfg();
    c.write = true;
    c.live_reload = true;
    let urls = urls_for(&c, 8080, &[]);
    let out = render(&c, Path::new("/r"), &urls, false);
    assert!(out.contains("Write mode is ON"), "{out}");
    assert!(out.contains("No auth"), "{out}");
    assert!(out.contains("Live reload is ON"), "{out}");

    c.username = Some("u".into());
    c.password = Some("p".into());
    let out = render(&c, Path::new("/r"), &urls, false);
    assert!(out.contains("Write mode is ON"));
    assert!(!out.contains("No auth"));
}

#[test]
fn render_warns_about_plain_http_auth_on_network_addresses() {
    let mut c = cfg();
    c.auth = vec!["alice:pw".into()];
    for address in [V4_ANY, V6_ANY, LAN[0]] {
        c.address = vec![V4_LOOP.into(), address.into()];
        let out = banner_of(&c, Path::new("/r"));
        assert!(
            out.contains("passwords cross the network in clear text"),
            "{out}"
        );
        assert!(out.contains("TLS-terminating reverse proxy"), "{out}");
    }
}

#[test]
fn render_omits_plain_http_auth_warning_without_network_http_sign_ins() {
    let mut c = cfg();
    c.auth = vec!["alice:pw".into()];
    c.address = vec![
        V4_LOOP.into(),
        V6_LOOP.into(),
        Ipv4Addr::LOCALHOST.to_ipv6_mapped().into(),
    ];
    let check = |config: &Config| {
        let out = banner_of(config, Path::new("/r"));
        assert!(
            !out.contains("passwords cross the network in clear text"),
            "{out}"
        );
    };
    check(&c);

    c.address = vec![unix("/run/serv/serv.sock")];
    check(&c);

    c.address = vec![V4_ANY.into()];
    c.tls = true;
    check(&c);

    c.tls = false;
    c.auth.clear();
    check(&c);
}

#[test]
fn render_names_the_write_operations_that_are_on() {
    let urls = urls_for(&cfg(), 8080, &[]);
    let banner = |c: &Config| render(c, Path::new("/r"), &urls, false);

    let mut c = cfg();
    let out = banner(&c);
    assert!(
        !out.contains("Write mode") && !out.contains("No auth"),
        "{out}"
    );

    c.allow_upload = true;
    let out = banner(&c);
    assert!(
        out.contains("  ! Write mode is ON: visitors can upload.\n"),
        "{out}"
    );
    assert!(!out.contains("rename") && !out.contains("delete"), "{out}");
    assert!(out.contains("No auth is set"), "{out}");

    c.allow_mkdir = true;
    assert!(
        banner(&c).contains("visitors can upload and create folders.\n"),
        "{}",
        banner(&c)
    );

    c.allow_delete = true;
    assert!(
        banner(&c).contains("visitors can upload, create folders and delete.\n"),
        "{}",
        banner(&c)
    );

    c.allow_rename = true;
    assert!(
        banner(&c).contains("visitors can upload, create folders, rename and delete.\n"),
        "{}",
        banner(&c)
    );

    c.allow_edit = true;
    assert!(
        banner(&c)
            .contains("Write mode is ON: visitors can upload, edit, rename and delete files.\n"),
        "{}",
        banner(&c)
    );

    let mut only_edit = cfg();
    only_edit.allow_edit = true;
    assert!(banner(&only_edit).contains("visitors can edit files.\n"));

    let mut only_rename = cfg();
    only_rename.allow_rename = true;
    assert!(banner(&only_rename).contains("visitors can rename.\n"));

    // A login removes the no-auth line but not the write warning.
    c.username = Some("u".into());
    c.password = Some("p".into());
    let out = banner(&c);
    assert!(
        out.contains("Write mode is ON") && !out.contains("No auth"),
        "{out}"
    );
}

#[test]
fn render_names_the_folders_the_write_switches_cover() {
    let urls = urls_for(&cfg(), 8080, &[]);
    let banner = |c: &Config| render(c, Path::new("/r"), &urls, false);

    // A folder alone: its line and the no-auth line, not the plain line.
    let mut c = cfg();
    c.allow_dirs = vec![(Op::Upload, "inbox".into())];
    let out = banner(&c);
    assert!(
        out.contains("  ! Write mode is ON in /inbox: visitors can upload.\n"),
        "{out}"
    );
    assert!(!out.contains("Write mode is ON:"), "{out}");
    assert!(out.contains("No auth is set"), "{out}");

    // A bare flag plus a folder prints both.
    c.allow_delete = true;
    let out = banner(&c);
    assert!(
        out.contains("  ! Write mode is ON: visitors can delete.\n"),
        "{out}"
    );
    // The folder line counts the bare flags too.
    assert!(
        out.contains("  ! Write mode is ON in /inbox: visitors can upload and delete.\n"),
        "{out}"
    );

    // Two operations on one folder share a line; two folders get a line each.
    c.allow_delete = false;
    c.allow_dirs = vec![
        (Op::Upload, "/b/".into()),
        (Op::Mkdir, "a".into()),
        (Op::Delete, "./b".into()),
    ];
    let out = banner(&c);
    let a = out
        .find("ON in /a: visitors can create folders.\n")
        .expect(&out);
    let b = out
        .find("ON in /b: visitors can upload and delete.\n")
        .expect(&out);
    assert!(a < b, "{out}");
    assert_eq!(out.matches("Write mode is ON in").count(), 2, "{out}");

    // A folder inside another one also has the rule above it.
    c.allow_dirs = vec![(Op::Upload, "a".into()), (Op::Delete, "a/b".into())];
    let out = banner(&c);
    assert!(out.contains("ON in /a: visitors can upload.\n"), "{out}");
    assert!(
        out.contains("ON in /a/b: visitors can upload and delete.\n"),
        "{out}"
    );

    // A rule for the whole share (`.` or `/`) is the plain line, not a folder line.
    for dir in [".", "/", "./"] {
        let mut c = cfg();
        c.allow_dirs = vec![(Op::Upload, dir.into())];
        let out = banner(&c);
        assert!(
            out.contains("  ! Write mode is ON: visitors can upload.\n"),
            "{dir}: {out}"
        );
        assert!(!out.contains("Write mode is ON in"), "{dir}: {out}");
        assert!(out.contains("No auth is set"), "{dir}: {out}");
    }

    // A folder rule the bare flags already cover adds no line.
    let mut covered = cfg();
    covered.write = true;
    covered.allow_dirs = vec![(Op::Upload, "inbox".into())];
    let out = banner(&covered);
    assert!(!out.contains("Write mode is ON in"), "{out}");

    // A login removes the no-auth line and keeps the folder line.
    c.username = Some("u".into());
    c.password = Some("p".into());
    let out = banner(&c);
    assert!(out.contains("Write mode is ON in /a"), "{out}");
    assert!(!out.contains("No auth"), "{out}");
}

#[test]
fn render_webdav_line_and_warning() {
    let mut c = cfg();
    let root = tempfile::tempdir().unwrap();
    let urls = urls_for(&c, 8080, &LAN);
    let out = render(&c, root.path(), &urls, false);
    assert!(!out.contains("WebDAV"), "{out}");

    c.webdav = true;
    let out = render(&c, root.path(), &urls, false);
    assert!(
        out.contains("WebDAV:   http://192.168.1.5:8080/dav/ (read-only)"),
        "{out}"
    );
    assert!(
        !out.contains('!'),
        "no warning without a dav folder:\n{out}"
    );

    // Loopback only: the local URL stands in for the missing LAN one.
    c.address = vec![Ipv4Addr::LOCALHOST.into()];
    let urls = urls_for(&c, 8080, &LAN);
    let out = render(&c, root.path(), &urls, false);
    assert!(
        out.contains("WebDAV:   http://127.0.0.1:8080/dav/"),
        "{out}"
    );

    std::fs::create_dir(root.path().join("dav")).unwrap();
    let out = render(&c, root.path(), &urls, false);
    assert!(out.contains("! /dav/ is now the WebDAV mount"), "{out}");

    c.webdav = false;
    let out = render(&c, root.path(), &urls, false);
    assert!(!out.contains("WebDAV") && !out.contains('!'), "{out}");
}

#[test]
fn render_webdav_line_says_read_write_only_with_write_and_a_user() {
    const RW: &str = "(read-write for signed-in users who may write)";
    let root = tempfile::tempdir().unwrap();
    let line = |c: &Config| {
        let urls = urls_for(c, 8080, &LAN);
        render(c, root.path(), &urls, false)
            .lines()
            .find(|l| l.contains("WebDAV:"))
            .map(str::to_owned)
            .unwrap_or_default()
    };
    let mut c = cfg();
    c.webdav = true;
    assert!(line(&c).ends_with("(read-only)"), "{}", line(&c));

    // Write mode alone: anonymous never writes over DAV.
    c.write = true;
    assert!(line(&c).ends_with("(read-only)"), "{}", line(&c));

    // Write mode and a user.
    c.username = Some("u".into());
    c.password = Some("p".into());
    assert!(
        line(&c).ends_with(&format!("http://192.168.1.5:8080/dav/ {RW}")),
        "{}",
        line(&c)
    );

    // A user but nothing writable.
    c.write = false;
    assert!(line(&c).ends_with("(read-only)"), "{}", line(&c));

    // Rules: a write grant counts, a read-only table doesn't.
    c.write = false;
    c.username = None;
    c.password = None;
    c.auth = vec!["alice:pw".into()];
    c.file_access = vec![FileRule::new("/", &[("anyone", "read")])];
    assert!(line(&c).ends_with("(read-only)"), "{}", line(&c));
    c.file_access = vec![FileRule::new("/", &[("anyone", "read"), ("alice", "all")])];
    assert!(line(&c).ends_with(RW), "{}", line(&c));

    // Not served: no line at all.
    c.webdav = false;
    assert!(line(&c).is_empty());
}

#[test]
fn render_qr_of_first_lan_url() {
    let c = cfg();
    let urls = urls_for(&c, 8080, &LAN);
    let out = render(&c, Path::new("/r"), &urls, true);
    let qr = qr_code("http://192.168.1.5:8080").unwrap();
    assert!(out.contains(&qr), "{out}");

    // No LAN URL, no QR.
    let local_only = Urls {
        local: vec!["http://127.0.0.1:8080".into()],
        lan: vec![],
    };
    let out = render(&c, Path::new("/r"), &local_only, true);
    assert!(!out.contains('█') && !out.contains('▀') && !out.contains('▄'));
}

#[test]
fn qr_uses_half_blocks() {
    let qr = qr_code("http://10.0.0.2:8080").unwrap();
    assert!(qr.chars().any(|c| matches!(c, '▀' | '▄' | '█')));
    // Half blocks pack two rows per line: fewer lines than columns.
    let lines = qr.lines().count();
    let cols = qr.lines().next().unwrap().chars().count();
    assert!(lines < cols, "{lines} lines, {cols} cols");
}

fn prefixed() -> Config {
    let mut c = cfg();
    c.path_prefix = PathPrefix::parse("/files").unwrap();
    c
}

#[test]
fn urls_for_stays_origins_under_a_prefix() {
    let u = urls_for(&prefixed(), 8080, &LAN);
    assert_eq!(u.local, vec!["http://127.0.0.1:8080"]);
    assert_eq!(
        u.lan,
        vec!["http://192.168.1.5:8080", "http://10.0.0.2:8080"]
    );
}

#[test]
fn render_under_a_prefix_shows_local_and_network_with_it() {
    let c = prefixed();
    let urls = urls_for(&c, 8080, &LAN);
    let out = render(&c, Path::new("/srv/site"), &urls, false);
    assert!(
        out.contains("Local:    http://127.0.0.1:8080/files/\n"),
        "{out}"
    );
    assert!(
        out.contains("Network:  http://192.168.1.5:8080/files/\n"),
        "{out}"
    );
    assert!(
        out.contains("Network:  http://10.0.0.2:8080/files/\n"),
        "{out}"
    );
}

#[test]
fn render_without_a_prefix_is_unchanged() {
    let c = cfg();
    let urls = urls_for(&c, 8080, &LAN);
    let out = render(&c, Path::new("/srv/site"), &urls, false);
    assert!(out.contains("Local:    http://127.0.0.1:8080\n"), "{out}");
    assert!(out.contains("Network:  http://192.168.1.5:8080\n"), "{out}");
    assert!(!out.contains("/files"), "{out}");
}

#[test]
fn render_under_a_prefix_puts_webdav_under_it() {
    let mut c = prefixed();
    c.webdav = true;
    let root = tempfile::tempdir().unwrap();
    let urls = urls_for(&c, 8080, &LAN);
    let out = render(&c, root.path(), &urls, false);
    assert!(
        out.contains("WebDAV:   http://192.168.1.5:8080/files/dav/ (read-only)"),
        "{out}"
    );
    assert!(!out.contains('!'), "{out}");

    // Loopback only: the local URL stands in.
    c.address = vec![Ipv4Addr::LOCALHOST.into()];
    let urls = urls_for(&c, 8080, &LAN);
    let out = render(&c, root.path(), &urls, false);
    assert!(
        out.contains("WebDAV:   http://127.0.0.1:8080/files/dav/ (read-only)"),
        "{out}"
    );

    std::fs::create_dir(root.path().join("dav")).unwrap();
    let out = render(&c, root.path(), &urls, false);
    assert!(
        out.contains("! /files/dav/ is now the WebDAV mount"),
        "{out}"
    );
}

#[test]
fn render_under_a_prefix_encodes_the_prefixed_url_in_the_qr() {
    let c = prefixed();
    let urls = urls_for(&c, 8080, &LAN);
    let out = render(&c, Path::new("/r"), &urls, true);
    let prefixed_qr = qr_code("http://192.168.1.5:8080/files/").unwrap();
    let origin_qr = qr_code("http://192.168.1.5:8080").unwrap();
    assert!(out.contains(&prefixed_qr), "{out}");
    assert!(!out.contains(&origin_qr), "{out}");
}

const V4_ANY: IpAddr = IpAddr::V4(Ipv4Addr::UNSPECIFIED);
const V6_ANY: IpAddr = IpAddr::V6(Ipv6Addr::UNSPECIFIED);
const V4_LOOP: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
const V6_LOOP: IpAddr = IpAddr::V6(Ipv6Addr::LOCALHOST);

fn v6(s: &str) -> IpAddr {
    s.parse().unwrap()
}

/// Interface addresses as `interface_ips` returns them: IPv4 first, then IPv6.
fn lan_v4_v6() -> [IpAddr; 3] {
    [LAN[0], LAN[1], v6("2001:db8::7")]
}

#[test]
fn urls_for_both_wildcards_lists_both_families_ipv4_first() {
    let u = urls("http", &[V4_ANY, V6_ANY], 8080, &lan_v4_v6());
    assert_eq!(u.local, vec!["http://127.0.0.1:8080", "http://[::1]:8080"]);
    assert_eq!(
        u.lan,
        vec![
            "http://192.168.1.5:8080",
            "http://10.0.0.2:8080",
            "http://[2001:db8::7]:8080"
        ]
    );
}

#[test]
fn urls_for_ipv6_wildcard_alone_has_only_ipv6_urls() {
    let u = urls("http", &[V6_ANY], 8080, &lan_v4_v6());
    assert_eq!(u.local, vec!["http://[::1]:8080"]);
    assert_eq!(u.lan, vec!["http://[2001:db8::7]:8080"]);
}

#[test]
fn urls_for_two_loopbacks_has_two_local_and_no_network() {
    let u = urls("http", &[V6_LOOP, V4_LOOP], 9000, &lan_v4_v6());
    assert_eq!(u.local, vec!["http://127.0.0.1:9000", "http://[::1]:9000"]);
    assert!(u.lan.is_empty());
}

#[test]
fn urls_for_a_wildcard_plus_a_specific_address_of_the_other_family() {
    let u = urls("http", &[V4_ANY, v6("2001:db8::9")], 8080, &lan_v4_v6());
    assert_eq!(u.local, vec!["http://127.0.0.1:8080"]);
    assert_eq!(
        u.lan,
        vec![
            "http://192.168.1.5:8080",
            "http://10.0.0.2:8080",
            "http://[2001:db8::9]:8080"
        ]
    );
}

#[test]
fn urls_for_a_repeated_interface_address_lists_it_once() {
    let u = urls("http", &[V4_ANY, LAN[0]], 8080, &LAN);
    assert_eq!(
        u.lan,
        vec!["http://192.168.1.5:8080", "http://10.0.0.2:8080"]
    );
    let u = urls("http", &[V4_LOOP, V4_LOOP], 8080, &[]);
    assert_eq!(u.local, vec!["http://127.0.0.1:8080"]);
}

#[test]
fn urls_for_skips_link_local_ipv6_interface_addresses() {
    let ips = [v6("fe80::1"), v6("2001:db8::7")];
    let u = urls("https", &[V6_ANY], 443, &ips);
    assert_eq!(u.lan, vec!["https://[2001:db8::7]:443"]);
}

#[test]
fn render_qr_is_the_ipv4_lan_url_when_there_is_one() {
    let c = cfg();
    let u = urls("http", &[V6_ANY, V4_ANY], 8080, &lan_v4_v6());
    let out = render(&c, Path::new("/r"), &u, true);
    let qr = qr_code("http://192.168.1.5:8080").unwrap();
    assert!(out.contains(&qr), "{out}");
    assert!(out.contains("  Local:    http://127.0.0.1:8080\n"), "{out}");
    assert!(out.contains("  Local:    http://[::1]:8080\n"), "{out}");
    assert!(
        out.contains("  Network:  http://[2001:db8::7]:8080\n"),
        "{out}"
    );
}

#[test]
fn render_qr_is_an_ipv6_url_when_that_is_all_there_is() {
    let c = cfg();
    let u = urls("http", &[V6_ANY], 8080, &lan_v4_v6());
    let out = render(&c, Path::new("/r"), &u, true);
    let qr = qr_code("http://[2001:db8::7]:8080").unwrap();
    assert!(out.contains(&qr), "{out}");
}

const ROUTE: &str = "/files/0123456789abcdef0123456789abcdef";

fn random_routed() -> Config {
    let mut c = cfg();
    c.path_prefix = PathPrefix::parse(ROUTE).unwrap();
    c.random_route = true;
    c
}

#[test]
fn render_with_a_random_route_shows_it() {
    let c = random_routed();
    let urls = urls_for(&c, 8080, &LAN);
    let out = render(&c, Path::new("/srv/site"), &urls, true);
    assert!(
        out.contains(&format!("Local:    http://127.0.0.1:8080{ROUTE}/\n")),
        "{out}"
    );
    assert!(
        out.contains(&format!("Network:  http://192.168.1.5:8080{ROUTE}/\n")),
        "{out}"
    );
    assert!(
        out.contains(&format!(
            "  Route:    {ROUTE}/ (random, new on every start)\n"
        )),
        "{out}"
    );
    let qr = qr_code(&format!("http://192.168.1.5:8080{ROUTE}/")).unwrap();
    assert!(out.contains(&qr), "{out}");
}

#[test]
fn render_without_a_random_route_has_no_route_line() {
    let c = prefixed();
    let urls = urls_for(&c, 8080, &LAN);
    let out = render(&c, Path::new("/srv/site"), &urls, false);
    assert!(!out.contains("Route:"), "{out}");
}

#[test]
fn render_socket_only_with_a_random_route_still_shows_it() {
    let mut c = socket_cfg(vec![unix("/run/serv/serv.sock")]);
    c.path_prefix = PathPrefix::parse(ROUTE).unwrap();
    c.random_route = true;
    let u = urls_for(&c, 8080, &LAN);
    let out = render(&c, Path::new("/r"), &u, false);
    assert!(
        !out.contains("Local:") && !out.contains("Network:"),
        "{out}"
    );
    assert!(
        out.contains(&format!(
            "  Route:    {ROUTE}/ (random, new on every start)\n"
        )),
        "{out}"
    );
}

fn unix(path: &str) -> BindAddr {
    BindAddr::Unix(PathBuf::from(path))
}

fn socket_cfg(address: Vec<BindAddr>) -> Config {
    let mut c = Config::for_root(".");
    c.address = address;
    c
}

#[test]
fn render_socket_only_shows_the_path_and_no_urls() {
    let mut c = socket_cfg(vec![unix("/run/serv/serv.sock")]);
    c.webdav = true;
    let u = urls_for(&c, 8080, &LAN);
    assert_eq!(
        u,
        Urls {
            local: vec![],
            lan: vec![]
        }
    );
    let out = render(&c, Path::new("/r"), &u, true);
    assert!(out.contains("  Socket:   /run/serv/serv.sock\n"), "{out}");
    assert!(!out.contains("Local:"), "{out}");
    assert!(!out.contains("Network:"), "{out}");
    assert!(!out.contains("WebDAV:"), "{out}");
    assert!(
        !out.contains('\u{2580}') && !out.contains('\u{2584}'),
        "{out}"
    );
    assert!(out.ends_with("\nHit Ctrl-C to stop.\n"), "{out}");
}

#[test]
fn render_socket_beside_a_wildcard_lists_local_network_then_socket() {
    let c = socket_cfg(vec![Ipv4Addr::UNSPECIFIED.into(), unix("/tmp/serv.sock")]);
    let u = urls_for(&c, 8080, &LAN);
    let out = render(&c, Path::new("/r"), &u, true);
    let local = out.find("  Local:    http://127.0.0.1:8080\n").expect(&out);
    let network = out
        .find("  Network:  http://192.168.1.5:8080\n")
        .expect(&out);
    let socket = out.find("  Socket:   /tmp/serv.sock\n").expect(&out);
    assert!(local < network && network < socket, "{out}");
    let qr = qr_code("http://192.168.1.5:8080").unwrap();
    assert!(out.contains(&qr), "{out}");
}

#[test]
fn urls_and_primary_url_ignore_a_socket() {
    let c = socket_cfg(vec![unix("/tmp/serv.sock")]);
    assert_eq!(primary_url(&c, 8080), "");
    let c = socket_cfg(vec![unix("/tmp/serv.sock"), Ipv4Addr::LOCALHOST.into()]);
    assert_eq!(primary_url(&c, 8080), "http://127.0.0.1:8080");
    let u = urls_for(&c, 8080, &LAN);
    assert_eq!(u.local, vec!["http://127.0.0.1:8080"]);
    assert!(u.lan.is_empty());
}

#[test]
fn render_two_sockets_give_two_lines_in_order() {
    let c = socket_cfg(vec![unix("/tmp/b.sock"), unix("a.sock")]);
    let u = urls_for(&c, 8080, &[]);
    let out = render(&c, Path::new("/r"), &u, false);
    let first = out.find("  Socket:   /tmp/b.sock\n").expect(&out);
    let second = out.find("  Socket:   a.sock\n").expect(&out);
    assert!(first < second, "{out}");
}

/// A config over a real temp folder with `dirs` made inside it, so `access()` can check them.
fn with_folders(dirs: &[&str]) -> (tempfile::TempDir, Config) {
    let root = tempfile::tempdir().unwrap();
    for dir in dirs {
        std::fs::create_dir_all(root.path().join(dir)).unwrap();
    }
    let mut c = Config::for_root(root.path());
    c.address = vec![Ipv4Addr::LOCALHOST.into()];
    (root, c)
}

fn banner_of(c: &Config, root: &Path) -> String {
    render(c, root, &urls_for(c, 8080, &[]), false)
}

#[test]
fn render_prints_the_rule_table_for_anonymous_with_write() {
    let (root, mut c) = with_folders(&[]);
    c.auth = vec!["me:pw".into()];
    c.write = true;
    c.anonymous = true;
    let out = banner_of(&c, root.path());
    assert!(
        out.contains("  Access:\n    /  anyone: read · users: all\n"),
        "{out}"
    );
    assert!(!out.contains("Write mode is ON"), "{out}");
    assert!(!out.contains("No auth"), "{out}");
    assert!(!out.contains("Anyone who can reach"), "{out}");
}

#[test]
fn render_prints_the_rule_table_for_anonymous_in_one_folder() {
    let (root, mut c) = with_folders(&["pub"]);
    c.auth = vec!["me:pw".into()];
    c.anonymous_dir = Some("pub".into());
    let out = banner_of(&c, root.path());
    assert!(
        out.contains("  Access:\n    /     users: read\n    /pub  anyone: read · users: read\n"),
        "{out}"
    );
}

#[test]
fn render_prints_the_rule_table_for_the_standard_tree() {
    let (root, mut c) = with_folders(&["pub", "private", "people/bob", "drop"]);
    c.auth = vec!["alice:pw-a".into(), "bob:pw-b".into()];
    c.file_access = vec![
        FileRule::new("/", &[("anyone", "read"), ("alice", "all")]),
        FileRule::new("/private", &[("alice", "all")]),
        FileRule::new("/people/bob", &[("bob", "all"), ("alice", "all")]),
        FileRule::new("/drop", &[("anyone", "upload"), ("alice", "all")]),
    ];
    let out = banner_of(&c, root.path());
    let table = "  Access:\n    \
        /            anyone: read · alice: all\n    \
        /drop        anyone: upload · alice: all\n    \
        /people/bob  alice: all · bob: all\n    \
        /private     alice: all\n";
    // Shallowest first; rules at one depth keep a stable order, so compare as a set of lines.
    let lines: Vec<&str> = table.lines().collect();
    for line in &lines {
        assert!(out.contains(line), "missing {line:?}:\n{out}");
    }
    assert!(out.contains("  Access:\n    /  "), "{out}");
    assert!(
        out.contains(
            "  ! Anyone who can reach this server can change files where a rule grants anyone a write operation.\n"
        ),
        "the drop box is open to anyone:\n{out}"
    );
    assert!(!out.contains("No auth"), "{out}");
}

#[test]
fn render_open_write_line_only_shows_for_a_rule_that_grants_anyone_a_write() {
    let (root, mut c) = with_folders(&["drop"]);
    c.auth = vec!["alice:pw-a".into()];
    c.file_access = vec![
        FileRule::new("/", &[("anyone", "read"), ("alice", "all")]),
        FileRule::new("/drop", &[("alice", "all")]),
    ];
    let out = banner_of(&c, root.path());
    assert!(out.contains("Access:"), "{out}");
    assert!(!out.contains("Anyone who can reach"), "{out}");
}

#[test]
fn render_says_nobody_for_a_rule_that_grants_nothing() {
    let (root, mut c) = with_folders(&["vault"]);
    c.auth = vec!["alice:pw-a".into()];
    c.file_access = vec![
        FileRule::new("/", &[("anyone", "read")]),
        FileRule::new("/vault", &[]),
    ];
    let out = banner_of(&c, root.path());
    assert!(out.contains("    /       anyone: read\n"), "{out}");
    assert!(out.contains("    /vault  nobody\n"), "{out}");
}

#[test]
fn render_prints_no_table_when_the_rules_cannot_be_built() {
    // Made-up paths: `access()` fails, and the banner carries on without the table.
    let mut c = cfg();
    c.auth = vec!["me:pw".into()];
    c.anonymous = true;
    c.anonymous_dir = Some("missing".into());
    let out = render(&c, Path::new("/srv/site"), &urls_for(&c, 8080, &[]), false);
    assert!(!out.contains("Access:"), "{out}");
}

#[test]
fn render_shows_the_title_after_the_version_line() {
    let mut c = cfg();
    c.title = Some("Family photos".into());
    let u = urls_for(&c, 8080, &LAN);
    let out = render(&c, Path::new("/r"), &u, false);
    let version = out.find("serv v").expect(&out);
    let title = out.find("\n  Title:    Family photos\n").expect(&out);
    let root = out.find("  Root:").expect(&out);
    assert!(version < title && title < root, "{out}");
}

#[test]
fn render_without_a_title_has_no_title_line() {
    let c = cfg();
    let u = urls_for(&c, 8080, &LAN);
    let out = render(&c, Path::new("/r"), &u, false);
    assert!(!out.contains("Title:"), "{out}");
}

/// The header turned on, trusting each of `trusted`, with `bob` who has no password.
fn header_cfg(trusted: &[&str]) -> Config {
    let mut c = cfg();
    c.auth_header = Some("X-Forwarded-User".into());
    c.trusted_proxy = trusted.iter().map(|t| t.parse().unwrap()).collect();
    c.auth = vec!["bob".into()];
    c
}

#[test]
fn render_shows_where_the_sign_in_header_is_trusted_from() {
    let one = banner_of(&header_cfg(&["127.0.0.1"]), Path::new("/r"));
    assert!(
        one.contains("  Sign-in:  X-Forwarded-User header from 127.0.0.1\n"),
        "{one}"
    );

    let two = banner_of(&header_cfg(&["127.0.0.1", "::1"]), Path::new("/r"));
    assert!(
        two.contains("  Sign-in:  X-Forwarded-User header from 127.0.0.1 and ::1\n"),
        "{two}"
    );
}

/// `unix` is refused on a platform without Unix sockets.
#[cfg(unix)]
#[test]
fn render_names_the_unix_socket_and_puts_the_sign_in_line_after_it() {
    let alone = banner_of(&header_cfg(&["unix"]), Path::new("/r"));
    assert!(
        alone.contains("  Sign-in:  X-Forwarded-User header from the Unix socket\n"),
        "{alone}"
    );

    let mut c = header_cfg(&["127.0.0.1", "10.0.0.0/8", "unix"]);
    c.address.push(unix("/tmp/serv.sock"));
    let out = banner_of(&c, Path::new("/r"));
    assert!(
        out.contains(
            "  Socket:   /tmp/serv.sock\n  \
             Sign-in:  X-Forwarded-User header from 127.0.0.1, 10.0.0.0/8 and the Unix socket\n"
        ),
        "{out}"
    );
}

#[test]
fn render_has_no_sign_in_line_without_a_sign_in_header() {
    let mut c = cfg();
    c.auth = vec!["alice:pw".into()];
    let out = banner_of(&c, Path::new("/r"));
    assert!(!out.contains("Sign-in:"), "{out}");
}

#[test]
fn render_warns_about_plain_http_only_when_some_user_has_a_password() {
    let mut c = header_cfg(&["127.0.0.1"]);
    let out = banner_of(&c, Path::new("/r"));
    assert!(!out.contains("plain HTTP"), "{out}");

    c.auth.push("alice:pw".into());
    let out = banner_of(&c, Path::new("/r"));
    assert!(
        out.contains("passwords cross the network in clear text"),
        "{out}"
    );
}

#[test]
fn render_webdav_is_read_only_when_no_user_has_a_password() {
    let mut c = header_cfg(&["127.0.0.1"]);
    c.write = true;
    c.webdav = true;
    let out = banner_of(&c, Path::new("/r"));
    assert!(out.contains("/dav/ (read-only)"), "{out}");
    // The header is a way in, so the open-write warning stays away.
    assert!(!out.contains("No auth"), "{out}");
}
