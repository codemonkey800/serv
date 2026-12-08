//! Folder listings rendered on the server, for clients without JavaScript.

use axum::body::Body;
use axum::http::header::{self, HeaderValue};
use axum::response::Response;

use crate::api::list::Listing;
use crate::safe_path::Resolved;
use crate::state::AppState;

/// Which plain listing a folder URL asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Plain {
    /// `?simple`: the names, one per line.
    Text,
}

/// The listing of `dir` in the requested form. One folder read, shared with the JSON listing.
pub(super) async fn respond(s: &AppState, dir: &Resolved, kind: Plain, hidden: bool) -> Response {
    crate::api::list::listing_with(s, dir, hidden, move |l| match kind {
        Plain::Text => text_response(text(l)),
    })
    .await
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

fn text(listing: &Listing) -> String {
    listing
        .entries
        .iter()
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
}
