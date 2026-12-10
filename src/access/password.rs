//! Passwords as digests: parsing `sha256:<hex>` and `sha512:<hex>`, and comparing in constant time.
//!
//! A password is written plain or as a hash, `sha256:<64 hex>` or `sha512:<128 hex>`, of the
//! password's exact bytes (no salt, no newline). Anything that starts with one of those scheme
//! names and a `:` is always a hash: if the rest is not the right length of hex digits it is an
//! error, never a plain password. Plain passwords are hashed with SHA-256 when parsed, so every
//! check compares digests of the same length and timing does not show a password's length.
//!
//! A [`Presented`] holds the digests of the password a request sent, one per scheme, so a list
//! of N users costs two hashes and not N.

use std::fmt::{self, Write as _};
use std::str::FromStr;

use sha2::{Digest, Sha256, Sha512};
use subtle::{Choice, ConstantTimeEq};
use thiserror::Error;

/// A hash function a password can be stored as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheme {
    Sha256,
    Sha512,
}

impl Scheme {
    /// Every scheme.
    pub const ALL: [Scheme; 2] = [Scheme::Sha256, Scheme::Sha512];

    /// The lowercase name that starts a hash, such as `sha256`.
    pub const fn name(self) -> &'static str {
        match self {
            Scheme::Sha256 => "sha256",
            Scheme::Sha512 => "sha512",
        }
    }

    /// How many hex digits the digest takes.
    pub const fn hex_len(self) -> usize {
        match self {
            Scheme::Sha256 => 64,
            Scheme::Sha512 => 128,
        }
    }

    /// The stored form of `password`: `sha256:<lowercase hex>` or `sha512:<lowercase hex>`.
    pub fn hash(self, password: &[u8]) -> String {
        let digest: Vec<u8> = match self {
            Scheme::Sha256 => Sha256::digest(password).to_vec(),
            Scheme::Sha512 => Sha512::digest(password).to_vec(),
        };
        let mut out = String::with_capacity(self.name().len() + 1 + self.hex_len());
        out.push_str(self.name());
        out.push(':');
        for b in digest {
            let _ = write!(out, "{b:02x}");
        }
        out
    }
}

impl fmt::Display for Scheme {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for Scheme {
    type Err = String;

    fn from_str(s: &str) -> Result<Scheme, String> {
        Scheme::ALL
            .into_iter()
            .find(|scheme| scheme.name().eq_ignore_ascii_case(s))
            .ok_or_else(|| {
                let names: Vec<&str> = Scheme::ALL.iter().map(|s| s.name()).collect();
                format!("unknown hash `{s}`: use {}", names.join(" or "))
            })
    }
}

/// Why a password was refused. Messages never show the value.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum PasswordError {
    /// The value starts with `scheme:` but is not `len` hex digits after it.
    #[error(
        "a {scheme} hash must be {len} hex characters (0-9, a-f) after `{scheme}:`. A password \
         that starts with `{scheme}:` is always read as a hash; run `serv --hash-password` to \
         make one"
    )]
    BadHash { scheme: Scheme, len: usize },
}

#[derive(Clone)]
enum Stored {
    Sha256([u8; 32]),
    Sha512([u8; 64]),
}

/// A password as the digest it is compared by.
#[derive(Clone)]
pub struct Password(Stored);

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Password({})", self.scheme())
    }
}

impl Password {
    /// Parses a password as written: a `sha256:`/`sha512:` hash, or a plain password.
    ///
    /// The scheme name matches in any case and the hex may be either case. A plain password is
    /// stored as its SHA-256.
    pub fn parse(spec: &str) -> Result<Password, PasswordError> {
        let bytes = spec.as_bytes();
        for scheme in Scheme::ALL {
            let name = scheme.name().as_bytes();
            let n = name.len();
            let is_hash =
                bytes.len() > n && bytes[..n].eq_ignore_ascii_case(name) && bytes[n] == b':';
            if !is_hash {
                continue;
            }
            let bad = PasswordError::BadHash {
                scheme,
                len: scheme.hex_len(),
            };
            let rest = &bytes[n + 1..];
            if rest.len() != scheme.hex_len() {
                return Err(bad);
            }
            let stored = match scheme {
                Scheme::Sha256 => Stored::Sha256(decode_hex(rest).ok_or(bad)?),
                Scheme::Sha512 => Stored::Sha512(decode_hex(rest).ok_or(bad)?),
            };
            return Ok(Password(stored));
        }
        Ok(Password(Stored::Sha256(Sha256::digest(bytes).into())))
    }

    /// The hash this password is compared by.
    pub fn scheme(&self) -> Scheme {
        match self.0 {
            Stored::Sha256(_) => Scheme::Sha256,
            Stored::Sha512(_) => Scheme::Sha512,
        }
    }

    /// Whether `given` is this password, compared as digests in constant time.
    pub fn matches(&self, given: &Presented) -> Choice {
        match &self.0 {
            Stored::Sha256(d) => d.ct_eq(&given.sha256),
            Stored::Sha512(d) => d.ct_eq(&given.sha512),
        }
    }
}

/// The password a request sent, hashed once per scheme.
pub struct Presented {
    sha256: [u8; 32],
    sha512: [u8; 64],
}

impl Presented {
    pub fn new(password: &[u8]) -> Presented {
        Presented {
            sha256: Sha256::digest(password).into(),
            sha512: Sha512::digest(password).into(),
        }
    }
}

/// Decodes exactly `N` bytes from `2 * N` hex digits of either case, or `None`.
fn decode_hex<const N: usize>(hex: &[u8]) -> Option<[u8; N]> {
    if hex.len() != 2 * N {
        return None;
    }
    let mut out = [0u8; N];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = (nibble(hex[2 * i])? << 4) | nibble(hex[2 * i + 1])?;
    }
    Some(out)
}

fn nibble(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}
