use serv::kind::{Kind, classify};

#[test]
fn extension_table() {
    let table: &[(Kind, &[&str])] = &[
        (
            Kind::Image,
            &[
                "png", "jpg", "jpeg", "gif", "webp", "avif", "bmp", "ico", "svg", "apng", "heic",
                "heif", "tif", "tiff",
            ],
        ),
        (
            Kind::Video,
            &["mp4", "m4v", "webm", "mov", "mkv", "ogv", "avi"],
        ),
        (
            Kind::Audio,
            &[
                "mp3", "m4a", "aac", "ogg", "oga", "opus", "wav", "flac", "weba",
            ],
        ),
        (Kind::Pdf, &["pdf"]),
        (Kind::Markdown, &["md", "markdown", "mdx"]),
        (Kind::Csv, &["csv", "tsv"]),
        (Kind::Json, &["json", "jsonc", "geojson"]),
        (Kind::Font, &["ttf", "otf", "woff", "woff2"]),
        (Kind::Archive, &["zip", "cbz", "jar"]),
        (Kind::Html, &["html", "htm"]),
        (Kind::Text, &["txt", "log", "srt", "vtt"]),
        (
            Kind::Code,
            &[
                "rs", "ts", "tsx", "js", "jsx", "mjs", "py", "go", "java", "kt", "c", "h", "cpp",
                "hpp", "cs", "rb", "php", "swift", "sh", "bash", "zsh", "fish", "toml", "yaml",
                "yml", "xml", "css", "scss", "less", "sql", "lua", "dart", "ex", "exs", "hs", "ml",
                "r", "scala", "vue", "svelte", "ini", "conf", "env", "gradle",
            ],
        ),
    ];
    for (kind, exts) in table {
        for ext in *exts {
            let name = format!("file.{ext}");
            assert_eq!(classify(&name, false), *kind, "{name}");
            let upper = format!("FILE.{}", ext.to_uppercase());
            assert_eq!(classify(&upper, false), *kind, "{upper}");
        }
    }
}

#[test]
fn names_without_extension() {
    for name in ["LICENSE", "README", "CHANGELOG", "license", "Readme"] {
        assert_eq!(classify(name, false), Kind::Text, "{name}");
    }
    for name in ["Dockerfile", "Makefile", "makefile"] {
        assert_eq!(classify(name, false), Kind::Code, "{name}");
    }
    assert_eq!(classify("noext", false), Kind::Other);
}

#[test]
fn directories_and_others() {
    assert_eq!(classify("photos.jpg", true), Kind::Directory);
    assert_eq!(classify("src", true), Kind::Directory);
    for name in ["a.exe", "a.bin", "a.", "archive.tar.gz", "x.unknown"] {
        assert_eq!(classify(name, false), Kind::Other, "{name}");
    }
    // The last extension wins.
    assert_eq!(classify("notes.txt.md", false), Kind::Markdown);
    assert_eq!(classify("README.md", false), Kind::Markdown);
    assert_eq!(classify("LICENSE.txt", false), Kind::Text);
}

#[test]
fn serializes_lowercase() {
    assert_eq!(
        serde_json::to_string(&Kind::Directory).unwrap(),
        "\"directory\""
    );
    assert_eq!(serde_json::to_string(&Kind::Pdf).unwrap(), "\"pdf\"");
    assert_eq!(Kind::Markdown.as_str(), "markdown");
}
