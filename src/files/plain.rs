//! Folder listings rendered on the server, for clients without JavaScript.

use axum::body::Body;
use axum::http::header::{self, HeaderValue};
use axum::response::Response;

use crate::api::list::{Entry, Listing};
use crate::fallback::escape_html;
use crate::prefix::PathPrefix;
use crate::safe_path::Resolved;
use crate::sort::Sort;
use crate::state::AppState;

/// Which plain listing a folder URL asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Plain {
    /// `?simple`: the names, one per line.
    Text,
    /// `?raw`: a table of links, as HTML.
    Html,
}

/// The listing of `dir` (`None`: the top level of several roots) in the requested form. One
/// folder read, shared with the JSON listing.
pub(super) async fn respond(
    s: &AppState,
    dir: Option<&Resolved>,
    kind: Plain,
    hidden: bool,
    caller: &crate::access::Caller,
) -> Response {
    let hidden = hidden && s.config.dotfiles;
    let prefix = s.config.path_prefix.clone();
    let title = s.config.title.clone();
    let sort = s.config.sort;
    let render = move |l: &Listing| match kind {
        Plain::Text => text_response(text(l, sort)),
        Plain::Html => html_response(html(l, &prefix, hidden, title.as_deref(), sort)),
    };
    match dir {
        Some(dir) => crate::api::list::listing_with(s, dir, hidden, caller, render).await,
        None => crate::api::list::top_with(s, caller, render).await,
    }
}

/// An href for the root-relative path `rel`: the prefix, the encoded path and `query`, escaped for
/// an HTML attribute. Every link on the page comes from here, so every link carries the prefix.
fn href(prefix: &PathPrefix, rel: &str, query: &str) -> String {
    escape_html(&format!(
        "{}{query}",
        prefix.join(&crate::media::encode_path(rel))
    ))
}

/// Text for the page: control characters become U+FFFD so they cannot reach a terminal, then
/// HTML-escaped.
fn shown(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .map(|c| if c.is_control() { '\u{FFFD}' } else { c })
        .collect();
    escape_html(&cleaned)
}

/// What follows the name of a symlink: ` -> target`, or ` (link)` when there is no target to show.
/// Empty for any other entry. Plain text after the anchor, so it adds no link to walk.
fn link_note(e: &Entry) -> String {
    if !e.is_symlink {
        return String::new();
    }
    match &e.link_target {
        Some(t) => format!(" -&gt; {}", shown(t)),
        None => " (link)".to_string(),
    }
}

/// `YYYY-MM-DD HH:MM` in UTC, or `-` for an unknown time.
fn modified(mtime_ms: u64) -> String {
    time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(mtime_ms) * 1_000_000)
        .ok()
        // Keep the listing's supported year range when displaying existing metadata.
        .filter(|date| mtime_ms != 0 && date.year() <= 262_142)
        .and_then(|date| {
            date.format(time::macros::format_description!(
                "[year]-[month]-[day] [hour]:[minute]"
            ))
            .ok()
        })
        .unwrap_or_else(|| "-".to_string())
}

fn html(
    listing: &Listing,
    prefix: &PathPrefix,
    hidden: bool,
    title: Option<&str>,
    sort: Sort,
) -> String {
    let query = if hidden { "?raw&hidden=1" } else { "?raw" };
    let index = format!("Index of {}", shown(&prefix.join(&listing.path)));
    let heading = match title {
        Some(t) => format!("{} - {index}", shown(t)),
        None => index,
    };
    let mut out = String::with_capacity(256 + 200 * listing.entries.len());
    out.push_str(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <meta name=\"color-scheme\" content=\"light dark\">\n",
    );
    out.push_str(&format!("<title>{heading}</title>\n</head>\n<body>\n"));
    out.push_str(&format!("<h1>{heading}</h1>\n<table>\n"));
    out.push_str("<tr><th>Name</th><th>Size</th><th>Modified (UTC)</th></tr>\n");
    if let Some(parent) = &listing.parent {
        out.push_str(&format!(
            "<tr><td><a href=\"{}\">../</a></td><td>-</td><td>-</td></tr>\n",
            href(prefix, parent, query)
        ));
    }
    for e in sort.apply(&listing.entries) {
        let when = modified(e.mtime);
        if e.is_dir {
            out.push_str(&format!(
                "<tr><td><a href=\"{}\">{}/</a>{}</td><td>-</td><td>{when}</td></tr>\n",
                href(prefix, &e.path, query),
                shown(&e.name),
                link_note(e)
            ));
        } else {
            out.push_str(&format!(
                "<tr><td><a href=\"{}\">{}</a>{}</td><td>{}</td><td>{when}</td></tr>\n",
                href(prefix, &e.path, ""),
                shown(&e.name),
                link_note(e),
                e.size
            ));
        }
    }
    out.push_str("</table>\n</body>\n</html>\n");
    out
}

fn html_response(body: String) -> Response {
    let mut res = Response::new(Body::from(body));
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'self'",
        ),
    );
    res
}

/// One line for an entry: its name, a `/` after a folder. `None` when the name holds a control
/// character, since a line must hold exactly one name and raw control bytes must not reach a
/// terminal.
fn line(name: &str, is_dir: bool) -> Option<String> {
    if name.chars().any(char::is_control) {
        return None;
    }
    let mut line = String::with_capacity(name.len() + 2);
    line.push_str(name);
    if is_dir {
        line.push('/');
    }
    line.push('\n');
    Some(line)
}

fn text(listing: &Listing, sort: Sort) -> String {
    sort.apply(&listing.entries)
        .into_iter()
        .filter_map(|e| line(&e.name, e.is_dir))
        .collect()
}

fn text_response(body: String) -> Response {
    let mut res = Response::new(Body::from(body));
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_marks_folders_and_ends_in_a_line_feed() {
        assert_eq!(line("a b.txt", false).as_deref(), Some("a b.txt\n"));
        assert_eq!(line("sub", true).as_deref(), Some("sub/\n"));
        assert_eq!(line("日本語.txt", false).as_deref(), Some("日本語.txt\n"));
    }

    #[test]
    fn line_leaves_out_names_with_control_characters() {
        for name in [
            "a\nb",
            "a\rb",
            "esc\x1b[31m",
            "tab\there",
            "nul\0",
            "\u{85}x",
        ] {
            assert_eq!(line(name, false), None, "{name:?}");
            assert_eq!(line(name, true), None, "{name:?}");
        }
    }

    fn p(s: &str) -> PathPrefix {
        PathPrefix::parse(s).unwrap()
    }

    #[test]
    fn href_carries_the_prefix_and_encodes_the_path() {
        assert_eq!(href(&PathPrefix::default(), "/a/b.txt", ""), "/a/b.txt");
        assert_eq!(href(&p("/files"), "/a/b.txt", ""), "/files/a/b.txt");
        assert_eq!(href(&p("/a/b"), "/sub/", "?raw"), "/a/b/sub/?raw");
        assert_eq!(href(&p("/files"), "/", "?raw"), "/files/?raw");
        assert_eq!(
            href(&PathPrefix::default(), "/a b&c#d%e\"f<g>h.txt", ""),
            "/a%20b%26c%23d%25e%22f%3Cg%3Eh.txt"
        );
        assert_eq!(
            href(&PathPrefix::default(), "/日本語.txt", ""),
            "/%E6%97%A5%E6%9C%AC%E8%AA%9E.txt"
        );
        assert_eq!(
            href(&PathPrefix::default(), "/d/", "?raw&hidden=1"),
            "/d/?raw&amp;hidden=1"
        );
    }

    #[test]
    fn shown_escapes_html_and_blanks_control_characters() {
        assert_eq!(
            shown("<a href=\"x\">&'"),
            "&lt;a href=&quot;x&quot;&gt;&amp;&#39;"
        );
        assert_eq!(shown("a\nb\x1b[0m"), "a\u{FFFD}b\u{FFFD}[0m");
        assert_eq!(shown("日本語 ok"), "日本語 ok");
    }

    fn entry(is_symlink: bool, link_target: Option<&str>) -> Entry {
        Entry {
            name: "n".into(),
            path: "/n".into(),
            kind: crate::kind::Kind::Other,
            mime: std::borrow::Cow::Borrowed("application/octet-stream"),
            size: 0,
            mtime: 0,
            is_dir: false,
            is_symlink,
            link_target: link_target.map(str::to_string),
            hidden: false,
        }
    }

    #[test]
    fn link_note_is_empty_for_a_plain_entry() {
        assert_eq!(link_note(&entry(false, None)), "");
    }

    #[test]
    fn link_note_shows_the_target_or_marks_the_link() {
        assert_eq!(
            link_note(&entry(true, Some("/real/file.txt"))),
            " -&gt; /real/file.txt"
        );
        assert_eq!(link_note(&entry(true, Some("/real/"))), " -&gt; /real/");
        assert_eq!(link_note(&entry(true, None)), " (link)");
    }

    #[test]
    fn link_note_escapes_the_target() {
        assert_eq!(
            link_note(&entry(true, Some("/a<b>&\"c\nd.txt"))),
            " -&gt; /a&lt;b&gt;&amp;&quot;c\u{FFFD}d.txt"
        );
    }

    #[test]
    fn modified_is_utc_minutes_or_a_dash() {
        assert_eq!(modified(0), "-");
        assert_eq!(modified(u64::MAX), "-");
        assert_eq!(modified(1_700_000_000_000), "2023-11-14 22:13");
        assert_eq!(modified(253_402_300_800_000), "+10000-01-01 00:00");
    }
}
