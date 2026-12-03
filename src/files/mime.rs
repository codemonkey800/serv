//! Content-Type selection: `mime_guess` plus `--mimetypes` overrides.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use dashmap::DashMap;

type Overrides = Arc<HashMap<String, String>>;

/// Parsed `--mimetypes` files, keyed by path so each is read once per process.
static CACHE: LazyLock<DashMap<PathBuf, Overrides>> = LazyLock::new(DashMap::new);

/// Parses an Apache `.types` file: `type/subtype ext ext ...`, `#` comments.
pub fn parse_types(text: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("");
        let mut parts = line.split_whitespace();
        let Some(ty) = parts.next() else { continue };
        if !ty.contains('/') {
            continue;
        }
        for ext in parts {
            let ext = ext.trim_start_matches('.').to_ascii_lowercase();
            if !ext.is_empty() {
                map.insert(ext, ty.to_string());
            }
        }
    }
    map
}

/// Loads (once) the overrides file. Blocking; call from `spawn_blocking`.
pub fn load_overrides(path: &Path) -> Overrides {
    if let Some(hit) = CACHE.get(path) {
        return hit.clone();
    }
    let map = match std::fs::read_to_string(path) {
        Ok(text) => parse_types(&text),
        Err(e) => {
            tracing::warn!("cannot read --mimetypes file {}: {e}", path.display());
            HashMap::new()
        }
    };
    let map = Arc::new(map);
    CACHE.insert(path.to_path_buf(), map.clone());
    map
}

/// The Content-Type for a file name, with `; charset=utf-8` on text, JavaScript and JSON.
pub fn content_type(name: &str, overrides: Option<&HashMap<String, String>>) -> String {
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    let custom = ext
        .as_deref()
        .and_then(|e| overrides.and_then(|o| o.get(e)))
        .cloned();
    let ty = custom.unwrap_or_else(|| {
        mime_guess::from_path(name)
            .first_raw()
            .unwrap_or("application/octet-stream")
            .to_string()
    });
    with_charset(ty)
}

fn with_charset(ty: String) -> String {
    if ty.contains(';') {
        return ty;
    }
    let lower = ty.to_ascii_lowercase();
    let texty = lower.starts_with("text/")
        || matches!(
            lower.as_str(),
            "application/javascript"
                | "application/x-javascript"
                | "application/ecmascript"
                | "application/json"
        )
        || lower.ends_with("+json");
    if texty {
        format!("{ty}; charset=utf-8")
    } else {
        ty
    }
}

/// The listing `mime` for a file name: [`essence`] of [`content_type`], without allocating
/// for the built-in table, whose types are already lowercase and parameter-free.
pub fn essence_for(name: &str, overrides: Option<&HashMap<String, String>>) -> Cow<'static, str> {
    if let Some(o) = overrides.filter(|o| !o.is_empty())
        && let Some(custom) = Path::new(name)
            .extension()
            .and_then(|e| e.to_str())
            .and_then(|e| o.get(&e.to_ascii_lowercase()))
    {
        return Cow::Owned(essence(custom));
    }
    let ty = mime_guess::from_path(name)
        .first_raw()
        .unwrap_or("application/octet-stream");
    if ty
        .bytes()
        .any(|b| b == b';' || b.is_ascii_uppercase() || b == b' ')
    {
        Cow::Owned(essence(ty))
    } else {
        Cow::Borrowed(ty)
    }
}

/// The type without parameters, lowercased.
pub fn essence(ty: &str) -> String {
    ty.split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charset_rules() {
        assert_eq!(content_type("a.txt", None), "text/plain; charset=utf-8");
        assert_eq!(
            content_type("a.json", None),
            "application/json; charset=utf-8"
        );
        assert!(content_type("a.js", None).ends_with("; charset=utf-8"));
        assert_eq!(content_type("a.png", None), "image/png");
        assert_eq!(content_type("noext", None), "application/octet-stream");
    }

    #[test]
    fn essence_for_matches_essence_of_content_type() {
        let map = parse_types("Foo/Bar baz\ntext/x-thing; charset=latin1 thing\n");
        for name in [
            "a.txt", "a.JSON", "a.js", "a.png", "noext", "a.baz", "a.THING", "a.html", "a.svg",
            "a.tar.gz", ".hidden", "a.",
        ] {
            for o in [None, Some(&map)] {
                assert_eq!(
                    essence_for(name, o),
                    essence(&content_type(name, o)),
                    "{name} {o:?}"
                );
            }
        }
    }

    #[test]
    fn overrides_win() {
        let map = parse_types("# comment\nfoo/bar  baz .QUX\ntext/x-thing thing # trailing\n");
        assert_eq!(content_type("a.baz", Some(&map)), "foo/bar");
        assert_eq!(content_type("a.QuX", Some(&map)), "foo/bar");
        assert_eq!(
            content_type("a.thing", Some(&map)),
            "text/x-thing; charset=utf-8"
        );
        assert_eq!(content_type("a.png", Some(&map)), "image/png");
    }
}
