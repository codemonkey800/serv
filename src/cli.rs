//! Command-line flags. Names follow NPM's `http-server`; serv's own features get new long flags.
//!
//! Every flag also reads a `SERV_*` environment variable: `SERV_` plus the arg id upper-cased
//! (`--follow-external-symlinks` is `SERV_FOLLOW_EXTERNAL_SYMLINKS`). Give each new flag an
//! explicit `env = "SERV_…"`; a test fails when one is missing or misnamed.
//!
//! Every flag also has a key in the config file (`--config FILE`). Give each new flag one line in
//! the `keys!` list in `src/config_file.rs`, named after its field; a test fails when it is
//! missing. Precedence is flags, then env vars, then the file, then the defaults.
//!
//! `-v`, `-h`, `--hash-password`, `--completions` and `--manpage` are actions, not settings: they
//! have no variable and no config key. The last three return before the config file is loaded.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use clap::builder::{BoolishValueParser, Resettable};
use clap::error::ErrorKind;
use clap::parser::ValueSource;
use clap::{Arg, ArgAction, ArgMatches, Command, CommandFactory, FromArgMatches, Parser};

use crate::access::{AuthFile, FileRule, Scheme, User};
use crate::bind::BindAddr;
use crate::config_file::{self, LoadError};
use crate::names::Pattern;
use crate::prefix::PathPrefix;
use crate::sort::{SortKey, SortOrder};
use crate::trusted_proxy::TrustedProxy;
use crate::write::UploadMode;

#[derive(Debug, Clone, Parser)]
#[command(
    name = "serv",
    version,
    about = "A fast static file server with a built-in file browser",
    disable_version_flag = true
)]
pub struct Cli {
    /// Folders to serve, or one file. Defaults to ./public if it exists, else the current folder.
    ///
    /// Several folders are served under one read-only top level, each at /NAME/, where NAME is
    /// the folder's own name. Write NAME=PATH to give it another one. A single PATH without a
    /// name is served at /. `SERV_PATH` takes one PATH per line.
    #[arg(env = "SERV_PATH")]
    pub path: Vec<PathBuf>,

    /// Port. An explicit port fails if busy. Omitted: 8080, then the next free port up to 8100.
    /// 0 picks an ephemeral port.
    #[arg(short = 'p', long, env = "SERV_PORT")]
    pub port: Option<u16>,

    /// Address to bind. Repeat it, or separate addresses with commas, to listen on several.
    /// `unix:PATH` listens on a Unix socket (not on Windows).
    /// Default: 0.0.0.0 and ::, every interface over IPv4 and IPv6.
    #[arg(
        short = 'a',
        long,
        value_name = "ADDR",
        value_delimiter = ',',
        env = "SERV_ADDRESS"
    )]
    pub address: Vec<BindAddr>,

    /// Show directory listings.
    #[arg(short = 'd', value_name = "BOOL", env = "SERV_SHOW_DIR", default_value_t = true, action = ArgAction::Set, value_parser = BoolishValueParser::new())]
    pub show_dir: bool,

    /// Serve index.html for folders.
    #[arg(short = 'i', value_name = "BOOL", env = "SERV_INDEX", default_value_t = true, action = ArgAction::Set, value_parser = BoolishValueParser::new())]
    pub index: bool,

    /// Allow scripts in raw pages on a writable share with trusted publishers.
    #[arg(long, env = "SERV_TRUSTED_STATIC_SITE")]
    pub trusted_static_site: bool,

    /// Serve a precompressed .gz sibling when the client accepts gzip.
    #[arg(short = 'g', long, env = "SERV_GZIP")]
    pub gzip: bool,

    /// Serve a precompressed .br sibling when the client accepts brotli.
    #[arg(short = 'b', long, env = "SERV_BROTLI")]
    pub brotli: bool,

    /// Disable on-the-fly response compression.
    #[arg(long, env = "SERV_NO_COMPRESS")]
    pub no_compress: bool,

    /// Default extension tried for extension-less paths.
    #[arg(short = 'e', long, env = "SERV_EXT", default_value = "html")]
    pub ext: String,

    /// No request log and no banner.
    #[arg(short = 's', long, env = "SERV_SILENT")]
    pub silent: bool,

    /// Enable CORS. Optionally `=` and a comma-separated list of extra allowed headers.
    ///
    /// Optional values need `=` so `serv --cors dist` serves `dist` instead of reading it as a value.
    #[arg(long, value_name = "HEADERS", env = "SERV_CORS", num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    pub cors: Option<String>,

    /// Restrict request hosts to IPs, localhost names and these comma-separated hostnames.
    /// A leading "*." allows subdomains of a name. Writes that aren't signed in, and names from
    /// --auth-header, also work on the listed names.
    #[arg(
        long,
        value_name = "HOST",
        env = "SERV_ALLOWED_HOSTS",
        value_delimiter = ','
    )]
    pub allowed_hosts: Option<Vec<String>>,

    /// Add a header to every response, like `--header 'X-Frame-Options: DENY'`. Repeat it for more.
    ///
    /// A header serv or a `-P` upstream already set on a response is never replaced. The same name
    /// given twice sends both values. `SERV_HEADER` takes one `Name: value` per line.
    #[arg(long, value_name = "NAME: VALUE", env = "SERV_HEADER")]
    pub header: Vec<String>,

    /// Open the browser after starting, optionally at a path given as `-o=/path` or `-o /path`.
    ///
    /// A space-separated value counts only when it starts with `/`, so `serv -o dist` serves `dist`.
    #[arg(short = 'o', value_name = "PATH", env = "SERV_OPEN", num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    pub open: Option<String>,

    /// Cache-Control max-age in seconds. -1 sends no-store. Unset sends no-cache with an ETag.
    #[arg(
        short = 'c',
        value_name = "SECS",
        env = "SERV_CACHE",
        allow_negative_numbers = true
    )]
    pub cache: Option<i64>,

    /// Log dates in UTC.
    #[arg(short = 'U', long, env = "SERV_UTC")]
    pub utc: bool,

    /// Log the client IP address.
    #[arg(long, env = "SERV_LOG_IP")]
    pub log_ip: bool,

    /// Request log format: default, common, combined, json, off, or a template with $variables
    /// such as `$remote_addr $request_method $uri $status`. Empty or off turns the log off.
    #[arg(long, value_name = "FORMAT", env = "SERV_LOG_FORMAT")]
    pub log_format: Option<String>,

    /// Write the request log to this file instead of stdout. Lines are appended.
    #[arg(long, value_name = "FILE", env = "SERV_LOG_FILE")]
    pub log_file: Option<PathBuf>,

    /// Proxy requests that resolve to nothing to this URL.
    #[arg(short = 'P', long, value_name = "URL", env = "SERV_PROXY")]
    pub proxy: Option<String>,

    /// SPA fallback: serve this root file, given as `--spa=FILE`, for unknown extension-less HTML
    /// requests.
    #[arg(long, value_name = "FILE", env = "SERV_SPA", num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    pub spa: Option<String>,

    /// Serve everything under this URL path prefix, like `/files`, for use behind a reverse proxy
    /// that does not strip it. Requests outside the prefix get 404.
    #[arg(long, env = "SERV_PATH_PREFIX", value_name = "PREFIX", value_parser = PathPrefix::parse)]
    pub path_prefix: Option<PathPrefix>,

    /// Serve everything under a random URL path that is new on every start, to share a link
    /// that can't be guessed. The banner and QR code show it. It goes under --path-prefix.
    /// It is not a login: use --auth for that.
    #[arg(long, env = "SERV_RANDOM_ROUTE")]
    pub random_route: bool,

    /// Basic auth username.
    #[arg(long, env = "SERV_USERNAME")]
    pub username: Option<String>,

    /// Basic auth password, or its Argon2id, SHA-256 or SHA-512 hash.
    #[arg(long, env = "SERV_PASSWORD", hide_env_values = true)]
    pub password: Option<String>,

    /// Add a basic auth user as `USER:PASS`. Repeat it for more users.
    ///
    /// `USER` alone, with no `:`, declares a user with no password for --auth-header.
    ///
    /// `PASS` may be an Argon2id PHC string, `sha256:<hex>` or `sha512:<hex>`. `--username` and `--password` are
    /// shorthand for one more. `SERV_AUTH` takes one `USER:PASS` per line. `--auth-file` reads
    /// them from a file.
    #[arg(long, value_name = "USER[:PASS]", env = "SERV_AUTH")]
    pub auth: Vec<String>,

    /// Read basic auth users from a file, one `USER:PASS` per line as `--auth` takes them.
    ///
    /// A line with `USER` alone, with no `:`, declares a user with no password for
    /// --auth-header. Blank lines and lines starting with `#` are skipped. The users are added to
    /// the other sources, and the file is read once at startup.
    #[arg(long, value_name = "FILE", env = "SERV_AUTH_FILE")]
    pub auth_file: Option<PathBuf>,

    /// The users read from `--auth-file`. Not a flag: `try_parse_from` fills it.
    #[arg(skip)]
    pub auth_file_loaded: Option<AuthFile>,

    /// Take the signed-in user's name from this request header, set by a reverse proxy that
    /// signs people in, like `X-Forwarded-User`. Needs --trusted-proxy.
    ///
    /// Only a declared user can be named: add one without a password as `--auth NAME` or a
    /// `[[user]]` entry with no password. The name works in the browser and the API, not for
    /// `curl -T` or WebDAV writes, which need a password.
    ///
    /// The header is taken only under an IP address, localhost or a name in --allowed-hosts, so
    /// list your public hostname there. A response to a name from it carries no CORS headers.
    #[arg(long, value_name = "NAME", env = "SERV_AUTH_HEADER")]
    pub auth_header: Option<String>,

    /// Address of the reverse proxy --auth-header is trusted from: an IP address, a range like
    /// 10.0.0.0/8, or `unix` for serv's own Unix socket. Repeat it, or separate entries with commas.
    #[arg(
        long,
        value_name = "ADDR",
        value_delimiter = ',',
        env = "SERV_TRUSTED_PROXY"
    )]
    pub trusted_proxy: Vec<TrustedProxy>,

    /// Print the hash of a password and exit, for use as `PASS` in `--auth` or as `--password`.
    ///
    /// Asks for the password twice without showing it. When stdin is not a terminal it reads
    /// stdin to its end instead (not hidden): one line, with one trailing newline allowed.
    /// Control characters are refused. The default scheme is Argon2id. Select `sha256` or
    /// `sha512` for a legacy hash. The `SERV_*` variables are ignored.
    #[arg(long, value_name = "SCHEME", num_args = 0..=1, require_equals = true, default_missing_value = "argon2id")]
    pub hash_password: Option<Scheme>,

    /// Serve HTTPS.
    #[arg(short = 'S', long = "tls", visible_alias = "ssl", env = "SERV_TLS")]
    pub tls: bool,

    /// TLS certificate file (PEM).
    #[arg(short = 'C', long, env = "SERV_CERT", default_value = "cert.pem")]
    pub cert: PathBuf,

    /// TLS private key file (PEM).
    #[arg(short = 'K', long, env = "SERV_KEY", default_value = "key.pem")]
    pub key: PathBuf,

    /// Serve /robots.txt, optionally with custom content given as `--robots=TXT`.
    #[arg(
        short = 'r',
        long,
        value_name = "TXT",
        env = "SERV_ROBOTS",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true"
    )]
    pub robots: Option<String>,

    /// Hide and refuse dotfiles.
    #[arg(long, env = "SERV_NO_DOTFILES")]
    pub no_dotfiles: bool,

    /// Hide and refuse names matching these glob patterns, like `*.log,node_modules`. Repeat it,
    /// or separate patterns with commas. Patterns match a file or folder name, not a path.
    #[arg(long, value_name = "GLOBS", value_delimiter = ',', env = "SERV_HIDE")]
    pub hide: Vec<Pattern>,

    /// Extra MIME mappings in Apache .types format.
    #[arg(long, value_name = "FILE", env = "SERV_MIMETYPES")]
    pub mimetypes: Option<PathBuf>,

    /// Inject live reload into served HTML.
    #[arg(long, env = "SERV_LIVE_RELOAD")]
    pub live_reload: bool,

    /// Enable write mode: all of upload, mkdir, rename, move, delete and edit.
    #[arg(long, env = "SERV_WRITE")]
    pub write: bool,

    /// Allow uploading new files, everywhere or only under `=DIR`. Replacing one also needs --allow-delete.
    ///
    /// `DIR` is relative to the served folder, as in `--allow-upload=inbox`. With several or
    /// named folders it starts with one's name, as in `--allow-upload=photos/inbox`. Like
    /// --cors, the value needs `=`, so `serv --allow-upload inbox` serves `inbox` with uploads
    /// everywhere. With two or more PATHs, this and the other --allow-* flags can't stand bare
    /// right before a PATH.
    #[arg(long, value_name = "DIR", env = "SERV_ALLOW_UPLOAD", num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    pub allow_upload: Option<String>,

    /// Allow creating folders, including the ones an upload creates, everywhere or only under `=DIR`.
    #[arg(long, value_name = "DIR", env = "SERV_ALLOW_MKDIR", num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    pub allow_mkdir: Option<String>,

    /// Allow renaming and moving files and folders, everywhere or only under `=DIR`.
    #[arg(long, value_name = "DIR", env = "SERV_ALLOW_RENAME", num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    pub allow_rename: Option<String>,

    /// Allow deleting files and folders, everywhere or only under `=DIR`.
    #[arg(long, value_name = "DIR", env = "SERV_ALLOW_DELETE", num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    pub allow_delete: Option<String>,

    /// Allow editing text files and creating new ones in the browser, everywhere or only under `=DIR`.
    #[arg(long, value_name = "DIR", env = "SERV_ALLOW_EDIT", num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    pub allow_edit: Option<String>,

    /// Let visitors who aren't signed in read, everywhere or only under `=DIR`. Needs at least one user.
    ///
    /// `DIR` is relative to the served folder, as in `--anonymous=pub`. With several or named
    /// folders it starts with one's name, as in `--anonymous=photos/pub`. Like --cors, the value
    /// needs `=`, so `serv --anonymous pub` serves `pub` with anonymous reads everywhere. With
    /// two or more PATHs, a bare --anonymous right before a PATH is refused.
    #[arg(long, value_name = "DIR", env = "SERV_ANONYMOUS", num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    pub anonymous: Option<String>,

    /// Serve over WebDAV at /dav/ too, read-write for signed-in users who may write.
    #[arg(long, env = "SERV_WEBDAV")]
    pub webdav: bool,

    /// Allow --write or any --allow-* flag on a non-loopback address without auth.
    #[arg(long, env = "SERV_UNSAFE_OPEN_WRITE")]
    pub unsafe_open_write: bool,

    /// Maximum upload size, like 500M or 2G. Default unlimited.
    #[arg(long, value_name = "SIZE", env = "SERV_MAX_UPLOAD")]
    pub max_upload: Option<String>,

    /// File mode for uploaded files, as octal digits like 644. Unix only. Default: the umask decides.
    #[arg(long, value_name = "OCTAL", env = "SERV_UPLOAD_MODE", value_parser = UploadMode::parse)]
    pub upload_mode: Option<UploadMode>,

    /// How long an unfinished upload is kept for resuming, like 30m, 24h or 7d. Default 24h.
    #[arg(long, value_name = "DURATION", env = "SERV_UPLOAD_EXPIRY")]
    pub upload_expiry: Option<String>,

    /// Move deleted files and folders to a hidden trash folder, and remove them for good after --trash-expiry.
    #[arg(long, env = "SERV_TRASH")]
    pub trash: bool,

    /// How long the trash keeps a deleted item, like 12h, 7d or 30d. Default 30d.
    #[arg(long, value_name = "DURATION", env = "SERV_TRASH_EXPIRY")]
    pub trash_expiry: Option<String>,

    /// Serve symlinks that point outside the root.
    #[arg(long, env = "SERV_FOLLOW_EXTERNAL_SYMLINKS")]
    pub follow_external_symlinks: bool,

    /// Thumbnail cache folder. Default: the OS cache folder plus /serv.
    #[arg(long, value_name = "DIR", env = "SERV_CACHE_DIR")]
    pub cache_dir: Option<PathBuf>,

    /// Disable thumbnails.
    #[arg(long, env = "SERV_NO_THUMBS")]
    pub no_thumbs: bool,

    /// Don't show a folder's README below its listing.
    #[arg(long, env = "SERV_NO_README")]
    pub no_readme: bool,

    /// Label for the share, shown as the page title, in the browser's header and in the banner.
    #[arg(long, value_name = "TEXT", env = "SERV_TITLE")]
    pub title: Option<String>,

    /// What the file browser sorts by at first: name, size, date or kind. Visitors can still
    /// pick their own.
    #[arg(long, value_name = "KEY", env = "SERV_SORT")]
    pub sort: Option<SortKey>,

    /// Which way the first sort runs: asc or desc. Default: the key's natural way, so name and
    /// kind run asc, size and date run desc (newest first).
    #[arg(long, value_name = "ORDER", env = "SERV_ORDER")]
    pub order: Option<SortOrder>,

    /// Don't print a QR code in the banner.
    #[arg(long, env = "SERV_NO_QR")]
    pub no_qr: bool,

    /// Read settings from a TOML config file. Flags and environment variables override it.
    #[arg(long, value_name = "FILE", env = "SERV_CONFIG")]
    pub config: Option<PathBuf>,

    /// The names the config file gives its `path` entries, in order. Not a flag:
    /// [`config_file::File::apply`] fills it.
    #[arg(skip)]
    pub file_path_names: Vec<Option<String>>,

    /// The config file's `[[user]]` entries. Not a flag: [`config_file::File::apply`] fills it.
    #[arg(skip)]
    pub file_users: Vec<User>,

    /// The config file's `[[access]]` rules. Not a flag: [`config_file::File::apply`] fills it.
    #[arg(skip)]
    pub file_access: Vec<FileRule>,

    /// True when the config file has `[[user]]`, `auth` or `password`, whether or not a flag
    /// overrode them. Not a flag: [`config_file::File::apply`] fills it.
    #[arg(skip)]
    pub file_has_passwords: bool,

    /// The arg ids the config file set, so an error can name the key instead of a flag. Not a
    /// flag: [`config_file::File::apply`] fills it.
    #[arg(skip)]
    pub file_keys: Vec<&'static str>,

    /// Print a shell completion script to stdout and exit. The `SERV_*` variables are ignored.
    ///
    /// SHELL is bash, elvish, fish, powershell or zsh.
    #[arg(long, value_name = "SHELL")]
    pub completions: Option<clap_complete::Shell>,

    /// Print the man page (roff) to stdout and exit. The `SERV_*` variables are ignored.
    #[arg(long)]
    pub manpage: bool,

    /// Print version.
    #[arg(short = 'v', long, action = ArgAction::Version)]
    pub version: Option<bool>,
}

impl Cli {
    /// The clap command with the env var rules applied. Shadows [`CommandFactory::command`].
    /// Every parse entry point ([`Cli::parse`], [`Cli::try_parse`], [`Cli::parse_from`] and
    /// [`Cli::try_parse_from`]) goes through it, so the env var rules always apply.
    pub fn command() -> Command {
        <Cli as CommandFactory>::command().mut_args(env_rules)
    }

    /// Parses `std::env::args_os()`, exiting on error. Shadows [`Parser::parse`].
    pub fn parse() -> Cli {
        Cli::try_parse().unwrap_or_else(|e| e.exit())
    }

    /// Parses `std::env::args_os()`. Shadows [`Parser::try_parse`].
    pub fn try_parse() -> Result<Cli, clap::Error> {
        Cli::try_parse_from(std::env::args_os())
    }

    /// Parses `args`, exiting on error. Shadows [`Parser::parse_from`].
    pub fn parse_from<I, T>(args: I) -> Cli
    where
        I: IntoIterator<Item = T>,
        T: Into<OsString> + Clone,
    {
        Cli::try_parse_from(args).unwrap_or_else(|e| e.exit())
    }

    /// [`Parser::try_parse_from`] plus http-server's `-o [path]` form: a bare `-o` followed by a
    /// word starting with `/` takes it as the open path. `-o` needs `=` in clap so any other
    /// following word stays the root folder.
    pub fn try_parse_from<I, T>(args: I) -> Result<Cli, clap::Error>
    where
        I: IntoIterator<Item = T>,
        T: Into<OsString> + Clone,
    {
        let args = join_open_path(args.into_iter().map(Into::into).collect());
        // An action (`--hash-password`, `--completions`, `--manpage`) never reads the
        // environment, so a bad or empty `SERV_*` variable can't get in its way.
        let action_mode = asks_for_action(&args);
        let mut command = Cli::command();
        if action_mode {
            command = command.mut_args(|arg| arg.env(Resettable::Reset));
        }
        let mut matches = command.try_get_matches_from(args.clone())?;
        if !action_mode {
            reject_empty_credentials(&matches)?;
            reject_bare_folder_flag(&args, &matches)?;
        }
        let explicit = explicit_ids(&matches);
        let auth_from_env = matches.value_source("auth") == Some(ValueSource::EnvVariable);
        let header_from_env = matches.value_source("header") == Some(ValueSource::EnvVariable);
        let path_from_env = matches.value_source("path") == Some(ValueSource::EnvVariable);
        let mut cli = <Cli as FromArgMatches>::from_arg_matches_mut(&mut matches)
            .map_err(|e| e.format(&mut Cli::command()))?;
        if auth_from_env {
            cli.auth = split_env_lines(&cli.auth);
        }
        if header_from_env {
            cli.header = split_env_lines(&cli.header);
        }
        if path_from_env {
            cli.path = split_env_paths(cli.path);
        }
        if cli.hash_password.is_some() || cli.completions.is_some() || cli.manpage {
            return Ok(cli);
        }
        if let Some(path) = cli.config.clone() {
            let file = config_file::load(&path).map_err(|e| {
                let kind = match e {
                    LoadError::Read { .. } => ErrorKind::Io,
                    LoadError::Parse { .. } => ErrorKind::InvalidValue,
                };
                Cli::command().error(kind, e)
            })?;
            file.apply(&mut cli, |id| explicit.contains(id));
        }
        if let Some(path) = &cli.auth_file {
            let loaded =
                AuthFile::load(path).map_err(|e| Cli::command().error(ErrorKind::Io, e))?;
            cli.auth_file_loaded = Some(loaded);
        }
        Ok(cli)
    }
}

/// Whether `args` (program name first) hold `--hash-password`, `--completions`, `--manpage` or
/// the `=VALUE` form of the first two before any `--`.
fn asks_for_action(args: &[OsString]) -> bool {
    args.iter()
        .skip(1)
        .take_while(|a| *a != "--")
        .filter_map(|a| a.to_str())
        .any(|a| {
            a == "--manpage"
                || ["--hash-password", "--completions"]
                    .iter()
                    .any(|f| a == *f || a.strip_prefix(f).is_some_and(|r| r.starts_with('=')))
        })
}

/// The ids of the args given as a flag or through their env var. The config file only fills in
/// the rest, so flags beat env vars and env vars beat the file.
fn explicit_ids(matches: &ArgMatches) -> HashSet<String> {
    matches
        .ids()
        .filter(|id| {
            matches!(
                matches.value_source(id.as_str()),
                Some(ValueSource::CommandLine | ValueSource::EnvVariable)
            )
        })
        .map(|id| id.as_str().to_owned())
        .collect()
}

/// `SERV_AUTH` holds one `USER:PASS` or bare `USER` per line (`\n` or `\r\n`), so several users fit in one
/// variable, and `SERV_HEADER` holds one `Name: value` per line. Blank lines are
/// dropped. A password can't hold a line break this way; use `--auth`.
fn split_env_lines(values: &[String]) -> Vec<String> {
    values
        .iter()
        .flat_map(|v| v.lines())
        .filter(|l| !l.trim().is_empty())
        .map(str::to_owned)
        .collect()
}

/// `SERV_PATH` holds one PATH per line, so several fit in one variable; blank lines are dropped.
/// A value with no line break is the one PATH exactly as it is. So is one with only blank lines,
/// which then fails as a missing path instead of serving the default folder.
fn split_env_paths(values: Vec<PathBuf>) -> Vec<PathBuf> {
    let has_break = |v: &PathBuf| v.as_os_str().as_encoded_bytes().contains(&b'\n');
    if !values.iter().any(has_break) {
        return values;
    }
    let mut paths = Vec::new();
    for value in &values {
        for line in value.as_os_str().as_encoded_bytes().split(|&b| b == b'\n') {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if !line.trim_ascii().is_empty() {
                // SAFETY: the bytes come from an `OsStr` and are split next to ASCII `\r` and
                // `\n`, which `from_encoded_bytes_unchecked` allows.
                let line = unsafe { OsStr::from_encoded_bytes_unchecked(line) };
                paths.push(PathBuf::from(line));
            }
        }
    }
    if paths.is_empty() { values } else { paths }
}

/// An empty `SERV_USERNAME`, `SERV_PASSWORD`, `SERV_AUTH` or `SERV_AUTH_FILE` counts as unset
/// like every other variable, which would silently start the server without auth. Fail instead,
/// unless the flag was given.
fn reject_empty_credentials(matches: &ArgMatches) -> Result<(), clap::Error> {
    for (id, var) in [
        ("username", "SERV_USERNAME"),
        ("password", "SERV_PASSWORD"),
        ("auth", "SERV_AUTH"),
        ("auth_file", "SERV_AUTH_FILE"),
    ] {
        let given = matches.value_source(id) == Some(ValueSource::CommandLine);
        if !given && std::env::var_os(var).is_some_and(|v| v.is_empty()) {
            return Err(Cli::command().error(
                ErrorKind::InvalidValue,
                format!("{var} is set but empty; unset it or give it a value"),
            ));
        }
    }
    Ok(())
}

/// The flags that take an optional `=DIR` and, bare, apply to every folder.
const FOLDER_FLAGS: [&str; 6] = [
    "--allow-upload",
    "--allow-mkdir",
    "--allow-rename",
    "--allow-delete",
    "--allow-edit",
    "--anonymous",
];

/// Refuses a bare folder flag right before a PATH when there are several PATHs on the command
/// line. `serv site --anonymous pub` reads as "anonymous in `pub`", a mistake without the `=`
/// that would serve `pub` too and open every folder to anyone. With one PATH there is nothing
/// else to open, so `serv --allow-upload inbox` stays as it is.
fn reject_bare_folder_flag(args: &[OsString], matches: &ArgMatches) -> Result<(), clap::Error> {
    let several = matches.value_source("path") == Some(ValueSource::CommandLine)
        && matches.get_raw("path").is_some_and(|p| p.count() > 1);
    if !several {
        return Ok(());
    }
    // After `--` every word is a PATH.
    let words: Vec<&OsString> = args.iter().skip(1).take_while(|a| *a != "--").collect();
    for pair in words.windows(2) {
        let (flag, next) = (pair[0], pair[1]);
        let Some(flag) = FOLDER_FLAGS.iter().find(|f| flag == **f) else {
            continue;
        };
        // A bare flag takes no following word, so one that isn't an option is a PATH.
        if next != "-" && next.as_encoded_bytes().starts_with(b"-") {
            continue;
        }
        let path = next.to_string_lossy();
        return Err(Cli::command().error(
            ErrorKind::ArgumentConflict,
            format!(
                "{flag} takes a folder only as {flag}=DIR, so `{flag} {path}` would apply it to \
                 every PATH and serve {path} as one of them. For one folder, write {flag}=DIR. \
                 For all of them, put {flag} after the last PATH."
            ),
        ));
    }
    Ok(())
}

/// Rules for every arg's env var: an empty variable counts as unset, switches read booleans like
/// `1` and `yes`, and `--help` shows the variable names without their current values.
fn env_rules(arg: Arg) -> Arg {
    let empty = arg
        .get_env()
        .and_then(std::env::var_os)
        .is_some_and(|v| v.is_empty());
    let arg = arg.hide_env_values(true);
    let arg = if matches!(arg.get_action(), ArgAction::SetTrue) {
        arg.value_parser(BoolishValueParser::new())
    } else {
        arg
    };
    if empty {
        arg.env(Resettable::Reset)
    } else {
        arg
    }
}

/// Rewrites `-o /path` (also at the end of a short cluster, like `-so /path`) into `-o=/path`.
/// Walks argv the way clap will, skipping other options' values and stopping at `--`.
fn join_open_path(mut args: Vec<OsString>) -> Vec<OsString> {
    let mut cmd = Cli::command();
    cmd.build();
    let mut i = 1;
    while i < args.len() {
        let Some(tok) = args[i].to_str() else {
            i += 1;
            continue;
        };
        if tok == "--" {
            break;
        }
        let next_is_value = if let Some(long) = tok.strip_prefix("--") {
            !long.contains('=')
                && cmd
                    .get_arguments()
                    .find(|a| {
                        a.get_long_and_visible_aliases()
                            .is_some_and(|l| l.contains(&long))
                    })
                    .is_some_and(takes_next)
        } else if let Some(shorts) = tok.strip_prefix('-').filter(|s| !s.is_empty()) {
            match short_cluster_next(&cmd, shorts) {
                Next::Value => true,
                Next::OpenPath
                    if args
                        .get(i + 1)
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with('/')) =>
                {
                    let mut joined = args[i].clone();
                    joined.push("=");
                    joined.push(args.remove(i + 1));
                    args[i] = joined;
                    false
                }
                _ => false,
            }
        } else {
            false
        };
        i += if next_is_value { 2 } else { 1 };
    }
    args
}

enum Next {
    /// The next word is this cluster's option value.
    Value,
    /// The cluster ends in a bare `-o`.
    OpenPath,
    Other,
}

fn short_cluster_next(cmd: &Command, shorts: &str) -> Next {
    let mut chars = shorts.chars().peekable();
    while let Some(c) = chars.next() {
        let Some(arg) = cmd.get_arguments().find(|a| a.get_short() == Some(c)) else {
            return Next::Other;
        };
        if takes_next(arg) {
            // The rest of the cluster is the value, or the next word is when nothing is left.
            return if chars.peek().is_none() {
                Next::Value
            } else {
                Next::Other
            };
        }
        if arg.get_id() == "open" {
            return if chars.peek().is_none() {
                Next::OpenPath
            } else {
                Next::Other
            };
        }
    }
    Next::Other
}

/// Whether a bare occurrence of the option consumes the following word as its value.
fn takes_next(arg: &Arg) -> bool {
    arg.get_action().takes_values()
        && !arg.is_require_equals_set()
        && arg.get_num_args().is_some_and(|n| n.min_values() > 0)
}
