//! The WebDAV `If` header (RFC 4918 section 10.4): parsing and evaluation, no I/O.
//!
//! ```text
//! If       = 1*No-tag-list | 1*Tagged-list
//! Tagged   = "<" resource ">" 1*List
//! List     = "(" 1*Condition ")"
//! Condition = ["Not"] ( "<" state-token ">" | "[" entity-tag "]" )
//! ```
//!
//! The parser is a single left-to-right pass over a length-capped string: no recursion, no
//! backtracking, so hostile input costs time linear in `MAX_LEN` at worst.

/// The longest header read; more is malformed.
pub const MAX_LEN: usize = 8 * 1024;
/// The most lists one header may carry.
pub const MAX_LISTS: usize = 64;
/// The most conditions in all lists together.
pub const MAX_CONDITIONS: usize = 256;
/// The state token that no resource ever holds: `(Not <DAV:no-lock>)` is always true.
pub const NO_LOCK: &str = "DAV:no-lock";

/// The header is not valid `If` syntax (or is over a limit).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BadIf;

/// One thing a list tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cond {
    /// A state token such as `opaquelocktoken:...`, between `<` and `>`.
    Token(String),
    /// An entity tag between `[` and `]`: `value` is the quoted string, quotes included.
    Etag { weak: bool, value: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Condition {
    pub not: bool,
    pub what: Cond,
}

/// One parenthesized list: true when every condition is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct List {
    /// The resource tag the list is under, as written, or `None` for an untagged list.
    pub resource: Option<String>,
    pub conditions: Vec<Condition>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IfHeader {
    pub lists: Vec<List>,
}

impl IfHeader {
    /// Every state token the client submitted outside a `Not`, in order, without repeats. These
    /// are the tokens offered to satisfy locks.
    pub fn tokens(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for c in self.lists.iter().flat_map(|l| &l.conditions) {
            if let (false, Cond::Token(t)) = (c.not, &c.what)
                && t != NO_LOCK
                && !out.contains(t)
            {
                out.push(t.clone());
            }
        }
        out
    }

    /// Whether the header is satisfied: some list has every one of its conditions true.
    /// `test` answers one un-negated condition for the list's resource tag (`None` when the list
    /// is untagged, which means the request resource); `Not` is applied here.
    pub fn holds(&self, mut test: impl FnMut(Option<&str>, &Cond) -> bool) -> bool {
        self.lists.iter().any(|list| {
            list.conditions
                .iter()
                .all(|c| test(list.resource.as_deref(), &c.what) != c.not)
        })
    }
}

/// Parses an `If` header value.
pub fn parse(input: &str) -> Result<IfHeader, BadIf> {
    if input.len() > MAX_LEN {
        return Err(BadIf);
    }
    let mut p = Cursor {
        s: input.as_bytes(),
        src: input,
        at: 0,
    };
    let mut lists: Vec<List> = Vec::new();
    let mut tag: Option<String> = None;
    let mut conditions = 0usize;
    loop {
        p.skip_ws();
        match p.peek() {
            None => break,
            Some(b'<') => {
                // A tag may not follow untagged lists: the two forms don't mix.
                if tag.is_none() && !lists.is_empty() {
                    return Err(BadIf);
                }
                tag = Some(p.angle()?.to_owned());
                p.skip_ws();
                if p.peek() != Some(b'(') {
                    return Err(BadIf);
                }
            }
            Some(b'(') => {
                if lists.len() >= MAX_LISTS {
                    return Err(BadIf);
                }
                let conds = p.list()?;
                conditions += conds.len();
                if conditions > MAX_CONDITIONS {
                    return Err(BadIf);
                }
                lists.push(List {
                    resource: tag.clone(),
                    conditions: conds,
                });
            }
            Some(_) => return Err(BadIf),
        }
    }
    if lists.is_empty() {
        return Err(BadIf);
    }
    Ok(IfHeader { lists })
}

struct Cursor<'a> {
    s: &'a [u8],
    src: &'a str,
    at: usize,
}

impl<'a> Cursor<'a> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.at).copied()
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.at += 1;
        }
    }

    /// `<` text `>`: the text, which must be non-empty with no whitespace, controls or `<`.
    fn angle(&mut self) -> Result<&'a str, BadIf> {
        if self.peek() != Some(b'<') {
            return Err(BadIf);
        }
        let start = self.at + 1;
        let len = self.s[start..]
            .iter()
            .position(|&b| b == b'>')
            .ok_or(BadIf)?;
        let text = &self.src[start..start + len];
        if text.is_empty()
            || text
                .bytes()
                .any(|b| b.is_ascii_whitespace() || b.is_ascii_control() || b == b'<')
        {
            return Err(BadIf);
        }
        self.at = start + len + 1;
        Ok(text)
    }

    /// `[` entity-tag `]`.
    fn etag(&mut self) -> Result<Cond, BadIf> {
        self.at += 1; // '['
        self.skip_ws();
        let weak = self.s[self.at..].starts_with(b"W/");
        if weak {
            self.at += 2;
        }
        if self.peek() != Some(b'"') {
            return Err(BadIf);
        }
        let start = self.at;
        let close = self.s[start + 1..]
            .iter()
            .position(|&b| b == b'"')
            .ok_or(BadIf)?;
        let end = start + 1 + close + 1;
        let value = &self.src[start..end];
        if value.bytes().any(|b| b.is_ascii_control()) {
            return Err(BadIf);
        }
        self.at = end;
        self.skip_ws();
        if self.peek() != Some(b']') {
            return Err(BadIf);
        }
        self.at += 1;
        Ok(Cond::Etag {
            weak,
            value: value.to_owned(),
        })
    }

    /// `(` 1*condition `)`.
    fn list(&mut self) -> Result<Vec<Condition>, BadIf> {
        self.at += 1; // '('
        let mut out = Vec::new();
        loop {
            self.skip_ws();
            match self.peek() {
                Some(b')') => {
                    self.at += 1;
                    return if out.is_empty() { Err(BadIf) } else { Ok(out) };
                }
                None => return Err(BadIf),
                _ => {}
            }
            let mut not = false;
            if self.s[self.at..].len() >= 3
                && self.s[self.at..self.at + 3].eq_ignore_ascii_case(b"not")
            {
                not = true;
                self.at += 3;
                self.skip_ws();
            }
            let what = match self.peek() {
                Some(b'<') => Cond::Token(self.angle()?.to_owned()),
                Some(b'[') => self.etag()?,
                _ => return Err(BadIf),
            };
            out.push(Condition { not, what });
            if out.len() > MAX_CONDITIONS {
                return Err(BadIf);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tok(t: &str) -> Cond {
        Cond::Token(t.into())
    }

    fn cond(not: bool, what: Cond) -> Condition {
        Condition { not, what }
    }

    #[test]
    fn an_untagged_list_with_a_token() {
        let h = parse("(<opaquelocktoken:abc>)").unwrap();
        assert_eq!(h.lists.len(), 1);
        assert_eq!(h.lists[0].resource, None);
        assert_eq!(
            h.lists[0].conditions,
            [cond(false, tok("opaquelocktoken:abc"))]
        );
    }

    #[test]
    fn a_tagged_list() {
        let h = parse("<http://host/dav/a.txt> (<opaquelocktoken:abc>)").unwrap();
        assert_eq!(
            h.lists[0].resource.as_deref(),
            Some("http://host/dav/a.txt")
        );
    }

    #[test]
    fn a_tag_covers_every_list_after_it_until_the_next_tag() {
        let h = parse("</dav/a> (<t1>) (<t2>) </dav/b> (<t3>)").unwrap();
        let tags: Vec<_> = h.lists.iter().map(|l| l.resource.as_deref()).collect();
        assert_eq!(tags, [Some("/dav/a"), Some("/dav/a"), Some("/dav/b")]);
    }

    #[test]
    fn several_untagged_lists() {
        let h = parse("(<a>) (<b>)  (<c>)").unwrap();
        assert_eq!(h.lists.len(), 3);
        assert!(h.lists.iter().all(|l| l.resource.is_none()));
    }

    #[test]
    fn not_and_the_no_lock_token() {
        let h = parse("(Not <DAV:no-lock>)").unwrap();
        assert_eq!(h.lists[0].conditions, [cond(true, tok("DAV:no-lock"))]);
        assert_eq!(
            parse("(not<a>)").unwrap().lists[0].conditions,
            [cond(true, tok("a"))]
        );
        assert_eq!(
            parse("(NOT <a>)").unwrap().lists[0].conditions,
            [cond(true, tok("a"))]
        );
    }

    #[test]
    fn strong_and_weak_etags() {
        let h = parse(r#"(["abc"] [W/"def"] Not ["x y"])"#).unwrap();
        assert_eq!(
            h.lists[0].conditions,
            [
                cond(
                    false,
                    Cond::Etag {
                        weak: false,
                        value: "\"abc\"".into()
                    }
                ),
                cond(
                    false,
                    Cond::Etag {
                        weak: true,
                        value: "\"def\"".into()
                    }
                ),
                cond(
                    true,
                    Cond::Etag {
                        weak: false,
                        value: "\"x y\"".into()
                    }
                ),
            ]
        );
    }

    #[test]
    fn a_token_and_an_etag_in_one_list() {
        let h = parse(r#"(<opaquelocktoken:abc> ["v1"])"#).unwrap();
        assert_eq!(h.lists[0].conditions.len(), 2);
    }

    #[test]
    fn whitespace_is_free_between_parts() {
        let h = parse("  \t</dav/a>\r\n (\n<a>\t[ \"e\" ]  Not\n<b> )  ").unwrap();
        assert_eq!(h.lists[0].conditions.len(), 3);
        assert_eq!(
            parse("(<a>)(<b>)").unwrap().lists.len(),
            2,
            "no space needed between lists"
        );
    }

    #[test]
    fn a_token_may_hold_non_ascii_text() {
        assert_eq!(parse("(<urn:ü>)").unwrap().tokens(), ["urn:ü"]);
    }

    #[test]
    fn tokens_are_the_non_negated_state_tokens() {
        let h =
            parse(r#"</a> (<t1> Not <t2> ["e"]) (<t3> <t1>) (Not <DAV:no-lock>) (<DAV:no-lock>)"#)
                .unwrap();
        assert_eq!(h.tokens(), ["t1", "t3"]);
    }

    #[test]
    fn holds_is_or_of_ands_with_not_applied() {
        let h = parse("(<a> <b>) (Not <c>)").unwrap();
        let only = |names: &'static [&'static str]| move |_: Option<&str>, c: &Cond| matches!(c, Cond::Token(t) if names.contains(&t.as_str()));
        assert!(h.holds(only(&["a", "b"])));
        assert!(
            h.holds(only(&["a"])),
            "the second list is true: c is absent"
        );
        assert!(!h.holds(only(&["c"])), "list one fails, and not-c is false");
        assert!(!h.holds(only(&["a", "c"])));
        assert!(h.holds(only(&[])));
    }

    #[test]
    fn holds_passes_the_list_tag_and_the_condition() {
        let h = parse(r#"</dav/x> (<t> ["e"]) (<u>)"#).unwrap();
        let mut seen = Vec::new();
        let ok = h.holds(|res, c| {
            seen.push((res.map(str::to_owned), c.clone()));
            true
        });
        assert!(ok);
        assert_eq!(seen.len(), 2, "short-circuits after the first true list");
        assert_eq!(seen[0], (Some("/dav/x".into()), tok("t")));
        assert!(matches!(seen[1].1, Cond::Etag { .. }));
    }

    #[test]
    fn no_lock_is_never_held_so_not_no_lock_is_true() {
        let h = parse("(Not <DAV:no-lock>)").unwrap();
        assert!(h.holds(|_, c| !matches!(c, Cond::Token(t) if t == NO_LOCK)));
    }

    #[test]
    fn malformed_headers_are_refused() {
        for bad in [
            "",
            "   ",
            "(",
            ")",
            "()",
            "( )",
            "(<a>",
            "(<a>))",
            "<a>",
            "</dav/a>",
            "</dav/a> ",
            "</dav/a> garbage",
            "(Not)",
            "(Not Not <a>)",
            "(<a> Not)",
            "(<>)",
            "(< a>)",
            "(<a b>)",
            "(<a<b>)",
            "(<a)",
            "(a)",
            "([abc])",
            "([\"abc\")",
            "([\"abc\"",
            "([W/abc])",
            "([\"abc\" x])",
            "([])",
            "(<a>) </dav/x> (<b>)",
            "<> (<a>)",
            "garbage",
            "(<a>) garbage",
            "<a> <b> (<c>)",
            "(<a>\0)",
            "(<a\n>)",
        ] {
            assert_eq!(parse(bad), Err(BadIf), "{bad:?} should be refused");
        }
    }

    #[test]
    fn limits_hold() {
        let long = format!("(<{}>)", "a".repeat(MAX_LEN));
        assert_eq!(parse(&long), Err(BadIf));
        let many_lists = "(<a>)".repeat(MAX_LISTS + 1);
        assert_eq!(parse(&many_lists), Err(BadIf));
        assert!(parse(&"(<a>)".repeat(MAX_LISTS)).is_ok());
        let many_conds = format!("({})", "<a> ".repeat(MAX_CONDITIONS + 1));
        assert_eq!(parse(&many_conds), Err(BadIf));
        let ok_conds = format!("({})", "<a> ".repeat(MAX_CONDITIONS));
        assert!(parse(&ok_conds).is_ok());
    }

    #[test]
    fn hostile_input_neither_panics_nor_hangs() {
        for s in [
            "(".repeat(MAX_LEN),
            "<".repeat(MAX_LEN),
            "[".repeat(MAX_LEN),
            "(Not ".repeat(1000),
            "(<a> ".repeat(1000),
            "\u{0}\u{ff}(<é>)\u{1f600}".to_owned(),
            "(<a>) ".repeat(2000),
            "[\"".repeat(2000),
        ] {
            let _ = parse(&s);
        }
    }
}
