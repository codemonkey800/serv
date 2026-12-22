//! Size and date filters typed in a search query: `size:>100mb`, `newer:7d`.
//!
//! [`parse`] takes the filter tokens out of a query and leaves the rest for the name pattern.
//! [`Filters::resolve`] applies the clock. Nothing here does I/O or reads the time, and no
//! input is an error: a token that is not a filter is part of the name query.

use std::borrow::Cow;

/// Most digits after the point in a size.
const MAX_FRACTION_DIGITS: usize = 9;
const MINUTE_MS: u64 = 60_000;
const HOUR_MS: u64 = 60 * MINUTE_MS;
const DAY_MS: u64 = 24 * HOUR_MS;
/// An inclusive size range that holds nothing, and stays empty when intersected.
const NO_SIZE: (u64, u64) = (1, 0);

/// What a query with no words to match is sorted by. The first filter in the query picks it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    Largest,
    Smallest,
    Newest,
    Oldest,
}

/// The filters of one query, before the clock is applied.
#[derive(Debug, Clone, Default)]
pub struct Filters {
    /// Inclusive byte bounds, the intersection of every size filter.
    size: Option<(u64, u64)>,
    /// The smallest `newer:` age in ms.
    newer: Option<u64>,
    /// The largest `older:` age in ms.
    older: Option<u64>,
    /// `None` exactly when there are no filters.
    order: Option<Order>,
    tokens: Vec<String>,
}

/// A query split into its name part and its filters.
#[derive(Debug, Clone)]
pub struct Parsed<'a> {
    /// The query with the filter tokens removed: what `Pattern::parse` gets. The query itself,
    /// byte for byte, when it has no filter.
    pub name: Cow<'a, str>,
    pub filters: Filters,
}

/// Filters with absolute bounds, cheap to copy into each scan thread.
#[derive(Debug, Clone, Copy)]
pub struct Resolved {
    size: Option<(u64, u64)>,
    mtime: Option<(i64, i64)>,
    order: Order,
}

#[derive(Debug, Clone, Copy)]
enum SizeOp {
    Over,
    AtLeast,
    Under,
    AtMost,
    Exactly,
}

/// One token that is a filter.
#[derive(Debug, Clone, Copy)]
enum Filter {
    Size(SizeOp, u64),
    Newer(u64),
    Older(u64),
}

/// Splits `q` into the name query and the filters.
pub fn parse(q: &str) -> Parsed<'_> {
    let mut filters = Filters::default();
    let mut rest = Vec::new();
    // Tokens split as nucleo splits atoms: on a space not preceded by a backslash.
    let mut saw_backslash = false;
    let tokens = q.split(move |c| {
        saw_backslash = match c {
            ' ' if !saw_backslash => return true,
            '\\' => true,
            _ => false,
        };
        false
    });
    for token in tokens {
        let lower = token.to_ascii_lowercase();
        match parse_token(&lower) {
            Some(filter) => filters.add(filter, lower),
            None => rest.push(token),
        }
    }
    let name = if filters.is_empty() {
        Cow::Borrowed(q)
    } else {
        rest.retain(|token| !token.is_empty());
        Cow::Owned(rest.join(" "))
    };
    Parsed { name, filters }
}

/// The filter `token` spells, if the whole of it is one. `token` is ASCII-lowercased.
fn parse_token(token: &str) -> Option<Filter> {
    if let Some(size) = token.strip_prefix("size:") {
        parse_size(size)
    } else if let Some(age) = token.strip_prefix("newer:") {
        parse_age(age).map(Filter::Newer)
    } else {
        parse_age(token.strip_prefix("older:")?).map(Filter::Older)
    }
}

/// An operator, a number and a unit, as in `>=1.5gb`. Units are 1024-based.
fn parse_size(s: &str) -> Option<Filter> {
    // The two-character operators come first, so `>=` is not read as `>`.
    let (op, s) = [
        (">=", SizeOp::AtLeast),
        ("<=", SizeOp::AtMost),
        (">", SizeOp::Over),
        ("<", SizeOp::Under),
        ("=", SizeOp::Exactly),
    ]
    .into_iter()
    .find_map(|(prefix, op)| Some((op, s.strip_prefix(prefix)?)))
    .unwrap_or((SizeOp::Exactly, s));
    let (int, s) = split_digits(s);
    if int.is_empty() {
        return None;
    }
    let (frac, unit) = match s.strip_prefix('.') {
        Some(s) => {
            let (frac, unit) = split_digits(s);
            if frac.is_empty() || frac.len() > MAX_FRACTION_DIGITS {
                return None;
            }
            (frac, unit)
        }
        None => ("", s),
    };
    let multiplier: u128 = match unit {
        "" | "b" => 1,
        "k" | "kb" | "kib" => 1 << 10,
        "m" | "mb" | "mib" => 1 << 20,
        "g" | "gb" | "gib" => 1 << 30,
        "t" | "tb" | "tib" => 1 << 40,
        _ => return None,
    };
    // At most 9 fraction digits times 2^40 fits, so only the integer part can saturate.
    let part = decimal(frac) * multiplier / 10u128.pow(frac.len() as u32);
    let bytes = decimal(int).saturating_mul(multiplier).saturating_add(part);
    Some(Filter::Size(op, u64::try_from(bytes).unwrap_or(u64::MAX)))
}

/// A whole number and a unit, as in `7d`, in ms.
fn parse_age(s: &str) -> Option<u64> {
    let (count, unit) = split_digits(s);
    if count.is_empty() {
        return None;
    }
    let unit_ms = match unit {
        "m" => MINUTE_MS,
        "h" => HOUR_MS,
        "d" => DAY_MS,
        "w" => 7 * DAY_MS,
        "y" => 365 * DAY_MS,
        _ => return None,
    };
    let count = u64::try_from(decimal(count)).unwrap_or(u64::MAX);
    Some(count.saturating_mul(unit_ms))
}

/// Splits `s` after its leading ASCII digits.
fn split_digits(s: &str) -> (&str, &str) {
    let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    s.split_at(end)
}

/// The value of a string of ASCII digits, saturating. 0 when empty.
fn decimal(digits: &str) -> u128 {
    digits.bytes().fold(0, |n: u128, digit| {
        n.saturating_mul(10)
            .saturating_add(u128::from(digit - b'0'))
    })
}

impl SizeOp {
    /// The inclusive range of sizes that compare this way with `n`.
    fn range(self, n: u64) -> (u64, u64) {
        match self {
            SizeOp::Over => n.checked_add(1).map_or(NO_SIZE, |min| (min, u64::MAX)),
            SizeOp::AtLeast => (n, u64::MAX),
            SizeOp::Under => n.checked_sub(1).map_or(NO_SIZE, |max| (0, max)),
            SizeOp::AtMost => (0, n),
            SizeOp::Exactly => (n, n),
        }
    }
}

impl Filters {
    pub fn is_empty(&self) -> bool {
        self.tokens.is_empty()
    }

    /// The recognized tokens, ASCII-lowercased, in query order.
    pub fn tokens(&self) -> &[String] {
        &self.tokens
    }

    /// ANDs `filter` with the ones so far.
    fn add(&mut self, filter: Filter, token: String) {
        let order = match filter {
            Filter::Size(op, bytes) => {
                let (min, max) = self.size.unwrap_or((0, u64::MAX));
                let (low, high) = op.range(bytes);
                self.size = Some((min.max(low), max.min(high)));
                match op {
                    SizeOp::Under | SizeOp::AtMost => Order::Smallest,
                    SizeOp::Over | SizeOp::AtLeast | SizeOp::Exactly => Order::Largest,
                }
            }
            Filter::Newer(age) => {
                self.newer = Some(self.newer.map_or(age, |other| other.min(age)));
                Order::Newest
            }
            Filter::Older(age) => {
                self.older = Some(self.older.map_or(age, |other| other.max(age)));
                Order::Oldest
            }
        };
        self.order.get_or_insert(order);
        self.tokens.push(token);
    }

    /// Applies the clock. `None` when there are no filters.
    pub fn resolve(&self, now_ms: i64) -> Option<Resolved> {
        let order = self.order?;
        let mtime = (self.newer.is_some() || self.older.is_some()).then(|| {
            // `i64::MIN` stands for an unknown time, so it is never inside the range.
            let min = self
                .newer
                .map_or(i64::MIN, |age| now_ms.saturating_sub_unsigned(age));
            let max = self.older.map_or(i64::MAX, |age| {
                now_ms.saturating_sub_unsigned(age).saturating_sub(1)
            });
            (min.max(i64::MIN + 1), max)
        });
        Some(Resolved {
            size: self.size,
            mtime,
            order,
        })
    }
}

impl Resolved {
    /// `size` and `mtime_ms` use the index's sentinels (`u64::MAX`, `i64::MIN`) for unknown,
    /// which match no filter. A size filter matches files only.
    pub fn matches(&self, is_dir: bool, size: u64, mtime_ms: i64) -> bool {
        let size_fits = self
            .size
            .is_none_or(|(min, max)| !is_dir && size != u64::MAX && (min..=max).contains(&size));
        // An unknown time is below every range `resolve` builds.
        let time_fits = self
            .mtime
            .is_none_or(|(min, max)| (min..=max).contains(&mtime_ms));
        size_fits && time_fits
    }

    /// Sort rank for a filter-only query: higher comes first.
    pub fn rank(&self, size: u64, mtime_ms: i64) -> u64 {
        // Flipping the sign bit keeps the order of `i64` in `u64`.
        let time = (mtime_ms as u64) ^ (1 << 63);
        match self.order {
            Order::Largest => size,
            Order::Smallest => !size,
            Order::Newest => time,
            Order::Oldest => !time,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cmp::Reverse;

    use super::*;

    const NOW: i64 = 1_800_000_000_000;
    const DAY: i64 = DAY_MS as i64;
    const ALL: u64 = u64::MAX;

    fn filters(q: &str) -> Filters {
        parse(q).filters
    }

    fn resolved(q: &str) -> Resolved {
        filters(q).resolve(NOW).unwrap()
    }

    /// Whether a file of `size` bytes, modified now, passes `q`.
    fn has_size(q: &str, size: u64) -> bool {
        resolved(q).matches(false, size, NOW)
    }

    /// Whether a file modified at `mtime_ms` passes `q`.
    fn has_time(q: &str, mtime_ms: i64) -> bool {
        resolved(q).matches(false, 1, mtime_ms)
    }

    #[test]
    fn size_filters_set_range_and_order() {
        use Order::{Largest, Smallest};
        for (q, range, order) in [
            ("size:>100mb", (104_857_601, ALL), Largest),
            ("size:<=1.5gb", (0, 1_610_612_736), Smallest),
            ("size:0", (0, 0), Largest),
            ("size:>1k", (1025, ALL), Largest),
            ("SIZE:>100MB", (104_857_601, ALL), Largest),
            ("size:>=1kb", (1024, ALL), Largest),
            ("size:<1kb", (0, 1023), Smallest),
            ("size:=1024", (1024, 1024), Largest),
            ("size:1024", (1024, 1024), Largest),
            ("size:1.5gb", (1_610_612_736, 1_610_612_736), Largest),
            // Rounded down.
            ("size:1.0009", (1, 1), Largest),
            ("size:0.999999999k", (1023, 1023), Largest),
            ("size:>1mb size:<10mb", (1_048_577, 10_485_759), Largest),
            ("size:<10mb size:>1mb", (1_048_577, 10_485_759), Smallest),
        ] {
            let got = filters(q);
            assert_eq!(got.size, Some(range), "{q}");
            assert_eq!((got.newer, got.older), (None, None), "{q}");
            assert_eq!(got.order, Some(order), "{q}");
        }
    }

    #[test]
    fn every_size_unit_is_1024_based() {
        for (units, bytes) in [
            (&["", "b"][..], 1),
            (&["k", "kb", "kib"], 1 << 10),
            (&["m", "mb", "mib"], 1 << 20),
            (&["g", "gb", "gib"], 1 << 30),
            (&["t", "tb", "tib"], 1 << 40),
        ] {
            for unit in units {
                let lower = format!("size:3{unit}");
                for q in [lower.to_ascii_uppercase(), lower] {
                    assert_eq!(filters(&q).size, Some((3 * bytes, 3 * bytes)), "{q}");
                }
            }
        }
    }

    #[test]
    fn date_filters_set_age_and_order() {
        let day = DAY_MS;
        for (q, newer, older, order) in [
            ("newer:7d", Some(7 * day), None, Order::Newest),
            ("Newer:7D", Some(7 * day), None, Order::Newest),
            ("older:1y", None, Some(365 * day), Order::Oldest),
            ("newer:90m", Some(5_400_000), None, Order::Newest),
            ("newer:2h", Some(7_200_000), None, Order::Newest),
            ("newer:2w", Some(14 * day), None, Order::Newest),
            (
                "newer:30d older:7d",
                Some(30 * day),
                Some(7 * day),
                Order::Newest,
            ),
            (
                "older:7d newer:30d",
                Some(30 * day),
                Some(7 * day),
                Order::Oldest,
            ),
            // The tightest of each wins.
            ("newer:30d newer:7d", Some(7 * day), None, Order::Newest),
            ("older:7d older:30d", None, Some(30 * day), Order::Oldest),
        ] {
            let got = filters(q);
            assert_eq!((got.newer, got.older), (newer, older), "{q}");
            assert_eq!(got.size, None, "{q}");
            assert_eq!(got.order, Some(order), "{q}");
        }
    }

    #[test]
    fn size_and_date_filters_combine() {
        let got = filters("size:>100mb newer:7d");
        assert_eq!(got.size, Some((104_857_601, ALL)));
        assert_eq!(got.newer, Some(7 * DAY_MS));
        assert_eq!(got.order, Some(Order::Largest));
        assert_eq!(filters("newer:7d size:>100mb").order, Some(Order::Newest));

        let both = resolved("size:>10 newer:1d");
        assert!(both.matches(false, 11, NOW));
        assert!(!both.matches(false, 10, NOW));
        assert!(!both.matches(false, 11, NOW - 2 * DAY));
    }

    #[test]
    fn other_tokens_stay_in_the_name_query() {
        for q in [
            "size:>100xb",
            "size:big",
            "size:>",
            "size:",
            "size:>-5mb",
            "size:>1e3",
            "size:>1,5gb",
            "size:>.5mb",
            "size:>5.mb",
            "size:>1.0000000001mb",
            "size:=>1mb",
            "size:>>1mb",
            "size: >100mb",
            "newer:7",
            "newer:d",
            "newer:1.5d",
            "newer:7days",
            "newer:>7d",
            "older:1mo",
            "newer:2026-01-01",
            "!size:>1mb",
            "'size:>1mb",
            "'newer:7d",
            "^newer:7d",
            "newer:7d$",
            "larger:1mb",
            "date:7d",
            "mtime:7d",
            "report",
            "  spaced   out  ",
            "",
            " ",
        ] {
            let got = parse(q);
            assert!(got.filters.is_empty(), "{q:?}");
            assert!(got.filters.tokens().is_empty(), "{q:?}");
            assert!(got.filters.resolve(NOW).is_none(), "{q:?}");
            assert!(
                matches!(got.name, Cow::Borrowed(name) if name == q),
                "{q:?}"
            );
        }
    }

    #[test]
    fn filters_are_taken_out_of_the_name_query() {
        for (q, name, tokens) in [
            ("report size:>1mb", "report", &["size:>1mb"][..]),
            ("size:>1mb report", "report", &["size:>1mb"]),
            (
                "a SIZE:>1MB b Newer:7D c",
                "a b c",
                &["size:>1mb", "newer:7d"],
            ),
            ("newer:1d .log$ !tmp", ".log$ !tmp", &["newer:1d"]),
            // The space ends the filter, which is then in bytes.
            ("size:>1 mb", "mb", &["size:>1"]),
            ("Report SIZE:0", "Report", &["size:0"]),
            ("size:>1mb", "", &["size:>1mb"]),
            (
                "  size:>1   a    b  older:1d ",
                "a b",
                &["size:>1", "older:1d"],
            ),
        ] {
            let got = parse(q);
            assert_eq!(got.name, name, "{q:?}");
            assert_eq!(got.filters.tokens(), tokens, "{q:?}");
            assert!(!got.filters.is_empty(), "{q:?}");
        }
    }

    #[test]
    fn tokens_split_as_nucleo_splits_atoms() {
        // An escaped space, and a tab, do not end a token.
        for q in ["size:>1mb\\ x", "x\\ size:>1mb", "a\tsize:>1mb"] {
            let got = parse(q);
            assert!(got.filters.is_empty(), "{q:?}");
            assert_eq!(got.name, q);
        }
        let got = parse("a\\ b size:>1 c\\");
        assert_eq!(got.name, "a\\ b c\\");
        assert_eq!(got.filters.tokens(), ["size:>1"]);
    }

    #[test]
    fn size_operators_at_their_bounds() {
        for (q, below, at, above) in [
            ("size:>1000", false, false, true),
            ("size:>=1000", false, true, true),
            ("size:<1000", true, false, false),
            ("size:<=1000", true, true, false),
            ("size:=1000", false, true, false),
            ("size:1000", false, true, false),
        ] {
            let got = [999, 1000, 1001].map(|size| has_size(q, size));
            assert_eq!(got, [below, at, above], "{q}");
        }
        assert!(!has_size("size:>0", 0));
        assert!(has_size("size:>0", 1));
        assert!(has_size("size:0", 0));
    }

    #[test]
    fn unsatisfiable_sizes_match_nothing() {
        for q in [
            "size:<0",
            "size:>18446744073709551615",
            "size:>1gb size:<1mb",
            "size:<0 size:>=0",
            "size:>18446744073709551615 size:<=5",
            "size:1 size:2",
        ] {
            for size in [0, 1, 2, 5, 1 << 20, 1 << 30, ALL - 1, ALL] {
                assert!(!has_size(q, size), "{q} {size}");
            }
        }
    }

    #[test]
    fn huge_numbers_saturate() {
        let nines = "9".repeat(30);
        for unit in ["", "tb"] {
            for size in [0, 1, ALL - 1] {
                assert!(!has_size(&format!("size:>{nines}{unit}"), size));
                assert!(!has_size(&format!("size:{nines}{unit}"), size));
                assert!(has_size(&format!("size:<{nines}{unit}"), size));
                assert!(has_size(&format!("size:<={nines}{unit}"), size));
            }
        }
        // Past `u128` too, with a fraction.
        let long = "9".repeat(200);
        assert_eq!(
            filters(&format!("size:{long}.999999999tb")).size,
            Some((ALL, ALL))
        );
        for unit in ["m", "h", "d", "w", "y"] {
            // An age that reaches back past 1970 in every unit.
            assert!(has_time(&format!("newer:99999999999{unit}"), 0), "{unit}");
            assert!(!has_time(&format!("older:99999999999{unit}"), 0), "{unit}");
            // One too large for the clock reaches back before every time.
            for mtime in [i64::MIN + 1, -1, 0, NOW, i64::MAX] {
                assert!(has_time(&format!("newer:{nines}{unit}"), mtime), "{unit}");
                assert!(!has_time(&format!("older:{nines}{unit}"), mtime), "{unit}");
            }
        }
        // The extremes of the clock don't overflow.
        for now in [i64::MIN, -1, 0, i64::MAX] {
            assert!(filters("newer:1d older:2d").resolve(now).is_some());
            assert!(filters("older:99999999999y").resolve(now).is_some());
        }
    }

    #[test]
    fn newer_and_older_complement_each_other() {
        for (mtime, newer) in [
            (NOW + DAY, true),
            (NOW, true),
            (NOW - DAY, true),
            (NOW - DAY - 1, false),
            (0, false),
            (-60_000, false),
        ] {
            assert_eq!(has_time("newer:1d", mtime), newer, "{mtime}");
            assert_eq!(has_time("older:1d", mtime), !newer, "{mtime}");
        }
        assert!(has_time("older:1y", -60_000));
        assert!(has_time("older:1y", 0));
    }

    #[test]
    fn date_filters_intersect_into_a_window() {
        for (days, inside) in [(6, false), (7, false), (8, true), (30, true), (31, false)] {
            let mtime = NOW - days * DAY;
            assert_eq!(has_time("newer:30d older:7d", mtime), inside, "{days}");
            assert!(!has_time("newer:1d older:7d", mtime), "{days}");
        }
    }

    #[test]
    fn folders_pass_date_filters_only() {
        for q in ["size:0", "size:>=0", "size:<1tb", "size:>=0 newer:1d"] {
            assert!(!resolved(q).matches(true, 0, NOW), "{q}");
        }
        assert!(resolved("newer:1d").matches(true, 0, NOW));
        assert!(resolved("older:1d").matches(true, 0, NOW - 2 * DAY));
    }

    #[test]
    fn unknown_metadata_matches_no_filter() {
        for q in ["size:>=0", "size:<1tb", "size:18446744073709551615"] {
            assert!(!resolved(q).matches(false, u64::MAX, NOW), "{q}");
        }
        for q in [
            "newer:1d",
            "older:1d",
            "newer:99999999999y",
            "older:99999999999y",
        ] {
            assert!(!resolved(q).matches(false, 1, i64::MIN), "{q}");
        }
        // Each filter looks only at its own value.
        assert!(resolved("size:1").matches(false, 1, i64::MIN));
        assert!(resolved("newer:1d").matches(false, u64::MAX, NOW));
    }

    #[test]
    fn rank_follows_the_order_of_the_first_filter() {
        let sizes = [10, 2000, 0, 300];
        for (q, want) in [
            ("size:>=0", [2000, 300, 10, 0]),
            ("size:<1mb", [0, 10, 300, 2000]),
        ] {
            let filter = resolved(q);
            let mut got = sizes;
            got.sort_by_key(|&size| Reverse(filter.rank(size, NOW)));
            assert_eq!(got, want, "{q}");
        }
        let times = [0, NOW, i64::MIN + 1, i64::MAX, -60_000];
        let newest = [i64::MAX, NOW, 0, -60_000, i64::MIN + 1];
        let mut oldest = newest;
        oldest.reverse();
        for (q, want) in [("newer:1d", newest), ("older:1d", oldest)] {
            let filter = resolved(q);
            let mut got = times;
            got.sort_by_key(|&mtime| Reverse(filter.rank(1, mtime)));
            assert_eq!(got, want, "{q}");
        }
    }

    #[test]
    fn no_input_panics() {
        let parts = [
            "",
            " ",
            "\\",
            "size:",
            "newer:",
            "older:",
            ">",
            "<",
            "=",
            ".",
            "0",
            "9999999999",
            "k",
            "tib",
            "d",
            "y",
            "é",
            "ｓｉｚｅ：",
            "\u{212a}b",
            "🦀",
            "\0",
            "\t",
            "!",
            "'",
        ];
        for a in parts {
            for b in parts {
                for c in parts {
                    for q in [format!("{a}{b}{c}"), format!("size:{a}{b}{c}")] {
                        let got = parse(&q);
                        if let Some(filter) = got.filters.resolve(NOW) {
                            filter.matches(false, 0, 0);
                        }
                    }
                }
            }
        }
    }
}
