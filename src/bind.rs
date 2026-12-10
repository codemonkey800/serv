//! Addresses serv listens on.
//!
//! [`BindAddr`] is the one type the flag, the environment variable and the config file all
//! produce. It holds an IP address, or a Unix socket path written `unix:<path>`.

use std::{
    fmt,
    net::{AddrParseError, IpAddr, Ipv4Addr, Ipv6Addr},
    path::PathBuf,
    str::FromStr,
};

use serde::{
    Deserialize, Deserializer,
    de::{self, Visitor},
};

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
