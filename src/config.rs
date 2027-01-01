//! Runtime configuration, built from the CLI with [`Config::from_args`] or for tests with
//! [`Config::for_root`].

use std::ffi::OsString;
use std::net::Ipv4Addr;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};

use crate::access::{
    Access, AuthFile, FileRule, Grants, Op, Ops, Password, Rule, User, UserError, Users,
    check_name, parse_dir,
};
use crate::bind::{self, BindAddr};
use crate::cli::Cli;
use crate::layers::auth_header::AuthHeader;
use crate::layers::headers::{self, ResponseHeaders};
use crate::layers::log::LogFormat;
use crate::names::{Excluded, NameFilter, Pattern};
use crate::prefix::PathPrefix;
use crate::roots::{Reserved, RootError, Roots, Spec, read_arg};
use crate::safe_path::RuleFolderError;
use crate::server::ConnLimits;
use crate::sort::Sort;
use crate::trusted_proxy::TrustedProxy;
use crate::write::UploadMode;

pub const DEFAULT_ROBOTS: &str = "User-agent: *\nDisallow: /";

/// A flag with an optional value also reads a boolean: `true` is the bare flag and `false`
/// is off. Anything else is the value. So `SERV_SPA=true` works like `--spa`.
fn optional_value(value: Option<String>, bare: &str) -> Option<String> {
    match value.as_deref().and_then(boolish) {
        Some(true) => Some(bare.to_string()),
        Some(false) => None,
        None => value,
    }
}

/// The words clap's `BoolishValueParser` accepts, in any case.
fn boolish(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "y" | "yes" | "t" | "true" | "on" | "1" => Some(true),
        "n" | "no" | "f" | "false" | "off" | "0" => Some(false),
        _ => None,
    }
}

/// First port tried when `-p` is omitted, and the last one before giving up.
pub const AUTO_PORT_START: u16 = 8080;
pub const AUTO_PORT_END: u16 = 8100;

/// How the roots get their names. See [`Config::roots`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RootNames {
    /// The command line or `SERV_PATH`: each PATH may be `NAME=PATH`.
    InPath,
    /// The config file or code: paths are literal, and slot `i` names PATH `i` (`root` first). A
    /// missing or `None` slot means the path's own last component.
    Given(Vec<Option<String>>),
}

#[derive(Debug, Clone)]
pub struct Config {
    /// Folder, or the one regular file, to serve, as given (not canonicalized). With several
    /// PATHs, the first.
    pub root: PathBuf,
    /// The PATHs after the first, as given.
    pub more_roots: Vec<PathBuf>,
    /// Where the roots' names come from.
    pub root_names: RootNames,
    /// `None` walks 8080..=8100 for a free port. `Some(0)` is ephemeral.
    pub port: Option<u16>,
    pub address: Vec<BindAddr>,
    /// Transport limits shared by all listeners.
    pub conn_limits: ConnLimits,
    /// No address was given, so `address` is the default list. Only then is a failing
    /// IPv6 listener skipped instead of fatal.
    pub address_is_default: bool,
    /// `-d`: directory listings.
    pub show_dir: bool,
    /// `-i`: serve index.html for folders.
    pub index: bool,
    /// Allow raw active pages on a writable share with trusted publishers.
    pub trusted_static_site: bool,
    /// `-g`: serve precompressed `.gz` siblings.
    pub gzip: bool,
    /// `-b`: serve precompressed `.br` siblings.
    pub brotli: bool,
    /// On-the-fly compression (off with `--no-compress`).
    pub compress: bool,
    /// `-e`: default extension, without the dot.
    pub ext: String,
    pub silent: bool,
    /// `--cors`: `None` = off, `Some(extra allowed headers)` = on.
    pub cors: Option<Vec<String>>,
    /// `--allowed-hosts`: `None` = off, `Some` adds these names to the built-in hosts.
    pub allowed_hosts: Option<Vec<String>>,
    /// Raw `--header NAME: VALUE` values, in order. Use [`Config::headers`].
    pub header: Vec<String>,
    /// `-o`: path to open in the browser after start.
    pub open: Option<String>,
    /// `-c`: `None` = no-cache + ETag, `Some(-1)` = no-store, `Some(n)` = max-age=n.
    pub cache: Option<i64>,
    pub utc: bool,
    pub log_ip: bool,
    /// Raw `--log-format` value. Use [`Config::log_format`].
    pub log_format: Option<String>,
    /// `--log-file`: the request log goes here instead of stdout.
    pub log_file: Option<PathBuf>,
    pub proxy: Option<String>,
    /// `--path-prefix`: the URL prefix serv is mounted under; empty means none.
    pub path_prefix: PathPrefix,
    /// `--random-route`: [`run`](crate::run) adds a random segment under `path_prefix` at
    /// startup. `serve` and `serve_all` serve `path_prefix` as it is. When it is true at serve
    /// time, the last segment of `path_prefix` is the secret, and the request log masks it.
    pub random_route: bool,
    /// `--spa`: root-relative fallback file.
    pub spa: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
    /// Raw `--auth` values, `USER:PASS` or a bare `USER`, in order. Use [`Config::users`].
    pub auth: Vec<String>,
    /// `--auth-file`, read once by the CLI. Use [`Config::users`].
    pub auth_file: Option<AuthFile>,
    /// The config file's `[[user]]` entries, in order. Use [`Config::users`].
    pub file_users: Vec<User>,
    /// `--auth-header`: the header a reverse proxy names the signed-in user in. Use
    /// [`Config::auth_header`].
    pub auth_header: Option<String>,
    /// `--trusted-proxy`: the peers `auth_header` is believed from.
    pub trusted_proxy: Vec<TrustedProxy>,
    /// The config file's `[[access]]` rules, in order. Use [`Config::access`].
    pub file_access: Vec<FileRule>,
    /// The `--config` file, for naming it in errors.
    pub config_file: Option<PathBuf>,
    /// The config file has `[[user]]`, `auth` or `password`. `validate` keeps such a file out of
    /// the served folder.
    pub config_file_has_passwords: bool,
    /// The arg ids the config file set (not a flag or variable), so errors can name the key.
    pub file_keys: Vec<&'static str>,
    pub tls: bool,
    pub cert: PathBuf,
    pub key: PathBuf,
    /// `-r`: robots.txt body.
    pub robots: Option<String>,
    /// Serve dotfiles (false with `--no-dotfiles`).
    pub dotfiles: bool,
    /// `--hide`: glob patterns for names to hide and refuse.
    pub hide: Vec<Pattern>,
    pub mimetypes: Option<PathBuf>,
    pub live_reload: bool,
    pub write: bool,
    /// `--allow-upload` with no folder: allow uploading new files everywhere.
    pub allow_upload: bool,
    /// `--allow-mkdir` with no folder: allow creating folders everywhere.
    pub allow_mkdir: bool,
    /// `--allow-rename` with no folder: allow renaming everywhere.
    pub allow_rename: bool,
    /// `--allow-delete` with no folder: allow deleting everywhere.
    pub allow_delete: bool,
    /// `--allow-edit` with no folder: allow editing text files everywhere.
    pub allow_edit: bool,
    /// The `--allow-*=DIR` forms, as written: the operation and the folder, relative to the
    /// served root (with several roots, starting with a root's name). `access` checks them
    /// against the disk.
    pub allow_dirs: Vec<(Op, String)>,
    /// The `--allow-*=WORD` values that read as the bare flag (`true`, `yes`, `1`, ...), as
    /// written. `access` refuses one that also names a folder in the root, or with several
    /// roots one of them.
    pub allow_words: Vec<(Op, String)>,
    /// `--anonymous` with no folder: let anyone read everywhere.
    pub anonymous: bool,
    /// `--anonymous=DIR`, as written, a folder like `allow_dirs`'. `access` checks it on disk.
    pub anonymous_dir: Option<String>,
    /// The `--anonymous=WORD` value that reads as the bare flag, as written. `access` refuses
    /// it when it also names a folder in the root.
    pub anonymous_word: Option<String>,
    /// `--webdav`: serve the root over WebDAV at `/dav/`, read-write for signed-in callers who may write.
    pub webdav: bool,
    pub unsafe_open_write: bool,
    /// Raw `--max-upload` value. Use [`Config::max_upload_bytes`].
    pub max_upload: Option<String>,
    /// `--upload-mode`: the mode every uploaded file gets. `None` leaves it to the umask.
    pub upload_mode: Option<UploadMode>,
    /// Raw `--upload-expiry` value. Use [`Config::upload_expiry`].
    pub upload_expiry: Option<String>,
    /// `--trash`: a delete moves the entry into the trash folder. Use [`Config::trash`].
    pub trash: bool,
    /// Raw `--trash-expiry` value. Use [`Config::trash_expiry`].
    pub trash_expiry: Option<String>,
    pub follow_external_symlinks: bool,
    pub cache_dir: PathBuf,
    pub thumbs: bool,
    /// False with `--no-readme`. Only tells the UI whether to show a folder's README.
    pub readme: bool,
    /// `--title`, a label for the page title, the UI header and the banner. Trimmed; `validate`
    /// refuses an empty one.
    pub title: Option<String>,
    /// `--sort` and `--order` resolved: the order the file browser starts in.
    pub sort: Sort,
    pub qr: bool,
    /// Age after which a search query triggers an index rebuild. Tests shorten it.
    pub search_stale_after: Duration,
    /// Deadline for a folder size walk. Tests shorten it.
    pub size_deadline: Duration,
}

/// A character a reader can see in a title: not whitespace, and not a zero-width or other
/// invisible format character (`Cf`, such as U+200B, U+2060 or U+FEFF).
fn is_visible_title_char(c: char) -> bool {
    !(c.is_whitespace()
        || matches!(
            c,
            '\u{00AD}'
                | '\u{061C}'
                | '\u{180E}'
                | '\u{200B}'..='\u{200F}'
                | '\u{2060}'..='\u{2064}'
                | '\u{FEFF}'
        ))
}

/// Characters a title can't hold: control characters, the line and paragraph separators, and
/// the bidi embedding, override and isolate controls that can reorder the text around them.
fn is_forbidden_title_char(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{2028}' | '\u{2029}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
        )
}

/// Checks one user's name and password, naming where each came from in the error. Every source of
/// users calls it.
fn check_user(name_source: &str, password_source: &str, user: &User) -> Result<()> {
    check_name(&user.name).map_err(|e| anyhow!("{name_source}: {e}"))?;
    if let Some(password) = &user.password {
        Password::parse(password).map_err(|e| anyhow!("{password_source}: {e}"))?;
    }
    Ok(())
}

impl Config {
    pub fn from_args(cli: Cli) -> Config {
        // A path from the config file is literal: it is never split at `=`, and the file says
        // what each is called.
        let root_names = if cli.file_keys.contains(&"path") {
            RootNames::Given(cli.file_path_names)
        } else {
            RootNames::InPath
        };
        let mut paths = cli.path.into_iter();
        let root = paths
            .next()
            .unwrap_or_else(|| default_root_in(Path::new(".")));
        let more_roots = paths.collect();
        let cors = optional_value(cli.cors, "").map(|s| {
            s.split(',')
                .map(str::trim)
                .filter(|h| !h.is_empty())
                .map(String::from)
                .collect()
        });
        let ext = cli.ext.trim_start_matches('.').to_string();
        let address_is_default = cli.address.is_empty();
        let address = if address_is_default {
            BindAddr::defaults()
        } else {
            bind::normalize(cli.address)
        };
        let mut allow_bools = [false; 5];
        let mut allow_dirs = Vec::new();
        let mut allow_words = Vec::new();
        for (i, (value, op)) in [
            (cli.allow_upload, Op::Upload),
            (cli.allow_mkdir, Op::Mkdir),
            (cli.allow_rename, Op::Rename),
            (cli.allow_delete, Op::Delete),
            (cli.allow_edit, Op::Edit),
        ]
        .into_iter()
        .enumerate()
        {
            match value {
                None => {}
                Some(v) => match boolish(&v) {
                    Some(on) => {
                        allow_bools[i] = on;
                        if on {
                            allow_words.push((op, v));
                        }
                    }
                    None => allow_dirs.push((op, v)),
                },
            }
        }
        let mut anonymous = false;
        let mut anonymous_dir = None;
        let mut anonymous_word = None;
        if let Some(v) = cli.anonymous {
            match boolish(&v) {
                Some(on) => {
                    anonymous = on;
                    if on {
                        anonymous_word = Some(v);
                    }
                }
                None => anonymous_dir = Some(v),
            }
        }
        Config {
            root,
            more_roots,
            root_names,
            port: cli.port,
            address,
            address_is_default,
            conn_limits: ConnLimits::default(),
            show_dir: cli.show_dir,
            index: cli.index,
            trusted_static_site: cli.trusted_static_site,
            gzip: cli.gzip,
            brotli: cli.brotli,
            compress: !cli.no_compress,
            ext,
            silent: cli.silent,
            cors,
            allowed_hosts: cli.allowed_hosts,
            header: cli.header,
            open: optional_value(cli.open, "/"),
            cache: cli.cache,
            utc: cli.utc,
            log_ip: cli.log_ip,
            log_format: cli.log_format,
            log_file: cli.log_file,
            proxy: cli.proxy,
            path_prefix: cli.path_prefix.unwrap_or_default(),
            random_route: cli.random_route,
            spa: optional_value(cli.spa, "index.html"),
            username: cli.username,
            password: cli.password,
            auth: cli.auth,
            auth_file: cli.auth_file_loaded,
            file_users: cli.file_users,
            auth_header: cli.auth_header,
            trusted_proxy: cli.trusted_proxy,
            file_access: cli.file_access,
            config_file: cli.config,
            config_file_has_passwords: cli.file_has_passwords,
            file_keys: cli.file_keys,
            tls: cli.tls,
            cert: cli.cert,
            key: cli.key,
            robots: optional_value(cli.robots, DEFAULT_ROBOTS),
            dotfiles: !cli.no_dotfiles,
            hide: cli.hide,
            mimetypes: cli.mimetypes,
            live_reload: cli.live_reload,
            write: cli.write,
            allow_upload: allow_bools[0],
            allow_mkdir: allow_bools[1],
            allow_rename: allow_bools[2],
            allow_delete: allow_bools[3],
            allow_edit: allow_bools[4],
            allow_dirs,
            allow_words,
            anonymous,
            anonymous_dir,
            anonymous_word,
            webdav: cli.webdav,
            unsafe_open_write: cli.unsafe_open_write,
            max_upload: cli.max_upload,
            upload_mode: cli.upload_mode,
            upload_expiry: cli.upload_expiry,
            trash: cli.trash,
            trash_expiry: cli.trash_expiry,
            follow_external_symlinks: cli.follow_external_symlinks,
            cache_dir: cli.cache_dir.unwrap_or_else(default_cache_dir),
            thumbs: !cli.no_thumbs,
            readme: !cli.no_readme,
            title: cli.title.map(|t| t.trim().to_string()),
            sort: Sort::new(cli.sort, cli.order),
            qr: !cli.no_qr,
            search_stale_after: Duration::from_secs(10),
            size_deadline: Duration::from_secs(2),
        }
    }

    /// Defaults for tests: loopback, ephemeral port, silent, no QR, cache in the temp dir.
    pub fn for_root(path: impl AsRef<Path>) -> Config {
        Config {
            root: path.as_ref().to_path_buf(),
            more_roots: Vec::new(),
            root_names: RootNames::Given(Vec::new()),
            port: Some(0),
            address: vec![Ipv4Addr::LOCALHOST.into()],
            address_is_default: false,
            conn_limits: ConnLimits::default(),
            show_dir: true,
            index: true,
            trusted_static_site: false,
            gzip: false,
            brotli: false,
            compress: true,
            ext: "html".into(),
            silent: true,
            cors: None,
            allowed_hosts: None,
            header: Vec::new(),
            open: None,
            cache: None,
            utc: false,
            log_ip: false,
            log_format: None,
            log_file: None,
            proxy: None,
            path_prefix: PathPrefix::default(),
            random_route: false,
            spa: None,
            username: None,
            password: None,
            auth: Vec::new(),
            auth_file: None,
            file_users: Vec::new(),
            auth_header: None,
            trusted_proxy: Vec::new(),
            file_access: Vec::new(),
            config_file: None,
            config_file_has_passwords: false,
            file_keys: Vec::new(),
            tls: false,
            cert: PathBuf::from("cert.pem"),
            key: PathBuf::from("key.pem"),
            robots: None,
            dotfiles: true,
            hide: Vec::new(),
            mimetypes: None,
            live_reload: false,
            write: false,
            allow_upload: false,
            allow_mkdir: false,
            allow_rename: false,
            allow_delete: false,
            allow_edit: false,
            allow_dirs: Vec::new(),
            allow_words: Vec::new(),
            anonymous: false,
            anonymous_dir: None,
            anonymous_word: None,
            webdav: false,
            unsafe_open_write: false,
            max_upload: None,
            upload_mode: None,
            upload_expiry: None,
            trash: false,
            trash_expiry: None,
            follow_external_symlinks: false,
            cache_dir: std::env::temp_dir().join("serv-test-cache"),
            thumbs: true,
            readme: true,
            title: None,
            sort: Sort::default(),
            qr: false,
            search_stale_after: Duration::from_secs(10),
            size_deadline: Duration::from_secs(2),
        }
    }

    /// [`Config::for_root`] serving several folders, each with its name, or `None` to call it by
    /// its last component. Panics when `roots` is empty.
    pub fn for_roots(roots: &[(Option<&str>, &Path)]) -> Config {
        let mut config = Config::for_root(roots[0].1);
        config.more_roots = roots[1..].iter().map(|(_, p)| p.to_path_buf()).collect();
        let names = roots.iter().map(|(name, _)| name.map(String::from));
        config.root_names = RootNames::Given(names.collect());
        config
    }

    /// What serv serves: `root` and `more_roots` with their names, checked on disk.
    ///
    /// One PATH without a name is served at `/`; more, or a name, make a top level.
    pub fn roots(&self) -> Result<Roots> {
        let specs = self.root_specs()?;
        // A bad --hide pattern is reported by `validate`, after the PATH itself.
        let names = self.names().unwrap_or_default();
        let reserved = Reserved {
            webdav: self.webdav,
            robots: self.robots.is_some(),
        };
        Ok(Roots::build(&specs, &names, reserved)?)
    }

    /// Each PATH with the name given to it, as [`Config::roots`] reads them.
    pub(crate) fn root_specs(&self) -> Result<Vec<Spec>, RootError> {
        let paths = std::iter::once(&self.root).chain(&self.more_roots);
        match &self.root_names {
            RootNames::InPath => paths.map(|path| read_arg(path)).collect(),
            RootNames::Given(names) => Ok(paths
                .enumerate()
                .map(|(i, path)| Spec {
                    name: names.get(i).cloned().flatten(),
                    path: path.clone(),
                })
                .collect()),
        }
    }

    /// Refuses `--random-route` with `--silent`: the banner is the only place the route is shown.
    /// [`run`](crate::run) calls this before it adds the random segment; `serve` and `serve_all`
    /// ignore `random_route`, so they don't need it.
    pub fn check_random_route(&self) -> Result<()> {
        if self.random_route && self.silent {
            let route = self.named("random_route", "--random-route");
            let silent = self.named("silent", "--silent");
            bail!(
                "{route} can't be used with {silent}: the banner is the only place the route \
                 is shown, so nobody could reach the server. Drop one of them"
            );
        }
        Ok(())
    }

    /// Checks flag combinations that can't work or aren't safe.
    pub fn validate(&self) -> Result<()> {
        let roots = self.roots()?;
        if roots.file().is_some() {
            self.check_flags_for_single_file()?;
        } else if roots.has_top() && self.spa.is_some() {
            let flag = self.named("spa", "--spa");
            bail!(
                "{flag} can't be used with several or named PATHs: a fallback file belongs to \
                 one served folder. Drop {flag}, or serve one folder without a name"
            );
        }
        for entry in self.allowed_hosts.iter().flatten() {
            let name = entry.strip_prefix("*.").unwrap_or(entry);
            let name = name.strip_suffix('.').unwrap_or(name);
            if !crate::layers::valid_hostname(name) {
                bail!(
                    "{} entry {entry:?} must be a hostname with an optional '*.' prefix",
                    self.named("allowed_hosts", "--allowed-hosts")
                );
            }
        }
        self.check_config_file_is_not_served(&roots)?;
        self.check_auth_file_is_not_served(&roots)?;
        let username = self.named("username", "--username");
        let password = self.named("password", "--password");
        match (&self.username, &self.password) {
            (Some(_), None) => bail!("{username} is set but {password} is missing"),
            (None, Some(_)) => bail!("{password} is set but {username} is missing"),
            _ => {}
        }
        // Before the users: a bare `USER` is read by whether `--auth-header` is set.
        self.check_auth_header_settings()?;
        self.users()?;
        let access = self.access()?;
        self.check_auth_header_can_work()?;
        if (self.anonymous || self.anonymous_dir.is_some()) && !self.has_auth() {
            bail!(
                "{} needs at least one user: add --auth USER:PASS, or drop it \
                 (without a login, everyone can already read)",
                self.named("anonymous", "--anonymous")
            );
        }
        if !self.has_auth() && !access.open_to_anyone() {
            bail!(
                "nobody could get in: no user is defined and no [[access]] rule in {} grants \
                 anyone anything. Add a user, or grant `anyone` something",
                self.config_file_name()
            );
        }
        if roots.file().is_some() && !self.file_access.is_empty() && access.any_write() {
            bail!(
                "an [[access]] rule in {} grants a write operation, but PATH is a file ({}): \
                 there is no folder to write to. Serve the folder, or grant only read",
                self.config_file_name(),
                self.root.display()
            );
        }
        if self.tls {
            for (flag, path) in [("--cert", &self.cert), ("--key", &self.key)] {
                if !path.is_file() {
                    bail!(
                        "--tls needs a {flag} file, but {} was not found",
                        path.display()
                    );
                }
            }
            self.check_tls_key_is_not_served(&roots)?;
            if let Some(socket) = self.address.iter().find(|a| matches!(a, BindAddr::Unix(_))) {
                bail!(
                    "--tls can't be used with {socket}; drop --tls and let the proxy terminate \
                     TLS, or drop the unix: address"
                );
            }
        }
        if let Some(raw) = &self.max_upload
            && parse_size(raw).is_none()
        {
            bail!(
                "--max-upload {raw:?} is not a size; use a number with an optional K, M, G or T suffix, like 500M"
            );
        }
        if self.upload_mode.is_some() && !cfg!(unix) {
            let flag = self.named("upload_mode", "--upload-mode");
            bail!(
                "{flag} works only on Unix (Linux, macOS, BSD), because this system has no file modes; remove it"
            );
        }
        if let Some(raw) = &self.upload_expiry {
            let flag = self.named("upload_expiry", "--upload-expiry");
            match parse_duration(raw) {
                None => bail!(
                    "{flag} {raw:?} is not a duration; use a number with an optional s, m, h or d suffix, like 30m, 24h or 7d"
                ),
                Some(d) if d.is_zero() => {
                    bail!("{flag} can't be 0; use a duration like 24h")
                }
                Some(_) => {}
            }
        }
        if let Some(raw) = &self.trash_expiry {
            let flag = self.named("trash_expiry", "--trash-expiry");
            match parse_duration(raw) {
                None => bail!(
                    "{flag} {raw:?} is not a duration; use a number with an optional s, m, h or d suffix, like 12h, 7d or 30d"
                ),
                Some(d) if d.is_zero() => {
                    bail!("{flag} can't be 0; use a duration like 30d")
                }
                Some(_) => {}
            }
        }
        if self.trash && !cfg!(unix) {
            let flag = self.named("trash", "--trash");
            bail!(
                "{flag} works only on Unix (Linux, macOS, BSD), because this system can't purge the trash safely; remove it"
            );
        }
        if self.webdav && !self.show_dir {
            bail!(
                "--webdav needs directory listings, because PROPFIND is a folder listing; \
                 remove -d false or drop --webdav"
            );
        }
        self.names()?;
        self.check_title()?;
        self.headers()?;
        self.log_format()?;
        self.check_log_file(&roots)?;
        let open_addrs: Vec<String> = self
            .address
            .iter()
            .filter(|a| !a.is_loopback())
            .map(|a| a.to_string())
            .collect();
        let rule_opens_write = self
            .file_access
            .iter()
            .any(|r| r.grants().anyone.any_write());
        if access.open_write() && !open_addrs.is_empty() && !self.unsafe_open_write {
            if rule_opens_write && (self.write_flags().is_empty() || self.has_auth()) {
                bail!(
                    "an [[access]] rule in {} grants anyone a write operation, and {} would let \
                     anyone on the network change files. Add --unsafe-open-write, or bind to \
                     loopback with -a 127.0.0.1, or grant the operation to signed-in users instead",
                    self.config_file_name(),
                    open_addrs.join(" and ")
                );
            }
            bail!(
                "{} on {} would let anyone on the network change files. \
                 Add a login with --auth USER:PASS (or --username and --password), \
                 or pass --unsafe-open-write \
                 (or bind to loopback with -a 127.0.0.1)",
                self.write_flags(),
                open_addrs.join(" and ")
            );
        }
        Ok(())
    }

    /// `--auth-header` and `--trusted-proxy` come together, and the name is one serv accepts.
    fn check_auth_header_settings(&self) -> Result<()> {
        let header = self.named("auth_header", "--auth-header (or SERV_AUTH_HEADER)");
        let trusted = self.named("trusted_proxy", "--trusted-proxy (or SERV_TRUSTED_PROXY)");
        match (&self.auth_header, self.trusted_proxy.is_empty()) {
            (Some(_), true) => bail!(
                "{header} needs {trusted}: name your proxy's address, or unix for serv's own \
                 Unix socket. Without it any client could send the header and pick a name"
            ),
            (None, false) => bail!(
                "{trusted} does nothing without {header}: add the header your proxy names the \
                 user in, or drop it"
            ),
            _ => {}
        }
        self.auth_header()?;
        Ok(())
    }

    /// With `--auth-header` there must be someone to name and a peer that could name them.
    fn check_auth_header_can_work(&self) -> Result<()> {
        let header = self.named("auth_header", "--auth-header (or SERV_AUTH_HEADER)");
        let trusted = self.named("trusted_proxy", "--trusted-proxy (or SERV_TRUSTED_PROXY)");
        if self.auth_header.is_some() && !self.has_auth() {
            bail!(
                "{header} needs at least one user: declare each person the proxy can name, with \
                 --auth USER or a [[user]] entry. An undeclared name is refused"
            );
        }
        let is_socket = |a: &BindAddr| matches!(a, BindAddr::Unix(_));
        let trusts_socket = self.trusted_proxy.contains(&TrustedProxy::Unix);
        if trusts_socket && !self.address.iter().any(is_socket) {
            bail!(
                "{trusted} lists unix, but serv listens on no unix: address, so there is nothing \
                 to trust: add one with -a unix:PATH, or drop unix"
            );
        }
        if self.auth_header.is_some() && !trusts_socket && self.address.iter().all(is_socket) {
            bail!(
                "{header} is set and serv listens only on Unix sockets, but {trusted} doesn't \
                 list unix, so nobody could ever be trusted: add unix, or listen on an IP address"
            );
        }
        Ok(())
    }

    /// The `--auth-header` name with the trusted list, checked; `None` when the feature is off.
    pub fn auth_header(&self) -> Result<Option<AuthHeader>> {
        let Some(name) = &self.auth_header else {
            return Ok(None);
        };
        let source = self.named("auth_header", "--auth-header (or SERV_AUTH_HEADER)");
        AuthHeader::new(name, self.trusted_proxy.clone())
            .map(Some)
            .map_err(|e| anyhow!("{source}: {e}"))
    }

    /// Reads an `--auth` value or an auth-file line. A bare `USER` is a user without a password,
    /// but only with `--auth-header`: without it, a value with no `:` is most likely a mistake.
    /// `setting` is what the error calls that setting.
    fn parse_user(&self, source: &str, spec: &str, setting: &str) -> Result<User> {
        match User::parse(spec) {
            Ok(user) => Ok(user),
            Err(UserError::MissingColon) if self.auth_header.is_some() => {
                Ok(User::passwordless(spec))
            }
            Err(e @ UserError::MissingColon) => Err(anyhow!(
                "{source}: {e}. A user with no password needs {setting}"
            )),
            Err(e) => Err(anyhow!("{source}: {e}")),
        }
    }

    /// `--title` must be visible text on one line: it goes into the page title, the header and
    /// the banner. A title with no visible character (blank, or only zero-width ones like
    /// U+200B) counts as empty, and control characters, line and paragraph separators and
    /// bidi controls are refused.
    fn check_title(&self) -> Result<()> {
        let Some(title) = &self.title else {
            return Ok(());
        };
        let flag = self.named("title", "--title (or SERV_TITLE)");
        if !title.chars().any(is_visible_title_char) {
            bail!("{flag} is empty; give it some text, or drop it");
        }
        if title.chars().any(is_forbidden_title_char) {
            bail!(
                "{flag} can't hold control characters, line breaks or text-direction controls, \
                 such as a line break or a tab"
            );
        }
        Ok(())
    }

    /// Single-file mode (PATH is a regular file): refuses the flags that need a folder to work
    /// on, in the order write flags, `--webdav`, `--spa`.
    fn check_flags_for_single_file(&self) -> Result<()> {
        let root = self.root.display();
        if self.write
            || self.allow_upload
            || self.allow_mkdir
            || self.allow_rename
            || self.allow_delete
            || self.allow_edit
            || !self.allow_dirs.is_empty()
        {
            bail!(
                "{} can't be used when PATH is a file ({root}): there is no folder to write to. \
                 Serve the folder, or drop the flag",
                self.write_flags()
            );
        }
        if self.anonymous_dir.is_some() {
            let flag = self.named("anonymous", "--anonymous");
            bail!(
                "{flag} can't name a folder when PATH is a file ({root}): there is no folder to \
                 scope it to. Use the bare {flag}, or serve the folder"
            );
        }
        if self.webdav {
            let flag = self.named("webdav", "--webdav");
            bail!("{flag} needs a folder to mount, but PATH is the file {root}");
        }
        if self.trash {
            let flag = self.named("trash", "--trash");
            bail!("{flag} needs a folder, but PATH is the file {root}");
        }
        if self.spa.is_some() {
            let flag = self.named("spa", "--spa");
            bail!("{flag} needs a folder, but PATH is the file {root}");
        }
        // A bad pattern is reported by `validate` itself.
        if let (Ok(names), Ok(canon)) = (self.names(), self.root.canonicalize()) {
            let name = crate::safe_path::served_name(&self.root, &canon);
            match names.why(&name) {
                Some(Excluded::Reserved) => {
                    bail!(
                        "{name:?} is a name serv reserves for itself, but PATH is \
                         that file ({root}): rename it, or serve its folder"
                    );
                }
                Some(Excluded::Dotfile) => {
                    let flag = self.named("no-dotfiles", "--no-dotfiles");
                    bail!(
                        "{flag} hides {name:?}, but PATH is that file ({root}): \
                         drop {flag}, or serve its folder"
                    );
                }
                Some(Excluded::Hidden) => {
                    let flag = self.named("hide", "--hide");
                    bail!(
                        "{flag} hides {name:?}, but PATH is that file ({root}): \
                         drop the pattern that matches it, or serve its folder"
                    );
                }
                None => {}
            }
        }
        Ok(())
    }

    /// Refuses a config file that holds passwords and sits inside the served folder, because
    /// `/serv.toml` would hand every password to any client. See `served_path` for how the path
    /// is compared.
    fn check_config_file_is_not_served(&self, roots: &Roots) -> Result<()> {
        let Some(file) = self.config_file.as_deref() else {
            return Ok(());
        };
        if !self.config_file_has_passwords {
            return Ok(());
        }
        let Some((root_abs, served_as)) = self.served_path(roots, file) else {
            return Ok(());
        };
        bail!(
            "config file {} holds passwords and is inside the served folder {}, \
             so anyone could download it. Move the file outside the folder, \
             or keep the passwords out of it and give them with --auth or SERV_AUTH, \
             or an --auth-file outside the folder",
            served_as.display(),
            root_abs.display()
        );
    }

    /// Refuses an auth file inside the served folder, because `/users.txt` would hand every
    /// password to any client. Same path rules as the config file check, whether or not the
    /// passwords are hashed.
    fn check_auth_file_is_not_served(&self, roots: &Roots) -> Result<()> {
        let Some(auth_file) = &self.auth_file else {
            return Ok(());
        };
        let Some((root_abs, served_as)) = self.served_path(roots, &auth_file.path) else {
            return Ok(());
        };
        bail!(
            "auth file {} is inside the served folder {}, so anyone could download it. \
             Move the file outside the folder",
            served_as.display(),
            root_abs.display()
        );
    }

    /// Refuses a TLS private key that would be served, including in single-file mode.
    fn check_tls_key_is_not_served(&self, roots: &Roots) -> Result<()> {
        let flag = self.named("key", "-K/--key (or SERV_KEY)");
        let location = match self.served_path(roots, &self.key) {
            Some((root, key)) if *root != key => {
                format!(
                    "{} is inside the served folder {}",
                    key.display(),
                    root.display()
                )
            }
            Some((_, key)) => format!("{} is the served file", key.display()),
            #[cfg(any(unix, windows))]
            None if roots.file().is_some() => {
                let same_file = same_file_identity(&self.root, &self.key).with_context(|| {
                    format!(
                        "could not compare {flag} {} with the served file {}",
                        self.key.display(),
                        self.root.display()
                    )
                })?;
                if !same_file {
                    return Ok(());
                }
                format!("{} is the served file", self.key.display())
            }
            None => return Ok(()),
        };
        bail!("{flag} {location}. Use a TLS private key outside the served path");
    }

    /// The warning for an auth file that group or others can access (Unix only), or `None`.
    /// [`run`](crate::run) prints it once on stderr; it never stops serv.
    pub fn auth_file_warning(&self) -> Option<String> {
        let auth_file = self.auth_file.as_ref()?;
        let mode = auth_file.open_mode?;
        Some(format!(
            "auth file {} has mode {mode:04o}: group or others on this machine can access it. \
             Run `chmod 600 {}`",
            auth_file.path.display(),
            shell_quote(&auth_file.path.to_string_lossy())
        ))
    }

    /// Where `file` would be served: the canonical root that holds it and the canonical path of
    /// the file, or `None` when it is outside every root. Paths are compared canonical, so
    /// symlinks and `..` can't hide the file. The file need not exist yet.
    ///
    /// With `--follow-external-symlinks` a symlink inside a served folder is served too, wherever
    /// it leads. So a path that goes through one is refused as well, by where the link itself is.
    /// That holds even when a `..` later climbs back out of the link, so the path returned need
    /// not be one the file can be fetched by.
    fn served_path<'a>(&self, roots: &'a Roots, file: &Path) -> Option<(&'a Path, PathBuf)> {
        let FollowedPath { real, mut links } = follow_path(file)?;
        if !self.follow_external_symlinks {
            links.clear();
        }
        real.into_iter()
            .chain(links)
            .find_map(|path| Some((roots.base_of(&path)?, path)))
    }

    /// The config file's name, for errors.
    fn config_file_name(&self) -> String {
        self.config_file
            .as_deref()
            .map(|p| p.file_name().unwrap_or(p.as_os_str()).to_string_lossy())
            .unwrap_or_default()
            .into_owned()
    }

    /// What to call a setting in an error: its `flag`, or its key and the file when the config
    /// file gave it.
    pub(crate) fn named(&self, id: &str, flag: &str) -> String {
        if self.file_keys.contains(&id) {
            format!("`{}` in {}", id.replace('_', "-"), self.config_file_name())
        } else {
            flag.to_string()
        }
    }

    /// Every user: the `--username`/`--password` pair first (when both are set), then each
    /// `--auth` value in order, then each entry of the `--auth-file`, then the config file's
    /// `[[user]]` entries. Names are checked, and a name may be defined once, across all of them.
    ///
    /// Errors say where the user came from and never show a password.
    pub fn users(&self) -> Result<Users> {
        // Each user with where it came from, so a duplicate can name both.
        let mut users: Vec<(String, User)> = Vec::new();
        if let (Some(name), Some(password)) = (&self.username, &self.password) {
            let source = self.named("username", "--username (or SERV_USERNAME)");
            let password_source = self.named("password", "--password (or SERV_PASSWORD)");
            let user = User {
                name: name.clone(),
                password: Some(password.clone()),
            };
            check_user(&source, &password_source, &user)?;
            users.push((source, user));
        }
        for (i, spec) in self.auth.iter().enumerate() {
            let (source, setting) = if self.file_keys.contains(&"auth") {
                let file = self.config_file_name();
                (format!("`auth` value {} in {file}", i + 1), "`auth-header`")
            } else {
                (format!("--auth value {}", i + 1), "--auth-header")
            };
            let user = self.parse_user(&source, spec, setting)?;
            check_user(&source, &source, &user)?;
            users.push((source, user));
        }
        if let Some(auth_file) = &self.auth_file {
            if auth_file.entries.is_empty() {
                bail!(
                    "auth file {} defines no users: add a USER:PASS line, or drop {}",
                    auth_file.path.display(),
                    self.named("auth_file", "--auth-file (or SERV_AUTH_FILE)")
                );
            }
            for (line, spec) in &auth_file.entries {
                let source = auth_file.source(*line);
                if spec.contains('\r') {
                    bail!(
                        "{source}: the line holds a carriage return (\\r), which would become \
                         part of the password. Use \\n or \\r\\n line endings"
                    );
                }
                let user = self.parse_user(&source, spec, "--auth-header")?;
                check_user(&source, &source, &user)?;
                users.push((source, user));
            }
        }
        let file = self.config_file_name();
        for (i, user) in self.file_users.iter().enumerate() {
            let source = format!("[[user]] entry {} in {file}", i + 1);
            check_user(&source, &source, user)?;
            if user.password.is_none() && self.auth_header.is_none() {
                bail!(
                    "{source}: `password` is missing; a user without a password needs \
                     `auth-header`"
                );
            }
            users.push((source, user.clone()));
        }
        for (i, (source, user)) in users.iter().enumerate() {
            if let Some((first, _)) = users[..i].iter().find(|(_, u)| u.name == user.name) {
                bail!(
                    "the username {:?} is defined more than once ({first} and {source})",
                    user.name
                );
            }
        }
        Users::new(users.into_iter().map(|(_, u)| u).collect()).map_err(|e| anyhow!("{e}"))
    }

    /// The write operations the flags turn on: all five with `--write`, else the `--allow-*`
    /// flags that are set.
    pub fn write_ops(&self) -> Ops {
        if self.write {
            return Ops::WRITE;
        }
        [
            (self.allow_upload, Op::Upload),
            (self.allow_mkdir, Op::Mkdir),
            (self.allow_rename, Op::Rename),
            (self.allow_delete, Op::Delete),
            (self.allow_edit, Op::Edit),
        ]
        .into_iter()
        .filter(|(on, _)| *on)
        .fold(Ops::NONE, |ops, (_, op)| ops.with(op))
    }

    /// Who may do what, from the flags: a rule for `/` and one for each `=DIR` folder.
    ///
    /// Each folder is read with [`parse_dir`] and checked on disk with [`Roots::rule_folder`],
    /// so a folder that is missing, not a folder, behind a symlink or outside the root is an
    /// error that names the flag (or the config file's key) it came from. With several roots a
    /// folder starts with a root's name, and `/` is every root and the top level.
    pub fn access(&self) -> Result<Access> {
        self.check_boolean_words()?;
        if !self.file_access.is_empty() {
            return self.access_from_rules();
        }
        let group = |ops: Ops| {
            if self.has_auth() {
                Grants::users(ops)
            } else {
                Grants::anyone(ops)
            }
        };
        let mut folders: Vec<(PathBuf, Grants)> = Vec::new();
        if !self.allow_dirs.is_empty() || self.anonymous_dir.is_some() {
            let roots = self.roots()?;
            for (op, dir) in &self.allow_dirs {
                let (id, flag) = match op {
                    Op::Upload => ("allow_upload", "--allow-upload (or SERV_ALLOW_UPLOAD)"),
                    Op::Mkdir => ("allow_mkdir", "--allow-mkdir (or SERV_ALLOW_MKDIR)"),
                    Op::Rename => ("allow_rename", "--allow-rename (or SERV_ALLOW_RENAME)"),
                    Op::Delete => ("allow_delete", "--allow-delete (or SERV_ALLOW_DELETE)"),
                    Op::Edit => ("allow_edit", "--allow-edit (or SERV_ALLOW_EDIT)"),
                    Op::Read => continue,
                };
                let source = self.named(id, flag);
                let rel = parse_dir(dir).map_err(|e| anyhow!("{source}: {e}"))?;
                let folder =
                    folder_for_rule(&roots, dir, &rel).map_err(|e| anyhow!("{source}: {e}"))?;
                folders.push((folder, group(Ops::of(*op))));
            }
            if let Some(dir) = &self.anonymous_dir {
                let source = self.named("anonymous", "--anonymous (or SERV_ANONYMOUS)");
                let rel = parse_dir(dir).map_err(|e| anyhow!("{source}: {e}"))?;
                let folder =
                    folder_for_rule(&roots, dir, &rel).map_err(|e| anyhow!("{source}: {e}"))?;
                folders.push((folder, Grants::anyone(Ops::READ)));
            }
        }
        let mut everywhere = group(Ops::READ.union(self.write_ops()));
        if self.anonymous {
            everywhere.anyone = everywhere.anyone.with(Op::Read);
        }
        Ok(Access::from_flag_grants(everywhere, &folders))
    }

    /// The table for a config file with `[[access]]` rules. Each rule is whole: nothing is copied
    /// from the rule above. The file's rule for `/` is the root rule; without one, the flags
    /// build it. Every error names the entry and the file.
    fn access_from_rules(&self) -> Result<Access> {
        let file = self.config_file_name();
        let roots = self.roots()?;
        let single_file = roots.file().is_some();

        // A flag with a folder starts as a copy of the rule above it, so it could replace a
        // stricter rule from the file.
        let mut flags: Vec<(String, String)> = self
            .allow_dirs
            .iter()
            .map(|(op, dir)| (format!("allow_{op}"), format!("--allow-{op}={dir}")))
            .collect();
        if let Some(dir) = &self.anonymous_dir {
            flags.push(("anonymous".to_string(), format!("--anonymous={dir}")));
        }
        if let Some((id, flag)) = flags.first() {
            bail!(
                "{} can't be used with the [[access]] rules in {file}: a flag with a folder \
                 starts as a copy of the rule above it and could loosen a stricter rule. \
                 Write that rule in {file} instead",
                self.named(id, flag)
            );
        }

        let users = self.users()?;
        let mut rules: Vec<(String, &str, Rule)> = Vec::new();
        for (i, rule) in self.file_access.iter().enumerate() {
            let entry = format!("[[access]] entry {} in {file}", i + 1);
            let rel = parse_dir(&rule.path).map_err(|e| anyhow!("{entry}: path: {e}"))?;
            let folder = if single_file {
                if !rel.as_os_str().is_empty() {
                    bail!(
                        "{entry}: path {:?} names a folder, but PATH is the file {}: only a \
                         rule for / can apply",
                        rule.path,
                        self.root.display()
                    );
                }
                rel
            } else {
                folder_for_rule(&roots, &rule.path, &rel).map_err(|e| anyhow!("{entry}: {e}"))?
            };
            for who in rule.allow.keys() {
                if matches!(who.as_str(), "anyone" | "users") {
                    continue;
                }
                if !users.names().any(|n| n == who) {
                    bail!("{entry}: {who:?} is not a defined user");
                }
            }
            if let Some((first, first_path, _)) = rules.iter().find(|(_, _, r)| r.folder == folder)
            {
                bail!(
                    "{entry}: {:?} is the same folder as {:?} in {first}. Keep one rule per folder",
                    rule.path,
                    first_path
                );
            }
            rules.push((
                entry,
                rule.path.as_str(),
                Rule {
                    folder,
                    grants: rule.grants(),
                },
            ));
        }

        let root_rule = rules
            .iter()
            .find(|(_, _, r)| r.folder.as_os_str().is_empty());
        let root_entry = root_rule.map(|(entry, _, _)| entry.clone());
        let mut rules: Vec<Rule> = rules.into_iter().map(|(_, _, r)| r).collect();
        match root_entry {
            Some(entry) => {
                // Silent precedence either way would hide a grant.
                let on = [
                    ("write", "--write", self.write),
                    ("allow_upload", "--allow-upload", self.allow_upload),
                    ("allow_mkdir", "--allow-mkdir", self.allow_mkdir),
                    ("allow_rename", "--allow-rename", self.allow_rename),
                    ("allow_delete", "--allow-delete", self.allow_delete),
                    ("allow_edit", "--allow-edit", self.allow_edit),
                    ("anonymous", "--anonymous", self.anonymous),
                ];
                if let Some((id, flag, _)) = on.iter().find(|(_, _, on)| *on) {
                    bail!(
                        "{} grants for / and so does the {entry}. Silent precedence would hide \
                         a grant: drop the flag, or move its grants into the rule",
                        self.named(id, flag)
                    );
                }
            }
            None => {
                let group = if self.has_auth() {
                    Grants::users(Ops::READ.union(self.write_ops()))
                } else {
                    Grants::anyone(Ops::READ.union(self.write_ops()))
                };
                let mut grants = group;
                if self.anonymous {
                    grants.anyone = grants.anyone.with(Op::Read);
                }
                rules.push(Rule {
                    folder: PathBuf::new(),
                    grants,
                });
            }
        }
        Ok(Access::from_rules(rules))
    }

    /// Refuses a `--allow-*=WORD` that reads as the bare flag (`true`, `yes`, `1`, ...) while a
    /// folder of that name exists in the root, or with several roots is one of them: it would
    /// silently turn the operation on everywhere. The message points at `./WORD`, which names
    /// the folder.
    fn check_boolean_words(&self) -> Result<()> {
        if self.allow_words.is_empty() && self.anonymous_word.is_none() {
            return Ok(());
        }
        let roots = self.roots()?;
        let top = roots.has_top();
        let taken = |word: &str| {
            if top {
                roots.mount(word).is_some()
            } else {
                self.root.join(word).is_dir()
            }
        };
        let clash = if top {
            "a served folder is named"
        } else {
            "the served folder has a folder named"
        };
        for (op, word) in &self.allow_words {
            if !taken(word) {
                continue;
            }
            let flag = format!("--allow-{op}");
            let source = self.named(
                &format!("allow_{op}"),
                &format!("{flag} (or SERV_ALLOW_{})", op.to_string().to_uppercase()),
            );
            bail!(
                "{source}: {word:?} reads as the bare {flag} (the whole share), but {clash} \
                 {word:?}; write {flag}=./{word} to limit {op} to that folder"
            );
        }
        if let Some(word) = &self.anonymous_word
            && taken(word)
        {
            let source = self.named("anonymous", "--anonymous (or SERV_ANONYMOUS)");
            bail!(
                "{source}: {word:?} reads as the bare --anonymous (read everywhere), but \
                 {clash} {word:?}; write --anonymous=./{word} to limit it to that folder"
            );
        }
        Ok(())
    }

    /// The write flags that were given, for messages: `--write`, or the `--allow-*` flags joined.
    fn write_flags(&self) -> String {
        let mut flags: Vec<String> = Vec::new();
        if self.write {
            flags.push("--write".to_string());
        }
        for (on, name) in [
            (self.allow_upload, "--allow-upload"),
            (self.allow_mkdir, "--allow-mkdir"),
            (self.allow_rename, "--allow-rename"),
            (self.allow_delete, "--allow-delete"),
            (self.allow_edit, "--allow-edit"),
        ] {
            if on {
                flags.push(name.to_string());
            }
        }
        for (op, dir) in &self.allow_dirs {
            flags.push(format!("--allow-{op}={dir}"));
        }
        flags.join(" ")
    }

    /// True when any user is defined. Cheap and infallible: the write guard calls it on every
    /// write, and `validate` has already checked the names.
    pub fn has_auth(&self) -> bool {
        (self.username.is_some() && self.password.is_some())
            || !self.auth.is_empty()
            || self
                .auth_file
                .as_ref()
                .is_some_and(|f| !f.entries.is_empty())
            || !self.file_users.is_empty()
    }

    /// True when some user has a password, so that somebody can sign in with one. As cheap and
    /// infallible as [`Config::has_auth`]: an entry with no `:` is a user without a password.
    pub fn has_passwords(&self) -> bool {
        (self.username.is_some() && self.password.is_some())
            || self.auth.iter().any(|spec| spec.contains(':'))
            || self
                .auth_file
                .as_ref()
                .is_some_and(|f| f.entries.iter().any(|(_, spec)| spec.contains(':')))
            || self.file_users.iter().any(|u| u.password.is_some())
    }

    /// `--max-upload` in bytes; `None` when unlimited (or invalid, which `validate` rejects).
    pub fn max_upload_bytes(&self) -> Option<u64> {
        self.max_upload.as_deref().and_then(parse_size)
    }

    /// `--upload-expiry`: how long an unfinished upload is kept. Default 24 hours. An invalid
    /// value, which `validate` rejects, also reads as the default.
    pub fn upload_expiry(&self) -> Duration {
        self.upload_expiry
            .as_deref()
            .and_then(parse_duration)
            .filter(|d| !d.is_zero())
            .unwrap_or(DEFAULT_UPLOAD_EXPIRY)
    }

    /// `--trash-expiry`: how long the trash keeps a deleted item. Default 30 days. An invalid
    /// value, which `validate` rejects, also reads as the default.
    pub fn trash_expiry(&self) -> Duration {
        self.trash_expiry
            .as_deref()
            .and_then(parse_duration)
            .filter(|d| !d.is_zero())
            .unwrap_or(DEFAULT_TRASH_EXPIRY)
    }

    /// The trash's retention with `--trash`; `None` when deletes are permanent.
    pub fn trash(&self) -> Option<Duration> {
        self.trash.then(|| self.trash_expiry())
    }

    /// The names serv never lists or serves: dotfiles with `--no-dotfiles`, and `--hide` matches.
    pub fn names(&self) -> Result<NameFilter> {
        NameFilter::new(self.dotfiles, &self.hide)
            .map_err(|e| anyhow!("{}: {e}", self.named("hide", "--hide")))
    }

    /// The `--header` values, checked. Errors say which value is wrong and where it came from.
    pub fn headers(&self) -> Result<ResponseHeaders> {
        let mut pairs = Vec::with_capacity(self.header.len());
        for (i, spec) in self.header.iter().enumerate() {
            let source = if self.file_keys.contains(&"header") {
                format!("`header` value {} in {}", i + 1, self.config_file_name())
            } else {
                format!("--header value {}", i + 1)
            };
            pairs.push(headers::parse(spec).map_err(|e| anyhow!("{source}: {e}"))?);
        }
        Ok(ResponseHeaders::new(pairs))
    }

    /// The `--log-format` value, parsed. Unset is the default format. Errors name where the value
    /// came from.
    pub fn log_format(&self) -> Result<LogFormat> {
        let Some(raw) = &self.log_format else {
            return Ok(LogFormat::Default);
        };
        let source = self.named("log_format", "--log-format (or SERV_LOG_FORMAT)");
        LogFormat::parse(raw).map_err(|e| anyhow!("{source}: {e}"))
    }

    /// Refuses a log file inside the served folder: any visitor could download it and read every
    /// client's address and username, and with `--live-reload` each line would trigger a reload
    /// that writes another line. See `served_path` for how the path is compared. Nothing is
    /// created, so this is safe to run twice. A log format of `off` never opens the file, so it
    /// is not checked.
    fn check_log_file(&self, roots: &Roots) -> Result<()> {
        let Some(file) = self.log_file.as_deref() else {
            return Ok(());
        };
        if matches!(self.log_format()?, LogFormat::Off) {
            return Ok(());
        }
        let Some((root_abs, real)) = self.served_path(roots, file) else {
            return Ok(());
        };
        // The single served file holds nothing but itself.
        if roots.file().is_none() || real == root_abs {
            let flag = self.named("log_file", "--log-file (or SERV_LOG_FILE)");
            bail!(
                "{flag} is {}, inside the served folder {}, so anyone who can read the folder \
                 could download the log. Put the log file outside the folder",
                real.display(),
                root_abs.display()
            );
        }
        Ok(())
    }

    pub fn scheme(&self) -> &'static str {
        if self.tls { "https" } else { "http" }
    }
}

/// [`Roots::rule_folder`] for the folder a flag or rule names, written as `written`. A name that
/// is no root's is refused with the names that are.
fn folder_for_rule(roots: &Roots, written: &str, rel: &Path) -> Result<PathBuf> {
    roots.rule_folder(rel).map_err(|e| match e {
        RuleFolderError::UnknownRoot(_) => {
            let names = roots.mounts().iter().map(|m| format!("{:?}", m.name));
            anyhow!(
                "the folder {written:?} is in no served folder: with several or named PATHs, a \
                 folder starts with the exact name of one of them ({})",
                names.collect::<Vec<_>>().join(", ")
            )
        }
        e => e.into(),
    })
}

/// Compares filesystem identities so distinct hard links still count as the same file.
#[cfg(unix)]
fn same_file_identity(a: &Path, b: &Path) -> std::io::Result<bool> {
    use std::os::unix::fs::MetadataExt;

    let a = a.metadata()?;
    let b = b.metadata()?;
    Ok(a.dev() == b.dev() && a.ino() == b.ino())
}

#[cfg(windows)]
fn same_file_identity(a: &Path, b: &Path) -> std::io::Result<bool> {
    use std::fs::File;
    use std::io;
    use std::os::windows::io::{AsRawHandle, RawHandle};

    const FILE_ID_INFO_CLASS: i32 = 18;

    #[repr(C)]
    #[derive(Default, PartialEq)]
    struct FileIdInfo {
        volume: u64,
        id: [u8; 16],
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandleEx(
            file: RawHandle,
            class: i32,
            info: *mut FileIdInfo,
            size: u32,
        ) -> i32;
    }

    fn file_id(file: &File) -> io::Result<FileIdInfo> {
        let mut info = FileIdInfo::default();
        // SAFETY: the file owns the live handle, and info is a writable FILE_ID_INFO buffer.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FILE_ID_INFO_CLASS,
                &mut info,
                std::mem::size_of::<FileIdInfo>() as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(info)
    }

    let a = File::open(a)?;
    let b = File::open(b)?;
    Ok(file_id(&a)? == file_id(&b)?)
}

/// Where a path leads, and the symlinks it goes through on the way.
struct FollowedPath {
    /// The canonical location of the file: the file itself when it exists, else its canonical
    /// parent plus the file name. `None` for a file that is there but that no path names, such as
    /// the pipe behind `<(...)`.
    real: Option<PathBuf>,
    /// One per symlink met, in order: where the link itself is (its canonical folder plus its
    /// name), then the names of the path still to come. Those may hold a `..` that leaves the
    /// link again.
    links: Vec<PathBuf>,
}

/// Follows `file`, which need not exist yet. A symlink that dangles is followed to where opening
/// it would create the file, so a link outside a served folder can't hide a target inside it.
/// `None` when that can't be resolved (a later open reports it). Nothing is created.
fn follow_path(file: &Path) -> Option<FollowedPath> {
    let mut links = Vec::new();
    let end = walk_links(file, &mut links);
    let real = match file.canonicalize() {
        Ok(real) => Some(real),
        Err(_) => {
            let end = end?;
            let built = end.parent()?.canonicalize().ok()?.join(end.file_name()?);
            // A file that is there while the built path isn't has no path to compare. Linux
            // links `/dev/fd/N` to names like `pipe:[1234]` that don't exist.
            (file.metadata().is_err() || built.symlink_metadata().is_ok()).then_some(built)
        }
    };
    Some(FollowedPath { real, links })
}

/// Walks `file` one name at a time, as opening it would, and adds every symlink met to `links`
/// (see [`FollowedPath::links`]). Returns the path with those links replaced by their targets,
/// or `None` when the walk can't finish, as in a loop.
fn walk_links(file: &Path, links: &mut Vec<PathBuf>) -> Option<PathBuf> {
    const MAX_LINKS: usize = 40;
    /// Puts the names of `path` on `todo`, a stack with the next name last. The flag marks a
    /// root or a Windows prefix.
    fn push_names(todo: &mut Vec<(OsString, bool)>, path: &Path) {
        todo.extend(path.components().rev().map(|c| {
            let anchor = matches!(c, Component::Prefix(_) | Component::RootDir);
            (c.as_os_str().to_owned(), anchor)
        }));
    }

    let mut todo = Vec::new();
    push_names(&mut todo, &std::path::absolute(file).ok()?);
    let mut at = PathBuf::new();
    while let Some((name, anchor)) = todo.pop() {
        // A root or a Windows prefix replaces `at`, so absolute targets need no special case.
        let next = at.join(&name);
        // Neither is tested for a link: Windows reads a bare `C:` as the current folder on that
        // drive, which may be a junction or a symlink.
        if anchor || !std::fs::symlink_metadata(&next).is_ok_and(|m| m.file_type().is_symlink()) {
            at = next;
            continue;
        }
        if links.len() == MAX_LINKS {
            return None;
        }
        let mut link = at.canonicalize().ok()?.join(&name);
        link.extend(todo.iter().rev().map(|(name, _)| name));
        links.push(link);
        // A relative target starts from `at`, the link's own folder.
        push_names(&mut todo, &std::fs::read_link(&next).ok()?);
    }
    Some(at)
}

/// Parses sizes like `500`, `500K`, `500M`, `2G`, `1T`, `1.5G`, `10MB`, `10MiB`.
/// Suffixes are binary (1K = 1024) and case-insensitive.
pub fn parse_size(s: &str) -> Option<u64> {
    let s = s.trim();
    let split = s
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(s.len());
    let (num, unit) = s.split_at(split);
    if num.is_empty() {
        return None;
    }
    let mult: u64 = match unit.trim().to_ascii_lowercase().as_str() {
        "" | "b" => 1,
        "k" | "kb" | "kib" => 1 << 10,
        "m" | "mb" | "mib" => 1 << 20,
        "g" | "gb" | "gib" => 1 << 30,
        "t" | "tb" | "tib" => 1 << 40,
        _ => return None,
    };
    if let Ok(n) = num.parse::<u64>() {
        return n.checked_mul(mult);
    }
    let f: f64 = num.parse().ok()?;
    let bytes = f * mult as f64;
    (bytes.is_finite() && bytes >= 0.0 && bytes < u64::MAX as f64).then_some(bytes as u64)
}

/// How long an unfinished upload is kept when `--upload-expiry` is not given.
pub const DEFAULT_UPLOAD_EXPIRY: Duration = Duration::from_secs(24 * 60 * 60);

/// How long the trash keeps a deleted item when `--trash-expiry` is not given.
pub const DEFAULT_TRASH_EXPIRY: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// Parses durations like `90` (seconds), `30s`, `15m`, `24h`, `7d`. Units are case-insensitive
/// and the number is a whole number, so `1.5h` is refused.
pub fn parse_duration(s: &str) -> Option<Duration> {
    let s = s.trim();
    let split = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let (num, unit) = s.split_at(split);
    let n: u64 = num.parse().ok()?;
    let mult: u64 = match unit.to_ascii_lowercase().as_str() {
        "" | "s" => 1,
        "m" => 60,
        "h" => 60 * 60,
        "d" => 24 * 60 * 60,
        _ => return None,
    };
    n.checked_mul(mult).map(Duration::from_secs)
}

/// The root used when no PATH is given: `<base>/public` if it is a folder, else `base`.
pub fn default_root_in(base: &Path) -> PathBuf {
    let public = base.join("public");
    if public.is_dir() {
        public
    } else {
        base.to_path_buf()
    }
}

fn default_cache_dir() -> PathBuf {
    directories::BaseDirs::new()
        .map(|d| d.cache_dir().join("serv"))
        .unwrap_or_else(|| std::env::temp_dir().join("serv-cache"))
}

/// Quotes `s` for a POSIX shell, unless it holds only characters that are safe bare.
fn shell_quote(s: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "/._-+=:,@%".contains(c);
    if !s.is_empty() && s.chars().all(safe) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

#[cfg(test)]
mod shell_quote_tests {
    use super::shell_quote;

    #[test]
    fn safe_paths_stay_bare() {
        assert_eq!(shell_quote("/etc/serv/users.txt"), "/etc/serv/users.txt");
    }

    #[test]
    fn other_paths_are_single_quoted() {
        assert_eq!(shell_quote("/my dir/users"), "'/my dir/users'");
        assert_eq!(shell_quote("a;rm -rf x"), "'a;rm -rf x'");
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
        assert_eq!(shell_quote(""), "''");
    }
}
