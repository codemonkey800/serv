//! The startup banner: version, root, URLs, sockets, warnings and a QR code of the LAN URL.

use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::io::IsTerminal;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::Path;

use qrcode::QrCode;
use qrcode::render::unicode::Dense1x2;

use crate::access::{Access, Op, Ops, parse_dir};
use crate::bind::BindAddr;
use crate::config::Config;
use crate::prefix::PathPrefix;
use crate::roots::Mount;
use crate::trusted_proxy::TrustedProxy;

/// URLs the server answers on. Each list puts IPv4 before IPv6 and holds no repeats.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Urls {
    /// Loopback URLs, for the bound addresses that cover loopback.
    pub local: Vec<String>,
    /// URLs reachable from other machines.
    pub lan: Vec<String>,
}

/// Non-loopback, non-link-local IPv4 and IPv6 addresses of this machine's interfaces, IPv4
/// first. Link-local IPv6 needs a zone id, which a browser URL can't carry.
pub fn interface_ips() -> Vec<IpAddr> {
    let mut ips: Vec<IpAddr> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .map(|i| i.ip())
        .filter(|ip| usable_interface_ip(*ip))
        .collect();
    ips.sort();
    ips.dedup();
    ips
}

/// Whether `ip` is an interface address worth listing as a network URL.
fn usable_interface_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => !v4.is_loopback() && !v4.is_link_local(),
        IpAddr::V6(v6) => !v6.is_loopback() && !v6.is_unicast_link_local(),
    }
}

/// Builds the URL lists for the bound addresses `addrs` and `port`, given the machine's
/// interface addresses `ips`.
///
/// `0.0.0.0` gives `127.0.0.1` (local) and each IPv4 interface address (network); `::` gives
/// `[::1]` and each usable IPv6 interface address; a loopback address is local; any other
/// address is network.
pub fn urls(scheme: &str, addrs: &[IpAddr], port: u16, ips: &[IpAddr]) -> Urls {
    let mut local: Vec<IpAddr> = Vec::new();
    let mut lan: Vec<IpAddr> = Vec::new();
    for &addr in addrs {
        if addr.is_unspecified() {
            local.push(match addr {
                IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::LOCALHOST),
                IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::LOCALHOST),
            });
            lan.extend(
                ips.iter()
                    .copied()
                    .filter(|ip| ip.is_ipv4() == addr.is_ipv4() && usable_interface_ip(*ip)),
            );
        } else if addr.is_loopback() {
            local.push(addr);
        } else {
            lan.push(addr);
        }
    }
    let render = |mut list: Vec<IpAddr>| -> Vec<String> {
        // Stable, so each family keeps the order it came in.
        list.sort_by_key(|ip| ip.is_ipv6());
        let mut seen = HashSet::new();
        list.retain(|ip| seen.insert(*ip));
        list.into_iter()
            .map(|ip| format!("{scheme}://{}", SocketAddr::new(ip, port)))
            .collect()
    };
    Urls {
        local: render(local),
        lan: render(lan),
    }
}

/// Builds the URL lists for the bind address and port, given the machine's interface IPs.
pub fn urls_for(config: &Config, port: u16, ips: &[IpAddr]) -> Urls {
    let addrs: Vec<IpAddr> = config.address.iter().filter_map(BindAddr::ip).collect();
    urls(config.scheme(), &addrs, port, ips)
}

/// The URL of the site root for an `origin`: the origin itself, or origin, prefix and `/`.
pub fn root_url(prefix: &PathPrefix, origin: &str) -> String {
    if prefix.is_empty() {
        origin.to_string()
    } else {
        prefix.url(origin, "/")
    }
}

/// The LAN URLs for this machine, as printed in the banner and returned by the info API.
/// With a path prefix each one ends in `{prefix}/`.
pub fn lan_urls(config: &Config, port: u16) -> Vec<String> {
    urls_for(config, port, &interface_ips())
        .lan
        .iter()
        .map(|origin| root_url(&config.path_prefix, origin))
        .collect()
}

/// The origin to open with `-o`: the first local URL, else the first network one. Add the
/// prefix with [`PathPrefix::url`].
pub fn primary_url(config: &Config, port: u16) -> String {
    let urls = urls_for(config, port, &[]);
    urls.local
        .into_iter()
        .chain(urls.lan)
        .next()
        .unwrap_or_default()
}

/// What visitors can do with the write operations in `ops`. All five keeps one fixed
/// wording; a subset names each operation.
fn write_actions(ops: Ops) -> String {
    if ops == Ops::WRITE {
        return "upload, edit, rename and delete files".to_string();
    }
    let names: Vec<&str> = ops
        .iter()
        .filter_map(|op| match op {
            Op::Upload => Some("upload"),
            Op::Mkdir => Some("create folders"),
            Op::Rename => Some("rename"),
            Op::Delete => Some("delete"),
            Op::Edit => Some("edit files"),
            Op::Read => None,
        })
        .collect();
    and_list(&names)
}

/// `a`, `a and b`, or `a, b and c`.
fn and_list<S: std::borrow::Borrow<str>>(items: &[S]) -> String {
    match items {
        [] => String::new(),
        [only] => only.borrow().to_string(),
        [init @ .., last] => format!("{} and {}", init.join(", "), last.borrow()),
    }
}

/// One grant list as the banner shows it: `read`, or `read, upload`; all six is `all`.
fn ops_words(ops: Ops) -> String {
    if ops == Ops::ALL {
        return "all".to_string();
    }
    ops.iter().map(Op::name).collect::<Vec<_>>().join(", ")
}

/// The `Access:` block: one line per rule, shallowest first, as `folder  who: ops · who: ops`.
fn access_table(access: &Access) -> String {
    let rows: Vec<(String, String)> = access
        .rules()
        .map(|rule| {
            let g = &rule.grants;
            let mut parts: Vec<String> = Vec::new();
            for (who, ops) in [("anyone", g.anyone), ("users", g.users)] {
                if !ops.is_empty() {
                    parts.push(format!("{who}: {}", ops_words(ops)));
                }
            }
            for (name, ops) in &g.names {
                if !ops.is_empty() {
                    parts.push(format!("{name}: {}", ops_words(*ops)));
                }
            }
            let grants = if parts.is_empty() {
                "nobody".to_string()
            } else {
                parts.join(" · ")
            };
            (rule.to_string(), grants)
        })
        .collect();
    let width = rows.iter().map(|(folder, _)| folder.chars().count()).max();
    let mut out = String::from("  Access:\n");
    for (folder, grants) in &rows {
        let _ = writeln!(out, "    {folder:<w$}  {grants}", w = width.unwrap_or(0));
    }
    out
}

/// Warns about unencrypted sign-ins based on the bound addresses, independent of the URL list.
pub(crate) fn plain_http_auth_warning(config: &Config) -> Option<&'static str> {
    (!config.tls
        && config.has_passwords()
        && config
            .address
            .iter()
            .filter_map(BindAddr::ip)
            .any(|ip| !ip.to_canonical().is_loopback()))
    .then_some(
        "Sign-ins use plain HTTP on a network address, so passwords cross the network in clear text. \
         A TLS-terminating reverse proxy is fine if its connection to serv stays private.",
    )
}

/// What the banner says is served.
enum Served<'a> {
    /// The canonical folder or file served at `/`.
    One(&'a Path),
    /// The folders under a virtual top level.
    Several(&'a [Mount]),
}

/// Renders the banner for one root served at `/`. `urls` holds origins; `config.path_prefix` is
/// added to each one. `qr` draws a QR code of the first LAN URL when there is one.
pub fn render(config: &Config, root: &Path, urls: &Urls, qr: bool) -> String {
    render_served(config, Served::One(root), urls, qr)
}

/// [`render`] for several or named roots under a top level, listed in the order given.
pub fn render_roots(config: &Config, roots: &[Mount], urls: &Urls, qr: bool) -> String {
    render_served(config, Served::Several(roots), urls, qr)
}

fn render_served(config: &Config, served: Served, urls: &Urls, qr: bool) -> String {
    let prefix = &config.path_prefix;
    let mut out = String::new();
    let _ = writeln!(out, "serv v{}", env!("CARGO_PKG_VERSION"));
    if let Some(title) = &config.title {
        let _ = writeln!(out, "  Title:    {title}");
    }
    // The single served file, and the single served folder.
    let (file, folder) = match served {
        Served::One(root) if root.is_file() => (Some(root), None),
        Served::One(root) => (None, Some(root)),
        Served::Several(_) => (None, None),
    };
    match served {
        Served::One(root) => {
            let label = if file.is_some() { "File:" } else { "Root:" };
            let _ = writeln!(out, "  {label:<9} {}", root.display());
        }
        Served::Several(roots) => {
            let _ = writeln!(out, "  Roots:");
            for Mount { name, root } in roots {
                let _ = writeln!(out, "    {name} -> {}", root.canon.display());
            }
        }
    }
    for local in &urls.local {
        let _ = writeln!(out, "  Local:    {}", root_url(prefix, local));
    }
    for lan in &urls.lan {
        let _ = writeln!(out, "  Network:  {}", root_url(prefix, lan));
    }
    for addr in &config.address {
        if let BindAddr::Unix(path) = addr {
            let _ = writeln!(out, "  Socket:   {}", path.display());
        }
    }
    // `validate` has already stopped serv for a name or a list it refuses.
    if let Ok(Some(header)) = config.auth_header() {
        let from: Vec<String> = header
            .trusted()
            .iter()
            .map(|entry| match entry {
                TrustedProxy::Unix => "the Unix socket".to_string(),
                net => net.to_string(),
            })
            .collect();
        // As the admin wrote it: `HeaderName` keeps only the lower-case form.
        let name = config.auth_header.as_deref().unwrap_or_default().trim();
        let _ = writeln!(out, "  Sign-in:  {name} header from {}", and_list(&from));
    }
    if config.random_route {
        let _ = writeln!(
            out,
            "  Route:    {} (random, new on every start)",
            prefix.join("/")
        );
    }
    if let Some(file) = file
        && let Some(base) = urls.lan.first().or(urls.local.first())
    {
        let name = crate::safe_path::served_name(&config.root, file);
        let path = format!("/{}?view", crate::media::encode_path(&name));
        let _ = writeln!(out, "  Viewer:   {}", prefix.url(base, &path));
    }
    if config.webdav {
        if let Some(base) = urls.lan.first().or(urls.local.first()) {
            // Read-write needs a password sign-in (the write door never opens for anonymous or a
            // proxy's header) and a rule that grants a write operation.
            let mode = if config.has_passwords() && config.access().is_ok_and(|a| a.any_write()) {
                "read-write for signed-in users who may write"
            } else {
                "read-only"
            };
            let _ = writeln!(out, "  WebDAV:   {} ({mode})", prefix.url(base, "/dav/"));
        }
        // No root under a top level can be called `dav`, so nothing there is shadowed.
        if folder.is_some_and(|root| root.join("dav").exists()) {
            let _ = writeln!(
                out,
                "  ! {} is now the WebDAV mount, so the files in the root's dav folder \
                 are not reachable at their regular URLs.",
                prefix.join("/dav/")
            );
        }
    }
    let mut write = config.write_ops();
    let mut folders: BTreeMap<std::path::PathBuf, Ops> = BTreeMap::new();
    for (op, dir) in &config.allow_dirs {
        // `validate` has already stopped serv for a value `parse_dir` refuses.
        if let Ok(path) = parse_dir(dir) {
            if path.as_os_str().is_empty() {
                // `.` and `/` are the whole share, the same as the bare flag.
                write = write.with(*op);
            } else {
                let ops = folders.entry(path).or_insert(Ops::NONE);
                *ops = ops.with(*op);
            }
        }
    }
    // What each folder really allows: the bare flags plus its own rule and those above it.
    let lines: Vec<(String, Ops)> = folders
        .keys()
        .map(|path| {
            let ops = folders
                .iter()
                .filter(|(other, _)| path.starts_with(other))
                .fold(write, |all, (_, ops)| all.union(*ops));
            let name = path
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            (name, ops)
        })
        .filter(|(_, ops)| *ops != write)
        .collect();
    // With `--anonymous` or `[[access]]` rules, the rule table takes the place of the write lines.
    let table =
        (config.anonymous || config.anonymous_dir.is_some() || !config.file_access.is_empty())
            .then(|| config.access().ok())
            .flatten();
    if let Some(access) = &table {
        out.push_str(&access_table(access));
        if access.open_write() {
            let _ = writeln!(
                out,
                "  ! Anyone who can reach this server can change files where a rule grants anyone a write operation."
            );
        }
    }
    if table.is_none() && write.any_write() {
        let _ = writeln!(
            out,
            "  ! Write mode is ON: visitors can {}.",
            write_actions(write)
        );
    }
    for (name, ops) in lines.iter().filter(|_| table.is_none()) {
        let _ = writeln!(
            out,
            "  ! Write mode is ON in /{name}: visitors can {}.",
            write_actions(*ops)
        );
    }
    if table.is_none() && (write.any_write() || !lines.is_empty()) && !config.has_auth() {
        let _ = writeln!(
            out,
            "  ! No auth is set: anyone who can reach this server can change files."
        );
    }
    if let Some(warning) = plain_http_auth_warning(config) {
        let _ = writeln!(out, "  ! {warning}");
    }
    if config.live_reload {
        let _ = writeln!(
            out,
            "  ! Live reload is ON: served HTML gets a reload script injected."
        );
    }
    if qr
        && let Some(first) = urls.lan.first()
        && let Some(code) = qr_code(&root_url(prefix, first))
    {
        out.push('\n');
        out.push_str(&code);
        out.push('\n');
    }
    let _ = writeln!(out, "\nHit Ctrl-C to stop.");
    out
}

/// A Unicode half-block QR code of `text`.
pub fn qr_code(text: &str) -> Option<String> {
    let code = QrCode::new(text.as_bytes()).ok()?;
    Some(
        code.render::<Dense1x2>()
            .dark_color(Dense1x2::Light)
            .light_color(Dense1x2::Dark)
            .quiet_zone(true)
            .build(),
    )
}

/// Prints the banner to stdout unless `-s`. The QR code needs `--no-qr` off and a TTY.
pub fn print(config: &Config, root: &Path, port: u16) {
    print_served(config, Served::One(root), port);
}

/// [`print()`] for several or named roots under a top level.
pub fn print_roots(config: &Config, roots: &[Mount], port: u16) {
    print_served(config, Served::Several(roots), port);
}

fn print_served(config: &Config, served: Served, port: u16) {
    if config.silent {
        return;
    }
    let urls = urls_for(config, port, &interface_ips());
    let qr = config.qr && std::io::stdout().is_terminal();
    print!("{}", render_served(config, served, &urls, qr));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_url_adds_the_prefix_and_a_slash() {
        let none = PathPrefix::default();
        assert_eq!(
            root_url(&none, "http://10.0.0.2:8080"),
            "http://10.0.0.2:8080"
        );
        let files = PathPrefix::parse("/files").unwrap();
        assert_eq!(
            root_url(&files, "http://10.0.0.2:8080"),
            "http://10.0.0.2:8080/files/"
        );
        let deep = PathPrefix::parse("/a/b").unwrap();
        assert_eq!(
            root_url(&deep, "https://[::1]:443"),
            "https://[::1]:443/a/b/"
        );
    }
}
