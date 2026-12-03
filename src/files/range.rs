//! Single byte-range parsing and `If-Range` evaluation.

use std::time::{SystemTime, UNIX_EPOCH};

/// What a `Range` header asks for, against a file of a known length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RangeOutcome {
    /// Serve the whole file with 200: no usable range, a multi-range, or bad syntax.
    Full,
    /// Serve `start..=end` with 206.
    Partial { start: u64, end: u64 },
    /// Answer 416 with `Content-Range: bytes */len`.
    Unsatisfiable,
}

/// Parses a `Range` header value. Only single `bytes=` ranges are honored: `a-b`, `a-`, `-n`.
pub fn parse(header: &str, len: u64) -> RangeOutcome {
    let header = header.trim();
    let Some(prefix) = header.get(..6) else {
        return RangeOutcome::Full;
    };
    if !prefix.eq_ignore_ascii_case("bytes=") {
        return RangeOutcome::Full;
    }
    let spec = header[6..].trim();
    if spec.contains(',') {
        return RangeOutcome::Full;
    }
    let Some((a, b)) = spec.split_once('-') else {
        return RangeOutcome::Full;
    };
    let (a, b) = (a.trim(), b.trim());
    if a.is_empty() {
        // Suffix range: the last n bytes.
        let Some(n) = parse_num(b) else {
            return RangeOutcome::Full;
        };
        if n == 0 || len == 0 {
            return RangeOutcome::Unsatisfiable;
        }
        return RangeOutcome::Partial {
            start: len.saturating_sub(n),
            end: len - 1,
        };
    }
    let Some(start) = parse_num(a) else {
        return RangeOutcome::Full;
    };
    let end = if b.is_empty() {
        None
    } else {
        match parse_num(b) {
            Some(e) if e >= start => Some(e),
            // `b < a` or garbage: the header is invalid and is ignored.
            _ => return RangeOutcome::Full,
        }
    };
    if start >= len {
        return RangeOutcome::Unsatisfiable;
    }
    let last = len - 1;
    RangeOutcome::Partial {
        start,
        end: end.map_or(last, |e| e.min(last)),
    }
}

fn parse_num(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// Whether an `If-Range` value still matches the representation, so the range applies.
/// ETags compare strongly; a weak tag never matches. Dates must equal Last-Modified.
pub fn if_range_matches(value: &str, etag: &str, mtime: SystemTime) -> bool {
    let value = value.trim();
    if value.starts_with("W/") {
        return false;
    }
    if value.starts_with('"') {
        return value == etag;
    }
    match httpdate::parse_http_date(value) {
        Ok(date) => secs(date) == secs(mtime),
        Err(_) => false,
    }
}

/// Whole seconds since the epoch, the precision of HTTP dates.
pub fn secs(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn forms() {
        assert_eq!(
            parse("bytes=0-9", 100),
            RangeOutcome::Partial { start: 0, end: 9 }
        );
        assert_eq!(
            parse("bytes=90-", 100),
            RangeOutcome::Partial { start: 90, end: 99 }
        );
        assert_eq!(
            parse("bytes=-10", 100),
            RangeOutcome::Partial { start: 90, end: 99 }
        );
        assert_eq!(
            parse("bytes=-500", 100),
            RangeOutcome::Partial { start: 0, end: 99 }
        );
        assert_eq!(
            parse("bytes=50-500", 100),
            RangeOutcome::Partial { start: 50, end: 99 }
        );
        assert_eq!(
            parse("Bytes= 1-2 ", 100),
            RangeOutcome::Partial { start: 1, end: 2 }
        );
    }

    #[test]
    fn unsatisfiable_and_ignored() {
        assert_eq!(parse("bytes=100-", 100), RangeOutcome::Unsatisfiable);
        assert_eq!(parse("bytes=-0", 100), RangeOutcome::Unsatisfiable);
        assert_eq!(parse("bytes=0-", 0), RangeOutcome::Unsatisfiable);
        assert_eq!(parse("bytes=0-1,5-6", 100), RangeOutcome::Full);
        assert_eq!(parse("bytes=5-1", 100), RangeOutcome::Full);
        assert_eq!(parse("bytes=x-1", 100), RangeOutcome::Full);
        assert_eq!(parse("bytes=+1-2", 100), RangeOutcome::Full);
        assert_eq!(parse("items=0-1", 100), RangeOutcome::Full);
        assert_eq!(parse("bytes", 100), RangeOutcome::Full);
        assert_eq!(parse("", 100), RangeOutcome::Full);
    }

    #[test]
    fn if_range() {
        let t = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let date = httpdate::fmt_http_date(t);
        assert!(if_range_matches("\"a-b\"", "\"a-b\"", t));
        assert!(!if_range_matches("\"a-c\"", "\"a-b\"", t));
        assert!(!if_range_matches("W/\"a-b\"", "\"a-b\"", t));
        assert!(if_range_matches(&date, "\"a-b\"", t));
        assert!(!if_range_matches(
            &date,
            "\"a-b\"",
            t + Duration::from_secs(5)
        ));
        assert!(!if_range_matches("garbage", "\"a-b\"", t));
    }
}
