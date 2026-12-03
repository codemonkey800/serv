//! File kinds used by the listing API and the UI to pick a viewer and an icon.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Directory,
    Image,
    Video,
    Audio,
    Pdf,
    Markdown,
    Code,
    Text,
    Csv,
    Json,
    Font,
    Archive,
    Html,
    Other,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Directory => "directory",
            Kind::Image => "image",
            Kind::Video => "video",
            Kind::Audio => "audio",
            Kind::Pdf => "pdf",
            Kind::Markdown => "markdown",
            Kind::Code => "code",
            Kind::Text => "text",
            Kind::Csv => "csv",
            Kind::Json => "json",
            Kind::Font => "font",
            Kind::Archive => "archive",
            Kind::Html => "html",
            Kind::Other => "other",
        }
    }
}

/// Classifies a file name (not a path) by extension, case-insensitively. A few well-known
/// extension-less names (README, LICENSE, Dockerfile, ...) are matched by name.
pub fn classify(name: &str, is_dir: bool) -> Kind {
    if is_dir {
        return Kind::Directory;
    }
    // Lowercase into a stack buffer: this runs once per entry of every listing.
    let mut buf = [0u8; 16];
    let lower = |s: &str, buf: &mut [u8; 16]| -> Option<usize> {
        let out = buf.get_mut(..s.len())?;
        out.copy_from_slice(s.as_bytes());
        out.make_ascii_lowercase();
        Some(s.len())
    };
    let Some((_, ext)) = name.rsplit_once('.') else {
        let n = lower(name, &mut buf).unwrap_or(0);
        return match &buf[..n] {
            b"license" | b"licence" | b"readme" | b"changelog" => Kind::Text,
            b"dockerfile" | b"makefile" => Kind::Code,
            _ => Kind::Other,
        };
    };
    // No known extension is longer than the buffer, so longer ones are `Other`.
    let Some(n) = lower(ext, &mut buf) else {
        return Kind::Other;
    };
    let Ok(ext) = std::str::from_utf8(&buf[..n]) else {
        return Kind::Other;
    };
    match ext {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "avif" | "bmp" | "ico" | "svg" | "apng"
        | "heic" | "heif" | "tif" | "tiff" => Kind::Image,
        "mp4" | "m4v" | "webm" | "mov" | "mkv" | "ogv" | "avi" => Kind::Video,
        "mp3" | "m4a" | "aac" | "ogg" | "oga" | "opus" | "wav" | "flac" | "weba" => Kind::Audio,
        "pdf" => Kind::Pdf,
        "md" | "markdown" | "mdx" => Kind::Markdown,
        "csv" | "tsv" => Kind::Csv,
        "json" | "jsonc" | "geojson" => Kind::Json,
        "ttf" | "otf" | "woff" | "woff2" => Kind::Font,
        "zip" | "cbz" | "jar" => Kind::Archive,
        "html" | "htm" => Kind::Html,
        "txt" | "log" | "srt" | "vtt" => Kind::Text,
        "rs" | "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "py" | "go" | "java" | "kt"
        | "kts" | "c" | "h" | "cc" | "cpp" | "hpp" | "cs" | "rb" | "php" | "swift" | "sh"
        | "bash" | "zsh" | "fish" | "toml" | "yaml" | "yml" | "xml" | "css" | "scss" | "less"
        | "sql" | "lua" | "dart" | "ex" | "exs" | "hs" | "ml" | "r" | "scala" | "vue"
        | "svelte" | "ini" | "conf" | "env" | "gradle" => Kind::Code,
        _ => Kind::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_cases() {
        assert_eq!(classify("a.PNG", false), Kind::Image);
        assert_eq!(classify("x.tar.ZIP", false), Kind::Archive);
        assert_eq!(classify("notes.Markdown", false), Kind::Markdown);
        assert_eq!(classify("README", false), Kind::Text);
        assert_eq!(classify("Makefile", false), Kind::Code);
        assert_eq!(classify("readme-but-very-long-name", false), Kind::Other);
        assert_eq!(classify("a.averyveryverylongextension", false), Kind::Other);
        assert_eq!(classify("ünïcode.Ünï", false), Kind::Other);
        assert_eq!(classify("ünïcode.TXT", false), Kind::Text);
        assert_eq!(classify("a.", false), Kind::Other);
        assert_eq!(classify("", false), Kind::Other);
        assert_eq!(classify("photos.png", true), Kind::Directory);
    }
}
