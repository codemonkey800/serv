//! Conditional uploads: `If-Match`, `If-None-Match` and `If-Unmodified-Since` (RFC 9110
//! section 13.1). [`Preconditions`] is plain data, parsed from the request headers by
//! [`crate::api::fs`]; [`Preconditions::holds`] is the pure check against what is on disk.
//!
//! The tag compared is [`crate::files::etag`], the one a `GET` of the file sends, so a client
//! can read a file and save it back with `If-Match`.

use std::fs;
use std::path::Path;
use std::time::SystemTime;

use crate::files::{etag, etag_in_list, range::secs};

/// The three preconditions of one request. All `None` means an unconditional upload.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Preconditions {
    /// The raw `If-Match` list (several header lines joined with `,`).
    pub if_match: Option<String>,
    /// The raw `If-None-Match` list.
    pub if_none_match: Option<String>,
    /// `If-Unmodified-Since`; an unparsable date is ignored by the parser.
    pub if_unmodified_since: Option<SystemTime>,
}

/// What is at the target right now, as `GET` would describe it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Current {
    pub etag: String,
    pub mtime: SystemTime,
}

impl Current {
    /// The file at `path`, following a link as `GET` does. `None` when nothing is there (or it
    /// can't be read), which is "no current representation".
    pub fn at(path: &Path) -> Option<Current> {
        let meta = fs::metadata(path).ok()?;
        let mtime = meta.modified().ok()?;
        Some(Current {
            etag: etag(meta.len(), mtime),
            mtime,
        })
    }
}

impl Preconditions {
    /// No precondition was sent.
    pub fn is_empty(&self) -> bool {
        self.if_match.is_none()
            && self.if_none_match.is_none()
            && self.if_unmodified_since.is_none()
    }

    /// `If-None-Match` lists `*`: the name must be free. That one is decided by an atomic
    /// no-replace move, not by a stat.
    pub fn requires_absent(&self) -> bool {
        self.if_none_match
            .as_deref()
            .is_some_and(|l| l.split(',').any(|t| t.trim() == "*"))
    }

    /// Whether the request may go ahead given what is at the target (`None` for nothing).
    /// RFC 9110 section 13.2.2 order: `If-Match`, else `If-Unmodified-Since`, then
    /// `If-None-Match`.
    ///
    /// - `If-Match` compares strongly (a `W/` tag never matches); `*` needs something there.
    /// - `If-Unmodified-Since` compares whole seconds, and is ignored when there is no file and
    ///   so no modification date.
    /// - `If-None-Match` compares weakly; `*` needs nothing there.
    pub fn holds(&self, current: Option<&Current>) -> bool {
        if let Some(list) = &self.if_match {
            match current {
                Some(c) if etag_in_list(list, &c.etag, true) => {}
                _ => return false,
            }
        } else if let (Some(date), Some(c)) = (self.if_unmodified_since, current)
            && secs(c.mtime) > secs(date)
        {
            return false;
        }
        if let (Some(list), Some(c)) = (&self.if_none_match, current)
            && etag_in_list(list, &c.etag, false)
        {
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const T: u64 = 1_700_000_000;

    fn at(secs: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(secs)
    }

    fn cur() -> Current {
        Current {
            etag: etag(5, at(T)),
            mtime: at(T),
        }
    }

    fn im(v: &str) -> Preconditions {
        Preconditions {
            if_match: Some(v.into()),
            ..Default::default()
        }
    }

    fn inm(v: &str) -> Preconditions {
        Preconditions {
            if_none_match: Some(v.into()),
            ..Default::default()
        }
    }

    fn ius(secs: u64) -> Preconditions {
        Preconditions {
            if_unmodified_since: Some(at(secs)),
            ..Default::default()
        }
    }

    #[test]
    fn nothing_sent_always_holds() {
        let p = Preconditions::default();
        assert!(p.is_empty());
        assert!(p.holds(None));
        assert!(p.holds(Some(&cur())));
    }

    #[test]
    fn if_match() {
        let c = cur();
        let tag = c.etag.clone();
        // Missing file: nothing can match, not even `*`.
        assert!(!im("*").holds(None));
        assert!(!im(&tag).holds(None));
        // Present.
        assert!(im("*").holds(Some(&c)));
        assert!(im(&tag).holds(Some(&c)));
        assert!(!im("\"other\"").holds(Some(&c)));
        // Strong comparison: a weak tag never matches, even with the same value.
        assert!(!im(&format!("W/{tag}")).holds(Some(&c)));
        // Lists.
        assert!(im(&format!("\"a\", {tag} , \"b\"")).holds(Some(&c)));
        assert!(!im("\"a\", \"b\"").holds(Some(&c)));
    }

    #[test]
    fn if_none_match() {
        let c = cur();
        let tag = c.etag.clone();
        // Missing file: always fine.
        assert!(inm("*").holds(None));
        assert!(inm(&tag).holds(None));
        // Present.
        assert!(!inm("*").holds(Some(&c)));
        assert!(!inm(&tag).holds(Some(&c)));
        assert!(inm("\"other\"").holds(Some(&c)));
        // Weak comparison: a weak tag with our value matches, so the request fails.
        assert!(!inm(&format!("W/{tag}")).holds(Some(&c)));
        assert!(!inm(&format!("\"a\", {tag}")).holds(Some(&c)));
        assert!(inm("\"a\", \"b\"").holds(Some(&c)));
    }

    #[test]
    fn if_unmodified_since() {
        let c = cur();
        // Missing file: no date to compare, so it is ignored.
        assert!(ius(0).holds(None));
        assert!(ius(T).holds(Some(&c)));
        assert!(ius(T + 60).holds(Some(&c)));
        assert!(!ius(T - 1).holds(Some(&c)));
        // Whole seconds only: a sub-second mtime counts as its second.
        let sub = Current {
            etag: c.etag.clone(),
            mtime: at(T) + Duration::from_millis(900),
        };
        assert!(ius(T).holds(Some(&sub)));
    }

    #[test]
    fn if_match_wins_over_if_unmodified_since() {
        let c = cur();
        let both = |tag: &str, date: u64| Preconditions {
            if_match: Some(tag.into()),
            if_unmodified_since: Some(at(date)),
            ..Default::default()
        };
        // A matching tag makes the (stale) date irrelevant, and a bad tag fails whatever the date.
        assert!(both(&c.etag, 0).holds(Some(&c)));
        assert!(!both("\"x\"", T + 60).holds(Some(&c)));
    }

    #[test]
    fn if_none_match_is_checked_after_the_others() {
        let c = cur();
        let p = Preconditions {
            if_match: Some(c.etag.clone()),
            if_none_match: Some(c.etag.clone()),
            ..Default::default()
        };
        // If-Match passes, then If-None-Match fails on the same tag.
        assert!(!p.holds(Some(&c)));
        let p = Preconditions {
            if_unmodified_since: Some(at(T)),
            if_none_match: Some("*".into()),
            ..Default::default()
        };
        assert!(!p.holds(Some(&c)));
        assert!(p.holds(None));
    }

    #[test]
    fn requires_absent_only_for_star() {
        assert!(inm("*").requires_absent());
        assert!(inm("\"a\", *").requires_absent());
        assert!(!inm("\"a\"").requires_absent());
        assert!(!im("*").requires_absent());
        assert!(!Preconditions::default().requires_absent());
    }
}
