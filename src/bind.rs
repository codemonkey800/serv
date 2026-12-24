//! Addresses serv listens on.
//!
//! [`BindAddr`] is the one type the flag, the environment variable and the config file all
//! produce. It holds an IP address, or a Unix socket path written `unix:<path>`.

use std::{
    fmt, io,
    net::{AddrParseError, IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::PathBuf,
    str::FromStr,
};
#[cfg(unix)]
use std::{
    fs::{self, Permissions},
    os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt},
    path::Path,
};

#[cfg(unix)]
use crate::server::ConnLimits;
#[cfg(unix)]
use axum::Router;
use serde::{
    Deserialize, Deserializer,
    de::{self, Visitor},
};
#[cfg(unix)]
use socket2::{Domain, SockAddr, Socket, Type};
#[cfg(unix)]
use std::sync::Arc;
use tokio::net::TcpListener;
#[cfg(unix)]
use tokio::sync::Semaphore;

/// One address to listen on: an IP address, or the path of a Unix socket.
///
/// `Unix` exists on every OS so that a `match` needs no `cfg`, but parsing one fails off Unix.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum BindAddr {
    Ip(IpAddr),
    /// A Unix domain socket, as written (a relative path resolves against the working directory).
    Unix(PathBuf),
}

/// Why a string is not a [`BindAddr`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParseBindAddrError {
    /// Not an IP address. Prints the std text.
    #[error(transparent)]
    Ip(#[from] AddrParseError),
    /// `unix:` with nothing after it.
    #[error("unix: needs a socket path, like unix:/run/serv.sock")]
    EmptyPath,
    /// A `unix:` address on a platform without Unix sockets.
    #[error("Unix sockets are not supported on this platform")]
    Unsupported,
}

impl BindAddr {
    /// The address serv listens on when none is given: every interface over IPv4 and IPv6,
    /// IPv4 first.
    pub fn defaults() -> Vec<BindAddr> {
        vec![Ipv4Addr::UNSPECIFIED.into(), Ipv6Addr::UNSPECIFIED.into()]
    }

    /// The IP address, if this is one.
    pub fn ip(&self) -> Option<IpAddr> {
        match self {
            BindAddr::Ip(ip) => Some(*ip),
            BindAddr::Unix(_) => None,
        }
    }

    /// Whether only this machine can reach the address. The open-write check uses this. A Unix
    /// socket counts: it is limited by file permissions, which is tighter than loopback.
    pub fn is_loopback(&self) -> bool {
        match self {
            BindAddr::Ip(ip) => ip.is_loopback(),
            BindAddr::Unix(_) => true,
        }
    }

    /// Whether this is `0.0.0.0` or `::`.
    pub fn is_unspecified(&self) -> bool {
        match self {
            BindAddr::Ip(ip) => ip.is_unspecified(),
            BindAddr::Unix(_) => false,
        }
    }
}

impl FromStr for BindAddr {
    type Err = ParseBindAddrError;

    fn from_str(s: &str) -> Result<BindAddr, ParseBindAddrError> {
        let s = s.trim();
        let Some(path) = s.strip_prefix("unix:") else {
            return Ok(BindAddr::Ip(s.parse::<IpAddr>()?));
        };
        if path.is_empty() {
            return Err(ParseBindAddrError::EmptyPath);
        }
        if cfg!(unix) {
            Ok(BindAddr::Unix(PathBuf::from(path)))
        } else {
            Err(ParseBindAddrError::Unsupported)
        }
    }
}

impl fmt::Display for BindAddr {
    /// The bare IP address, without brackets, or `unix:<path>`.
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            BindAddr::Ip(ip) => ip.fmt(f),
            BindAddr::Unix(path) => write!(f, "unix:{}", path.display()),
        }
    }
}

impl From<IpAddr> for BindAddr {
    fn from(ip: IpAddr) -> BindAddr {
        BindAddr::Ip(ip)
    }
}

impl From<Ipv4Addr> for BindAddr {
    fn from(ip: Ipv4Addr) -> BindAddr {
        BindAddr::Ip(ip.into())
    }
}

impl From<Ipv6Addr> for BindAddr {
    fn from(ip: Ipv6Addr) -> BindAddr {
        BindAddr::Ip(ip.into())
    }
}

impl<'de> Deserialize<'de> for BindAddr {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<BindAddr, D::Error> {
        struct V;
        impl Visitor<'_> for V {
            type Value = BindAddr;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an address")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<BindAddr, E> {
                v.parse().map_err(E::custom)
            }
        }
        d.deserialize_str(V)
    }
}

/// Drops exact repeats (the first one stays) and every specific address whose family's wildcard
/// is also listed: `0.0.0.0` covers every IPv4 address, `::` every IPv6 one. Order is kept. A
/// socket is never covered; only its exact repeats are dropped.
///
/// Without this `-a 127.0.0.1 -a 127.0.0.1` would fail as "address in use", and
/// `-a 0.0.0.0 -a 127.0.0.1` would fail on Linux but work on macOS.
pub fn normalize(addrs: Vec<BindAddr>) -> Vec<BindAddr> {
    let wildcard_v4 = addrs.contains(&Ipv4Addr::UNSPECIFIED.into());
    let wildcard_v6 = addrs.contains(&Ipv6Addr::UNSPECIFIED.into());
    let mut out: Vec<BindAddr> = Vec::with_capacity(addrs.len());
    for addr in addrs {
        let covered = match addr.ip() {
            Some(IpAddr::V4(ip)) => wildcard_v4 && !ip.is_unspecified(),
            Some(IpAddr::V6(ip)) => wildcard_v6 && !ip.is_unspecified(),
            None => false,
        };
        if !covered && !out.contains(&addr) {
            out.push(addr);
        }
    }
    out
}

/// The config file's `address` key: one address as a string, or a non-empty list of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Addresses(pub Vec<BindAddr>);

impl From<Addresses> for Vec<BindAddr> {
    fn from(a: Addresses) -> Vec<BindAddr> {
        a.0
    }
}

impl<'de> Deserialize<'de> for Addresses {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Addresses, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Addresses;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an address or a list of addresses")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Addresses, E> {
                v.parse().map(|a| Addresses(vec![a])).map_err(E::custom)
            }

            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Addresses, A::Error> {
                let mut addrs = Vec::new();
                while let Some(addr) = seq.next_element::<BindAddr>()? {
                    addrs.push(addr);
                }
                if addrs.is_empty() {
                    return Err(de::Error::custom("needs at least one address"));
                }
                Ok(Addresses(addrs))
            }
        }
        d.deserialize_any(V)
    }
}

/// The mode of a Unix socket serv creates: read and write for its owner and group, nothing for
/// anyone else. A reverse proxy that runs as another user can connect when that user is in the
/// socket's group.
pub const SOCKET_MODE: u32 = 0o660;

/// A Unix socket serv listens on. Dropping it removes the socket file, if the path still holds
/// the socket serv made.
#[cfg(unix)]
#[derive(Debug)]
pub struct UnixSocket {
    listener: tokio::net::UnixListener,
    path: PathBuf,
    _guard: SocketGuard,
}

/// Unlinks the socket file on drop, but only the very socket it was made for.
#[cfg(unix)]
#[derive(Debug)]
struct SocketGuard {
    path: PathBuf,
    dev: u64,
    ino: u64,
}

#[cfg(unix)]
impl Drop for SocketGuard {
    fn drop(&mut self) {
        let Ok(meta) = fs::symlink_metadata(&self.path) else {
            return;
        };
        if meta.file_type().is_socket() && meta.dev() == self.dev && meta.ino() == self.ino {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(unix)]
impl UnixSocket {
    /// Creates the socket at `path` with mode [`SOCKET_MODE`]. Must be called inside a tokio
    /// runtime.
    ///
    /// A leftover socket that refuses connections is replaced. A path that holds anything else
    /// (a file, a folder, a symlink, a socket another process listens on) is an error and is
    /// left alone.
    pub fn bind(path: &Path) -> io::Result<UnixSocket> {
        remove_if_stale(path)?;

        let abs_path = std::path::absolute(path)?;
        let socket = Socket::new(Domain::UNIX, Type::STREAM, None)?;
        socket.bind(&SockAddr::unix(path)?)?;

        // From here on, dropping the guard removes the new file on any failure. The file is
        // created with the umask's permissions and nobody can connect before `listen`, so the
        // mode is set in between.
        let meta = match fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(e) => {
                // No guard yet, so unlink the file `bind` just made.
                let _ = fs::remove_file(path);
                return Err(e);
            }
        };
        let guard = SocketGuard {
            path: abs_path,
            dev: meta.dev(),
            ino: meta.ino(),
        };
        fs::set_permissions(path, Permissions::from_mode(SOCKET_MODE))?;
        socket.listen(1024)?;
        socket.set_nonblocking(true)?;
        let listener =
            tokio::net::UnixListener::from_std(std::os::unix::net::UnixListener::from(socket))?;
        Ok(UnixSocket {
            listener,
            path: path.to_path_buf(),
            _guard: guard,
        })
    }

    /// The path as it was given.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The tokio listener, for accepting connections.
    pub fn listener(&self) -> &tokio::net::UnixListener {
        &self.listener
    }

    /// Serves `app` on the socket until `shutdown` resolves, then drains connections. The socket
    /// file is removed when this returns or the future is dropped. Requests have no client IP,
    /// so there is no `ConnectInfo`; each one carries the
    /// [`UnixPeer`](crate::trusted_proxy::UnixPeer) marker instead.
    pub async fn serve(
        self,
        app: Router,
        shutdown: impl Future<Output = ()> + Send + 'static,
    ) -> anyhow::Result<()> {
        let limits = ConnLimits::default();
        self.serve_with_limits(
            app,
            limits,
            Arc::new(Semaphore::new(limits.max_connections)),
            shutdown,
        )
        .await
    }

    pub(crate) async fn serve_with_limits(
        self,
        app: Router,
        limits: ConnLimits,
        slots: Arc<Semaphore>,
        shutdown: impl Future<Output = ()> + Send,
    ) -> anyhow::Result<()> {
        // The guard lives until the end of the function, so the file is removed afterwards.
        let UnixSocket {
            listener,
            _guard: guard,
            ..
        } = self;
        let _guard = guard;
        // Says these requests came over a socket, which a missing `ConnectInfo` alone doesn't.
        let app = app.layer(axum::Extension(crate::trusted_proxy::UnixPeer));
        crate::server::serve_limited(
            listener,
            app,
            |_| None,
            axum_server::accept::DefaultAcceptor::new(),
            limits,
            slots,
            shutdown,
        )
        .await;
        Ok(())
    }
}

/// Removes the socket at `path` when it is a leftover: a socket that refuses connections.
/// Nothing else is ever removed. Symlinks are not followed.
#[cfg(unix)]
fn remove_if_stale(path: &Path) -> io::Result<()> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        // Nothing there. A missing parent folder is for `bind` to report.
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if !meta.file_type().is_socket() {
        return Err(not_a_socket());
    }
    // A non-blocking probe, so a server with a full backlog can't hang startup.
    let probe = Socket::new(Domain::UNIX, Type::STREAM, None)?;
    probe.set_nonblocking(true)?;
    match probe.connect(&SockAddr::unix(path)?) {
        Ok(()) => Err(in_use()),
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => Err(in_use()),
        Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => {
            // The path was probed by name, so make sure it is still the same socket before
            // unlinking it: something else may have been put there in the meantime.
            match fs::symlink_metadata(path) {
                Ok(now)
                    if now.file_type().is_socket()
                        && now.dev() == meta.dev()
                        && now.ino() == meta.ino() => {}
                Ok(_) => return Err(not_a_socket()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
                Err(e) => return Err(e),
            }
            match fs::remove_file(path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(e),
            }
        }
        Err(e) => Err(e),
    }
}

#[cfg(unix)]
fn not_a_socket() -> io::Error {
    io::Error::new(
        io::ErrorKind::AlreadyExists,
        "the path exists and is not a socket, so serv won't replace it",
    )
}

#[cfg(unix)]
fn in_use() -> io::Error {
    io::Error::new(
        io::ErrorKind::AddrInUse,
        "another process is listening on it",
    )
}

/// A bound listener: a TCP one, or a Unix socket.
#[derive(Debug)]
#[non_exhaustive]
pub enum Listener {
    Tcp(TcpListener),
    #[cfg(unix)]
    Unix(UnixSocket),
}

impl From<TcpListener> for Listener {
    fn from(l: TcpListener) -> Listener {
        Listener::Tcp(l)
    }
}

#[cfg(unix)]
impl From<UnixSocket> for Listener {
    fn from(s: UnixSocket) -> Listener {
        Listener::Unix(s)
    }
}

impl Listener {
    /// The address this listener is bound to: the IP address of a TCP listener, or the socket
    /// path as given.
    pub fn addr(&self) -> io::Result<BindAddr> {
        match self {
            Listener::Tcp(l) => Ok(BindAddr::Ip(l.local_addr()?.ip())),
            #[cfg(unix)]
            Listener::Unix(s) => Ok(BindAddr::Unix(s.path().to_path_buf())),
        }
    }

    /// The socket address of a TCP listener, `None` for a Unix socket.
    pub fn tcp_addr(&self) -> io::Result<Option<SocketAddr>> {
        match self {
            Listener::Tcp(l) => l.local_addr().map(Some),
            #[cfg(unix)]
            Listener::Unix(_) => Ok(None),
        }
    }
}

/// Why a Unix socket could not be bound.
#[derive(Debug, thiserror::Error)]
#[error("cannot listen on {addr}")]
pub struct SocketBindError {
    pub addr: BindAddr,
    #[source]
    pub source: io::Error,
}

impl SocketBindError {
    /// The underlying I/O error kind.
    pub fn kind(&self) -> io::ErrorKind {
        self.source.kind()
    }
}

/// Binds every [`BindAddr::Unix`] in `addrs`, in order, and skips the IP addresses. If one
/// fails, the sockets made before it are dropped, which removes them again. Must be called
/// inside a tokio runtime.
pub fn bind_sockets(addrs: &[BindAddr]) -> Result<Vec<Listener>, SocketBindError> {
    let mut listeners = Vec::new();
    for addr in addrs {
        let BindAddr::Unix(path) = addr else {
            continue;
        };
        #[cfg(unix)]
        let bound = UnixSocket::bind(path).map(Listener::Unix);
        #[cfg(not(unix))]
        let bound: io::Result<Listener> = {
            let _ = path;
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                ParseBindAddrError::Unsupported,
            ))
        };
        match bound {
            Ok(l) => listeners.push(l),
            Err(source) => {
                return Err(SocketBindError {
                    addr: addr.clone(),
                    source,
                });
            }
        }
    }
    Ok(listeners)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addr(s: &str) -> BindAddr {
        s.parse().unwrap()
    }

    fn list(s: &[&str]) -> Vec<BindAddr> {
        s.iter().map(|s| addr(s)).collect()
    }

    #[derive(Debug, Deserialize)]
    struct File {
        address: Addresses,
    }

    fn file(toml: &str) -> Result<Vec<BindAddr>, String> {
        toml::from_str::<File>(toml)
            .map(|f| f.address.into())
            .map_err(|e| e.to_string())
    }

    #[test]
    fn parses_and_displays_ipv4() {
        let a = addr("192.168.1.5");
        assert_eq!(a, BindAddr::Ip(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 5))));
        assert_eq!(a.to_string(), "192.168.1.5");
        assert_eq!(a.ip(), Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 5))));
    }

    #[test]
    fn parses_and_displays_ipv6_without_brackets() {
        let a = addr("::1");
        assert_eq!(a, BindAddr::Ip(IpAddr::V6(Ipv6Addr::LOCALHOST)));
        assert_eq!(a.to_string(), "::1");
        assert_eq!(addr("2001:db8::1").to_string(), "2001:db8::1");
    }

    #[test]
    fn trims_whitespace_around_an_address() {
        assert_eq!(addr(" ::1"), BindAddr::from(Ipv6Addr::LOCALHOST));
        assert_eq!(addr("127.0.0.1 "), BindAddr::from(Ipv4Addr::LOCALHOST));
    }

    #[test]
    fn rejects_hostnames_and_brackets() {
        assert!("localhost".parse::<BindAddr>().is_err());
        assert!("[::1]".parse::<BindAddr>().is_err());
        assert!("".parse::<BindAddr>().is_err());
        assert!("127.0.0.1,::1".parse::<BindAddr>().is_err());
    }

    #[test]
    fn error_is_the_std_text() {
        let want = "nope".parse::<IpAddr>().unwrap_err().to_string();
        assert_eq!("nope".parse::<BindAddr>().unwrap_err().to_string(), want);
    }

    #[cfg(unix)]
    #[test]
    fn unix_addresses_round_trip() {
        for s in [
            "unix:/run/serv.sock",
            "unix:rel/s.sock",
            "unix:/tmp/a b/s.sock",
        ] {
            let a = addr(s);
            assert_eq!(a.to_string(), s);
            assert_eq!(a.to_string().parse::<BindAddr>().unwrap(), a);
        }
        assert_eq!(
            addr("unix:/run/serv.sock"),
            BindAddr::Unix(PathBuf::from("/run/serv.sock"))
        );
        assert_eq!(addr(" unix:/s.sock "), addr("unix:/s.sock"));
    }

    #[cfg(unix)]
    #[test]
    fn unix_address_needs_a_path() {
        let err = "unix:".parse::<BindAddr>().unwrap_err();
        assert_eq!(err, ParseBindAddrError::EmptyPath);
        assert!(err.to_string().contains("unix:/run/serv.sock"), "{err}");
        // The prefix is lower-case only; anything else is an IP parse error.
        assert!("UNIX:/s.sock".parse::<BindAddr>().is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_socket_counts_as_local() {
        let a = addr("unix:/run/serv.sock");
        assert_eq!(a.ip(), None);
        assert!(a.is_loopback());
        assert!(!a.is_unspecified());
    }

    #[cfg(unix)]
    #[test]
    fn normalize_keeps_a_socket_next_to_wildcards_and_drops_its_repeat() {
        let got = normalize(list(&[
            "unix:/a.sock",
            "0.0.0.0",
            "::",
            "unix:/b.sock",
            "unix:/a.sock",
            "127.0.0.1",
        ]));
        assert_eq!(
            got,
            list(&["unix:/a.sock", "0.0.0.0", "::", "unix:/b.sock"])
        );
    }

    #[cfg(unix)]
    #[test]
    fn addresses_from_toml_with_a_socket() {
        assert_eq!(
            file("address = \"unix:/run/serv.sock\"").unwrap(),
            list(&["unix:/run/serv.sock"])
        );
        assert_eq!(
            file("address = [\"127.0.0.1\", \"unix:/run/serv.sock\"]").unwrap(),
            list(&["127.0.0.1", "unix:/run/serv.sock"])
        );
        let err = file("address = \"unix:\"").unwrap_err();
        assert!(err.contains("needs a socket path"), "{err}");
    }

    #[cfg(not(unix))]
    #[test]
    fn unix_address_is_not_supported_here() {
        let err = "unix:/run/serv.sock".parse::<BindAddr>().unwrap_err();
        assert_eq!(err, ParseBindAddrError::Unsupported);
        assert!(err.to_string().contains("not supported"), "{err}");
    }

    #[test]
    fn converts_from_ip_types() {
        assert_eq!(BindAddr::from(Ipv4Addr::LOCALHOST), addr("127.0.0.1"));
        assert_eq!(BindAddr::from(Ipv6Addr::LOCALHOST), addr("::1"));
        assert_eq!(
            BindAddr::from(IpAddr::V4(Ipv4Addr::LOCALHOST)),
            addr("127.0.0.1")
        );
    }

    #[test]
    fn loopback_and_unspecified() {
        assert!(addr("127.0.0.1").is_loopback());
        assert!(addr("::1").is_loopback());
        assert!(!addr("0.0.0.0").is_loopback());
        assert!(!addr("::").is_loopback());
        assert!(!addr("192.168.1.5").is_loopback());
        assert!(addr("0.0.0.0").is_unspecified());
        assert!(addr("::").is_unspecified());
        assert!(!addr("127.0.0.1").is_unspecified());
    }

    #[test]
    fn defaults_are_both_wildcards_ipv4_first() {
        assert_eq!(BindAddr::defaults(), list(&["0.0.0.0", "::"]));
    }

    #[test]
    fn normalize_drops_repeats_and_keeps_order() {
        let got = normalize(list(&["::1", "127.0.0.1", "::1", "127.0.0.1", "10.0.0.2"]));
        assert_eq!(got, list(&["::1", "127.0.0.1", "10.0.0.2"]));
    }

    #[test]
    fn normalize_wildcard_covers_its_own_family_only() {
        let got = normalize(list(&["127.0.0.1", "0.0.0.0", "::1", "10.0.0.2"]));
        assert_eq!(got, list(&["0.0.0.0", "::1"]));

        let got = normalize(list(&["127.0.0.1", "::", "::1", "fe80::1"]));
        assert_eq!(got, list(&["127.0.0.1", "::"]));

        let got = normalize(list(&["0.0.0.0", "::", "127.0.0.1", "::1"]));
        assert_eq!(got, list(&["0.0.0.0", "::"]));
    }

    #[test]
    fn normalize_leaves_a_clean_list_alone() {
        let l = list(&["127.0.0.1", "::1"]);
        assert_eq!(normalize(l.clone()), l);
        assert!(normalize(Vec::new()).is_empty());
    }

    #[test]
    fn addresses_from_a_string() {
        assert_eq!(file("address = \"::1\"").unwrap(), list(&["::1"]));
    }

    #[test]
    fn addresses_from_a_list() {
        assert_eq!(
            file("address = [\"127.0.0.1\", \"::1\"]").unwrap(),
            list(&["127.0.0.1", "::1"])
        );
    }

    #[test]
    fn addresses_string_is_not_comma_split() {
        assert!(file("address = \"127.0.0.1,::1\"").is_err());
    }

    #[test]
    fn addresses_reject_an_empty_list() {
        let err = file("address = []").unwrap_err();
        assert!(err.contains("needs at least one address"), "{err}");
    }

    #[test]
    fn addresses_reject_wrong_types_and_bad_entries() {
        let err = file("address = 1").unwrap_err();
        assert!(err.contains("an address or a list of addresses"), "{err}");
        let err = file("address = [1]").unwrap_err();
        assert!(err.contains("an address"), "{err}");
        assert!(file("address = \"localhost\"").is_err());
        assert!(file("address = [\"127.0.0.1\", \"nope\"]").is_err());
    }
}
