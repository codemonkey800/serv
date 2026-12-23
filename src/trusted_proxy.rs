//! The reverse proxies serv believes, and where a request came from.
//!
//! [`TrustedProxy`] is one entry of the trusted list: an IP address, a CIDR range, or `unix`.
//! [`Peer`] is what an entry is compared with: the other end of the connection a request arrived
//! on. It is never read from a header such as `X-Forwarded-For`, which the client can write.

use std::{
    fmt,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    str::FromStr,
};

use axum::{extract::ConnectInfo, http::Extensions};
use serde::{
    Deserialize, Deserializer,
    de::{self, Visitor},
};

/// One `--trusted-proxy` entry.
///
/// `Unix` exists on every OS so that a `match` needs no `cfg`, but parsing one fails off Unix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustedProxy {
    /// Any TCP peer inside this network.
    Net(Net),
    /// Whoever connects over one of serv's Unix sockets.
    Unix,
}

/// A network: its address has no host bits set. A bare address is a /32 or /128.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Net {
    addr: IpAddr,
    /// At least 1 and at most the width of `addr`'s family. A prefix of 0 would trust everyone.
    prefix: u8,
}

/// Marker extension on every request that arrives over a Unix socket. Such a request has no
/// `ConnectInfo`, and neither does one driven through the router in-process, which must not be
/// mistaken for a socket peer.
#[derive(Debug, Clone, Copy)]
pub struct UnixPeer;

/// Where a request came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Peer {
    /// A TCP peer, in canonical form: an IPv4-mapped IPv6 address is the IPv4 one.
    Ip(IpAddr),
    /// A Unix socket.
    Unix,
    /// Nothing says, so nothing is trusted.
    Unknown,
}

/// The config file's `trusted-proxy` key: one entry as a string, or a non-empty list of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedProxies(pub Vec<TrustedProxy>);

/// Why a string is not a [`TrustedProxy`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParseTrustedProxyError {
    /// Not an IP address, a hostname included.
    #[error("use an IP address, a range like 10.0.0.0/8, or unix; hostnames are not looked up")]
    NotAnAddress,
    /// A prefix of 0.
    #[error("a prefix of 0 would trust every client; list your proxy's address or its network")]
    TrustsEveryone,
    /// A prefix that is empty, not a number, or wider than the address.
    #[error("the prefix after / must be a number from 1 to {max}")]
    BadPrefix {
        /// 32 for IPv4, 128 for IPv6.
        max: u8,
    },
    /// An address inside the network rather than the network itself. It is refused rather than
    /// rounded down, which would trust more than what was written.
    #[error("the address has bits set past /{prefix}; for that network write {network}/{prefix}")]
    HostBits {
        /// The address with those bits cleared.
        network: IpAddr,
        /// The prefix as written.
        prefix: u8,
    },
    /// An IPv4-mapped IPv6 address. Peers are compared in canonical form, so it would never
    /// match.
    #[error("write an IPv4-mapped address in its IPv4 form, {0}")]
    Mapped(Ipv4Addr),
    /// `unix` on a platform without Unix sockets.
    #[error("unix: Unix sockets are not supported on this platform")]
    Unsupported,
}

/// The number of bits in an address of `addr`'s family.
fn width(addr: IpAddr) -> u8 {
    match addr {
        IpAddr::V4(_) => 32,
        IpAddr::V6(_) => 128,
    }
}

/// `addr` with everything past the first `prefix` bits cleared. `prefix` must be from 1 to the
/// width of the family.
fn mask(addr: IpAddr, prefix: u8) -> IpAddr {
    let host_bits = u32::from(width(addr) - prefix);
    match addr {
        IpAddr::V4(ip) => Ipv4Addr::from_bits(ip.to_bits() & (u32::MAX << host_bits)).into(),
        IpAddr::V6(ip) => Ipv6Addr::from_bits(ip.to_bits() & (u128::MAX << host_bits)).into(),
    }
}

impl Net {
    /// Whether `ip` is in the network. An IPv4 network holds no IPv6 address, and the reverse.
    pub fn contains(&self, ip: IpAddr) -> bool {
        // The family check comes first: `mask` can't take a prefix wider than the address.
        ip.is_ipv4() == self.addr.is_ipv4() && mask(ip, self.prefix) == self.addr
    }
}

impl FromStr for Net {
    type Err = ParseTrustedProxyError;

    fn from_str(s: &str) -> Result<Net, ParseTrustedProxyError> {
        let (addr, prefix) = match s.split_once('/') {
            Some((addr, prefix)) => (addr, Some(prefix)),
            None => (s, None),
        };
        let addr: IpAddr = addr
            .parse()
            .map_err(|_| ParseTrustedProxyError::NotAnAddress)?;
        if let IpAddr::V6(v6) = addr
            && let Some(v4) = v6.to_ipv4_mapped()
        {
            return Err(ParseTrustedProxyError::Mapped(v4));
        }
        let max = width(addr);
        let prefix = match prefix {
            None => max,
            // `u8::from_str` also takes a leading `+`.
            Some(text) => text
                .parse::<u8>()
                .ok()
                .filter(|&n| n <= max && !text.starts_with('+'))
                .ok_or(ParseTrustedProxyError::BadPrefix { max })?,
        };
        if prefix == 0 {
            return Err(ParseTrustedProxyError::TrustsEveryone);
        }
        let network = mask(addr, prefix);
        if network != addr {
            return Err(ParseTrustedProxyError::HostBits { network, prefix });
        }
        Ok(Net { addr, prefix })
    }
}

impl fmt::Display for Net {
    /// The address, with `/prefix` unless the network is that one address.
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.addr.fmt(f)?;
        if self.prefix != width(self.addr) {
            write!(f, "/{}", self.prefix)?;
        }
        Ok(())
    }
}

impl FromStr for TrustedProxy {
    type Err = ParseTrustedProxyError;

    fn from_str(s: &str) -> Result<TrustedProxy, ParseTrustedProxyError> {
        match s.trim() {
            "unix" if cfg!(unix) => Ok(TrustedProxy::Unix),
            "unix" => Err(ParseTrustedProxyError::Unsupported),
            s => s.parse().map(TrustedProxy::Net),
        }
    }
}

impl fmt::Display for TrustedProxy {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            TrustedProxy::Net(net) => net.fmt(f),
            TrustedProxy::Unix => f.write_str("unix"),
        }
    }
}

impl Peer {
    /// The peer of the request that carries `extensions`.
    pub fn of(extensions: &Extensions) -> Peer {
        if let Some(ConnectInfo(addr)) = extensions.get::<ConnectInfo<SocketAddr>>() {
            Peer::Ip(addr.ip().to_canonical())
        } else if extensions.get::<UnixPeer>().is_some() {
            Peer::Unix
        } else {
            Peer::Unknown
        }
    }
}

/// Whether some entry of `list` covers `peer`.
pub fn trusts(list: &[TrustedProxy], peer: &Peer) -> bool {
    list.iter().any(|entry| match (entry, peer) {
        (TrustedProxy::Net(net), Peer::Ip(ip)) => net.contains(*ip),
        (TrustedProxy::Unix, Peer::Unix) => true,
        _ => false,
    })
}

impl<'de> Deserialize<'de> for TrustedProxy {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<TrustedProxy, D::Error> {
        struct V;
        impl Visitor<'_> for V {
            type Value = TrustedProxy;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a proxy address")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<TrustedProxy, E> {
                v.parse().map_err(E::custom)
            }
        }
        d.deserialize_str(V)
    }
}

impl From<TrustedProxies> for Vec<TrustedProxy> {
    fn from(p: TrustedProxies) -> Vec<TrustedProxy> {
        p.0
    }
}

impl<'de> Deserialize<'de> for TrustedProxies {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<TrustedProxies, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = TrustedProxies;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a proxy address or a list of them")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<TrustedProxies, E> {
                v.parse()
                    .map(|p| TrustedProxies(vec![p]))
                    .map_err(E::custom)
            }

            fn visit_seq<A: de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<TrustedProxies, A::Error> {
                let mut proxies = Vec::new();
                while let Some(proxy) = seq.next_element::<TrustedProxy>()? {
                    proxies.push(proxy);
                }
                if proxies.is_empty() {
                    return Err(de::Error::custom("needs at least one entry"));
                }
                Ok(TrustedProxies(proxies))
            }
        }
        d.deserialize_any(V)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ParseTrustedProxyError as E;

    fn proxy(s: &str) -> TrustedProxy {
        s.parse().unwrap()
    }

    fn net(s: &str) -> Net {
        s.parse().unwrap()
    }

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    fn refusal(s: &str) -> (E, String) {
        let e = s.parse::<TrustedProxy>().unwrap_err();
        let message = e.to_string();
        (e, message)
    }

    #[test]
    fn parses_every_accepted_form_and_displays_it_back() {
        for text in [
            "127.0.0.1",
            "::1",
            "10.0.0.0/8",
            "192.168.1.0/24",
            "128.0.0.0/1",
            "fd00::/8",
            "2001:db8::1",
        ] {
            let parsed = proxy(text);
            assert_eq!(parsed.to_string(), text);
            assert_eq!(proxy(&parsed.to_string()), parsed);
        }
        // A full-width prefix is the bare address.
        assert_eq!(proxy("127.0.0.1/32"), proxy("127.0.0.1"));
        assert_eq!(proxy("127.0.0.1/32").to_string(), "127.0.0.1");
        assert_eq!(proxy("::1/128").to_string(), "::1");
        assert_eq!(proxy("  10.0.0.0/8\t"), proxy("10.0.0.0/8"));
        assert_ne!(proxy("127.0.0.1"), proxy("::1"));
    }

    #[cfg(unix)]
    #[test]
    fn parses_unix() {
        assert_eq!(proxy(" unix "), TrustedProxy::Unix);
        assert_eq!(TrustedProxy::Unix.to_string(), "unix");
        // Only the exact word, and not the `unix:PATH` of `--address`.
        for text in ["Unix", "UNIX", "unix:/run/serv.sock"] {
            assert_eq!(refusal(text).0, E::NotAnAddress, "{text}");
        }
    }

    #[cfg(not(unix))]
    #[test]
    fn unix_is_unsupported_here() {
        assert_eq!(refusal("unix").0, E::Unsupported);
    }

    #[test]
    fn refuses_a_prefix_of_zero() {
        for text in ["0.0.0.0/0", "::/0", "10.0.0.1/0"] {
            let (e, message) = refusal(text);
            assert_eq!(e, E::TrustsEveryone, "{text}");
            assert!(message.contains("trust every client"), "{message}");
        }
    }

    #[test]
    fn refuses_host_bits_and_names_the_network() {
        let (_, message) = refusal("10.0.0.5/8");
        assert_eq!(
            message,
            "the address has bits set past /8; for that network write 10.0.0.0/8"
        );
        let (_, message) = refusal("fd00::1/8");
        assert!(message.ends_with("write fd00::/8"), "{message}");
        let (_, message) = refusal("192.168.1.255/31");
        assert!(message.ends_with("write 192.168.1.254/31"), "{message}");
    }

    #[test]
    fn refuses_a_bad_prefix() {
        for text in [
            "10.0.0.0/33",
            "10.0.0.0/",
            "10.0.0.0/x",
            "10.0.0.0/+8",
            "10.0.0.0/-1",
            "10.0.0.0/ 8",
            "10.0.0.0/8/8",
            "10.0.0.0/256",
        ] {
            let (e, message) = refusal(text);
            assert_eq!(e, E::BadPrefix { max: 32 }, "{text}");
            assert!(message.ends_with("from 1 to 32"), "{message}");
        }
        let (e, message) = refusal("fd00::/129");
        assert_eq!(e, E::BadPrefix { max: 128 });
        assert!(message.ends_with("from 1 to 128"), "{message}");
    }

    #[test]
    fn refuses_an_ipv4_mapped_address_and_names_the_ipv4_one() {
        for text in ["::ffff:10.0.0.1", "::ffff:10.0.0.0/104"] {
            let (e, message) = refusal(text);
            assert!(matches!(e, E::Mapped(_)), "{text}");
            assert!(message.contains("IPv4 form, 10.0.0."), "{message}");
        }
    }

    #[test]
    fn refuses_what_is_not_an_address() {
        for text in [
            "traefik",
            "localhost",
            "traefik/24",
            "",
            "  ",
            "10.0.0",
            "127.0.0.1:80",
            "[::1]",
        ] {
            let (e, message) = refusal(text);
            assert_eq!(e, E::NotAnAddress, "{text:?}");
            assert!(message.contains("hostnames are not looked up"), "{message}");
        }
    }

    #[test]
    fn contains_stops_at_the_edges_of_the_network() {
        for (network, inside, outside) in [
            (
                "10.0.0.0/8",
                ["10.0.0.0", "10.255.255.255"],
                ["9.255.255.255", "11.0.0.0"],
            ),
            (
                "192.168.1.0/24",
                ["192.168.1.0", "192.168.1.255"],
                ["192.168.0.255", "192.168.2.0"],
            ),
            (
                "fd00::/8",
                ["fd00::", "fdff:ffff:ffff:ffff:ffff:ffff:ffff:ffff"],
                ["fcff:ffff:ffff:ffff:ffff:ffff:ffff:ffff", "fe00::"],
            ),
            (
                "10.0.0.1",
                ["10.0.0.1", "10.0.0.1"],
                ["10.0.0.0", "10.0.0.2"],
            ),
            ("::1", ["::1", "::1"], ["::", "::2"]),
        ] {
            let net = net(network);
            for addr in inside {
                assert!(net.contains(ip(addr)), "{network} should hold {addr}");
            }
            for addr in outside {
                assert!(!net.contains(ip(addr)), "{network} should not hold {addr}");
            }
        }
    }

    #[test]
    fn contains_never_crosses_address_families() {
        assert!(!net("10.0.0.0/8").contains(ip("a00::1")));
        assert!(!net("10.0.0.0/8").contains(ip("::ffff:10.0.0.1")));
        assert!(!net("fd00::/8").contains(ip("253.0.0.1")));
        assert!(!net("::1").contains(ip("127.0.0.1")));
        assert!(!net("127.0.0.1").contains(ip("::1")));
    }

    fn peer(connect: Option<&str>, socket: bool) -> Peer {
        let mut extensions = Extensions::new();
        if let Some(addr) = connect {
            extensions.insert(ConnectInfo(addr.parse::<SocketAddr>().unwrap()));
        }
        if socket {
            extensions.insert(UnixPeer);
        }
        Peer::of(&extensions)
    }

    #[test]
    fn peer_of_reads_the_connection() {
        let mapped = peer(Some("[::ffff:127.0.0.1]:1"), false);
        assert_eq!(mapped, Peer::Ip(ip("127.0.0.1")));
        assert!(trusts(&[proxy("127.0.0.1")], &mapped));
        assert!(trusts(&[proxy("127.0.0.0/8")], &mapped));
        assert!(!trusts(&[proxy("::1")], &mapped));

        assert_eq!(peer(None, true), Peer::Unix);
        assert_eq!(peer(None, false), Peer::Unknown);
        assert_eq!(
            peer(Some("10.0.0.1:9"), true),
            Peer::Ip(ip("10.0.0.1")),
            "an address wins over the marker"
        );
    }

    #[test]
    fn trusts_a_socket_only_by_name_and_an_unknown_peer_never() {
        let ranges = [proxy("128.0.0.0/1"), proxy("::/1"), proxy("10.0.0.1")];
        assert!(!trusts(&ranges, &Peer::Unix));
        assert!(!trusts(&ranges, &Peer::Unknown));
        assert!(trusts(&ranges, &Peer::Ip(ip("10.0.0.1"))));
        assert!(!trusts(&ranges, &Peer::Ip(ip("10.0.0.2"))));
        assert!(!trusts(&[], &Peer::Ip(ip("10.0.0.1"))));

        let with_unix = [TrustedProxy::Unix, proxy("128.0.0.0/1")];
        assert!(trusts(&with_unix, &Peer::Unix));
        assert!(!trusts(&with_unix, &Peer::Unknown));
        assert!(!trusts(&[TrustedProxy::Unix], &Peer::Ip(ip("127.0.0.1"))));
    }

    #[derive(Debug, Deserialize)]
    struct File {
        value: TrustedProxies,
    }

    fn from_toml(value: &str) -> Result<Vec<TrustedProxy>, String> {
        toml::from_str::<File>(&format!("value = {value}"))
            .map(|f| f.value.into())
            .map_err(|e| e.to_string())
    }

    #[test]
    fn toml_takes_a_string_or_a_list() {
        assert_eq!(
            from_toml(r#""127.0.0.1""#).unwrap(),
            vec![proxy("127.0.0.1")]
        );
        assert_eq!(
            from_toml(r#"["127.0.0.1", "10.0.0.0/8"]"#).unwrap(),
            vec![proxy("127.0.0.1"), proxy("10.0.0.0/8")]
        );
    }

    #[test]
    fn toml_refuses_an_empty_list_a_number_and_a_bad_entry() {
        for (value, expected) in [
            ("[]", "needs at least one entry"),
            ("5", "a proxy address or a list of them"),
            ("[5]", "a proxy address"),
            (r#""traefik""#, "hostnames are not looked up"),
            (r#"["127.0.0.1", "10.0.0.5/8"]"#, "write 10.0.0.0/8"),
        ] {
            let message = from_toml(value).unwrap_err();
            assert!(message.contains(expected), "{value}: {message}");
        }
    }
}
