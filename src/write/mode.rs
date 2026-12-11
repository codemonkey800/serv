//! The file mode `--upload-mode` gives every uploaded file.

use std::fmt;

use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer};
use thiserror::Error;

/// A file mode from `000` to `777`, as `--upload-mode` takes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UploadMode(u32);

/// Why a value was rejected by [`UploadMode::parse`]. Each variant carries the value as written.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ModeError {
    #[error("{0:?} is not a file mode; use three octal digits, like 644 or 0644")]
    NotAMode(String),
    #[error(
        "{0:?} sets setuid, setgid or sticky, which an upload mode can't; use a mode up to 777"
    )]
    SpecialBits(String),
}

impl UploadMode {
    /// Parses three octal digits with an optional single leading `0`: `644` and `0644` both mean
    /// `0o644`. A four-digit value that starts with `1` to `7` sets setuid, setgid or sticky,
    /// which is refused. Nothing is trimmed.
    pub fn parse(s: &str) -> Result<UploadMode, ModeError> {
        let octal = |c: char| ('0'..='7').contains(&c);
        if !(3..=4).contains(&s.len()) || !s.chars().all(octal) {
            return Err(ModeError::NotAMode(s.to_owned()));
        }
        if s.len() == 4 && !s.starts_with('0') {
            return Err(ModeError::SpecialBits(s.to_owned()));
        }
        u32::from_str_radix(s, 8)
            .map(UploadMode)
            .map_err(|_| ModeError::NotAMode(s.to_owned()))
    }

    /// The permission bits, like `0o644`.
    pub fn bits(self) -> u32 {
        self.0
    }

    /// Sets this mode on `file` through its open handle (`fchmod`), never by path, so a link
    /// swapped in for the file is not followed. The file is synced so the mode is on disk
    /// before the file moves into place. Off Unix there are no file modes, and `validate`
    /// refuses the flag, so this does nothing.
    pub fn apply(self, file: &std::fs::File) -> std::io::Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(self.0))?;
            file.sync_all()
        }
        #[cfg(not(unix))]
        {
            let _ = file;
            Ok(())
        }
    }
}

impl fmt::Display for UploadMode {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{:03o}", self.0)
    }
}

/// Reads a string through [`UploadMode::parse`]. A number is refused, because TOML reads `644`
/// as decimal and the mode would come out wrong without a sound.
impl<'de> Deserialize<'de> for UploadMode {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<UploadMode, D::Error> {
        struct V;
        impl Visitor<'_> for V {
            type Value = UploadMode;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a string of octal digits like \"644\"")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<UploadMode, E> {
                UploadMode::parse(v).map_err(E::custom)
            }

            fn visit_i64<E: de::Error>(self, _: i64) -> Result<UploadMode, E> {
                Err(E::custom(NUMBER))
            }

            fn visit_u64<E: de::Error>(self, _: u64) -> Result<UploadMode, E> {
                Err(E::custom(NUMBER))
            }
        }
        d.deserialize_any(V)
    }
}

const NUMBER: &str = "write the mode as a string, like \"644\"; a bare number is read as decimal";

#[cfg(test)]
mod tests {
    use super::*;

    fn bits(s: &str) -> u32 {
        UploadMode::parse(s).unwrap().bits()
    }

    #[test]
    fn accepts_three_digits_with_an_optional_leading_zero() {
        assert_eq!(bits("644"), 0o644);
        assert_eq!(bits("0644"), 0o644);
        assert_eq!(bits("000"), 0);
        assert_eq!(bits("777"), 0o777);
        assert_eq!(bits("0777"), 0o777);
        assert_eq!(bits("600"), 0o600);
    }

    #[test]
    fn refuses_what_is_not_a_mode() {
        for s in [
            "", "64", "7", "00644", "0o644", "888", "64a", " 644", "u=rw", "-644",
        ] {
            assert_eq!(
                UploadMode::parse(s),
                Err(ModeError::NotAMode(s.to_owned())),
                "{s:?}"
            );
        }
    }

    #[test]
    fn refuses_special_bits_with_their_own_message() {
        for s in ["1777", "4755", "2644"] {
            let e = UploadMode::parse(s).unwrap_err();
            assert_eq!(e, ModeError::SpecialBits(s.to_owned()), "{s:?}");
            assert!(e.to_string().contains("setuid"), "{e}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn apply_sets_the_mode_on_the_open_file() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("f");
        let file = std::fs::File::create(&path).unwrap();
        UploadMode::parse("640").unwrap().apply(&file).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o7777, 0o640);
    }

    #[test]
    fn displays_three_octal_digits() {
        assert_eq!(UploadMode::parse("0644").unwrap().to_string(), "644");
        assert_eq!(UploadMode::parse("000").unwrap().to_string(), "000");
    }
}
