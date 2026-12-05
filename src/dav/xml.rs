//! The XML side of WebDAV: a scanner for PROPFIND request bodies and a writer for
//! `207 Multi-Status` responses. Everything here is pure; nothing touches the filesystem
//! or the network.
//!
//! No XML library is linked into the server. The request body comes from a client we don't
//! control, so the scanner is small, allocation-light and total: any input ends in a value or
//! [`BadXml`], with no recursion and no step that fails to advance. The writer builds strings
//! and escapes every piece of text, so a file name can't break the document.

use std::borrow::Cow;
use std::collections::HashSet;
use std::fmt::Write as _;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{DateTime, SecondsFormat, Utc};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};

/// The `DAV:` namespace.
const DAV_NS: &str = "DAV:";
/// Bound to the `xml` prefix without a declaration.
const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";
/// Nesting beyond this is a `BadXml`; real PROPFIND bodies are three levels deep.
const MAX_DEPTH: usize = 64;
/// Cap on live `xmlns` declarations, so prefix lookups stay cheap on hostile input.
const MAX_BINDINGS: usize = 256;
/// The last second `httpdate` can format (year 9999).
const MAX_HTTP_SECS: u64 = 253_402_300_799;

/// Everything but ASCII letters, digits and `-`, `_`, `.`, `~`.
const SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

/// Opens a multistatus document: the XML declaration and the root element.
pub const MULTISTATUS_OPEN: &str =
    "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<D:multistatus xmlns:D=\"DAV:\">";
/// Closes the document [`MULTISTATUS_OPEN`] started.
pub const MULTISTATUS_CLOSE: &str = "</D:multistatus>";

/// The `DAV:` properties this server answers, in the order `allprop` lists them.
const KNOWN: [&str; 9] = [
    "displayname",
    "resourcetype",
    "getcontentlength",
    "getcontenttype",
    "getetag",
    "getlastmodified",
    "creationdate",
    "supportedlock",
    "lockdiscovery",
];

// ---------------------------------------------------------------------------------------
// Request side
// ---------------------------------------------------------------------------------------

/// A property name with its namespace URI (`""` when it has none).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PropName {
    pub ns: String,
    pub local: String,
}

/// What a PROPFIND body asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PropRequest {
    /// `<allprop/>` or an empty body; `include` holds any `<include>` names.
    AllProp { include: Vec<PropName> },
    /// `<propname/>`: names only.
    PropName,
    /// `<prop>` with the listed names, in request order.
    Props(Vec<PropName>),
}

/// The body isn't a PROPFIND document this server accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("malformed PROPFIND body")]
pub struct BadXml;

/// Reads a PROPFIND body. An empty body means `allprop`, as RFC 4918 says.
pub fn parse_propfind(body: &[u8]) -> Result<PropRequest, BadXml> {
    let body = body.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(body);
    if body.iter().all(|&b| is_ws(b)) {
        return Ok(PropRequest::AllProp {
            include: Vec::new(),
        });
    }
    let src = std::str::from_utf8(body).map_err(|_| BadXml)?;
    if !src.chars().all(is_xml_char) {
        return Err(BadXml);
    }
    Parser::new(src).run()
}

/// The structural elements under `<propfind>`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    AllProp,
    PropName,
    Prop,
    Include,
}

/// An open element: its tag as written (end tags must match it byte for byte) and how many
/// namespace bindings were live before it, so closing it can drop its own.
struct Frame<'a> {
    raw: &'a str,
    bindings: usize,
}

struct Parser<'a> {
    src: &'a str,
    pos: usize,
    stack: Vec<Frame<'a>>,
    /// `(prefix, uri)`; the default namespace has prefix `""`.
    bindings: Vec<(&'a str, String)>,
    root_done: bool,
    /// The one `allprop`, `propname` or `prop` seen under `<propfind>`.
    mode: Option<Kind>,
    /// The child of `<propfind>` we are inside, if any.
    section: Option<Kind>,
    seen_include: bool,
    seen: HashSet<(String, String)>,
    names: Vec<PropName>,
    include: Vec<PropName>,
}

impl<'a> Parser<'a> {
    fn new(src: &'a str) -> Self {
        Parser {
            src,
            pos: 0,
            stack: Vec::new(),
            bindings: Vec::new(),
            root_done: false,
            mode: None,
            section: None,
            seen_include: false,
            seen: HashSet::new(),
            names: Vec::new(),
            include: Vec::new(),
        }
    }

    fn run(mut self) -> Result<PropRequest, BadXml> {
        let src = self.src;
        // Every arm advances `pos` or returns an error, so this ends.
        while self.pos < src.len() {
            let rest = &src[self.pos..];
            if rest.starts_with("<!--") {
                self.skip_until(4, "-->")?;
            } else if rest.starts_with("<![CDATA[") {
                // Character data, so it can only sit inside a requested property.
                if self.stack.len() < 3 {
                    return Err(BadXml);
                }
                self.skip_until(9, "]]>")?;
            } else if rest.starts_with("<!") {
                // `<!DOCTYPE`, and with it every way to declare an entity.
                return Err(BadXml);
            } else if rest.starts_with("<?") {
                self.processing_instruction()?;
            } else if rest.starts_with("</") {
                self.end_tag()?;
            } else if rest.starts_with('<') {
                self.start_tag()?;
            } else {
                self.text()?;
            }
        }
        if !self.stack.is_empty() || !self.root_done {
            return Err(BadXml);
        }
        match self.mode {
            Some(Kind::AllProp) => Ok(PropRequest::AllProp {
                include: self.include,
            }),
            Some(Kind::PropName) => Ok(PropRequest::PropName),
            Some(Kind::Prop) => Ok(PropRequest::Props(self.names)),
            _ => Err(BadXml),
        }
    }

    /// Moves past `terminator`, searching from `skip` bytes after the current position.
    fn skip_until(&mut self, skip: usize, terminator: &str) -> Result<(), BadXml> {
        let from = self.pos + skip;
        let at = self.src[from..].find(terminator).ok_or(BadXml)?;
        self.pos = from + at + terminator.len();
        Ok(())
    }

    /// `<?target ...?>`, including the XML declaration. The contents are ignored.
    fn processing_instruction(&mut self) -> Result<(), BadXml> {
        let start = self.pos + 2;
        let rest = &self.src[start..];
        let len = rest
            .find(|c: char| is_ws_char(c) || c == '?')
            .unwrap_or(rest.len());
        if !valid_name(&rest[..len]) {
            return Err(BadXml);
        }
        self.skip_until(2 + len, "?>")
    }

    fn end_tag(&mut self) -> Result<(), BadXml> {
        let src = self.src;
        let start = self.pos + 2;
        let rest = &src[start..];
        let len = rest
            .find(|c: char| is_ws_char(c) || c == '>')
            .unwrap_or(rest.len());
        let name = &rest[..len];
        let mut p = start + len;
        p = skip_ws(src, p);
        if !src[p..].starts_with('>') {
            return Err(BadXml);
        }
        self.pos = p + 1;
        match self.stack.last() {
            Some(open) if open.raw == name => {}
            _ => return Err(BadXml),
        }
        self.pop_frame();
        Ok(())
    }

    fn pop_frame(&mut self) {
        if let Some(frame) = self.stack.pop() {
            self.bindings.truncate(frame.bindings);
        }
        match self.stack.len() {
            0 => self.root_done = true,
            1 => self.section = None,
            _ => {}
        }
    }

    fn start_tag(&mut self) -> Result<(), BadXml> {
        let src = self.src;
        if self.root_done || self.stack.len() >= MAX_DEPTH {
            return Err(BadXml);
        }
        let name_start = self.pos + 1;
        let name_end = name_start
            + src[name_start..]
                .find(|c: char| is_ws_char(c) || c == '/' || c == '>')
                .ok_or(BadXml)?;
        let name = &src[name_start..name_end];
        if !valid_name(name) {
            return Err(BadXml);
        }

        let mut p = name_end;
        let mut attrs: Vec<(&'a str, String)> = Vec::new();
        let empty = loop {
            let before = p;
            p = skip_ws(src, p);
            let spaced = p > before;
            match src.as_bytes().get(p) {
                None => return Err(BadXml),
                Some(b'>') => {
                    p += 1;
                    break false;
                }
                Some(b'/') => {
                    if src[p + 1..].starts_with('>') {
                        p += 2;
                        break true;
                    }
                    return Err(BadXml);
                }
                Some(_) => {}
            }
            // Attributes are separated by whitespace.
            if !spaced {
                return Err(BadXml);
            }
            let an_len = src[p..]
                .find(|c: char| is_ws_char(c) || matches!(c, '=' | '/' | '>' | '"' | '\'' | '<'))
                .ok_or(BadXml)?;
            let attr = &src[p..p + an_len];
            if !valid_name(attr) {
                return Err(BadXml);
            }
            p = skip_ws(src, p + an_len);
            if src.as_bytes().get(p) != Some(&b'=') {
                return Err(BadXml);
            }
            p = skip_ws(src, p + 1);
            let quote = match src.as_bytes().get(p) {
                Some(&q @ (b'"' | b'\'')) => q as char,
                _ => return Err(BadXml),
            };
            p += 1;
            let close = src[p..].find(quote).ok_or(BadXml)?;
            let raw_value = &src[p..p + close];
            if raw_value.contains('<') {
                return Err(BadXml);
            }
            attrs.push((attr, decode_entities(raw_value)?));
            p += close + 1;
        };
        self.pos = p;

        let mark = self.bindings.len();
        let mut raw_seen: HashSet<&str> = HashSet::new();
        for &(attr, ref value) in &attrs {
            if !raw_seen.insert(attr) {
                return Err(BadXml);
            }
            if attr == "xmlns" {
                self.bindings.push(("", value.clone()));
            } else if let Some(prefix) = attr.strip_prefix("xmlns:") {
                // A prefix can't be undeclared, and `xmlns` itself can't be bound.
                if prefix == "xmlns" || value.is_empty() {
                    return Err(BadXml);
                }
                self.bindings.push((prefix, value.clone()));
            }
        }
        if self.bindings.len() > MAX_BINDINGS {
            return Err(BadXml);
        }

        // Two attributes may not expand to the same name through different prefixes.
        let mut expanded: HashSet<(String, String)> = HashSet::new();
        for &(attr, _) in &attrs {
            if attr == "xmlns" || attr.starts_with("xmlns:") {
                continue;
            }
            if !expanded.insert(self.resolve(attr, false)?) {
                return Err(BadXml);
            }
        }

        let (ns, local) = self.resolve(name, true)?;
        self.on_start(ns, local)?;
        self.stack.push(Frame {
            raw: name,
            bindings: mark,
        });
        if empty {
            self.pop_frame();
        }
        Ok(())
    }

    /// Expands `name` to `(namespace, local)`. Unprefixed attributes have no namespace;
    /// unprefixed elements take the default one.
    fn resolve(&self, name: &str, element: bool) -> Result<(String, String), BadXml> {
        let lookup = |prefix: &str| {
            self.bindings
                .iter()
                .rev()
                .find(|(p, _)| *p == prefix)
                .map(|(_, uri)| uri.clone())
        };
        match name.split_once(':') {
            Some((prefix, local)) => {
                let ns = if prefix == "xml" {
                    XML_NS.to_owned()
                } else {
                    lookup(prefix).ok_or(BadXml)?
                };
                Ok((ns, local.to_owned()))
            }
            None if element => Ok((lookup("").unwrap_or_default(), name.to_owned())),
            None => Ok((String::new(), name.to_owned())),
        }
    }

    /// Checks the element against the PROPFIND grammar. `self.stack.len()` is its depth.
    fn on_start(&mut self, ns: String, local: String) -> Result<(), BadXml> {
        match self.stack.len() {
            0 => {
                if ns == DAV_NS && local == "propfind" {
                    Ok(())
                } else {
                    Err(BadXml)
                }
            }
            1 => {
                if ns != DAV_NS {
                    return Err(BadXml);
                }
                let kind = match local.as_str() {
                    "allprop" => Kind::AllProp,
                    "propname" => Kind::PropName,
                    "prop" => Kind::Prop,
                    "include" => Kind::Include,
                    _ => return Err(BadXml),
                };
                if kind == Kind::Include {
                    // Only after `allprop`, and only once.
                    if self.mode != Some(Kind::AllProp) || self.seen_include {
                        return Err(BadXml);
                    }
                    self.seen_include = true;
                } else {
                    if self.mode.is_some() {
                        return Err(BadXml);
                    }
                    self.mode = Some(kind);
                }
                self.section = Some(kind);
                Ok(())
            }
            2 => match self.section {
                Some(kind @ (Kind::Prop | Kind::Include)) => {
                    if self.seen.insert((ns.clone(), local.clone())) {
                        let name = PropName { ns, local };
                        if kind == Kind::Prop {
                            self.names.push(name);
                        } else {
                            self.include.push(name);
                        }
                    }
                    Ok(())
                }
                // `allprop` and `propname` are empty.
                _ => Err(BadXml),
            },
            // Inside a requested property: skipped.
            _ => Ok(()),
        }
    }

    fn text(&mut self) -> Result<(), BadXml> {
        let rest = &self.src[self.pos..];
        let len = rest.find('<').unwrap_or(rest.len());
        let text = &rest[..len];
        decode_entities(text)?;
        // Only the children of a requested property may hold text.
        if self.stack.len() < 3 && !text.bytes().all(is_ws) {
            return Err(BadXml);
        }
        self.pos += len;
        Ok(())
    }
}

fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

fn is_ws_char(c: char) -> bool {
    c.is_ascii() && is_ws(c as u8)
}

/// The index of the first non-whitespace byte at or after `p`.
fn skip_ws(src: &str, mut p: usize) -> usize {
    while src.as_bytes().get(p).is_some_and(|&b| is_ws(b)) {
        p += 1;
    }
    p
}

/// Characters XML 1.0 can carry.
fn is_xml_char(c: char) -> bool {
    matches!(c,
        '\t' | '\n' | '\r'
        | '\u{20}'..='\u{D7FF}'
        | '\u{E000}'..='\u{FFFD}'
        | '\u{10000}'..='\u{10FFFF}')
}

/// Letters, digits, `-`, `_`, `.` and at most one `:`, with a letter or `_` first in each
/// part and no empty part.
fn valid_name(name: &str) -> bool {
    let part_ok = |part: &str| {
        let mut chars = part.chars();
        chars.next().is_some_and(|c| c.is_alphabetic() || c == '_')
            && chars.all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    let mut parts = name.split(':');
    let ok = parts.next().is_some_and(part_ok);
    match (parts.next(), parts.next()) {
        (None, _) => ok,
        (Some(local), None) => ok && part_ok(local),
        _ => false,
    }
}

/// Replaces the five predefined entities and numeric references. Any other `&` is an
/// error, which is what keeps entity declarations from meaning anything.
fn decode_entities(s: &str) -> Result<String, BadXml> {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let end = after.find(';').ok_or(BadXml)?;
        let name = &after[..end];
        match name {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            _ => {
                let digits = name.strip_prefix('#').ok_or(BadXml)?;
                let (digits, radix) = match digits.strip_prefix('x') {
                    Some(hex) => (hex, 16),
                    None => (digits, 10),
                };
                // `from_str_radix` would accept a leading `+`.
                if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
                    return Err(BadXml);
                }
                let c = u32::from_str_radix(digits, radix)
                    .ok()
                    .and_then(char::from_u32)
                    .filter(|&c| is_xml_char(c))
                    .ok_or(BadXml)?;
                out.push(c);
            }
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

// ---------------------------------------------------------------------------------------
// Response side
// ---------------------------------------------------------------------------------------

/// XML-escapes text or an attribute value. Characters XML 1.0 can't carry become U+FFFD,
/// and a carriage return becomes a reference because parsers fold a literal one into a
/// line feed.
pub fn escape(s: &str) -> Cow<'_, str> {
    let plain = |c: char| is_xml_char(c) && !matches!(c, '&' | '<' | '>' | '"' | '\'' | '\r');
    if s.chars().all(plain) {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len() + 16);
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\r' => out.push_str("&#13;"),
            c if !is_xml_char(c) => out.push('\u{FFFD}'),
            c => out.push(c),
        }
    }
    Cow::Owned(out)
}

/// [`escape`] for an attribute value, where a parser also folds tabs and line feeds into
/// spaces.
fn escape_attr(s: &str) -> String {
    escape(s).replace('\n', "&#10;").replace('\t', "&#9;")
}

/// Percent-encodes one path segment for an href. Only ASCII letters, digits, `-`, `_`, `.`
/// and `~` stay as they are, so no href holds a character XML cares about; multi-byte text
/// is encoded byte by byte as UTF-8.
pub fn encode_segment(seg: &str) -> String {
    utf8_percent_encode(seg, SEGMENT).to_string()
}

/// `/dav` plus each non-empty segment of `rel`, encoded, with a trailing `/` when `is_dir`.
/// `rel` is root-relative like `Resolved.rel` (`/`, `/a/b.txt`, `/a/`).
pub fn href(rel: &str, is_dir: bool) -> String {
    let mut out = String::from("/dav");
    for seg in rel.split('/').filter(|s| !s.is_empty()) {
        out.push('/');
        out.extend(utf8_percent_encode(seg, SEGMENT));
    }
    if is_dir {
        out.push('/');
    }
    out
}

/// One file or folder to describe in a multistatus.
pub struct Resource<'a> {
    /// Already encoded, see [`href`].
    pub href: &'a str,
    /// Raw; the writer escapes it.
    pub displayname: &'a str,
    pub is_dir: bool,
    pub len: u64,
    pub mtime: SystemTime,
    pub created: SystemTime,
    /// Files only.
    pub content_type: &'a str,
    /// Files only, quoted as GET sends it.
    pub etag: &'a str,
}

/// Appends one `<D:response>` for `res` to `out`, answering `req`: found properties in a
/// 200 propstat, unknown or inapplicable ones in a 404 propstat.
pub fn write_response(out: &mut String, res: &Resource<'_>, req: &PropRequest) {
    let mut found = String::new();
    let mut missing = String::new();
    let applicable = || KNOWN.iter().copied().filter(|p| applies(p, res.is_dir));
    match req {
        PropRequest::AllProp { include } => {
            for prop in applicable() {
                write_value(&mut found, prop, res);
            }
            for name in include {
                if known(name, res.is_dir).is_none() {
                    write_unknown(&mut missing, name);
                }
            }
        }
        PropRequest::PropName => {
            for prop in applicable() {
                let _ = write!(found, "<D:{prop}/>");
            }
        }
        PropRequest::Props(names) => {
            for name in names {
                match known(name, res.is_dir) {
                    Some(prop) => write_value(&mut found, prop, res),
                    None => write_unknown(&mut missing, name),
                }
            }
        }
    }

    out.push_str("<D:response><D:href>");
    out.push_str(&escape(res.href));
    out.push_str("</D:href>");
    for (props, status) in [
        (&found, "HTTP/1.1 200 OK"),
        (&missing, "HTTP/1.1 404 Not Found"),
    ] {
        if !props.is_empty() {
            let _ = write!(
                out,
                "<D:propstat><D:prop>{props}</D:prop><D:status>{status}</D:status></D:propstat>"
            );
        }
    }
    out.push_str("</D:response>");
}

/// Folders have no length, type or etag.
fn applies(prop: &str, is_dir: bool) -> bool {
    !(is_dir && matches!(prop, "getcontentlength" | "getcontenttype" | "getetag"))
}

/// The static name of `name` when it is a `DAV:` property that applies to the resource.
fn known(name: &PropName, is_dir: bool) -> Option<&'static str> {
    if name.ns != DAV_NS {
        return None;
    }
    KNOWN
        .iter()
        .copied()
        .find(|k| *k == name.local && applies(k, is_dir))
}

/// An empty element for a property we don't have, in its own namespace.
fn write_unknown(out: &mut String, name: &PropName) {
    let local = escape(&name.local);
    if name.ns == DAV_NS {
        let _ = write!(out, "<D:{local}/>");
    } else {
        let _ = write!(out, "<{local} xmlns=\"{}\"/>", escape_attr(&name.ns));
    }
}

/// One `DAV:` property with its value for `res`.
fn write_value(out: &mut String, prop: &str, res: &Resource<'_>) {
    match prop {
        "displayname" => {
            let _ = write!(
                out,
                "<D:displayname>{}</D:displayname>",
                escape(res.displayname)
            );
        }
        "resourcetype" if res.is_dir => {
            out.push_str("<D:resourcetype><D:collection/></D:resourcetype>");
        }
        "getcontentlength" => {
            let _ = write!(out, "<D:getcontentlength>{}</D:getcontentlength>", res.len);
        }
        "getcontenttype" => {
            let _ = write!(
                out,
                "<D:getcontenttype>{}</D:getcontenttype>",
                escape(res.content_type)
            );
        }
        "getetag" => {
            let _ = write!(out, "<D:getetag>{}</D:getetag>", escape(res.etag));
        }
        "getlastmodified" => {
            let secs = clamp_secs(res.mtime).as_secs();
            let when = httpdate::fmt_http_date(UNIX_EPOCH + Duration::from_secs(secs));
            let _ = write!(out, "<D:getlastmodified>{when}</D:getlastmodified>");
        }
        "creationdate" => {
            let _ = write!(
                out,
                "<D:creationdate>{}</D:creationdate>",
                rfc3339(res.created)
            );
        }
        // `resourcetype` of a file, `supportedlock` and `lockdiscovery`: no children.
        other => {
            let _ = write!(out, "<D:{other}/>");
        }
    }
}

/// Time since the epoch, held inside what `httpdate` formats (it panics outside 1970..9999).
fn clamp_secs(t: SystemTime) -> Duration {
    let since = t.duration_since(UNIX_EPOCH).unwrap_or_default();
    Duration::from_secs(since.as_secs().min(MAX_HTTP_SECS))
}

/// `2026-12-05T10:00:00Z`.
fn rfc3339(t: SystemTime) -> String {
    let secs = i64::try_from(clamp_secs(t).as_secs()).unwrap_or(0);
    DateTime::<Utc>::from_timestamp(secs, 0)
        .unwrap_or(DateTime::UNIX_EPOCH)
        .to_rfc3339_opts(SecondsFormat::Secs, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- escaping and hrefs ----

    #[test]
    fn escape_replaces_the_five_specials() {
        assert_eq!(escape("a&b<c>d\"e'f"), "a&amp;b&lt;c&gt;d&quot;e&apos;f");
    }

    #[test]
    fn escape_borrows_clean_text() {
        assert!(matches!(escape("plain text é 日本"), Cow::Borrowed(_)));
    }

    #[test]
    fn escape_replaces_what_xml_cannot_carry() {
        assert_eq!(
            escape("a\u{0}b\u{1}c\u{1f}d\u{fffe}e\u{ffff}f"),
            "a\u{fffd}b\u{fffd}c\u{fffd}d\u{fffd}e\u{fffd}f"
        );
        // Tab and line feed are legal and stay; a carriage return becomes a reference.
        assert_eq!(escape("a\tb\nc"), "a\tb\nc");
        assert_eq!(escape("a\rb"), "a&#13;b");
    }

    #[test]
    fn encode_segment_leaves_only_unreserved() {
        assert_eq!(encode_segment("aZ09-_.~"), "aZ09-_.~");
        for (raw, enc) in [
            (" ", "%20"),
            ("#", "%23"),
            ("%", "%25"),
            ("&", "%26"),
            ("'", "%27"),
            ("+", "%2B"),
            ("?", "%3F"),
            ("<", "%3C"),
            ("\"", "%22"),
            ("/", "%2F"),
        ] {
            assert_eq!(encode_segment(raw), enc, "{raw:?}");
        }
    }

    #[test]
    fn encode_segment_encodes_multibyte_per_byte() {
        assert_eq!(encode_segment("é"), "%C3%A9");
        assert_eq!(encode_segment("日"), "%E6%97%A5");
        assert_eq!(encode_segment("🎉"), "%F0%9F%8E%89");
    }

    #[test]
    fn href_for_root_file_and_folder() {
        assert_eq!(href("/", true), "/dav/");
        assert_eq!(href("/", false), "/dav");
        assert_eq!(href("/a/b c.txt", false), "/dav/a/b%20c.txt");
        assert_eq!(href("/a/b/", true), "/dav/a/b/");
        assert_eq!(href("/a/b", true), "/dav/a/b/");
        assert_eq!(href("/a//é", false), "/dav/a/%C3%A9");
    }

    // ---- scanner ----

    fn prop(ns: &str, local: &str) -> PropName {
        PropName {
            ns: ns.into(),
            local: local.into(),
        }
    }

    fn dav(local: &str) -> PropName {
        prop("DAV:", local)
    }

    fn parse(s: &str) -> Result<PropRequest, BadXml> {
        parse_propfind(s.as_bytes())
    }

    fn props(names: &[PropName]) -> Result<PropRequest, BadXml> {
        Ok(PropRequest::Props(names.to_vec()))
    }

    #[test]
    fn empty_and_blank_bodies_are_allprop() {
        let all = Ok(PropRequest::AllProp { include: vec![] });
        assert_eq!(parse_propfind(b""), all);
        assert_eq!(parse_propfind(b" \r\n\t "), all);
        assert_eq!(parse_propfind(b"\xEF\xBB\xBF"), all);
    }

    #[test]
    fn prefixed_namespace() {
        let body = r#"<D:propfind xmlns:D="DAV:"><D:prop><D:getetag/><D:displayname></D:displayname></D:prop></D:propfind>"#;
        assert_eq!(parse(body), props(&[dav("getetag"), dav("displayname")]));
    }

    #[test]
    fn any_prefix_works() {
        let body = r#"<x:propfind xmlns:x="DAV:"><x:propname/></x:propfind>"#;
        assert_eq!(parse(body), Ok(PropRequest::PropName));
    }

    #[test]
    fn default_namespace() {
        let body = r#"<propfind xmlns="DAV:"><prop><getlastmodified/></prop></propfind>"#;
        assert_eq!(parse(body), props(&[dav("getlastmodified")]));
    }

    #[test]
    fn namespace_declared_on_an_inner_element() {
        let body = r#"<propfind xmlns="DAV:"><prop xmlns:Z="urn:z"><Z:x/></prop></propfind>"#;
        assert_eq!(parse(body), props(&[prop("urn:z", "x")]));
        let body = r#"<D:propfind xmlns:D="DAV:"><allprop xmlns="DAV:"/></D:propfind>"#;
        assert_eq!(parse(body), Ok(PropRequest::AllProp { include: vec![] }));
        let body = r#"<propfind xmlns="DAV:"><D:propname xmlns:D="DAV:"/></propfind>"#;
        assert_eq!(parse(body), Ok(PropRequest::PropName));
    }

    #[test]
    fn redeclared_prefix_on_a_nested_element() {
        let body = r#"<a:propfind xmlns:a="DAV:"><a:prop><a:x xmlns:a="urn:other"><a:y/></a:x><a:getetag/></a:prop></a:propfind>"#;
        assert_eq!(
            parse(body),
            props(&[prop("urn:other", "x"), dav("getetag")])
        );
    }

    #[test]
    fn default_namespace_can_be_undeclared() {
        let body = r#"<propfind xmlns="DAV:"><prop><plain xmlns=""/></prop></propfind>"#;
        assert_eq!(parse(body), props(&[prop("", "plain")]));
    }

    #[test]
    fn wrong_namespace_or_root_is_bad() {
        assert!(parse(r#"<propfind xmlns="urn:x"><allprop/></propfind>"#).is_err());
        assert!(parse(r#"<propfind><allprop/></propfind>"#).is_err());
        assert!(parse(r#"<D:other xmlns:D="DAV:"><D:allprop/></D:other>"#).is_err());
        assert!(
            parse(r#"<propfind xmlns="DAV:"><x:allprop xmlns:x="urn:x"/></propfind>"#).is_err()
        );
    }

    #[test]
    fn undeclared_prefix_is_bad() {
        assert!(parse(r#"<D:propfind><D:allprop/></D:propfind>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:"><prop><Z:x/></prop></propfind>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:" Z:a="1"><allprop/></propfind>"#).is_err());
    }

    #[test]
    fn allprop_with_and_without_include() {
        let body = r#"<propfind xmlns="DAV:"><allprop/></propfind>"#;
        assert_eq!(parse(body), Ok(PropRequest::AllProp { include: vec![] }));
        let body = r#"<propfind xmlns="DAV:"><allprop/><include><quota-used-bytes/><x:y xmlns:x="urn:x"/></include></propfind>"#;
        assert_eq!(
            parse(body),
            Ok(PropRequest::AllProp {
                include: vec![dav("quota-used-bytes"), prop("urn:x", "y")]
            })
        );
    }

    #[test]
    fn include_needs_a_preceding_allprop() {
        assert!(parse(r#"<propfind xmlns="DAV:"><include><a/></include></propfind>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:"><include/><allprop/></propfind>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:"><prop/><include/></propfind>"#).is_err());
        assert!(
            parse(r#"<propfind xmlns="DAV:"><allprop/><include/><include/></propfind>"#).is_err()
        );
    }

    #[test]
    fn exactly_one_mode() {
        assert!(parse(r#"<propfind xmlns="DAV:"/>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:"></propfind>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:"><allprop/><propname/></propfind>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:"><prop/><prop/></propfind>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:"><bogus/></propfind>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:"><allprop><x/></allprop></propfind>"#).is_err());
    }

    #[test]
    fn self_closing_and_paired_tags_are_the_same() {
        let a = parse(r#"<propfind xmlns="DAV:"><propname/></propfind>"#);
        let b = parse(r#"<propfind xmlns="DAV:"><propname></propname></propfind>"#);
        let c = parse(r#"<propfind xmlns="DAV:"><propname / ></propfind>"#);
        assert_eq!(a, Ok(PropRequest::PropName));
        assert_eq!(a, b);
        assert!(c.is_err(), "`/ >` is not a tag end");
        assert_eq!(
            parse("<propfind xmlns=\"DAV:\"><prop ></prop ></propfind >"),
            props(&[])
        );
    }

    #[test]
    fn comments_whitespace_declaration_and_pis() {
        let body = "\u{feff}<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n<!-- hi -->\n<?pi data?>\n<propfind xmlns='DAV:'>\n  <!-- c -- d -->\n  <prop>\n\t<?pi?><getetag/>\n  <displayname />\n </prop>\n</propfind>\n<!-- after -->\n<?tail?>\n";
        assert_eq!(parse(body), props(&[dav("getetag"), dav("displayname")]));
    }

    #[test]
    fn single_and_double_quoted_attributes_with_references() {
        let body = r#"<propfind xmlns='DAV:' a = "x &amp; &lt;&gt;&quot;&apos; &#65;&#x42;" b='"'><prop><p xmlns="urn:a&amp;b&#x21;"/></prop></propfind>"#;
        assert_eq!(parse(body), props(&[prop("urn:a&b!", "p")]));
    }

    #[test]
    fn requested_property_children_are_skipped() {
        let body = r#"<propfind xmlns="DAV:"><prop><x:a xmlns:x="urn:x">text &amp; more<b><c/>tail</b><![CDATA[ <raw> ]]><!-- c --></x:a><getetag>ignored</getetag></prop></propfind>"#;
        assert_eq!(parse(body), props(&[prop("urn:x", "a"), dav("getetag")]));
    }

    #[test]
    fn duplicate_properties_are_recorded_once() {
        let body = r#"<propfind xmlns="DAV:"><prop><getetag/><getetag/><x xmlns="urn:x"/><x xmlns="urn:x"/><x xmlns="urn:y"/></prop></propfind>"#;
        assert_eq!(
            parse(body),
            props(&[dav("getetag"), prop("urn:x", "x"), prop("urn:y", "x")])
        );
    }

    #[test]
    fn custom_namespace_property() {
        let body = r#"<D:propfind xmlns:D="DAV:" xmlns:o="http://example.com/ns"><D:prop><o:thing/></D:prop></D:propfind>"#;
        assert_eq!(
            parse(body),
            props(&[prop("http://example.com/ns", "thing")])
        );
    }

    #[test]
    fn doctype_and_entities_are_bad() {
        let body =
            r#"<!DOCTYPE propfind [<!ENTITY x "y">]><propfind xmlns="DAV:"><allprop/></propfind>"#;
        assert!(parse(body).is_err());
        assert!(parse(r#"<!DOCTYPE a><propfind xmlns="DAV:"><allprop/></propfind>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:"><prop><a>&xxe;</a></prop></propfind>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:" a="&xxe;"><allprop/></propfind>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:"><prop><a>&amp</a></prop></propfind>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:"><prop><a>&</a></prop></propfind>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:" a="&#x110000;"><allprop/></propfind>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:" a="&#+65;"><allprop/></propfind>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:" a="&#;"><allprop/></propfind>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:" a="&#0;"><allprop/></propfind>"#).is_err());
    }

    #[test]
    fn mismatched_and_unclosed_tags_are_bad() {
        assert!(parse(r#"<propfind xmlns="DAV:"><prop></propfind></prop>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:"><allprop/>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:"><prop><a></prop></propfind>"#).is_err());
        assert!(
            parse(r#"<D:propfind xmlns:D="DAV:" xmlns:E="DAV:"><E:allprop/></E:propfind>"#)
                .is_err()
        );
        assert!(parse(r#"<propfind xmlns="DAV:"><allprop/></propfind></propfind>"#).is_err());
        assert!(parse(r#"</propfind>"#).is_err());
    }

    #[test]
    fn content_after_the_root_is_bad() {
        assert!(
            parse(r#"<propfind xmlns="DAV:"><allprop/></propfind><propfind xmlns="DAV:"/>"#)
                .is_err()
        );
        assert!(parse(r#"<propfind xmlns="DAV:"><allprop/></propfind>x"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:"><allprop/></propfind><![CDATA[x]]>"#).is_err());
        assert!(parse(r#"x<propfind xmlns="DAV:"><allprop/></propfind>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:"><allprop/>text</propfind>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:"><prop>text</prop></propfind>"#).is_err());
    }

    #[test]
    fn malformed_attributes_are_bad() {
        assert!(parse(r#"<propfind xmlns="DAV:" a><allprop/></propfind>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:" a=><allprop/></propfind>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:" a=b><allprop/></propfind>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:" a="1><allprop/></propfind>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:" a="<"><allprop/></propfind>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:" a="1"b="2"><allprop/></propfind>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:" a="1" a="2"><allprop/></propfind>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:" xmlns="DAV:"><allprop/></propfind>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:" xmlns:p=""><allprop/></propfind>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:" xmlns:p="a" p:x="1" xmlns:q="a" q:x="2"><allprop/></propfind>"#).is_err());
    }

    #[test]
    fn bad_element_names_are_bad() {
        assert!(parse(r#"<propfind xmlns="DAV:"><prop><a$b/></prop></propfind>"#).is_err());
        assert!(
            parse(r#"<propfind xmlns="DAV:"><prop><a:b:c xmlns:a="x"/></prop></propfind>"#)
                .is_err()
        );
        assert!(parse(r#"<propfind xmlns="DAV:"><prop><:b/></prop></propfind>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:"><prop><a:/></prop></propfind>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:"><prop><1a/></prop></propfind>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:"><prop><a b="c"d/></prop></propfind>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:"><prop><></prop></propfind>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:"><prop>< a/></prop></propfind>"#).is_err());
        assert!(parse(r#"<propfind xmlns="DAV:"><prop><a-b_c.d/></prop></propfind>"#).is_ok());
    }

    #[test]
    fn truncated_documents_are_bad() {
        let full = r#"<?xml version="1.0"?><!-- c --><D:propfind xmlns:D="DAV:"><D:prop><D:getetag/></D:prop></D:propfind>"#;
        assert!(parse(full).is_ok());
        for end in (0..full.len()).filter(|&i| full.is_char_boundary(i)) {
            let cut = &full[..end];
            if cut.trim().is_empty() {
                continue;
            }
            assert!(parse(cut).is_err(), "{cut:?}");
        }
        assert!(parse("<!-- never closed").is_err());
        assert!(parse("<!-- only a comment -->").is_err());
        assert!(parse("<?xml version=\"1.0\"").is_err());
    }

    #[test]
    fn invalid_encodings_and_characters_are_bad() {
        assert!(parse_propfind(b"<propfind xmlns=\"DAV:\"><allprop/>\xFF</propfind>").is_err());
        assert!(parse_propfind(b"<propfind xmlns=\"DAV:\"><allprop/>\x00</propfind>").is_err());
        assert!(parse("<propfind xmlns=\"DAV:\"><allprop/>\u{1}</propfind>").is_err());
        assert!(parse("<propfind xmlns=\"DAV:\"><allprop/>\u{ffff}</propfind>").is_err());
    }

    #[test]
    fn hostile_input_terminates() {
        let deep = format!(r#"<propfind xmlns="DAV:"><prop>{}"#, "<a>".repeat(10_000));
        assert!(parse(&deep).is_err());
        let wide = format!(
            r#"<propfind xmlns="DAV:"><prop>{}</prop></propfind>"#,
            "<a/>".repeat(10_000)
        );
        assert!(parse(&wide).is_ok());
        let many_ns = format!(
            r#"<propfind xmlns="DAV:" {}><allprop/></propfind>"#,
            (0..1000)
                .map(|i| format!("xmlns:p{i}=\"u\""))
                .collect::<Vec<_>>()
                .join(" ")
        );
        assert!(parse(&many_ns).is_err());
        for junk in [
            "&", "&&&&", "<", "<<<<", "<?", "<!", "</", "<a ", "<a b=\"", "\"", "<a/", "]]>",
        ] {
            assert!(parse(&junk.repeat(1000)).is_err(), "{junk:?}");
        }
        // Every prefix of a spread of byte soup returns rather than panicking.
        let soup = "<<a b='&#x;' c=\"&lt;\"/></a><?x ?><!-- -- --><![CDATA[&]]>&amp;\u{ffff}é";
        for end in (0..soup.len()).filter(|&i| soup.is_char_boundary(i)) {
            let _ = parse(&soup[..end]);
        }
    }

    // ---- writer ----

    const NS: &str = "DAV:";

    fn at(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(secs)
    }

    fn file<'a>() -> Resource<'a> {
        Resource {
            href: "/dav/a/b%20c.txt",
            displayname: "b c.txt",
            is_dir: false,
            len: 1234,
            // Sat, 05 Dec 2026 10:00:00 GMT
            mtime: at(1_796_464_800),
            created: at(1_796_464_800),
            content_type: "text/plain; charset=utf-8",
            etag: "\"abc-123\"",
        }
    }

    fn folder<'a>() -> Resource<'a> {
        Resource {
            href: "/dav/a/",
            displayname: "a",
            is_dir: true,
            len: 0,
            mtime: at(0),
            created: at(1_796_464_800),
            content_type: "",
            etag: "",
        }
    }

    fn all() -> PropRequest {
        PropRequest::AllProp { include: vec![] }
    }

    fn render(res: &Resource<'_>, req: &PropRequest) -> String {
        let mut out = String::new();
        write_response(&mut out, res, req);
        out
    }

    /// Wraps one response in a document, so `roxmltree` checks it is well-formed.
    fn doc(xml: &str) -> String {
        format!("{MULTISTATUS_OPEN}{xml}{MULTISTATUS_CLOSE}")
    }

    /// `(status, [(namespace, local, text)])` for each propstat of the only response.
    type Propstat = (String, Vec<(String, String, String)>);

    fn propstats(xml: &str) -> Vec<Propstat> {
        let full = doc(xml);
        let parsed = roxmltree::Document::parse(&full).expect("well-formed");
        let response = parsed
            .root_element()
            .children()
            .find(|n| n.has_tag_name((NS, "response")))
            .expect("response");
        response
            .children()
            .filter(|n| n.has_tag_name((NS, "propstat")))
            .map(|ps| {
                let status = ps
                    .children()
                    .find(|n| n.has_tag_name((NS, "status")))
                    .and_then(|n| n.text())
                    .unwrap_or_default()
                    .to_owned();
                let props = ps
                    .children()
                    .find(|n| n.has_tag_name((NS, "prop")))
                    .map(|p| {
                        p.children()
                            .filter(|n| n.is_element())
                            .map(|n| {
                                (
                                    n.tag_name().namespace().unwrap_or("").to_owned(),
                                    n.tag_name().name().to_owned(),
                                    n.text().unwrap_or("").to_owned(),
                                )
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                (status, props)
            })
            .collect()
    }

    fn t(ns: &str, local: &str) -> (String, String, String) {
        (ns.into(), local.into(), String::new())
    }

    fn names(props: &[(String, String, String)]) -> Vec<&str> {
        props.iter().map(|(_, l, _)| l.as_str()).collect()
    }

    fn value<'a>(props: &'a [(String, String, String)], local: &str) -> &'a str {
        props
            .iter()
            .find(|(_, l, _)| l == local)
            .map(|(_, _, t)| t.as_str())
            .unwrap_or_else(|| panic!("no {local}"))
    }

    const OK: &str = "HTTP/1.1 200 OK";
    const NOT_FOUND: &str = "HTTP/1.1 404 Not Found";

    #[test]
    fn allprop_on_a_file() {
        let xml = render(&file(), &all());
        let sets = propstats(&xml);
        assert_eq!(sets.len(), 1);
        let (status, props) = &sets[0];
        assert_eq!(status, OK);
        assert_eq!(
            names(props),
            [
                "displayname",
                "resourcetype",
                "getcontentlength",
                "getcontenttype",
                "getetag",
                "getlastmodified",
                "creationdate",
                "supportedlock",
                "lockdiscovery"
            ]
        );
        assert_eq!(value(props, "displayname"), "b c.txt");
        assert_eq!(value(props, "getcontentlength"), "1234");
        assert_eq!(value(props, "getcontenttype"), "text/plain; charset=utf-8");
        assert_eq!(value(props, "getetag"), "\"abc-123\"");
        assert_eq!(
            value(props, "getlastmodified"),
            "Sat, 05 Dec 2026 10:00:00 GMT"
        );
        assert_eq!(value(props, "creationdate"), "2026-12-05T10:00:00Z");
        assert!(xml.contains("<D:resourcetype/>"));
        assert!(xml.contains("<D:href>/dav/a/b%20c.txt</D:href>"));
    }

    #[test]
    fn allprop_on_a_folder() {
        let xml = render(&folder(), &all());
        let sets = propstats(&xml);
        assert_eq!(sets.len(), 1);
        let (status, props) = &sets[0];
        assert_eq!(status, OK);
        assert_eq!(
            names(props),
            [
                "displayname",
                "resourcetype",
                "getlastmodified",
                "creationdate",
                "supportedlock",
                "lockdiscovery"
            ]
        );
        assert!(xml.contains("<D:resourcetype><D:collection/></D:resourcetype>"));
        assert_eq!(
            value(props, "getlastmodified"),
            "Thu, 01 Jan 1970 00:00:00 GMT"
        );
    }

    #[test]
    fn allprop_include_sends_unknown_names_to_the_404_propstat() {
        let req = PropRequest::AllProp {
            include: vec![dav("getetag"), dav("quota-used-bytes"), prop("urn:x", "y")],
        };
        let sets = propstats(&render(&file(), &req));
        assert_eq!(sets.len(), 2);
        assert_eq!(sets[0].0, OK);
        // The known name is there once, not repeated from `include`.
        assert_eq!(
            names(&sets[0].1)
                .iter()
                .filter(|n| **n == "getetag")
                .count(),
            1
        );
        assert_eq!(sets[1].0, NOT_FOUND);
        assert_eq!(sets[1].1, [t(NS, "quota-used-bytes"), t("urn:x", "y")]);
    }

    #[test]
    fn propname_lists_names_only() {
        let xml = render(&file(), &PropRequest::PropName);
        let sets = propstats(&xml);
        assert_eq!(sets.len(), 1);
        assert_eq!(sets[0].0, OK);
        assert_eq!(sets[0].1.len(), 9);
        assert!(
            sets[0]
                .1
                .iter()
                .all(|(ns, _, text)| ns == NS && text.is_empty())
        );
        assert!(!xml.contains("b c.txt"));
        assert!(xml.contains("<D:resourcetype/>"));

        let dir = propstats(&render(&folder(), &PropRequest::PropName));
        assert_eq!(dir[0].1.len(), 6);
        assert!(!names(&dir[0].1).contains(&"getetag"));
    }

    #[test]
    fn props_subset_keeps_request_order() {
        let req = PropRequest::Props(vec![
            dav("getetag"),
            dav("displayname"),
            dav("getcontentlength"),
        ]);
        let sets = propstats(&render(&file(), &req));
        assert_eq!(sets.len(), 1);
        assert_eq!(sets[0].0, OK);
        assert_eq!(
            names(&sets[0].1),
            ["getetag", "displayname", "getcontentlength"]
        );
    }

    #[test]
    fn unknown_properties_are_echoed_with_their_namespace() {
        let req = PropRequest::Props(vec![
            dav("displayname"),
            dav("quota-available-bytes"),
            prop("http://apple.com/ns", "foo"),
            prop("urn:schemas-microsoft-com:", "Win32FileAttributes"),
            prop("", "bare"),
            prop("urn:a&b\"<", "odd"),
        ]);
        let xml = render(&file(), &req);
        let sets = propstats(&xml);
        assert_eq!(sets.len(), 2);
        assert_eq!(names(&sets[0].1), ["displayname"]);
        assert_eq!(sets[1].0, NOT_FOUND);
        assert_eq!(
            sets[1].1,
            [
                t(NS, "quota-available-bytes"),
                t("http://apple.com/ns", "foo"),
                t("urn:schemas-microsoft-com:", "Win32FileAttributes"),
                t("", "bare"),
                t("urn:a&b\"<", "odd"),
            ]
        );
        assert!(xml.contains("<D:quota-available-bytes/>"));
        assert!(xml.contains("<bare xmlns=\"\"/>"));
        assert!(xml.contains("<odd xmlns=\"urn:a&amp;b&quot;&lt;\"/>"));
    }

    #[test]
    fn only_unknown_properties_leave_out_the_200_propstat() {
        let req = PropRequest::Props(vec![prop("urn:x", "y")]);
        let sets = propstats(&render(&file(), &req));
        assert_eq!(sets.len(), 1);
        assert_eq!(sets[0].0, NOT_FOUND);
    }

    #[test]
    fn file_only_properties_on_a_folder_are_404() {
        let req = PropRequest::Props(vec![
            dav("getcontentlength"),
            dav("getcontenttype"),
            dav("getetag"),
            dav("displayname"),
        ]);
        let sets = propstats(&render(&folder(), &req));
        assert_eq!(sets.len(), 2);
        assert_eq!(sets[0].0, OK);
        assert_eq!(names(&sets[0].1), ["displayname"]);
        assert_eq!(sets[1].0, NOT_FOUND);
        assert_eq!(
            names(&sets[1].1),
            ["getcontentlength", "getcontenttype", "getetag"]
        );
        assert!(
            sets[1]
                .1
                .iter()
                .all(|(ns, _, text)| ns == NS && text.is_empty())
        );
    }

    #[test]
    fn lock_properties_are_empty_with_status_200() {
        let req = PropRequest::Props(vec![dav("supportedlock"), dav("lockdiscovery")]);
        for res in [file(), folder()] {
            let xml = render(&res, &req);
            let sets = propstats(&xml);
            assert_eq!(sets.len(), 1);
            assert_eq!(sets[0].0, OK);
            assert_eq!(names(&sets[0].1), ["supportedlock", "lockdiscovery"]);
            assert!(xml.contains("<D:supportedlock/><D:lockdiscovery/>"));
        }
    }

    #[test]
    fn a_dav_name_in_another_namespace_is_not_a_known_property() {
        let req = PropRequest::Props(vec![prop("urn:x", "displayname")]);
        let sets = propstats(&render(&file(), &req));
        assert_eq!(sets.len(), 1);
        assert_eq!(sets[0].0, NOT_FOUND);
    }

    #[test]
    fn displayname_with_specials_round_trips() {
        let name = "a<&>\"' b\tc\nd\re\u{1}f\u{fffe}g é 🎉";
        let mut res = file();
        res.displayname = name;
        let req = PropRequest::Props(vec![dav("displayname")]);
        let xml = render(&res, &req);
        let sets = propstats(&xml);
        // The control characters are replaced; the rest is exact, even the carriage return.
        assert_eq!(
            value(&sets[0].1, "displayname"),
            "a<&>\"' b\tc\nd\re\u{fffd}f\u{fffd}g é 🎉"
        );
        assert!(xml.contains("a&lt;&amp;&gt;&quot;&apos; b"));
    }

    #[test]
    fn content_type_and_etag_are_escaped() {
        let mut res = file();
        res.content_type = "a/b; x=\"<&>\"";
        res.etag = "W/\"<&>'\"";
        let req = PropRequest::Props(vec![dav("getcontenttype"), dav("getetag")]);
        let sets = propstats(&render(&res, &req));
        assert_eq!(value(&sets[0].1, "getcontenttype"), "a/b; x=\"<&>\"");
        assert_eq!(value(&sets[0].1, "getetag"), "W/\"<&>'\"");
    }

    #[test]
    fn out_of_range_times_do_not_panic() {
        let mut res = file();
        res.mtime = UNIX_EPOCH - Duration::from_secs(10);
        res.created = UNIX_EPOCH + Duration::from_secs(300_000_000_000);
        let sets = propstats(&render(&res, &all()));
        assert_eq!(
            value(&sets[0].1, "getlastmodified"),
            "Thu, 01 Jan 1970 00:00:00 GMT"
        );
        assert_eq!(value(&sets[0].1, "creationdate"), "9999-12-31T23:59:59Z");
    }

    #[test]
    fn a_whole_multistatus_is_one_well_formed_document() {
        let mut out = String::from(MULTISTATUS_OPEN);
        write_response(&mut out, &folder(), &all());
        write_response(&mut out, &file(), &all());
        let mut odd = file();
        odd.href = "/dav/a/%3C%26%3E.txt";
        odd.displayname = "<&>.txt";
        write_response(&mut out, &odd, &PropRequest::PropName);
        out.push_str(MULTISTATUS_CLOSE);

        let parsed = roxmltree::Document::parse(&out).expect("well-formed");
        let root = parsed.root_element();
        assert!(root.has_tag_name((NS, "multistatus")));
        let hrefs: Vec<_> = root
            .children()
            .filter(|n| n.is_element())
            .map(|r| {
                assert!(r.has_tag_name((NS, "response")));
                r.children()
                    .find(|n| n.has_tag_name((NS, "href")))
                    .and_then(|n| n.text())
                    .unwrap()
            })
            .collect();
        assert_eq!(
            hrefs,
            ["/dav/a/", "/dav/a/b%20c.txt", "/dav/a/%3C%26%3E.txt"]
        );
        assert!(out.starts_with("<?xml version=\"1.0\" encoding=\"utf-8\"?>"));
    }

    #[test]
    fn an_empty_multistatus_is_well_formed() {
        let out = format!("{MULTISTATUS_OPEN}{MULTISTATUS_CLOSE}");
        roxmltree::Document::parse(&out).expect("well-formed");
    }
}
