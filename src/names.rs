//! Which file and folder names serv never lists and never serves.
//!
//! Two rules feed one predicate: `--no-dotfiles` (names starting with `.`) and `--hide` (glob
//! patterns matched against a single name, never a path). Every site that lists, walks or
//! resolves names asks [`NameFilter::excludes`], so the two flags cannot drift apart.
//! Whatever the flags say, serv also reserves two kinds of name for itself: its upload temp
//! files and the trash folder ([`TRASH_DIR`]).
//! The thumbnail cache is reserved by its real root-relative path so unrelated entries with
//! the same basename remain visible. An existing trash folder is reserved that way too, so
//! that an alias of it is hidden as well.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use globset::{Glob, GlobBuilder, GlobSet, GlobSetBuilder};
use serde::de::{self, Deserialize, Deserializer, Visitor};

/// Why a `--hide` pattern was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PatternError {
    #[error("a pattern can't be empty")]
    Empty,
    #[error("patterns match names, not paths, so `/` isn't allowed")]
    Slash,
    #[error("`{{` and `}}` aren't allowed, and commas always separate patterns")]
    Braces,
    #[error("{0}")]
    Invalid(String),
}

/// One `--hide` pattern: a glob matched against a single file or folder name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pattern(Glob);

impl FromStr for Pattern {
    type Err = PatternError;

    fn from_str(s: &str) -> Result<Pattern, PatternError> {
        let s = s.trim();
        if s.is_empty() {
            return Err(PatternError::Empty);
        }
        if s.contains('/') {
            return Err(PatternError::Slash);
        }
        if s.contains(['{', '}']) {
            return Err(PatternError::Braces);
        }
        // Case is folded everywhere: macOS and Windows filesystems fold it, so a case-sensitive
        // match would let `/server.KEY` past `*.key` there. Globset only folds ASCII, so both
        // the pattern and the name (see [`NameFilter::why`]) are lowercased with Unicode rules.
        GlobBuilder::new(&s.to_lowercase())
            .case_insensitive(true)
            .backslash_escape(true)
            .build()
            .map(Pattern)
            .map_err(|e| PatternError::Invalid(e.kind().to_string()))
    }
}

impl fmt::Display for Pattern {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(self.0.glob())
    }
}

/// The config file's `hide` key: a string or a list of strings, each split on commas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Patterns(pub Vec<Pattern>);

impl From<Patterns> for Vec<Pattern> {
    fn from(p: Patterns) -> Vec<Pattern> {
        p.0
    }
}

fn split(v: &str, out: &mut Vec<Pattern>) -> Result<(), PatternError> {
    for part in v.split(',') {
        out.push(part.parse()?);
    }
    Ok(())
}

impl<'de> Deserialize<'de> for Patterns {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Patterns, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Patterns;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a glob pattern or a list of glob patterns")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Patterns, E> {
                let mut out = Vec::new();
                split(v, &mut out).map_err(E::custom)?;
                Ok(Patterns(out))
            }

            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Patterns, A::Error> {
                let mut out = Vec::new();
                while let Some(s) = seq.next_element::<String>()? {
                    split(&s, &mut out).map_err(de::Error::custom)?;
                }
                Ok(Patterns(out))
            }
        }
        d.deserialize_any(V)
    }
}

/// True for the names serv gives its upload temp files: `.serv-upload-<id>.part`. They are
/// matched without regard to ASCII case and never listed, served, counted or archived.
pub fn is_upload_temp(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with(".serv-upload-") && name.ends_with(".part")
}

/// The folder deleted entries are kept in, at the root of the share.
pub const TRASH_DIR: &str = ".serv-trash";

/// True for [`TRASH_DIR`], at any depth and without regard to ASCII case. It is never listed,
/// served, counted, archived or written to.
pub fn is_trash(name: &str) -> bool {
    name.eq_ignore_ascii_case(TRASH_DIR)
}

/// True for the names serv reserves for itself: upload temp files and the trash folder.
pub fn is_reserved(name: &str) -> bool {
    is_upload_temp(name) || is_trash(name)
}

/// Which rule refuses a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Excluded {
    /// A name serv reserves for itself (see [`is_reserved`]): an upload temp file or the trash
    /// folder.
    Reserved,
    /// A dotfile, with `--no-dotfiles`.
    Dotfile,
    /// A `--hide` pattern matched.
    Hidden,
}

/// The names serv never lists and never serves.
#[derive(Debug, Clone)]
pub struct NameFilter {
    dotfiles: bool,
    hide: GlobSet,
    cache: Vec<CacheReservation>,
}

#[derive(Debug, Clone)]
struct CacheReservation {
    /// The name of the root that holds it, with a virtual top level: a root-relative path then
    /// starts with that exact name. `None` with one root.
    mount: Option<String>,
    /// Relative to `root`.
    real: PathBuf,
    root: PathBuf,
    /// One lookup mode per component of `real`, in root-to-leaf order.
    case_modes: Vec<bool>,
}

impl CacheReservation {
    /// The root-relative path `path` as a path inside this reservation's root, or `None` when it
    /// is in another root or is the top level.
    fn inside<'a>(&self, path: &'a Path) -> Option<&'a Path> {
        let Some(mount) = &self.mount else {
            return Some(path);
        };
        let mut parts = path.components();
        (parts.next()?.as_os_str() == mount.as_str()).then_some(parts.as_path())
    }

    fn starts_with(&self, path: &Path, prefix: &Path) -> bool {
        if path.starts_with(prefix) {
            return true;
        }
        let prefix_len = prefix.components().count();
        if path.components().count() < prefix_len {
            return false;
        }
        path.components()
            .zip(prefix.components())
            .zip(&self.case_modes)
            .enumerate()
            .all(|(index, ((a, b), &case_insensitive))| {
                let a = a.as_os_str();
                let b = b.as_os_str();
                if !case_insensitive {
                    return a == b;
                }
                if a.eq_ignore_ascii_case(b)
                    || a.to_str()
                        .zip(b.to_str())
                        .is_some_and(|(a, b)| a.to_lowercase() == b.to_lowercase())
                {
                    return true;
                }
                // The filesystem can recognize additional Unicode equivalences for existing
                // directories. Compare through this component so it works for missing tails.
                if a.as_encoded_bytes().is_ascii() && b.as_encoded_bytes().is_ascii() {
                    return false;
                }
                let through_component = |relative: &Path| {
                    let leading: PathBuf = relative.components().take(index + 1).collect();
                    self.root.join(leading)
                };
                directories_match(&through_component(path), &through_component(prefix))
            })
    }
}

fn directories_match(a: &Path, b: &Path) -> bool {
    match (fs::metadata(a), fs::metadata(b)) {
        (Ok(meta_a), Ok(meta_b)) if meta_a.is_dir() && meta_b.is_dir() => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                meta_a.dev() == meta_b.dev() && meta_a.ino() == meta_b.ino()
            }
            #[cfg(not(unix))]
            fs::canonicalize(a).is_ok_and(|a| fs::canonicalize(b).is_ok_and(|b| a == b))
        }
        _ => false,
    }
}

// Not derived: a derived default has `dotfiles: false`, which would refuse every dotfile.
impl Default for NameFilter {
    fn default() -> NameFilter {
        NameFilter {
            dotfiles: true,
            hide: GlobSet::empty(),
            cache: Vec::new(),
        }
    }
}

impl NameFilter {
    /// `dotfiles` is true when dotfiles are shown (no `--no-dotfiles`).
    pub fn new(dotfiles: bool, hide: &[Pattern]) -> Result<NameFilter, globset::Error> {
        let mut b = GlobSetBuilder::new();
        for p in hide {
            b.add(p.0.clone());
        }
        Ok(NameFilter {
            dotfiles,
            hide: b.build()?,
            cache: Vec::new(),
        })
    }

    /// Reserves the trash folder of `root` by its path, so that a symlink into it, or a name
    /// the filesystem folds onto it, is hidden like the folder itself. `mount` is as for
    /// [`NameFilter::hide_cache`].
    pub(crate) fn hide_trash(&mut self, mount: Option<&str>, root: &Path) {
        self.hide_cache(PathBuf::from(TRASH_DIR), mount, root, vec![true]);
    }

    /// Reserves the cache at its real location `real`, relative to `root`. With a virtual top
    /// level `mount` is the name of `root`.
    pub(crate) fn hide_cache(
        &mut self,
        real: PathBuf,
        mount: Option<&str>,
        root: &Path,
        case_modes: Vec<bool>,
    ) {
        assert_eq!(real.components().count(), case_modes.len());
        self.cache.push(CacheReservation {
            mount: mount.map(str::to_owned),
            real,
            root: root.to_path_buf(),
            case_modes,
        });
    }

    /// Whether any location is reserved: the reserved cache or trash.
    pub(crate) fn has_hidden_cache(&self) -> bool {
        !self.cache.is_empty()
    }

    /// Whether a directory at a root-relative location (virtual with a top level) holds the
    /// reserved cache or trash. The top level holds every one.
    pub(crate) fn contains_cache(&self, real: &Path) -> bool {
        self.cache.iter().any(|cache| {
            cache
                .inside(real)
                .map_or(real.as_os_str().is_empty(), |rel| {
                    cache.starts_with(&cache.real, rel)
                })
        })
    }

    /// Whether a root-relative location (virtual with a top level) is in the reserved cache or
    /// trash.
    pub(crate) fn hides_real(&self, real: &Path) -> bool {
        self.cache.iter().any(|cache| {
            cache
                .inside(real)
                .is_some_and(|rel| cache.starts_with(rel, &cache.real))
        })
    }

    /// Whether an absolute location is in the reserved cache or trash. Pass the real location
    /// when the path has been reached through a symlink. With a top level, `root` is the root
    /// being looked in, and only its own reservations count.
    pub(crate) fn hides_path(&self, root: &Path, path: &Path) -> bool {
        self.has_hidden_cache()
            && path.strip_prefix(root).is_ok_and(|rel| {
                self.cache
                    .iter()
                    .filter(|cache| cache.mount.is_none() || cache.root == root)
                    .any(|cache| cache.starts_with(rel, &cache.real))
            })
    }

    /// Which rule refuses `name` (one path segment): reserved names first, then dotfiles.
    pub fn why(&self, name: &str) -> Option<Excluded> {
        if is_reserved(name) {
            return Some(Excluded::Reserved);
        }
        if !self.dotfiles && name.starts_with('.') {
            return Some(Excluded::Dotfile);
        }
        if !self.hide.is_empty() && self.hide.is_match(name.to_lowercase()) {
            return Some(Excluded::Hidden);
        }
        None
    }

    pub fn excludes(&self, name: &str) -> bool {
        self.why(name).is_some()
    }

    /// False with `--no-dotfiles`. Only for the `hidden=1` toggle and `ignore`'s `.hidden()`.
    pub fn dotfiles(&self) -> bool {
        self.dotfiles
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pat(s: &str) -> Pattern {
        s.parse().unwrap()
    }

    fn filter(dotfiles: bool, globs: &[&str]) -> NameFilter {
        let hide: Vec<Pattern> = globs.iter().map(|g| pat(g)).collect();
        NameFilter::new(dotfiles, &hide).unwrap()
    }

    #[derive(Debug, Deserialize)]
    struct File {
        hide: Patterns,
    }

    use serde::Deserialize;

    fn file(toml: &str) -> Result<Vec<String>, String> {
        toml::from_str::<File>(toml)
            .map(|f| f.hide.0.iter().map(|p| p.to_string()).collect())
            .map_err(|e| e.to_string())
    }

    #[test]
    fn pattern_trims_whitespace() {
        assert_eq!(pat("  *.log ").to_string(), "*.log");
    }

    #[test]
    fn pattern_errors() {
        assert_eq!("".parse::<Pattern>().unwrap_err(), PatternError::Empty);
        assert_eq!("  ".parse::<Pattern>().unwrap_err(), PatternError::Empty);
        assert_eq!("a/b".parse::<Pattern>().unwrap_err(), PatternError::Slash);
        assert_eq!("{a".parse::<Pattern>().unwrap_err(), PatternError::Braces);
        assert_eq!("b}".parse::<Pattern>().unwrap_err(), PatternError::Braces);
        assert!(matches!(
            "[ab".parse::<Pattern>().unwrap_err(),
            PatternError::Invalid(_)
        ));
    }

    #[test]
    fn default_excludes_nothing() {
        let f = NameFilter::default();
        assert!(f.dotfiles());
        assert!(!f.excludes(".env"));
        assert!(!f.excludes("a.txt"));
    }

    #[test]
    fn cache_reservation_matches_equivalent_case_by_component() {
        let mut f = NameFilter::default();
        let root = tempfile::tempdir().unwrap();
        f.hide_cache(
            PathBuf::from("Media/Client-Cache"),
            None,
            root.path(),
            vec![true, true],
        );
        f.hide_cache(
            PathBuf::from("Media/Other-Cache"),
            None,
            root.path(),
            vec![false, false],
        );
        assert!(f.hides_real(Path::new("media/CLIENT-CACHE/thumbs/image.jpg")));
        assert!(f.contains_cache(Path::new("MEDIA/client-cache")));
        assert!(f.contains_cache(Path::new("media")));
        assert!(!f.hides_real(Path::new("media/Client-Cache-old")));
        assert!(!f.contains_cache(Path::new("MEDIA/client-cache/thumbs")));
        assert!(f.hides_real(Path::new("Media/Other-Cache/thumbs/image.jpg")));
        assert!(!f.hides_real(Path::new("Media/OTHER-CACHE/thumbs/image.jpg")));
        assert!(!f.contains_cache(Path::new("Media/OTHER-CACHE")));
    }

    #[test]
    fn cache_reservation_uses_enclosing_directory_case_modes() {
        let root = tempfile::tempdir().unwrap();
        let mut f = NameFilter::default();
        f.hide_cache(
            PathBuf::from("Albums/Previews"),
            None,
            root.path(),
            vec![true, false],
        );
        f.hide_cache(
            PathBuf::from("Projects/Samples"),
            None,
            root.path(),
            vec![false, true],
        );

        assert!(f.hides_real(Path::new("albums/Previews/example.png")));
        assert!(f.contains_cache(Path::new("albums")));
        assert!(!f.hides_real(Path::new("Albums/previews/example.png")));
        assert!(!f.contains_cache(Path::new("Albums/previews")));

        assert!(f.hides_real(Path::new("Projects/samples/example.png")));
        assert!(f.contains_cache(Path::new("Projects/samples")));
        assert!(!f.hides_real(Path::new("projects/Samples/example.png")));
        assert!(!f.contains_cache(Path::new("projects")));
    }

    #[test]
    fn upload_temp_names_are_reserved_regardless_of_ascii_case() {
        assert!(is_upload_temp(".SERV-UPLOAD-x.PART"));
    }

    #[test]
    fn upload_temp_names_are_reserved() {
        assert!(is_upload_temp(".serv-upload-abc.part"));
        assert!(is_upload_temp(".serv-upload-.part"));
        assert!(!is_upload_temp(".serv-upload-abc"));
        assert!(!is_upload_temp("serv-upload-abc.part"));
        assert!(!is_upload_temp("a.serv-upload-abc.part"));
        assert!(!is_upload_temp(".serv-upload-abc.part.txt"));
        // Excluded by every filter, whatever the flags say.
        for f in [
            NameFilter::default(),
            filter(true, &["*.log"]),
            filter(false, &[]),
        ] {
            assert_eq!(f.why(".serv-upload-abc.part"), Some(Excluded::Reserved));
            assert!(f.excludes(".serv-upload-0123.part"));
            assert_ne!(f.why(".serv-upload-abc.partial"), Some(Excluded::Reserved));
        }
        // Reserved wins over a dotfile or `--hide` match.
        let f = filter(false, &[".serv-*"]);
        assert_eq!(f.why(".serv-upload-a.part"), Some(Excluded::Reserved));
        assert_eq!(f.why(".serv-other"), Some(Excluded::Dotfile));
    }

    #[test]
    fn trash_names_are_reserved() {
        assert!(is_trash(".serv-trash"));
        assert!(is_trash(".SERV-Trash"));
        assert!(!is_trash(".serv-trash2"));
        assert!(!is_trash("serv-trash"));
        assert!(!is_trash("x.serv-trash"));
        assert!(is_reserved(".serv-trash"));
        assert!(is_reserved(".serv-upload-a.part"));
        assert!(!is_reserved(".serv-other"));
        // Excluded by every filter, and reserved wins over a dotfile or `--hide` match.
        for f in [
            NameFilter::default(),
            filter(false, &[]),
            filter(true, &["*.log"]),
            filter(false, &[".serv-*"]),
        ] {
            assert_eq!(f.why(".serv-trash"), Some(Excluded::Reserved));
            assert_eq!(f.why(".SERV-TRASH"), Some(Excluded::Reserved));
            assert_ne!(f.why(".serv-trash2"), Some(Excluded::Reserved));
        }
    }

    #[test]
    fn a_hidden_trash_is_reserved_by_path() {
        let root = tempfile::tempdir().unwrap();
        let mut f = NameFilter::default();
        assert!(!f.has_hidden_cache());
        f.hide_trash(None, root.path());
        assert!(f.has_hidden_cache());
        assert!(f.hides_real(Path::new(".serv-trash/a/b")));
        assert!(f.hides_real(Path::new(".SERV-TRASH/a")));
        assert!(!f.hides_real(Path::new("sub/.serv-trashx")));
    }

    #[test]
    fn a_reservation_applies_only_in_its_own_root() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b) = (tmp.path().join("A"), tmp.path().join("B"));
        let mut f = NameFilter::default();
        f.hide_cache("cache".into(), Some("A"), &a, vec![false]);
        f.hide_trash(Some("B"), &b);

        assert!(f.hides_real(Path::new("A/cache/x")));
        assert!(!f.hides_real(Path::new("B/cache/x")));
        assert!(f.hides_real(Path::new("B/.serv-trash/x")));
        assert!(!f.hides_real(Path::new("A/.serv-trash/x")));
        // Without the root's name the path is in no root.
        assert!(!f.hides_real(Path::new("cache/x")));
        assert!(!f.hides_real(Path::new("")));

        assert!(f.contains_cache(Path::new("")));
        assert!(f.contains_cache(Path::new("A")));
        assert!(f.contains_cache(Path::new("A/cache")));
        assert!(!f.contains_cache(Path::new("A/other")));
        assert!(!f.contains_cache(Path::new("C")));

        assert!(f.hides_path(&a, &a.join("cache/x")));
        assert!(!f.hides_path(&b, &b.join("cache/x")));
        assert!(f.hides_path(&b, &b.join(".serv-trash/x")));
        assert!(!f.hides_path(&a, &a.join(".serv-trash/x")));
        // Paths inside one root carry no root name, so another root's name means nothing there.
        assert!(!f.hides_path(&b, &b.join("A/cache/x")));
    }

    #[test]
    fn a_reservation_needs_the_exact_root_name() {
        let root = tempfile::tempdir().unwrap();
        let mut f = NameFilter::default();
        f.hide_cache("cache".into(), Some("Videos"), root.path(), vec![true]);
        // The folder inside the root folds case as its filesystem does; the root's name never.
        assert!(f.hides_real(Path::new("Videos/CACHE")));
        for other in [
            "videos/cache",
            "VIDEOS/cache",
            "Videos2/cache",
            "Video/cache",
        ] {
            assert!(!f.hides_real(Path::new(other)), "{other}");
            assert!(!f.contains_cache(Path::new(other)), "{other}");
        }
    }

    #[test]
    fn no_dotfiles_excludes_dot_names() {
        let f = filter(false, &[]);
        assert_eq!(f.why(".env"), Some(Excluded::Dotfile));
        assert_eq!(f.why("a.txt"), None);
        assert!(!f.dotfiles());
    }

    #[test]
    fn star_extension() {
        let f = filter(true, &["*.log"]);
        assert_eq!(f.why("a.log"), Some(Excluded::Hidden));
        assert_eq!(f.why("A.LOG"), Some(Excluded::Hidden));
        assert_eq!(f.why(".x.log"), Some(Excluded::Hidden));
        assert_eq!(f.why("a.log.txt"), None);
    }

    #[test]
    fn case_folding_is_unicode() {
        let f = filter(true, &["ärger*", "STRASSE", "ÉCOLE.txt"]);
        assert_eq!(f.why("Ärger.txt"), Some(Excluded::Hidden));
        assert_eq!(f.why("ÄRGER.TXT"), Some(Excluded::Hidden));
        assert_eq!(f.why("ärger.txt"), Some(Excluded::Hidden));
        assert_eq!(f.why("strasse"), Some(Excluded::Hidden));
        assert_eq!(f.why("école.TXT"), Some(Excluded::Hidden));
        assert_eq!(f.why("Arger.txt"), None);
        // `?` and `[...]` count bytes, so a single non-ASCII character is not one of them.
        let f = filter(true, &["caf?.txt", "caf[éè].txt"]);
        assert!(!f.excludes("café.txt"));
    }

    #[test]
    fn literal_name() {
        let f = filter(true, &["node_modules"]);
        assert!(f.excludes("node_modules"));
        assert!(f.excludes("Node_Modules"));
        assert!(!f.excludes("node_modules2"));
    }

    #[test]
    fn question_mark_and_class() {
        let f = filter(true, &["a?c", "x[ab]"]);
        assert!(f.excludes("abc"));
        assert!(!f.excludes("ac"));
        assert!(f.excludes("xa"));
        assert!(f.excludes("xb"));
        assert!(!f.excludes("xc"));
    }

    #[test]
    fn escaped_star_is_literal() {
        let f = filter(true, &[r"\*"]);
        assert!(f.excludes("*"));
        assert!(!f.excludes("a"));
    }

    #[test]
    fn dotfile_rule_reports_first() {
        let f = filter(false, &[".*.log"]);
        assert_eq!(f.why(".x.log"), Some(Excluded::Dotfile));
        assert_eq!(
            filter(true, &[".*.log"]).why(".x.log"),
            Some(Excluded::Hidden)
        );
    }

    #[test]
    fn patterns_from_toml() {
        assert_eq!(file(r#"hide = "a,b""#).unwrap(), ["a", "b"]);
        assert_eq!(file(r#"hide = ["a", "b,c"]"#).unwrap(), ["a", "b", "c"]);
        assert!(file("hide = []").unwrap().is_empty());
        assert!(file("hide = 5").is_err());
        assert!(file(r#"hide = ["a/b"]"#).is_err());
        assert!(file(r#"hide = "a,,b""#).is_err());
    }
}
