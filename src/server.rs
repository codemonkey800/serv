//! Binding and serving, plain and TLS.

use std::io;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};

use anyhow::{Context, Result};
use axum::Router;
use axum_server::Handle;
use axum_server::tls_rustls::RustlsConfig;
use socket2::SockRef;
use tokio::net::{TcpListener, TcpSocket};

use crate::bind::BindAddr;
use crate::config::{AUTO_PORT_END, AUTO_PORT_START, Config};

/// Why [`bind`] or [`bind_first_free`] failed.
#[derive(Debug, thiserror::Error)]
pub enum BindError {
    #[error("cannot listen on {addr}")]
    Listen {
        addr: SocketAddr,
        #[source]
        source: io::Error,
    },
    #[error("no free port in {start}..={end} on {addresses}")]
    NoFreePort {
        addresses: String,
        start: u16,
        end: u16,
    },
}

impl BindError {
    /// The underlying I/O error kind; `AddrInUse` when no port was free.
    pub fn kind(&self) -> io::ErrorKind {
        match self {
            BindError::Listen { source, .. } => source.kind(),
            BindError::NoFreePort { .. } => io::ErrorKind::AddrInUse,
        }
    }
}

/// Opens one listener. IPv6 sockets are v6-only so `::` and `0.0.0.0` can share a
/// port on every OS; `SO_REUSEADDR` is set off Windows, as `TcpListener::bind` does.
fn listen(addr: SocketAddr) -> io::Result<TcpListener> {
    let socket = match addr {
        SocketAddr::V4(_) => TcpSocket::new_v4()?,
        SocketAddr::V6(_) => {
            let socket = TcpSocket::new_v6()?;
            SockRef::from(&socket).set_only_v6(true)?;
            socket
        }
    };
    #[cfg(not(windows))]
    socket.set_reuseaddr(true)?;
    socket.bind(addr)?;
    socket.listen(1024)
}

/// Binds every address on one port, in order. Port 0: the first address takes an
/// ephemeral port and the rest bind that same port. On an error the listeners made
/// so far are dropped.
///
/// With `best_effort_v6`, an IPv6 address that fails with anything but `AddrInUse`
/// is skipped (a host without IPv6), as long as another listener is already bound.
/// So is `::` when IPv6 is unusable (see [`ipv6_usable`]), since binding it can
/// succeed on a host with IPv6 disabled by sysctl.
fn bind_all(
    addrs: &[IpAddr],
    port: u16,
    best_effort_v6: bool,
) -> Result<Vec<TcpListener>, BindError> {
    bind_all_with(addrs, port, best_effort_v6, ipv6_usable)
}

/// Whether IPv6 works on this host: `[::1]` can be listened on. Binding `::` alone
/// proves nothing, it succeeds with `net.ipv6.conf.all.disable_ipv6=1`.
fn ipv6_usable() -> bool {
    listen(SocketAddr::new(Ipv6Addr::LOCALHOST.into(), 0)).is_ok()
}

/// [`bind_all`] with the IPv6 probe passed in, so tests can fake a host without IPv6.
fn bind_all_with(
    addrs: &[IpAddr],
    port: u16,
    best_effort_v6: bool,
    v6_usable: impl Fn() -> bool,
) -> Result<Vec<TcpListener>, BindError> {
    let mut listeners: Vec<TcpListener> = Vec::with_capacity(addrs.len());
    let mut port = port;
    for &ip in addrs {
        let addr = SocketAddr::new(ip, port);
        if best_effort_v6
            && ip == IpAddr::V6(Ipv6Addr::UNSPECIFIED)
            && !listeners.is_empty()
            && !v6_usable()
        {
            tracing::debug!("skipping {addr}: IPv6 is not usable on this host");
            continue;
        }
        let listener = match listen(addr) {
            Ok(listener) => listener,
            Err(source)
                if best_effort_v6
                    && ip.is_ipv6()
                    && !listeners.is_empty()
                    && source.kind() != io::ErrorKind::AddrInUse =>
            {
                tracing::debug!("skipping {addr}: {source}");
                continue;
            }
            Err(source) => return Err(BindError::Listen { addr, source }),
        };
        if port == 0 {
            port = listener
                .local_addr()
                .map_err(|source| BindError::Listen { addr, source })?
                .port();
        }
        listeners.push(listener);
    }
    Ok(listeners)
}

/// The IP addresses of `config.address`.
fn config_ips(config: &Config) -> Vec<IpAddr> {
    config.address.iter().filter_map(BindAddr::ip).collect()
}

/// Most times `-p 0` picks a new ephemeral port when a later address has it taken.
const EPHEMERAL_ATTEMPTS: usize = 16;

/// Binds per `-p`: an explicit port fails if busy on any address; port 0 takes an
/// ephemeral port (retrying if a later address has it taken); no port walks
/// 8080..=8100 for the first one free on every address.
pub async fn bind(config: &Config) -> Result<Vec<TcpListener>, BindError> {
    let addrs = config_ips(config);
    match config.port {
        Some(0) => {
            let mut last = None;
            for _ in 0..EPHEMERAL_ATTEMPTS {
                match bind_all(&addrs, 0, config.address_is_default) {
                    Ok(listeners) => return Ok(listeners),
                    Err(e) if e.kind() == io::ErrorKind::AddrInUse && addrs.len() > 1 => {
                        last = Some(e)
                    }
                    Err(e) => return Err(e),
                }
            }
            Err(last.expect("at least one attempt was made"))
        }
        Some(port) => bind_all(&addrs, port, config.address_is_default),
        None => bind_first_free(config, AUTO_PORT_START, AUTO_PORT_END).await,
    }
}

/// Binds the first port in `start..=end` that is free on every configured address.
pub async fn bind_first_free(
    config: &Config,
    start: u16,
    end: u16,
) -> Result<Vec<TcpListener>, BindError> {
    let addrs = config_ips(config);
    for port in start..=end {
        match bind_all(&addrs, port, config.address_is_default) {
            Ok(listeners) => return Ok(listeners),
            Err(e) if e.kind() == io::ErrorKind::AddrInUse => continue,
            Err(e) => return Err(e),
        }
    }
    Err(BindError::NoFreePort {
        addresses: addrs
            .iter()
            .map(IpAddr::to_string)
            .collect::<Vec<_>>()
            .join(" and "),
        start,
        end,
    })
}

/// Serves plain HTTP until `shutdown` resolves, then drains connections.
pub async fn serve_plain(
    listener: TcpListener,
    app: Router,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<()> {
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown)
    .await?;
    Ok(())
}

/// Reads the `-C`/`-K` PEM files once, so several listeners can share the result.
pub async fn load_tls(config: &Config) -> Result<RustlsConfig> {
    RustlsConfig::from_pem_file(&config.cert, &config.key)
        .await
        .with_context(|| {
            format!(
                "cannot load TLS cert {} and key {}",
                config.cert.display(),
                config.key.display()
            )
        })
}

/// Serves HTTPS with the `-C`/`-K` PEM files until `shutdown` resolves, then drains
/// connections like [`serve_plain`].
pub async fn serve_tls(
    listener: TcpListener,
    app: Router,
    config: &Config,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<()> {
    let tls = load_tls(config).await?;
    serve_tls_with(listener, app, tls, shutdown).await
}

/// [`serve_tls`] with the certificate already loaded.
pub async fn serve_tls_with(
    listener: TcpListener,
    app: Router,
    tls: RustlsConfig,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<()> {
    let handle = Handle::new();
    let on_shutdown = handle.clone();
    tokio::spawn(async move {
        shutdown.await;
        on_shutdown.graceful_shutdown(None);
    });
    axum_server::from_tcp_rustls(listener.into_std()?, tls)?
        .handle(handle)
        .serve(app.into_make_service_with_connect_info::<SocketAddr>())
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const V4_ALL: IpAddr = IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED);
    const V6_ALL: IpAddr = IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED);
    const V4_LO: IpAddr = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);
    const V6_LO: IpAddr = IpAddr::V6(std::net::Ipv6Addr::LOCALHOST);

    fn have_ipv6() -> bool {
        let ok = listen(SocketAddr::new(V6_LO, 0)).is_ok();
        if !ok {
            eprintln!("skipping: no IPv6 loopback on this host");
        }
        ok
    }

    #[tokio::test]
    async fn wildcards_of_both_families_share_a_port() {
        if !have_ipv6() {
            return;
        }
        let ls = bind_all(&[V4_ALL, V6_ALL], 0, false).unwrap();
        assert_eq!(ls.len(), 2);
        let (a, b) = (ls[0].local_addr().unwrap(), ls[1].local_addr().unwrap());
        assert!(a.is_ipv4() && b.is_ipv6());
        assert_eq!(a.port(), b.port());
    }

    #[tokio::test]
    async fn loopbacks_of_both_families_share_a_port_and_accept() {
        if !have_ipv6() {
            return;
        }
        let ls = bind_all(&[V4_LO, V6_LO], 0, false).unwrap();
        let port = ls[0].local_addr().unwrap().port();
        assert_eq!(ls[1].local_addr().unwrap().port(), port);
        for (l, ip) in ls.iter().zip([V4_LO, V6_LO]) {
            let client = tokio::net::TcpStream::connect(SocketAddr::new(ip, port));
            let (accepted, connected) = tokio::join!(l.accept(), client);
            accepted.unwrap();
            connected.unwrap();
        }
    }

    #[tokio::test]
    async fn busy_second_address_is_addr_in_use_and_frees_the_first() {
        if !have_ipv6() {
            return;
        }
        // A port that is busy on ::1 only: bind both on port 0, drop the IPv4 one.
        let mut both = bind_all(&[V4_LO, V6_LO], 0, false).unwrap();
        let port = both[0].local_addr().unwrap().port();
        let _v6 = both.pop().unwrap();
        drop(both);

        let err = bind_all(&[V4_LO, V6_LO], port, false).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AddrInUse);
        assert!(err.to_string().contains(&format!("[::1]:{port}")), "{err}");
        // The IPv4 listener made before the failure is gone again.
        listen(SocketAddr::new(V4_LO, port)).expect("IPv4 side of the port is free");
    }

    /// An IPv6 address no host owns, so binding it fails with `AddrNotAvailable`.
    const V6_UNOWNED: IpAddr = IpAddr::V6(std::net::Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1));

    #[tokio::test]
    async fn best_effort_skips_an_ipv6_address_that_cannot_bind() {
        let ls = bind_all(&[V4_LO, V6_UNOWNED], 0, true).unwrap();
        assert_eq!(ls.len(), 1);
        assert!(ls[0].local_addr().unwrap().is_ipv4());

        let err = bind_all(&[V4_LO, V6_UNOWNED], 0, false).unwrap_err();
        assert!(err.to_string().contains("2001:db8::1"), "{err}");
    }

    #[tokio::test]
    async fn best_effort_skips_wildcard_v6_when_the_probe_fails() {
        let ls = bind_all_with(&[V4_LO, V6_ALL], 0, true, || false).unwrap();
        assert_eq!(ls.len(), 1);
        assert!(ls[0].local_addr().unwrap().is_ipv4());
    }

    #[tokio::test]
    async fn best_effort_keeps_wildcard_v6_when_the_probe_passes() {
        if !have_ipv6() {
            return;
        }
        let ls = bind_all_with(&[V4_LO, V6_ALL], 0, true, || true).unwrap();
        assert_eq!(ls.len(), 2);
    }

    #[tokio::test]
    async fn probe_is_ignored_unless_best_effort_or_a_listener_exists() {
        if !have_ipv6() {
            return;
        }
        // An address the user listed: no skipping, whatever the probe says.
        let ls = bind_all_with(&[V4_LO, V6_ALL], 0, false, || false).unwrap();
        assert_eq!(ls.len(), 2);
        // `::` alone: never skipped, the process needs one listener.
        let ls = bind_all_with(&[V6_ALL], 0, true, || false).unwrap();
        assert_eq!(ls.len(), 1);
    }

    #[tokio::test]
    async fn best_effort_still_fails_when_ipv6_port_is_taken() {
        if !have_ipv6() {
            return;
        }
        let mut both = bind_all(&[V4_ALL, V6_ALL], 0, false).unwrap();
        let port = both[0].local_addr().unwrap().port();
        let _v6 = both.pop().unwrap();
        drop(both);

        let err = bind_all(&[V4_ALL, V6_ALL], port, true).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AddrInUse);
    }
}
