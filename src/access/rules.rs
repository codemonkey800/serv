//! The config file's `[[access]]` rules, as written.
//!
//! A rule is a `path` and an `allow` table that maps `anyone`, `users` or a username to a grant.
//! A grant is one word or a list of words: `read`, `upload`, `mkdir`, `rename`, `delete`, `edit`,
//! `write` (the five write operations) or `all`. [`FileRule`] only reads the file. `Config`
//! checks the folders and the names on disk and builds an [`Access`](super::Access) from them.

use std::collections::BTreeMap;
use std::fmt;

use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer};

use super::{Grants, Op, Ops};

/// The words a grant may use, for the error that lists them.
const WORDS: &str = "read, upload, mkdir, rename, delete, edit, write, all";

/// One `[[access]]` entry. Both keys are required and nothing else is allowed, so a top-level
/// key written after an `[[access]]` header (which TOML reads as part of that rule) is an error.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileRule {
    /// The folder, relative to the served root (with several roots, starting with a root's
    /// name), as written.
    pub path: String,
    /// Who gets what: `anyone`, `users` or a username, each with a grant.
    #[serde(deserialize_with = "allow")]
    pub allow: BTreeMap<String, Ops>,
}

impl FileRule {
    /// A rule for tests: each grant is one word, like `("alice", "all")`.
    ///
    /// # Panics
    /// When a word isn't one of the seven.
    pub fn new(path: &str, allow: &[(&str, &str)]) -> FileRule {
        let mut map = BTreeMap::new();
        for (who, word) in allow {
            let ops = word_ops(word).unwrap_or_else(|| panic!("{word:?} is not a grant word"));
            let entry = map.entry(who.to_string()).or_insert(Ops::NONE);
            *entry = entry.union(ops);
        }
        FileRule {
            path: path.to_string(),
            allow: map,
        }
    }

    /// The rule's grants: `anyone` and `users` go to their fields, every other key to `names`.
    pub fn grants(&self) -> Grants {
        let mut grants = Grants::default();
        for (who, ops) in &self.allow {
            match who.as_str() {
                "anyone" => grants.anyone = *ops,
                "users" => grants.users = *ops,
                name => grants = grants.with_named(name, *ops),
            }
        }
        grants
    }
}

/// One grant word as a set of operations, or `None` when it isn't a word.
fn word_ops(word: &str) -> Option<Ops> {
    Some(match word {
        "read" => Ops::of(Op::Read),
        "upload" => Ops::of(Op::Upload),
        "mkdir" => Ops::of(Op::Mkdir),
        "rename" => Ops::of(Op::Rename),
        "delete" => Ops::of(Op::Delete),
        "edit" => Ops::of(Op::Edit),
        "write" => Ops::WRITE,
        "all" => Ops::ALL,
        _ => return None,
    })
}

/// A grant: one word, or a list of words (an empty list grants nothing).
struct Grant(Ops);

impl<'de> Deserialize<'de> for Grant {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Grant, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Grant;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                write!(f, "a grant word or a list of them ({WORDS})")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Grant, E> {
                word_ops(v)
                    .map(Grant)
                    .ok_or_else(|| E::custom(format!("unknown operation {v:?}; use {WORDS}")))
            }

            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Grant, A::Error> {
                let mut ops = Ops::NONE;
                while let Some(word) = seq.next_element::<String>()? {
                    let one = word_ops(&word).ok_or_else(|| {
                        de::Error::custom(format!("unknown operation {word:?}; use {WORDS}"))
                    })?;
                    ops = ops.union(one);
                }
                Ok(Grant(ops))
            }
        }
        d.deserialize_any(V)
    }
}

/// Reads the `allow` table.
fn allow<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, Ops>, D::Error> {
    let raw = BTreeMap::<String, Grant>::deserialize(d)?;
    Ok(raw.into_iter().map(|(who, g)| (who, g.0)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<FileRule, toml::de::Error> {
        toml::from_str(text)
    }

    #[test]
    fn a_grant_is_a_word_or_a_list() {
        let r = parse(
            r#"
            path = "/"
            allow = { anyone = "read", users = ["read", "upload"], alice = "all", bob = [] }
            "#,
        )
        .unwrap();
        assert_eq!(r.allow["anyone"], Ops::READ);
        assert_eq!(r.allow["users"], Ops::READ.with(Op::Upload));
        assert_eq!(r.allow["alice"], Ops::ALL);
        assert_eq!(r.allow["bob"], Ops::NONE);
    }

    #[test]
    fn write_is_the_four_write_operations() {
        let r = parse("path = \"/\"\nallow = { alice = \"write\" }").unwrap();
        assert_eq!(r.allow["alice"], Ops::WRITE);
    }

    #[test]
    fn an_unknown_word_lists_the_eight() {
        let e = parse("path = \"/\"\nallow = { alice = \"move\" }").unwrap_err();
        let m = e.message();
        assert!(m.contains("\"move\""), "{m}");
        assert!(m.contains(WORDS), "{m}");
        let e = parse("path = \"/\"\nallow = { alice = [\"read\", \"Read\"] }").unwrap_err();
        assert!(e.message().contains(WORDS), "{}", e.message());
    }

    #[test]
    fn both_keys_are_required_and_nothing_else_is_allowed() {
        assert!(parse("allow = {}").is_err());
        assert!(parse("path = \"/\"").is_err());
        assert!(parse("path = \"/\"\nallow = {}\nextra = 1").is_err());
    }

    #[test]
    fn grants_split_the_groups_from_the_names() {
        let g = FileRule::new("/", &[("anyone", "read"), ("alice", "all")]).grants();
        assert_eq!(g.anyone, Ops::READ);
        assert_eq!(g.users, Ops::NONE);
        assert_eq!(g.names, vec![("alice".to_string(), Ops::ALL)]);
    }
}
