//! The startup banner: version, root, URLs, warnings and a QR code of the LAN URL.

use std::fmt::Write as _;
use std::io::IsTerminal;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;

use qrcode::QrCode;
use qrcode::render::unicode::Dense1x2;

use crate::access::{Op, Ops};
use crate::config::Config;
use crate::prefix::PathPrefix;

/// URLs the server answers on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Urls {
    /// The loopback URL, when the bind address covers loopback.
    pub local: Option<String>,
    /// URLs reachable from other machines.
    pub lan: Vec<String>,
}

/// Non-loopback, non-link-local IPv4 addresses of this machine's interfaces.
pub fn interface_ipv4s() -> Vec<Ipv4Addr> {
    let mut ips: Vec<Ipv4Addr> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| match i.ip() {
            IpAddr::V4(v4) if !v4.is_loopback() && !v4.is_link_local() => Some(v4),
            _ => None,
        })
        .collect();
    ips.sort();
    ips.dedup();
    ips
}

/// Builds the URL list for a bind address and port, given the machine's interface IPs.
pub fn urls_for(config: &Config, port: u16, ips: &[Ipv4Addr]) -> Urls {
    let scheme = config.scheme();
    let url = |ip: IpAddr| format!("{scheme}://{}", SocketAddr::new(ip, port));
    let addr = config.address;
    if addr.is_unspecified() {
        Urls {
            local: Some(url(IpAddr::V4(Ipv4Addr::LOCALHOST))),
            lan: ips.iter().map(|ip| url(IpAddr::V4(*ip))).collect(),
        }
    } else if addr.is_loopback() {
        Urls {
            local: Some(url(addr)),
            lan: Vec::new(),
        }
    } else {
        Urls {
            local: None,
            lan: vec![url(addr)],
        }
    }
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
    urls_for(config, port, &interface_ipv4s())
        .lan
        .iter()
        .map(|origin| root_url(&config.path_prefix, origin))
        .collect()
}

/// The origin to open with `-o`, or to show first. Add the prefix with [`PathPrefix::url`].
pub fn primary_url(config: &Config, port: u16) -> String {
    let urls = urls_for(config, port, &[]);
    urls.local
        .or_else(|| urls.lan.into_iter().next())
        .unwrap_or_default()
}

/// What visitors can do with the write operations in `ops`. All four keeps the long-standing
/// wording; a subset names each operation.
fn write_actions(ops: Ops) -> String {
    if ops == Ops::WRITE {
        return "upload, rename and delete files".to_string();
    }
    let names: Vec<&str> = ops
        .iter()
        .filter_map(|op| match op {
            Op::Upload => Some("upload"),
            Op::Mkdir => Some("create folders"),
            Op::Rename => Some("rename"),
            Op::Delete => Some("delete"),
            Op::Read => None,
        })
        .collect();
    match names.as_slice() {
        [] => String::new(),
        [only] => (*only).to_string(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    }
}

/// Renders the banner. `urls` holds origins; `config.path_prefix` is added to each one. `qr`
/// draws a QR code of the first LAN URL when there is one.
pub fn render(config: &Config, root: &Path, urls: &Urls, qr: bool) -> String {
    let prefix = &config.path_prefix;
    let mut out = String::new();
    let _ = writeln!(out, "serv v{}", env!("CARGO_PKG_VERSION"));
    let _ = writeln!(out, "  Root:     {}", root.display());
    if let Some(local) = &urls.local {
        let _ = writeln!(out, "  Local:    {}", root_url(prefix, local));
    }
    for lan in &urls.lan {
        let _ = writeln!(out, "  Network:  {}", root_url(prefix, lan));
    }
    if config.webdav {
        if let Some(base) = urls.lan.first().or(urls.local.as_ref()) {
            let _ = writeln!(out, "  WebDAV:   {} (read-only)", prefix.url(base, "/dav/"));
        }
        if root.join("dav").exists() {
            let _ = writeln!(
                out,
                "  ! {} is now the WebDAV mount, so the files in the root's dav folder \
                 are not reachable at their regular URLs.",
                prefix.join("/dav/")
            );
        }
    }
    let write = config.write_ops();
    if write.any_write() {
        let _ = writeln!(
            out,
            "  ! Write mode is ON: visitors can {}.",
            write_actions(write)
        );
        if !config.has_auth() {
            let _ = writeln!(
                out,
                "  ! No auth is set: anyone who can reach this server can change files."
            );
        }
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
    if config.silent {
        return;
    }
    let urls = urls_for(config, port, &interface_ipv4s());
    let qr = config.qr && std::io::stdout().is_terminal();
    print!("{}", render(config, root, &urls, qr));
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
