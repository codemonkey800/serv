//! The config file (`--config FILE`): a TOML file with a key for every flag.
//!
//! The key is the flag's arg id with `_` as `-` (`--no-dotfiles` is `no-dotfiles`). Short-only
//! flags use their field name (`show-dir`, `index`, `open`, `cache`) and what is served is `path`:
//! one path, or a list of paths and `{ name, path }` tables.
//! There is no key for `--config`, `-v`, `-h` or `--hash-password`. The `[[user]]` and
//! `[[access]]` lists are not flags, so they have no flag either.
//!
//! Give each new flag one line in the [`keys!`] list below, named after its field in
//! [`Cli`](crate::cli::Cli). A misspelled field fails to compile and a missing line fails the
//! `every_arg_has_its_config_key` test.
//!
//! Errors never print the file's source line and never echo a password: they are built from
//! [`toml::de::Error::message`] and its span rather than its `Display`, and `password` and `auth`
//! deserialize through [`Secret`] and [`Secrets`], whose type errors carry no value.
//!
//! A `[[user]]` may leave `password` out, for a user that only a reverse proxy signs in.
//! [`Config`](crate::config::Config) allows that only with `auth-header`.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde::de::{self, IgnoredAny, Visitor};
use serde::{Deserialize, Deserializer};
use thiserror::Error;

use crate::access::{FileRule, User};
use crate::bind::Addresses;
use crate::cli::Cli;
use crate::names::Patterns;
use crate::prefix::PathPrefix;
use crate::sort::{SortKey, SortOrder};
use crate::trusted_proxy::TrustedProxies;
use crate::write::UploadMode;

/// Generates [`File`], [`FLAG_KEYS`], [`File::rebase`] and [`File::apply`] from one
/// `field: Type,` line per flag.
///
/// The field is the [`Cli`] field and the TOML key is the field with `-` for `_`. The type is the
/// key's TOML type and must convert with `.into()` to the field's type (`T` to `T` and `T` to
/// `Option<T>` already do) and implement [`Rebase`].
///
/// `[[user]]` and `[[access]]` are not flags, so the macro adds them by hand: every `[[user]]` is
/// added to the users from the flags, whatever the flags say, and the `[[access]]` rules are
/// handed over as they are (a flag with a folder can't be used with them, `Config` checks).
macro_rules! keys {
    ($($field:ident: $ty:ty,)*) => {
        /// A parsed config file: every flag as an optional key.
        #[derive(Debug, Default, Deserialize)]
        #[serde(rename_all = "kebab-case", deny_unknown_fields)]
        pub struct File {
            $(pub $field: Option<$ty>,)*
            /// The `[[user]]` entries, in file order.
            #[serde(default, deserialize_with = "users")]
            pub user: Vec<FileUser>,
            /// The `[[access]]` rules, in file order.
            #[serde(default)]
            pub access: Vec<FileRule>,
        }

        /// The arg id of every flag that has a key.
        pub const FLAG_KEYS: &[&str] = &[$(stringify!($field)),*];

        impl File {
            /// Joins every relative path key to `dir`.
            fn rebase(&mut self, dir: &Path) {
                $(
                    if let Some(v) = &mut self.$field {
                        Rebase::rebase(v, dir);
                    }
                )*
            }

            /// Sets each key on `cli` unless `explicit(arg_id)` says the flag or its variable
            /// was given, so flags beat env vars and env vars beat the file.
            pub fn apply(self, cli: &mut Cli, explicit: impl Fn(&str) -> bool) {
                let path_names = self.path.as_ref().map(FilePaths::names);
                // Whatever the flags override, the file still holds the passwords it holds.
                cli.file_has_passwords = !self.user.is_empty()
                    || self.auth.is_some()
                    || self.password.is_some();
                $(
                    if let Some(v) = self.$field {
                        if !explicit(stringify!($field)) {
                            cli.$field = v.into();
                            cli.file_keys.push(stringify!($field));
                        }
                    }
                )*
                // The names go with the paths: a flag or variable replaces both.
                if cli.file_keys.contains(&"path") {
                    cli.file_path_names = path_names.unwrap_or_default();
                }
                cli.file_users = self.user.into_iter().map(User::from).collect();
                cli.file_access = self.access;
            }
        }
    };
}

keys! {
    path: FilePaths,
    port: u16,
    address: Addresses,
    show_dir: bool,
    index: bool,
    trusted_static_site: bool,
    gzip: bool,
    brotli: bool,
    no_compress: bool,
    ext: String,
    silent: bool,
    cors: Flexible,
    allowed_hosts: Vec<String>,
    header: Vec<String>,
    open: Flexible,
    cache: i64,
    utc: bool,
    log_ip: bool,
    log_format: String,
    log_file: FilePath,
    proxy: String,
    spa: Flexible,
    path_prefix: PathPrefix,
    random_route: bool,
    username: String,
    password: Secret,
    auth: Secrets,
    auth_file: FilePath,
    auth_header: String,
    trusted_proxy: TrustedProxies,
    tls: bool,
    cert: FilePath,
    key: FilePath,
    robots: Flexible,
    no_dotfiles: bool,
    hide: Patterns,
    mimetypes: FilePath,
    live_reload: bool,
    write: bool,
    allow_upload: Flexible,
    allow_mkdir: Flexible,
    allow_rename: Flexible,
    allow_delete: Flexible,
    allow_edit: Flexible,
    anonymous: Flexible,
    webdav: bool,
    unsafe_open_write: bool,
    max_upload: Size,
    upload_mode: UploadMode,
    upload_expiry: String,
    trash: bool,
    trash_expiry: String,
    follow_external_symlinks: bool,
    cache_dir: FilePath,
    no_thumbs: bool,
    no_readme: bool,
    title: String,
    sort: SortKey,
    order: SortOrder,
    no_qr: bool,
}

/// One `[[user]]` entry: `name` is required, `password` is optional. Nothing else is allowed, so
/// a top-level key written after a `[[user]]` header (which TOML reads as part of that user) is an
/// error.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileUser {
    name: String,
    #[serde(default)]
    password: Option<Secret>,
}

const USERS_SHAPE: &str = "expected a list of `[[user]]` tables";

/// Rejects every scalar but a string with `$shape` instead of serde's `invalid type: ...`, which
/// would print the value.
macro_rules! reject_non_strings {
    ($shape:expr) => {
        fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
            Err(E::custom($shape))
        }
        fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
            Err(E::custom($shape))
        }
        fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
            Err(E::custom($shape))
        }
        fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
            Err(E::custom($shape))
        }
        fn visit_bytes<E: de::Error>(self, _: &[u8]) -> Result<Self::Value, E> {
            Err(E::custom($shape))
        }
    };
}

/// [`reject_non_strings`] for a value that can't be a string either, which would print a
/// `USER:PASS` written in the wrong place.
macro_rules! reject_scalars {
    ($shape:expr) => {
        reject_non_strings!($shape);
        fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
            Err(E::custom($shape))
        }
    };
}

/// Deserializes `user`: a list of tables and nothing else. A string, a list of strings or a list
/// of lists is an error that does not include it, and a table is read as a [`FileUser`] only.
fn users<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<FileUser>, D::Error> {
    struct List;
    impl<'de> Visitor<'de> for List {
        type Value = Vec<FileUser>;

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str(USERS_SHAPE)
        }

        reject_scalars!(USERS_SHAPE);

        fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut users = Vec::new();
            while let Some(Table(user)) = seq.next_element()? {
                users.push(user);
            }
            Ok(users)
        }
    }

    /// One list entry, which must be a table.
    struct Table(FileUser);
    impl<'de> Deserialize<'de> for Table {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Table, D::Error> {
            struct Entry;
            impl<'de> Visitor<'de> for Entry {
                type Value = Table;

                fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                    f.write_str(USERS_SHAPE)
                }

                reject_scalars!(USERS_SHAPE);

                fn visit_map<A: de::MapAccess<'de>>(self, map: A) -> Result<Table, A::Error> {
                    FileUser::deserialize(de::value::MapAccessDeserializer::new(map)).map(Table)
                }
            }
            d.deserialize_any(Entry)
        }
    }

    d.deserialize_any(List)
}

impl From<FileUser> for User {
    fn from(u: FileUser) -> User {
        User {
            name: u.name,
            password: u.password.map(|p| p.0),
        }
    }
}

/// A key that may hold a path. Relative paths resolve against the config file's folder, so a
/// file means the same thing wherever serv is started. Only [`FilePath`] does anything; give a
/// new key type an empty `impl Rebase for T {}`.
trait Rebase {
    fn rebase(&mut self, _dir: &Path) {}
}

/// A path key: a non-empty string. An empty one would join to the config file's folder, which is
/// never what `path = ""` means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePath(pub PathBuf);

impl Rebase for FilePath {
    fn rebase(&mut self, dir: &Path) {
        // An absolute path replaces `dir` in `join`, so it stays as it is.
        self.0 = dir.join(&self.0);
    }
}

impl From<FilePath> for PathBuf {
    fn from(v: FilePath) -> PathBuf {
        v.0
    }
}

impl From<FilePath> for Option<PathBuf> {
    fn from(v: FilePath) -> Option<PathBuf> {
        Some(v.0)
    }
}

impl<'de> Deserialize<'de> for FilePath {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<FilePath, D::Error> {
        let path = PathBuf::deserialize(d)?;
        if path.as_os_str().is_empty() {
            return Err(de::Error::custom("a path can't be empty"));
        }
        Ok(FilePath(path))
    }
}

const PATH_SHAPE: &str = "expected a path, or a list of paths and `{ name, path }` tables";

/// `path`: one path, or a list of paths and `{ name = "...", path = "..." }` tables. A path is
/// always literal, never split at `=`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePaths(pub Vec<NamedPath>);

/// One `path` entry. `name` is set by the table form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedPath {
    pub name: Option<String>,
    pub path: PathBuf,
}

impl FilePaths {
    /// Each entry's name, in the order of the paths.
    fn names(&self) -> Vec<Option<String>> {
        self.0.iter().map(|entry| entry.name.clone()).collect()
    }
}

impl Rebase for FilePaths {
    fn rebase(&mut self, dir: &Path) {
        for entry in &mut self.0 {
            entry.path = dir.join(&entry.path);
        }
    }
}

impl From<FilePaths> for Vec<PathBuf> {
    fn from(v: FilePaths) -> Vec<PathBuf> {
        v.0.into_iter().map(|entry| entry.path).collect()
    }
}

fn non_empty_path<E: de::Error>(path: &str) -> Result<PathBuf, E> {
    if path.is_empty() {
        return Err(E::custom("a path can't be empty"));
    }
    Ok(PathBuf::from(path))
}

/// A string in a `path` table. Any other value is an error that does not include it.
fn text<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    match OrAnything::<String>::deserialize(d)? {
        OrAnything::Value(s) => Ok(s),
        OrAnything::Other(_) => Err(de::Error::custom("expected a string")),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PathTable {
    #[serde(deserialize_with = "text")]
    name: String,
    #[serde(deserialize_with = "text")]
    path: String,
}

/// One entry of the `path` list.
struct Entry(NamedPath);

impl<'de> Deserialize<'de> for Entry {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Entry, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Entry;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str(PATH_SHAPE)
            }

            reject_non_strings!(PATH_SHAPE);

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Entry, E> {
                let path = non_empty_path(v)?;
                Ok(Entry(NamedPath { name: None, path }))
            }

            fn visit_seq<A: de::SeqAccess<'de>>(self, _: A) -> Result<Entry, A::Error> {
                Err(de::Error::custom(PATH_SHAPE))
            }

            fn visit_map<A: de::MapAccess<'de>>(self, map: A) -> Result<Entry, A::Error> {
                let table = PathTable::deserialize(de::value::MapAccessDeserializer::new(map))?;
                let path = non_empty_path(&table.path)?;
                Ok(Entry(NamedPath {
                    name: Some(table.name),
                    path,
                }))
            }
        }
        d.deserialize_any(V)
    }
}

impl<'de> Deserialize<'de> for FilePaths {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<FilePaths, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = FilePaths;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str(PATH_SHAPE)
            }

            reject_non_strings!(PATH_SHAPE);

            fn visit_str<E: de::Error>(self, v: &str) -> Result<FilePaths, E> {
                let path = non_empty_path(v)?;
                Ok(FilePaths(vec![NamedPath { name: None, path }]))
            }

            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<FilePaths, A::Error> {
                let mut paths = Vec::new();
                while let Some(Entry(entry)) = seq.next_element()? {
                    paths.push(entry);
                }
                if paths.is_empty() {
                    return Err(de::Error::custom("a list of paths can't be empty"));
                }
                Ok(FilePaths(paths))
            }

            // A table is only a list entry, so `name` can't be given to the one-path form.
            fn visit_map<A: de::MapAccess<'de>>(self, _: A) -> Result<FilePaths, A::Error> {
                Err(de::Error::custom(PATH_SHAPE))
            }
        }
        d.deserialize_any(V)
    }
}

/// `max-upload`: a size string like `"500M"`, or a whole number of bytes, as `--max-upload`
/// takes either.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Size(pub String);

impl Rebase for Size {}

impl From<Size> for Option<String> {
    fn from(v: Size) -> Option<String> {
        Some(v.0)
    }
}

impl<'de> Deserialize<'de> for Size {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Size, D::Error> {
        struct V;
        impl Visitor<'_> for V {
            type Value = Size;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a number of bytes or a string like \"500M\"")
            }

            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Size, E> {
                if v < 0 {
                    return Err(E::custom("a size can't be negative"));
                }
                Ok(Size(v.to_string()))
            }

            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Size, E> {
                Ok(Size(v.to_string()))
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Size, E> {
                Ok(Size(v.to_owned()))
            }
        }
        d.deserialize_any(V)
    }
}

impl Rebase for bool {}
impl Rebase for u16 {}
impl Rebase for i64 {}
impl Rebase for Addresses {}
impl Rebase for String {}
impl Rebase for PathPrefix {}
impl Rebase for Flexible {}
impl Rebase for Secret {}
impl Rebase for Secrets {}
impl Rebase for TrustedProxies {}
impl Rebase for Patterns {}
impl Rebase for UploadMode {}
impl Rebase for SortKey {}
impl Rebase for SortOrder {}
impl Rebase for Vec<String> {}

/// An optional-value flag's key: `true` (the bare flag), `false` or a string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Flexible {
    Bool(bool),
    Text(String),
}

impl From<Flexible> for Option<String> {
    /// The strings `Config::from_args` already reads for these flags: `"true"`, `"false"` or the
    /// value itself.
    fn from(v: Flexible) -> Option<String> {
        Some(match v {
            Flexible::Bool(b) => b.to_string(),
            Flexible::Text(s) => s,
        })
    }
}

impl<'de> Deserialize<'de> for Flexible {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Flexible, D::Error> {
        struct V;
        impl Visitor<'_> for V {
            type Value = Flexible;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("`true`, `false` or a string")
            }

            fn visit_bool<E: de::Error>(self, v: bool) -> Result<Flexible, E> {
                Ok(Flexible::Bool(v))
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Flexible, E> {
                Ok(Flexible::Text(v.to_owned()))
            }
        }
        d.deserialize_any(V)
    }
}

/// Either the wanted value or anything else, which is dropped so no error can show it.
#[derive(Deserialize)]
#[serde(untagged)]
enum OrAnything<T> {
    Value(T),
    Other(IgnoredAny),
}

/// A password: a string. A value of any other type is an error that does not include it.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl From<Secret> for Option<String> {
    fn from(v: Secret) -> Option<String> {
        Some(v.0)
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

impl<'de> Deserialize<'de> for Secret {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Secret, D::Error> {
        match OrAnything::<String>::deserialize(d)? {
            OrAnything::Value(s) => Ok(Secret(s)),
            OrAnything::Other(_) => Err(de::Error::custom("expected a string")),
        }
    }
}

/// `USER:PASS` or bare `USER` entries: a list of strings. Anything else is an error that does not include it.
#[derive(Clone, PartialEq, Eq)]
pub struct Secrets(Vec<String>);

impl From<Secrets> for Vec<String> {
    fn from(v: Secrets) -> Vec<String> {
        v.0
    }
}

impl fmt::Debug for Secrets {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "Secrets({} entries)", self.0.len())
    }
}

impl<'de> Deserialize<'de> for Secrets {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Secrets, D::Error> {
        match OrAnything::<Vec<String>>::deserialize(d)? {
            OrAnything::Value(v) => Ok(Secrets(v)),
            OrAnything::Other(_) => Err(de::Error::custom("expected a list of strings")),
        }
    }
}

/// Why a config file could not be loaded.
#[derive(Debug, Error)]
pub enum LoadError {
    /// The file could not be read.
    #[error("cannot read config file {}: {source}", path.display())]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    /// The file is not valid TOML, has an unknown key or has a value of the wrong type.
    #[error("config file {}{}: {message}", path.display(), location(*line_col))]
    Parse {
        path: PathBuf,
        /// 1-based line and column, when the parser knows where.
        line_col: Option<(usize, usize)>,
        /// What is wrong. Never holds the source line or a password.
        message: String,
    },
}

fn location(line_col: Option<(usize, usize)>) -> String {
    line_col.map_or_else(String::new, |(l, c)| format!(":{l}:{c}"))
}

/// Reads and parses the config file at `path`. Relative path keys are joined to its folder.
pub fn load(path: &Path) -> Result<File, LoadError> {
    let text = fs::read_to_string(path).map_err(|source| LoadError::Read {
        path: path.to_owned(),
        source,
    })?;
    let mut file = parse(&text, path)?;
    file.rebase(path.parent().unwrap_or(Path::new("")));
    Ok(file)
}

fn parse(text: &str, path: &Path) -> Result<File, LoadError> {
    toml::from_str(text).map_err(|e| LoadError::Parse {
        path: path.to_owned(),
        line_col: e.span().map(|s| line_col(text, s.start)),
        message: e.message().to_owned(),
    })
}

/// 1-based line and column (in characters) of byte `offset`.
fn line_col(text: &str, offset: usize) -> (usize, usize) {
    let mut end = offset.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    // A byte order mark is not a column.
    let before = &text[..end];
    let before = before.strip_prefix('\u{feff}').unwrap_or(before);
    let line = before.matches('\n').count() + 1;
    let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    (line, col)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(text: &str) -> File {
        parse(text, Path::new("serv.toml")).unwrap_or_else(|e| panic!("{e}"))
    }

    fn err(text: &str) -> String {
        match parse(text, Path::new("serv.toml")) {
            Ok(_) => panic!("{text:?} should not parse"),
            Err(e) => e.to_string(),
        }
    }

    #[test]
    fn empty_file_is_valid() {
        let f = ok("");
        assert!(f.port.is_none() && f.write.is_none());
        ok("# only a comment\n");
    }

    #[test]
    fn every_kind_of_key_parses() {
        let f = ok(r#"
            path = "public"
            port = 9000
            address = "127.0.0.1"
            show-dir = false
            index = false
            gzip = true
            ext = "htm"
            cors = true
            open = "/docs"
            spa = false
            robots = "User-agent: *"
            cache = -1
            proxy = "http://localhost:3000"
            path-prefix = "files/"
            username = "alice"
            password = "pw"
            auth = ["bob:pw", "carol:pw"]
            cert = "c.pem"
            max-upload = "2G"
            no-dotfiles = true
            "#);
        assert_eq!(f.path.map(Vec::from), Some(vec![PathBuf::from("public")]));
        assert_eq!(f.port, Some(9000));
        assert_eq!(
            f.address,
            Some(Addresses(vec!["127.0.0.1".parse().unwrap()]))
        );
        assert_eq!(f.show_dir, Some(false));
        assert_eq!(f.index, Some(false));
        assert_eq!(f.gzip, Some(true));
        assert_eq!(f.ext.as_deref(), Some("htm"));
        assert_eq!(f.cors, Some(Flexible::Bool(true)));
        assert_eq!(f.open, Some(Flexible::Text("/docs".into())));
        assert_eq!(f.spa, Some(Flexible::Bool(false)));
        assert_eq!(f.robots, Some(Flexible::Text("User-agent: *".into())));
        assert_eq!(f.cache, Some(-1));
        assert_eq!(f.proxy.as_deref(), Some("http://localhost:3000"));
        assert_eq!(f.path_prefix.unwrap().as_str(), "/files");
        assert_eq!(f.username.as_deref(), Some("alice"));
        assert_eq!(
            Option::<String>::from(f.password.unwrap()).as_deref(),
            Some("pw")
        );
        assert_eq!(Vec::<String>::from(f.auth.unwrap()), ["bob:pw", "carol:pw"]);
        assert_eq!(f.cert.map(|p| p.0), Some(PathBuf::from("c.pem")));
        assert_eq!(f.max_upload.map(|s| s.0).as_deref(), Some("2G"));
        assert_eq!(f.no_dotfiles, Some(true));
    }

    #[test]
    fn flexible_converts_to_the_flag_strings() {
        assert_eq!(
            Option::<String>::from(Flexible::Bool(true)).as_deref(),
            Some("true")
        );
        assert_eq!(
            Option::<String>::from(Flexible::Bool(false)).as_deref(),
            Some("false")
        );
        assert_eq!(
            Option::<String>::from(Flexible::Text("x".into())).as_deref(),
            Some("x")
        );
    }

    #[test]
    fn every_key_name_is_the_kebab_case_arg_id() {
        for id in FLAG_KEYS {
            assert!(!id.starts_with('_') && !id.ends_with('_'), "{id}");
        }
        // One key written under its kebab-case name proves the rename rule.
        assert!(
            ok("follow-external-symlinks = true")
                .follow_external_symlinks
                .unwrap()
        );
        assert!(
            err("follow_external_symlinks = true").contains("unknown field"),
            "snake case is not a key"
        );
    }

    #[test]
    fn unknown_key_fails_with_its_location() {
        let msg = err("port = 1\nbogus = 2\n");
        assert!(msg.starts_with("config file serv.toml:2:1: "), "{msg}");
        assert!(msg.contains("unknown field `bogus`"), "{msg}");
        assert!(!msg.contains("bogus = 2"), "{msg}");
    }

    #[test]
    fn an_access_rule_needs_its_allow_table() {
        let msg = err("[[access]]\npath = \"/private\"\n");
        assert!(msg.starts_with("config file serv.toml:1:"), "{msg}");
        assert!(msg.contains("missing field `allow`"), "{msg}");
    }

    #[test]
    fn wrong_type_fails_with_its_location() {
        let msg = err("port = 1\nwrite = \"yes\"\n");
        assert!(msg.starts_with("config file serv.toml:2:9: "), "{msg}");
        assert!(msg.contains("expected a boolean"), "{msg}");
        assert!(!msg.contains("write = "), "{msg}");

        let msg = err("port = \"80\"\n");
        assert!(msg.starts_with("config file serv.toml:1:8: "), "{msg}");
        assert!(!msg.contains("port = "), "{msg}");

        let msg = err("cors = 5\n");
        assert!(msg.contains("`true`, `false` or a string"), "{msg}");
    }

    #[test]
    fn bad_path_prefix_fails() {
        let msg = err("path-prefix = \"a b\"\n");
        assert!(msg.starts_with("config file serv.toml:1:"), "{msg}");
        assert!(msg.contains("path prefix"), "{msg}");
    }

    #[test]
    fn syntax_error_fails_with_its_location() {
        let msg = err("port = 1\nthis is not toml\n");
        assert!(msg.starts_with("config file serv.toml:2:"), "{msg}");
        assert!(!msg.contains("this is not toml"), "{msg}");
    }

    #[test]
    fn errors_never_show_a_password() {
        for text in [
            "password = hunter2\n",
            "password = 12345\n",
            "password = true\n",
            "password = [\"hunter2\"]\n",
            "auth = \"alice:s3cret\"\n",
            "auth = 12345\n",
            "auth = [\"alice:s3cret\", 12345]\n",
            "auth = [[\"alice:s3cret\"]]\n",
            "password = \"fine\"\nauth = \"alice:s3cret\"\n",
            "user = \"alice:s3cret\"\n",
            "user = [\"alice:s3cret\"]\n",
            "user = [[\"alice\", \"s3cret\"]]\n",
            "user = [12345]\n",
            "user = 12345\n",
            "user = { name = \"alice\", password = \"s3cret\" }\n",
        ] {
            let msg = err(text);
            assert!(msg.starts_with("config file serv.toml:"), "{text:?}: {msg}");
            for secret in ["hunter2", "12345", "s3cret", "alice"] {
                assert!(!msg.contains(secret), "{text:?} leaked {secret:?}: {msg}");
            }
        }
        assert!(err("password = 12345\n").contains("expected a string"));
        assert!(err("auth = \"x\"\n").contains("expected a list of strings"));
        for text in ["user = \"x\"\n", "user = [\"x\"]\n", "user = [[\"x\"]]\n"] {
            assert!(
                err(text).contains("expected a list of `[[user]]` tables"),
                "{text:?}"
            );
        }
    }

    #[test]
    fn users_must_be_tables() {
        // A table is the only entry shape: no strings and no lists, which serde would also read
        // as a struct's fields in order.
        assert!(ok("user = []\n").user.is_empty());
        let one = ok("user = [{ name = \"a\", password = \"p\" }]\n");
        assert_eq!(one.user.len(), 1);
        assert!(err("user = [[\"a\", \"p\"]]\n").contains("`[[user]]` tables"));
        assert!(err("[user]\nname = \"a\"\npassword = \"p\"\n").contains("`[[user]]` tables"));
    }

    #[test]
    fn empty_paths_are_an_error_with_a_location() {
        for key in ["path", "cert", "key", "mimetypes", "cache-dir", "log-file"] {
            let msg = err(&format!("port = 1\n{key} = \"\"\n"));
            assert!(msg.starts_with("config file serv.toml:2:"), "{key}: {msg}");
            assert!(msg.contains("can't be empty"), "{key}: {msg}");
        }
    }

    #[test]
    fn max_upload_takes_an_integer_or_a_string() {
        let bytes = |t: &str| ok(t).max_upload.map(|s| s.0);
        assert_eq!(bytes("max-upload = 1048576").as_deref(), Some("1048576"));
        assert_eq!(bytes("max-upload = \"500M\"").as_deref(), Some("500M"));
        assert!(err("max-upload = -1").contains("negative"));
        assert!(err("max-upload = true").contains("a number of bytes"));
    }

    #[test]
    fn debug_output_hides_passwords() {
        let f = ok("password = \"hunter2\"\nauth = [\"alice:s3cret\"]\n");
        let dbg = format!("{f:?}");
        assert!(!dbg.contains("hunter2") && !dbg.contains("s3cret"), "{dbg}");
    }

    #[test]
    fn line_col_counts_characters() {
        assert_eq!(line_col("abc", 0), (1, 1));
        assert_eq!(line_col("abc\ndef", 5), (2, 2));
        // `é` is two bytes but one column.
        assert_eq!(line_col("é = x", 3), (1, 3));
        assert_eq!(line_col("abc", 99), (1, 4));
    }

    #[test]
    fn a_byte_order_mark_is_not_a_column() {
        assert_eq!(line_col("\u{feff}abc", 3), (1, 1));
        assert_eq!(line_col("\u{feff}abc", 4), (1, 2));
        assert_eq!(line_col("\u{feff}a\nbc", 5), (2, 1));
        let msg = err("\u{feff}port = \"80\"\n");
        assert!(msg.starts_with("config file serv.toml:1:8: "), "{msg}");
    }

    #[test]
    fn load_joins_relative_paths_to_the_files_folder() {
        let dir = tempfile::tempdir().unwrap();
        let abs = std::env::temp_dir().join("abs-cert.pem");
        let file = dir.path().join("serv.toml");
        fs::write(
            &file,
            format!(
                "path = \"site\"\ncert = '{}'\nkey = \"keys/k.pem\"\nmimetypes = \"m.types\"\ncache-dir = \"c\"\nproxy = \"rel/not/a/path\"\nport = 1\n",
                abs.display()
            ),
        )
        .unwrap();
        let f = load(&file).unwrap();
        let paths = |p: Option<FilePath>| p.map(|p| p.0);
        assert_eq!(f.path.map(Vec::from), Some(vec![dir.path().join("site")]));
        assert_eq!(paths(f.cert), Some(abs), "absolute paths are kept");
        assert_eq!(paths(f.key), Some(dir.path().join("keys/k.pem")));
        assert_eq!(paths(f.mimetypes), Some(dir.path().join("m.types")));
        assert_eq!(paths(f.cache_dir), Some(dir.path().join("c")));
        assert_eq!(
            f.proxy.as_deref(),
            Some("rel/not/a/path"),
            "only path keys move"
        );
        assert_eq!(f.port, Some(1));
    }

    #[test]
    fn load_leaves_paths_alone_for_a_file_in_the_current_folder() {
        let mut f = ok("path = \"site\"");
        f.rebase(Path::new(""));
        assert_eq!(f.path.map(Vec::from), Some(vec![PathBuf::from("site")]));
    }

    #[test]
    fn load_reports_a_missing_file_with_its_path() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("nope.toml");
        let msg = load(&file).unwrap_err().to_string();
        assert!(msg.starts_with("cannot read config file "), "{msg}");
        assert!(msg.contains("nope.toml"), "{msg}");
    }

    #[test]
    fn load_reports_a_bad_file_with_its_path() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("serv.toml");
        fs::write(&file, "port = 1\nbogus = 2\n").unwrap();
        let msg = load(&file).unwrap_err().to_string();
        assert!(msg.starts_with("config file "), "{msg}");
        assert!(msg.contains("serv.toml:2:1: "), "{msg}");
    }

    #[test]
    fn user_entries_parse_in_order() {
        let f = ok(
            "[[user]]\nname = \"alice\"\npassword = \"a\"\n[[user]]\nname = \"bob\"\npassword = \"b\"\n",
        );
        let users: Vec<User> = f.user.into_iter().map(User::from).collect();
        assert_eq!(users.len(), 2);
        assert_eq!(
            (users[0].name.as_str(), users[0].password.as_deref()),
            ("alice", Some("a"))
        );
        assert_eq!(
            (users[1].name.as_str(), users[1].password.as_deref()),
            ("bob", Some("b"))
        );
        assert!(ok("port = 1\n").user.is_empty());
    }

    #[test]
    fn user_entries_need_a_name_and_allow_no_other_keys() {
        let users: Vec<User> = ok("[[user]]\nname = \"a\"\n")
            .user
            .into_iter()
            .map(User::from)
            .collect();
        assert_eq!(users, [User::passwordless("a")]);
        assert!(err("[[user]]\npassword = \"a\"\n").contains("missing field `name`"));
        assert!(
            err("[[user]]\nname = \"a\"\npassword = \"p\"\nrole = \"x\"\n")
                .contains("unknown field `role`")
        );
        // A top-level key after a header belongs to that user.
        let msg = err("[[user]]\nname = \"a\"\npassword = \"p\"\nport = 9000\n");
        assert!(msg.starts_with("config file serv.toml:4:1: "), "{msg}");
        assert!(msg.contains("unknown field `port`"), "{msg}");
    }

    #[test]
    fn user_passwords_never_show_in_errors_or_debug() {
        for text in [
            "[[user]]\nname = \"alice\"\npassword = hunter2\n",
            "[[user]]\nname = \"alice\"\npassword = 12345\n",
            "[[user]]\nname = \"alice\"\npassword = [\"hunter2\"]\n",
        ] {
            let msg = err(text);
            assert!(msg.starts_with("config file serv.toml:"), "{text:?}: {msg}");
            for secret in ["hunter2", "12345"] {
                assert!(!msg.contains(secret), "{text:?} leaked {secret:?}: {msg}");
            }
        }
        let f = ok("[[user]]\nname = \"alice\"\npassword = \"hunter2\"\n");
        assert!(!format!("{f:?}").contains("hunter2"));
    }
}
