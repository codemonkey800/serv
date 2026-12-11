//! The order the file browser starts in: `--sort` and `--order`.

use std::fmt;

use clap::ValueEnum;
use serde::Deserialize;

/// What `--sort` orders by. `Date` is the modified time; the web UI calls it `mtime`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SortKey {
    Name,
    Size,
    Date,
    Kind,
}

/// The direction `--order` sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SortOrder {
    Asc,
    Desc,
}

impl SortKey {
    /// The direction picking this key starts in, as in the web UI and `ls`: names and kinds run
    /// ascending, sizes and dates run largest and newest first.
    pub fn default_order(self) -> SortOrder {
        match self {
            SortKey::Name | SortKey::Kind => SortOrder::Asc,
            SortKey::Size | SortKey::Date => SortOrder::Desc,
        }
    }

    fn word(self) -> &'static str {
        match self {
            SortKey::Name => "name",
            SortKey::Size => "size",
            SortKey::Date => "date",
            SortKey::Kind => "kind",
        }
    }
}

impl SortOrder {
    fn word(self) -> &'static str {
        match self {
            SortOrder::Asc => "asc",
            SortOrder::Desc => "desc",
        }
    }
}

/// The resolved default sort: a key and its direction, with the key's own default direction
/// already applied. Folders always come first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sort {
    pub key: SortKey,
    pub order: SortOrder,
}

impl Default for Sort {
    /// Name, ascending: the order listings have without the flags.
    fn default() -> Sort {
        Sort {
            key: SortKey::Name,
            order: SortOrder::Asc,
        }
    }
}

impl Sort {
    /// Resolves `--sort` and `--order`. No key means `name`; no order means the key's
    /// [`default_order`](SortKey::default_order).
    pub fn new(key: Option<SortKey>, order: Option<SortOrder>) -> Sort {
        let key = key.unwrap_or(SortKey::Name);
        Sort {
            key,
            order: order.unwrap_or_else(|| key.default_order()),
        }
    }

    /// True for name ascending, the order listings have without the flags.
    pub fn is_default(&self) -> bool {
        *self == Sort::default()
    }
}

impl fmt::Display for Sort {
    /// The wire format: `<key> <order>`, like `date desc`.
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{} {}", self.key.word(), self.order.word())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEYS: [SortKey; 4] = [SortKey::Name, SortKey::Size, SortKey::Date, SortKey::Kind];

    #[test]
    fn default_is_name_ascending() {
        let s = Sort::default();
        assert_eq!((s.key, s.order), (SortKey::Name, SortOrder::Asc));
        assert!(s.is_default());
        assert_eq!(Sort::new(None, None), s);
    }

    #[test]
    fn a_key_alone_takes_its_natural_order() {
        for (key, order) in [
            (SortKey::Name, SortOrder::Asc),
            (SortKey::Size, SortOrder::Desc),
            (SortKey::Date, SortOrder::Desc),
            (SortKey::Kind, SortOrder::Asc),
        ] {
            let s = Sort::new(Some(key), None);
            assert_eq!((s.key, s.order), (key, order), "{key:?}");
            assert_eq!(key.default_order(), order);
        }
    }

    #[test]
    fn an_explicit_order_wins_for_every_key() {
        for key in KEYS {
            for order in [SortOrder::Asc, SortOrder::Desc] {
                let s = Sort::new(Some(key), Some(order));
                assert_eq!((s.key, s.order), (key, order));
            }
        }
    }

    #[test]
    fn an_order_alone_applies_to_name() {
        let s = Sort::new(None, Some(SortOrder::Desc));
        assert_eq!((s.key, s.order), (SortKey::Name, SortOrder::Desc));
        assert!(!s.is_default());
        assert!(Sort::new(Some(SortKey::Name), Some(SortOrder::Asc)).is_default());
    }

    #[test]
    fn only_name_ascending_is_the_default() {
        for key in KEYS {
            for order in [SortOrder::Asc, SortOrder::Desc] {
                let is_name_asc = key == SortKey::Name && order == SortOrder::Asc;
                assert_eq!(Sort::new(Some(key), Some(order)).is_default(), is_name_asc);
            }
        }
    }

    #[test]
    fn display_is_the_wire_format() {
        assert_eq!(
            Sort::new(Some(SortKey::Date), None).to_string(),
            "date desc"
        );
        assert_eq!(Sort::default().to_string(), "name asc");
        assert_eq!(
            Sort::new(Some(SortKey::Size), Some(SortOrder::Asc)).to_string(),
            "size asc"
        );
        assert_eq!(Sort::new(Some(SortKey::Kind), None).to_string(), "kind asc");
    }
}
