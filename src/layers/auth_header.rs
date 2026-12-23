//! The `--auth-header` header: a reverse proxy that already signs people in names the caller
//! in it.
//!
//! [`AuthHeader`] is the header's name with the `--trusted-proxy` list, and
//! [`AuthHeader::claim`] reads what one request says through it. The header is only text that
//! any client can send, so it says nothing unless the request's [`Peer`] is a trusted proxy.

use axum::extract::Request;
use axum::http::HeaderName;

use crate::trusted_proxy::{Peer, TrustedProxy, trusts};

/// Names that already mean something to HTTP, the browser, serv or its `-P` forwarding, in lower
/// case. A user name in one of them would be a silent misconfiguration.
const REFUSED_NAMES: &[&str] = &[
    "authorization",
    "proxy-authorization",
    "cookie",
    "set-cookie",
    "host",
    "origin",
    "referer",
    "user-agent",
    "connection",
    "keep-alive",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "content-length",
    "content-type",
    "content-encoding",
    "content-range",
    "range",
    "expect",
    "accept",
    "accept-encoding",
    "accept-language",
    "forwarded",
    "via",
    "x-forwarded-for",
    "x-forwarded-host",
    "x-forwarded-proto",
    "x-forwarded-prefix",
    "x-real-ip",
    "x-serv-write",
    "x-serv-ui",
    "x-requested-with",
    "service-worker",
    "upload-token",
    "upload-offset",
    "upload-length",
    "destination",
    "depth",
    "overwrite",
    "lock-token",
    "if",
    "timeout",
    "x-expected-entity-length",
];

/// Whole families of such names.
const REFUSED_PREFIXES: &[&str] = &["sec-", "if-", "access-control-"];

/// Why a string can't be the `--auth-header` name.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AuthHeaderError {
    /// Not a header name at all.
    #[error("{0:?} is not a header name; use one like X-Forwarded-User")]
    Invalid(String),
    /// A name from [`REFUSED_NAMES`] or [`REFUSED_PREFIXES`].
    #[error(
        "{0:?} is a header that HTTP or serv already uses; use one that only your proxy sets, \
         like X-Forwarded-User"
    )]
    Taken(String),
}

/// `--auth-header` with its `--trusted-proxy` list, checked.
#[derive(Debug, Clone)]
pub struct AuthHeader {
    name: HeaderName,
    trusted: Vec<TrustedProxy>,
}

/// What a request says through the header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Claim<'a> {
    /// No header, or an empty one from a trusted proxy: nobody is named.
    Absent,
    /// The header, with any value, from a peer that is not a trusted proxy.
    Untrusted,
    /// More than one field line. A proxy that appends instead of replacing lets the client's own
    /// copy through, so none of them is picked.
    Repeated,
    /// A value that no name can equal.
    NotUtf8,
    /// The whole value, as sent. Whether it is a declared user is the caller's question.
    Name(&'a str),
}

impl AuthHeader {
    /// Checks the header name. `name` may have any case and surrounding spaces.
    pub fn new(name: &str, trusted: Vec<TrustedProxy>) -> Result<AuthHeader, AuthHeaderError> {
        let name = name.trim();
        // `HeaderName` is lower case from here on, as the lists are.
        let parsed: HeaderName = name
            .parse()
            .map_err(|_| AuthHeaderError::Invalid(name.to_string()))?;
        let lower = parsed.as_str();
        if REFUSED_NAMES.contains(&lower) || REFUSED_PREFIXES.iter().any(|p| lower.starts_with(p)) {
            return Err(AuthHeaderError::Taken(name.to_string()));
        }
        Ok(AuthHeader {
            name: parsed,
            trusted,
        })
    }

    pub fn name(&self) -> &HeaderName {
        &self.name
    }

    pub fn trusted(&self) -> &[TrustedProxy] {
        &self.trusted
    }

    /// What `req` says through the header. The peer is judged before the value, so an untrusted
    /// client learns nothing from the shape of what it sent.
    pub fn claim<'a>(&self, req: &'a Request) -> Claim<'a> {
        let mut lines = req.headers().get_all(&self.name).iter();
        let Some(value) = lines.next() else {
            return Claim::Absent;
        };
        if !trusts(&self.trusted, &Peer::of(req.extensions())) {
            return Claim::Untrusted;
        }
        if lines.next().is_some() {
            return Claim::Repeated;
        }
        if value.is_empty() {
            return Claim::Absent;
        }
        // Not `to_str`, which refuses anything but ASCII: names may hold other letters.
        match std::str::from_utf8(value.as_bytes()) {
            Ok(name) => Claim::Name(name),
            Err(_) => Claim::NotUtf8,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use axum::body::Body;
    use axum::extract::ConnectInfo;
    use axum::http::HeaderValue;

    use super::*;
    use crate::trusted_proxy::UnixPeer;

    fn header(trusted: &[&str]) -> AuthHeader {
        let trusted = trusted.iter().map(|t| t.parse().unwrap()).collect();
        AuthHeader::new("X-User", trusted).unwrap()
    }

    /// Where a test request comes from.
    #[derive(Debug, Clone, Copy)]
    enum From {
        Ip(&'static str),
        Socket,
        Nowhere,
    }

    fn request(from: From, values: &[&[u8]]) -> Request {
        let mut req = Request::new(Body::empty());
        match from {
            From::Ip(addr) => {
                let addr: SocketAddr = addr.parse().unwrap();
                req.extensions_mut().insert(ConnectInfo(addr));
            }
            From::Socket => {
                req.extensions_mut().insert(UnixPeer);
            }
            From::Nowhere => {}
        }
        for value in values {
            let value = HeaderValue::from_bytes(value).unwrap();
            req.headers_mut()
                .append(HeaderName::from_static("x-user"), value);
        }
        req
    }

    const PROXY: From = From::Ip("10.0.0.1:5000");

    #[test]
    fn refuses_every_name_that_is_already_used() {
        let prefixed = ["sec-foo", "if-foo", "access-control-foo"];
        for name in REFUSED_NAMES.iter().copied().chain(prefixed) {
            let upper = name.to_ascii_uppercase();
            let mixed: String = name
                .chars()
                .enumerate()
                .map(|(i, c)| {
                    if i % 2 == 0 {
                        c.to_ascii_uppercase()
                    } else {
                        c
                    }
                })
                .collect();
            for spelling in [name.to_string(), upper, mixed, format!(" {name} ")] {
                let e = AuthHeader::new(&spelling, Vec::new()).unwrap_err();
                assert!(matches!(e, AuthHeaderError::Taken(_)), "{spelling:?}: {e}");
                let message = e.to_string();
                assert!(message.contains("HTTP or serv already uses"), "{message}");
                assert!(message.contains("X-Forwarded-User"), "{message}");
            }
        }
    }

    #[test]
    fn takes_the_names_proxies_use() {
        for name in [
            "X-Forwarded-User",
            "Remote-User",
            "X-Remote-User",
            "X-Auth-Request-User",
            "Tailscale-User-Login",
            "Cf-Access-Authenticated-User-Email",
            "X-Webauth-User",
        ] {
            let header = AuthHeader::new(name, Vec::new()).unwrap();
            assert_eq!(header.name().as_str(), name.to_ascii_lowercase());
        }
        let header = AuthHeader::new("  X-User\t", vec![TrustedProxy::Unix]).unwrap();
        assert_eq!(header.name().as_str(), "x-user");
        assert_eq!(header.trusted(), [TrustedProxy::Unix]);
    }

    #[test]
    fn refuses_what_is_not_a_header_name() {
        for name in ["x user", "", "   ", "x:y", "x\ny", "josé"] {
            let e = AuthHeader::new(name, Vec::new()).unwrap_err();
            assert!(matches!(e, AuthHeaderError::Invalid(_)), "{name:?}: {e}");
            assert!(e.to_string().contains("X-Forwarded-User"), "{e}");
        }
    }

    #[test]
    fn no_header_is_absent_whoever_asks() {
        let header = header(&["10.0.0.1"]);
        for from in [
            PROXY,
            From::Ip("10.0.0.2:5000"),
            From::Socket,
            From::Nowhere,
        ] {
            assert_eq!(header.claim(&request(from, &[])), Claim::Absent, "{from:?}");
        }
    }

    #[test]
    fn an_untrusted_peer_is_untrusted_whatever_it_sends() {
        let header = header(&["10.0.0.1"]);
        for from in [From::Ip("10.0.0.2:5000"), From::Socket, From::Nowhere] {
            let values: [&[&[u8]]; 4] = [&[b"bob"], &[b""], &[b"bob", b"alice"], &[b"\xff"]];
            for values in values {
                assert_eq!(
                    header.claim(&request(from, values)),
                    Claim::Untrusted,
                    "{from:?} {values:?}"
                );
            }
        }
    }

    #[test]
    fn a_trusted_peer_names_one_user() {
        let header = header(&["10.0.0.1"]);
        let cases: [(&[&[u8]], Claim); 8] = [
            (&[b"bob"], Claim::Name("bob")),
            (&[b""], Claim::Absent),
            (&[b"bob", b"alice"], Claim::Repeated),
            (&[b"bob", b"bob"], Claim::Repeated),
            (&[b"", b"bob"], Claim::Repeated),
            (&[b"\xff"], Claim::NotUtf8),
            (&["josé".as_bytes()], Claim::Name("josé")),
            (&[b"alice b, mallory"], Claim::Name("alice b, mallory")),
        ];
        for (values, expected) in cases {
            assert_eq!(
                header.claim(&request(PROXY, values)),
                expected,
                "{values:?}"
            );
        }
    }

    #[test]
    fn the_header_name_matches_in_any_case() {
        let header = AuthHeader::new("x-USER", vec!["10.0.0.1".parse().unwrap()]).unwrap();
        let mut req = request(PROXY, &[]);
        req.headers_mut().insert(
            HeaderName::from_bytes(b"X-User").unwrap(),
            HeaderValue::from_static("Bob"),
        );
        // The value keeps its case.
        assert_eq!(header.claim(&req), Claim::Name("Bob"));
    }

    #[cfg(unix)]
    #[test]
    fn a_socket_is_trusted_only_by_name() {
        let header = header(&["unix"]);
        assert_eq!(
            header.claim(&request(From::Socket, &[b"bob"])),
            Claim::Name("bob")
        );
        for from in [From::Nowhere, PROXY] {
            assert_eq!(
                header.claim(&request(from, &[b"bob"])),
                Claim::Untrusted,
                "{from:?}"
            );
        }
    }

    #[test]
    fn an_ipv4_mapped_peer_is_its_ipv4_address() {
        let header = header(&["10.0.0.1"]);
        let mapped = request(From::Ip("[::ffff:10.0.0.1]:5000"), &[b"bob"]);
        assert_eq!(header.claim(&mapped), Claim::Name("bob"));
    }
}
