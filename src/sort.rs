//! The order the file browser starts in: `--sort` and `--order`.

use std::cmp::Ordering;
use std::fmt;

use clap::ValueEnum;
use serde::Deserialize;

use crate::api::list::{Entry, natural_cmp};
use crate::kind;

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

    /// `entries` in this sort, for the plain listings.
    ///
    /// `entries` must be in listing order: folders first, then natural name order. The sort is
    /// stable, so ties keep that name order, as in the web UI (`sortEntries` in
    /// `web/src/browser/order.ts`). Folders stay first. With the default sort the entries are
    /// returned as they are.
    pub fn apply<'a>(&self, entries: &'a [Entry]) -> Vec<&'a Entry> {
        if self.is_default() {
            return entries.iter().collect();
        }
        let directed = |o: Ordering| match self.order {
            SortOrder::Asc => o,
            SortOrder::Desc => o.reverse(),
        };
        let folders_first = |a: &Entry, b: &Entry| b.is_dir.cmp(&a.is_dir);
        match self.key {
            SortKey::Name => {
                let mut out: Vec<&Entry> = entries.iter().collect();
                out.sort_by(|a, b| {
                    folders_first(a, b).then_with(|| directed(natural_cmp(&a.name, &b.name)))
                });
                out
            }
            SortKey::Size | SortKey::Date => {
                let num = |e: &Entry| {
                    if self.key == SortKey::Size {
                        e.size
                    } else {
                        e.mtime
                    }
                };
                let mut out: Vec<&Entry> = entries.iter().collect();
                out.sort_by(|a, b| folders_first(a, b).then_with(|| directed(num(a).cmp(&num(b)))));
                out
            }
            SortKey::Kind => {
                // The labels are built once per entry, not once per comparison.
                let mut out: Vec<(String, &Entry)> = entries
                    .iter()
                    .map(|e| (kind::label(&e.name, e.kind), e))
                    .collect();
                out.sort_by(|(la, a), (lb, b)| {
                    folders_first(a, b).then_with(|| directed(natural_cmp(la, lb)))
                });
                out.into_iter().map(|(_, e)| e).collect()
            }
        }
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

    fn entry(name: &str, is_dir: bool, kind: kind::Kind, size: u64, mtime: u64) -> Entry {
        Entry {
            name: name.into(),
            path: format!("/{name}"),
            kind,
            mime: std::borrow::Cow::Borrowed("application/octet-stream"),
            size,
            mtime,
            is_dir,
            is_symlink: false,
            link_target: None,
            hidden: false,
        }
    }

    /// The fixture of `order.test.ts`, in listing order: folders first, natural name order.
    fn listing() -> Vec<Entry> {
        use kind::Kind::*;
        vec![
            entry("a-dir", true, Directory, 0, 7),
            entry("z-dir", true, Directory, 0, 1),
            entry("b.mp3", false, Audio, 50, 9),
            entry("Img1.png", false, Image, 200, 2),
            entry("img2.png", false, Image, 100, 1),
            entry("img10.png", false, Image, 300, 3),
            entry("notes.md", false, Markdown, 400, 5),
        ]
    }

    fn order_of(key: SortKey, order: SortOrder) -> Vec<String> {
        let entries = listing();
        Sort { key, order }
            .apply(&entries)
            .iter()
            .map(|e| e.name.clone())
            .collect()
    }

    #[test]
    fn the_default_sort_leaves_the_order_alone() {
        assert_eq!(
            order_of(SortKey::Name, SortOrder::Asc),
            [
                "a-dir",
                "z-dir",
                "b.mp3",
                "Img1.png",
                "img2.png",
                "img10.png",
                "notes.md"
            ]
        );
    }

    #[test]
    fn name_runs_both_ways_with_folders_first() {
        assert_eq!(
            order_of(SortKey::Name, SortOrder::Desc),
            [
                "z-dir",
                "a-dir",
                "notes.md",
                "img10.png",
                "img2.png",
                "Img1.png",
                "b.mp3"
            ]
        );
    }

    #[test]
    fn size_runs_both_ways_with_folders_first() {
        assert_eq!(
            order_of(SortKey::Size, SortOrder::Asc),
            [
                "a-dir",
                "z-dir",
                "b.mp3",
                "img2.png",
                "Img1.png",
                "img10.png",
                "notes.md"
            ]
        );
        assert_eq!(
            order_of(SortKey::Size, SortOrder::Desc),
            [
                "a-dir",
                "z-dir",
                "notes.md",
                "img10.png",
                "Img1.png",
                "img2.png",
                "b.mp3"
            ]
        );
    }

    #[test]
    fn date_runs_both_ways_with_folders_first() {
        assert_eq!(
            order_of(SortKey::Date, SortOrder::Asc),
            [
                "z-dir",
                "a-dir",
                "img2.png",
                "Img1.png",
                "img10.png",
                "notes.md",
                "b.mp3"
            ]
        );
        assert_eq!(
            order_of(SortKey::Date, SortOrder::Desc),
            [
                "a-dir",
                "z-dir",
                "b.mp3",
                "notes.md",
                "img10.png",
                "Img1.png",
                "img2.png"
            ]
        );
    }

    #[test]
    fn kind_orders_by_the_label_with_ties_in_name_order() {
        // Labels: `Folder`, `Markdown`, `MP3 audio`, and `PNG image` for the three images.
        assert_eq!(
            order_of(SortKey::Kind, SortOrder::Asc),
            [
                "a-dir",
                "z-dir",
                "notes.md",
                "b.mp3",
                "Img1.png",
                "img2.png",
                "img10.png"
            ]
        );
        assert_eq!(
            order_of(SortKey::Kind, SortOrder::Desc),
            [
                "a-dir",
                "z-dir",
                "Img1.png",
                "img2.png",
                "img10.png",
                "b.mp3",
                "notes.md"
            ]
        );
    }

    #[test]
    fn ties_stay_in_name_order_in_both_directions() {
        // Equal sizes and equal dates: the ties do not flip with the direction (the UI's rule).
        let entries = vec![
            entry("b", false, kind::Kind::Other, 5, 5),
            entry("a2", false, kind::Kind::Other, 5, 5),
            entry("a10", false, kind::Kind::Other, 5, 5),
        ];
        let mut sorted = entries.clone();
        sorted.sort_by(|a, b| natural_cmp(&a.name, &b.name));
        for key in [SortKey::Size, SortKey::Date, SortKey::Kind] {
            for order in [SortOrder::Asc, SortOrder::Desc] {
                let names: Vec<&str> = Sort { key, order }
                    .apply(&sorted)
                    .iter()
                    .map(|e| e.name.as_str())
                    .collect();
                assert_eq!(names, ["a2", "a10", "b"], "{key:?} {order:?}");
            }
        }
    }
}
