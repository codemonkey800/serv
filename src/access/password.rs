//! Parses and verifies Argon2id PHC strings and legacy SHA password digests.

use std::fmt::{self, Write as _};
use std::str::FromStr;
use std::sync::Arc;

use argon2::{
    Algorithm, Argon2, MIN_SALT_LEN, Params, PasswordHash, PasswordHasher, PasswordVerifier,
    Version,
};

use sha2::{Digest, Sha256, Sha512};
use subtle::{Choice, ConstantTimeEq};
use thiserror::Error;

/// Maximum memory in KiB that one configured hash may request.
const MAX_MEMORY_KIB: u32 = 1024 * 1024;
/// Maximum number of passes a configured hash may request.
const MAX_PASSES: u32 = 10;
/// Maximum number of lanes a configured hash may request.
const MAX_LANES: u32 = 16;
/// Salt length in bytes for newly generated hashes.
const SALT_BYTES: usize = 16;

/// A hash function a password can be stored as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheme {
    Argon2id,
    Sha256,
    Sha512,
}

impl Scheme {
    /// Every scheme.
    pub const ALL: [Scheme; 3] = [Scheme::Argon2id, Scheme::Sha256, Scheme::Sha512];

    pub(super) const SHA_SCHEMES: [Scheme; 2] = [Scheme::Sha256, Scheme::Sha512];

    /// The lowercase name that starts a hash, such as `sha256`.
    pub const fn name(self) -> &'static str {
        match self {
            Scheme::Argon2id => "argon2id",
            Scheme::Sha256 => "sha256",
            Scheme::Sha512 => "sha512",
        }
    }

    /// How many hex digits the digest takes, or zero for the PHC scheme.
    pub const fn hex_len(self) -> usize {
        match self {
            Scheme::Argon2id => 0,
            Scheme::Sha256 => 64,
            Scheme::Sha512 => 128,
        }
    }

    /// The stored form of `password`, with a fresh random salt for Argon2id.
    pub fn hash(self, password: &[u8]) -> String {
        let digest: Vec<u8> = match self {
            Scheme::Argon2id => {
                let salt = rand::random::<[u8; SALT_BYTES]>();
                // RustCrypto defaults to Argon2id v19 with the OWASP baseline (19456, 2, 1).
                return Argon2::default()
                    .hash_password_with_salt(password, &salt)
                    .expect("default Argon2id parameters and a generated salt are valid")
                    .to_string();
            }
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
    /// A malformed Argon2id PHC string or one whose costs exceed the supported limits.
    #[error(
        "a password starting with `$argon2` must be an Argon2id v19 PHC hash with supported costs \
         (at most {MAX_MEMORY_KIB} KiB, {MAX_PASSES} passes and {MAX_LANES} lanes); \
         run `serv --hash-password` to make one"
    )]
    BadArgon2Hash,
}

#[derive(Clone)]
enum Stored {
    Argon2id(Arc<str>),
    Sha256([u8; 32]),
    Sha512([u8; 64]),
}

/// A parsed password hash.
#[derive(Clone)]
pub struct Password(Stored);

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Password({})", self.scheme())
    }
}

impl Password {
    /// Parses an Argon2id PHC string, a `sha256:`/`sha512:` hash, or a plain password.
    ///
    /// The scheme name matches in any case and the hex may be either case. A plain password is
    /// stored as its SHA-256.
    pub fn parse(spec: &str) -> Result<Password, PasswordError> {
        if spec.starts_with("$argon2") {
            validate_argon2id(spec).ok_or(PasswordError::BadArgon2Hash)?;
            return Ok(Password(Stored::Argon2id(Arc::from(spec))));
        }
        let bytes = spec.as_bytes();
        for scheme in Scheme::SHA_SCHEMES {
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
                Scheme::Argon2id => unreachable!("only SHA schemes use hex digests"),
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
            Stored::Argon2id(_) => Scheme::Argon2id,
            Stored::Sha256(_) => Scheme::Sha256,
            Stored::Sha512(_) => Scheme::Sha512,
        }
    }

    /// Whether `given` is this password. Argon2id verification blocks the calling thread.
    pub fn matches(&self, given: &Presented<'_>) -> Choice {
        match &self.0 {
            Stored::Argon2id(hash) => Choice::from(u8::from(verify_argon2id(hash, given.raw))),
            Stored::Sha256(d) => d.ct_eq(&given.sha256),
            Stored::Sha512(d) => d.ct_eq(&given.sha512),
        }
    }

    pub(super) fn argon2id(&self) -> Option<&Arc<str>> {
        match &self.0 {
            Stored::Argon2id(hash) => Some(hash),
            _ => None,
        }
    }
}

fn validate_argon2id(spec: &str) -> Option<()> {
    let hash = PasswordHash::new(spec).ok()?;
    let salt = hash.salt.as_ref()?.len();
    if hash.algorithm != Algorithm::Argon2id.ident()
        || hash.version != Some(Version::V0x13.into())
        || hash.hash.is_none()
        || salt < MIN_SALT_LEN
        || ["m", "t", "p"]
            .iter()
            .any(|name| hash.params.get(*name).is_none())
    {
        return None;
    }
    let params = Params::try_from(&hash).ok()?;
    (params.m_cost() <= MAX_MEMORY_KIB
        && params.t_cost() <= MAX_PASSES
        && params.p_cost() <= MAX_LANES)
        .then_some(())
}

pub(super) fn verify_argon2id(hash: &str, password: &[u8]) -> bool {
    let hash = PasswordHash::new(hash).expect("stored Argon2id hash was validated");
    Argon2::default().verify_password(password, &hash).is_ok()
}

/// The password a request sent and its two SHA digests.
pub struct Presented<'a> {
    raw: &'a [u8],
    sha256: [u8; 32],
    sha512: [u8; 64],
}

impl<'a> Presented<'a> {
    pub fn new(password: &'a [u8]) -> Self {
        Self {
            raw: password,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_verifies_argon2id() {
        let hash = Scheme::Argon2id.hash(b"right");
        let stored = Password::parse(&hash).unwrap();
        assert_eq!(stored.scheme(), Scheme::Argon2id);
        assert!(bool::from(stored.matches(&Presented::new(b"right"))));
        assert!(!bool::from(stored.matches(&Presented::new(b"wrong"))));
    }

    /// A hash `serv --hash-password` printed under argon2 0.5.3 / password-hash 0.5. Hashes users
    /// already put in configs must keep verifying across argon2 upgrades.
    #[test]
    fn verifies_hashes_made_by_argon2_0_5() {
        const HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$6fJsc+bIvVPLBFBgW/iEHA$oml3Gs9i14dpW5eg3sbsLM3EdsAWv+u3rVrM26/ILYY";
        let stored = Password::parse(HASH).unwrap();
        assert_eq!(stored.scheme(), Scheme::Argon2id);
        assert!(bool::from(
            stored.matches(&Presented::new(b"correct horse battery staple"))
        ));
        assert!(!bool::from(
            stored.matches(&Presented::new(b"correct horse battery stapler"))
        ));
    }

    #[test]
    fn new_hashes_keep_the_argon2id_v19_default_format() {
        let hash = Scheme::Argon2id.hash(b"right");
        let rest = hash
            .strip_prefix("$argon2id$v=19$m=19456,t=2,p=1$")
            .expect("default Argon2id v19 parameters");
        let (salt, digest) = rest.split_once('$').unwrap();
        // 16 salt bytes and a 32-byte digest in unpadded B64.
        assert_eq!((salt.len(), digest.len()), (22, 43));
    }

    #[test]
    fn rejects_invalid_argon2_strings_and_excessive_costs() {
        let hash = Scheme::Argon2id.hash(b"right");
        for invalid in [
            "$argon2".into(),
            "$argon2plain".into(),
            hash.replace("$argon2id$", "$argon2i$"),
            hash.replace("v=19", "v=999"),
            hash.replace("m=19456", "m=1048577"),
            hash.replace("t=2", "t=11"),
            hash.replace("p=1", "p=17"),
            hash.replace(",p=1", ""),
            hash.rsplit_once('$').unwrap().0.into(),
            format!("{hash}!"),
        ] {
            assert_eq!(
                Password::parse(&invalid).unwrap_err(),
                PasswordError::BadArgon2Hash
            );
        }
    }
}
