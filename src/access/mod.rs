//! Who is asking: the caller of a request, and the users serv knows.
//!
//! A [`Caller`] is anonymous, or a [`User`] signed in by password or named by a trusted
//! proxy's header. The [`Users`] list holds every user defined with `--auth`, `--auth-file`
//! (or `--username` and `--password`) and the config file, and [`Users::verify`] checks
//! credentials against legacy digests or Argon2id PHC hashes. A user may have no password, and
//! then no credentials sign them in.
//!
//! An [`Op`] is one thing a caller can do, and [`Ops`] is a set of them. [`Access`] says which
//! operations a caller holds. It has a rule per folder, built from the `--write` and
//! `--allow-*` flags or the config file's `[[access]]` rules, and the closest rule wins whole.
//! A rule grants operations to `anyone`, to every signed-in user (`users`), and to users by name.

mod auth_file;
mod filter;
mod password;
mod rules;

use std::collections::{HashMap, hash_map};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde::{Serialize, Serializer};
use sha2::{Digest, Sha256};
use subtle::{Choice, ConditionallySelectable, ConstantTimeEq};
use thiserror::Error;
use tokio::sync::{Semaphore, SemaphorePermit};

pub use auth_file::{AuthFile, AuthFileError};
pub use filter::ReadFilter;
pub use password::{Password, PasswordError, Presented, Scheme};
pub use rules::FileRule;

/// Names that stand for a group of callers in rules, so no user may take them.
pub const RESERVED_NAMES: [&str; 2] = ["anyone", "users"];

/// The party that sent a request.
///
/// Rules treat both named variants alike. They differ in how the name was proven, which
/// decides the doors that have no `X-Serv-Write` guard: see [`Caller::by_password`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Caller {
    /// Nobody signed in.
    Anonymous,
    /// Signed in with a valid `Authorization` on this request.
    User(Arc<str>),
    /// Named by the trusted proxy's header. Ambient, like a cookie: it never opens the raw
    /// `PUT` door or the WebDAV write verbs.
    Proxied(Arc<str>),
}

impl Caller {
    /// The user's name, or `None` for an anonymous caller.
    pub fn name(&self) -> Option<&str> {
        match self {
            Caller::Anonymous => None,
            Caller::User(name) | Caller::Proxied(name) => Some(name),
        }
    }

    /// Whether the request itself proved who it is from, with a password. A browser attaches a
    /// proxy's sign-in to requests other sites start, so a header identity does not count.
    pub fn by_password(&self) -> bool {
        matches!(self, Caller::User(_))
    }

    /// The caller the auth layer stored in `extensions`, or `Anonymous` when there is none.
    pub fn of(extensions: &axum::http::Extensions) -> Caller {
        extensions
            .get::<Caller>()
            .cloned()
            .unwrap_or(Caller::Anonymous)
    }
}

/// One thing a caller can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Read,
    Upload,
    Mkdir,
    Rename,
    Delete,
    /// Create or replace a text file through the browser editor.
    Edit,
}

impl Op {
    /// Every operation, in the order they are listed in JSON.
    pub const ALL: [Op; 6] = [
        Op::Read,
        Op::Upload,
        Op::Mkdir,
        Op::Rename,
        Op::Delete,
        Op::Edit,
    ];

    /// The operations that change files: all but `Read`.
    pub const WRITE: [Op; 5] = [Op::Upload, Op::Mkdir, Op::Rename, Op::Delete, Op::Edit];

    /// The lowercase name used in JSON, messages and flags.
    pub const fn name(self) -> &'static str {
        match self {
            Op::Read => "read",
            Op::Upload => "upload",
            Op::Mkdir => "mkdir",
            Op::Rename => "rename",
            Op::Delete => "delete",
            Op::Edit => "edit",
        }
    }

    const fn bit(self) -> u8 {
        1 << self as u8
    }
}

impl fmt::Display for Op {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A set of [`Op`]s, kept as one byte of bits.
///
/// It serializes as an array of names in the fixed [`Op::ALL`] order, such as
/// `["read","upload"]`.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct Ops(u8);

impl Ops {
    pub const NONE: Ops = Ops(0);
    pub const READ: Ops = Ops::of(Op::Read);
    /// The five write operations, without `read`.
    pub const WRITE: Ops = Ops(Op::Upload.bit()
        | Op::Mkdir.bit()
        | Op::Rename.bit()
        | Op::Delete.bit()
        | Op::Edit.bit());
    pub const ALL: Ops = Ops(Ops::READ.0 | Ops::WRITE.0);

    /// The set holding only `op`.
    pub const fn of(op: Op) -> Ops {
        Ops(op.bit())
    }

    /// This set plus `op`.
    pub const fn with(self, op: Op) -> Ops {
        Ops(self.0 | op.bit())
    }

    /// Everything in either set.
    pub const fn union(self, other: Ops) -> Ops {
        Ops(self.0 | other.0)
    }

    pub const fn contains(self, op: Op) -> bool {
        self.0 & op.bit() != 0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Only what both sets hold.
    pub const fn intersect(self, other: Ops) -> Ops {
        Ops(self.0 & other.0)
    }

    /// Whether the set holds any write operation (`read` alone does not count).
    pub const fn any_write(self) -> bool {
        self.0 & Ops::WRITE.0 != 0
    }

    /// The operations in the set, in [`Op::ALL`] order.
    pub fn iter(self) -> impl Iterator<Item = Op> {
        Op::ALL.into_iter().filter(move |op| self.contains(*op))
    }
}

impl fmt::Debug for Ops {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter().map(Op::name)).finish()
    }
}

impl Serialize for Ops {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.iter().map(Op::name))
    }
}

/// What the callers of one rule may do: a set of operations for each group, and for each
/// user named in the rule.
///
/// `anyone` applies to every caller, `users` only to signed-in ones, and `names` to the user
/// with that exact name.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Grants {
    pub anyone: Ops,
    pub users: Ops,
    pub names: Vec<(String, Ops)>,
}

impl Grants {
    /// Grants that give `ops` to everyone.
    pub fn anyone(ops: Ops) -> Grants {
        Grants {
            anyone: ops,
            ..Grants::default()
        }
    }

    /// Grants that give `ops` to every signed-in user.
    pub fn users(ops: Ops) -> Grants {
        Grants {
            users: ops,
            ..Grants::default()
        }
    }

    /// Grants that give `ops` to the user `name` only.
    pub fn named(name: &str, ops: Ops) -> Grants {
        Grants::default().with_named(name, ops)
    }

    /// These grants plus `ops` for the user `name`, merged with an entry already there.
    pub fn with_named(mut self, name: &str, ops: Ops) -> Grants {
        match self.names.iter_mut().find(|(n, _)| n == name) {
            Some(entry) => entry.1 = entry.1.union(ops),
            None => self.names.push((name.to_string(), ops)),
        }
        self
    }

    /// Everything granted by either set of grants, with `names` merged by name.
    pub fn union(&self, other: &Grants) -> Grants {
        let mut out = Grants {
            anyone: self.anyone.union(other.anyone),
            users: self.users.union(other.users),
            names: self.names.clone(),
        };
        for (name, ops) in &other.names {
            out = out.with_named(name, *ops);
        }
        out
    }

    /// Whether nothing is granted to anybody.
    pub fn is_empty(&self) -> bool {
        self.anyone.is_empty()
            && self.users.is_empty()
            && self.names.iter().all(|(_, ops)| ops.is_empty())
    }

    /// Whether any of the three kinds of grant holds a write operation.
    pub fn any_write(&self) -> bool {
        self.anyone.any_write()
            || self.users.any_write()
            || self.names.iter().any(|(_, ops)| ops.any_write())
    }

    /// Whether any of the three kinds of grant holds `op`.
    pub fn any_holds(&self, op: Op) -> bool {
        self.anyone.contains(op)
            || self.users.contains(op)
            || self.names.iter().any(|(_, ops)| ops.contains(op))
    }

    /// The operations `caller` holds under these grants.
    pub fn for_caller(&self, caller: &Caller) -> Ops {
        match caller {
            Caller::Anonymous => self.anyone,
            Caller::User(name) | Caller::Proxied(name) => {
                let own = self
                    .names
                    .iter()
                    .filter(|(n, _)| n.as_str() == &**name)
                    .fold(Ops::NONE, |all, (_, ops)| all.union(*ops));
                self.anyone.union(self.users).union(own)
            }
        }
    }
}

/// The grants for one folder, which cover everything below it unless a deeper rule exists.
///
/// `folder` is relative to the served root with no leading `/`: the root is the empty path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub folder: PathBuf,
    pub grants: Grants,
}

impl fmt::Display for Rule {
    /// `/` for the root, `/inbox` and `/a/b` for folders.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.folder.as_os_str().is_empty() {
            return f.write_str("/");
        }
        for part in self.folder.components() {
            write!(f, "/{}", part.as_os_str().to_string_lossy())?;
        }
        Ok(())
    }
}

/// Why a `DIR` value was refused. Messages fit after a `--allow-upload=...: ` prefix.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum DirError {
    #[error("the folder is empty; leave out the = for the whole share, or name a folder")]
    Empty,
    #[error("a folder cannot hold a '..' segment")]
    ParentSegment,
    #[error("a folder cannot hold a drive or ':' segment")]
    BadSegment,
}

/// Reads a `DIR` value: plain text relative to the served root, with no disk access.
///
/// Splits on `/` (and `\` on Windows) and drops empty and `.` segments, so `inbox`, `/inbox`,
/// `inbox/` and `./inbox` are the same folder, and `/`, `.` and `./` are the root (the empty
/// path). An empty value, a `..` segment and, on Windows, a segment with `:` are errors.
pub fn parse_dir(dir: &str) -> Result<PathBuf, DirError> {
    if dir.is_empty() {
        return Err(DirError::Empty);
    }
    let is_sep = |c: char| c == '/' || (cfg!(windows) && c == '\\');
    let mut out = PathBuf::new();
    for seg in dir.split(is_sep) {
        match seg {
            "" | "." => {}
            ".." => return Err(DirError::ParentSegment),
            _ if cfg!(windows) && seg.contains(':') => return Err(DirError::BadSegment),
            _ => out.push(seg),
        }
    }
    Ok(out)
}

/// What each caller may do, by folder.
///
/// A rule per folder, always with one for the root. The closest rule above a path (or at it)
/// wins whole: rules do not stack. Every check takes a root-relative path.
#[derive(Debug, Clone)]
pub struct Access {
    /// Deepest folder first, so the first prefix match is the closest rule.
    rules: Vec<Rule>,
}

impl Access {
    /// Builds the rules from the flags.
    ///
    /// `everywhere` is the write operations the bare flags turn on. `folders` holds the
    /// operations each `=DIR` flag turns on, with canonical root-relative paths; the same
    /// folder twice merges, and the empty path merges into the root rule. `users` is true when
    /// any user is defined, which makes the default group `users` instead of `anyone`.
    ///
    /// The root rule gets `read` plus `everywhere`. Each folder then gets a rule, shallowest
    /// first, that starts as a copy of the closest rule above it and adds its own operations.
    pub fn from_flags(everywhere: Ops, folders: &[(PathBuf, Ops)], users: bool) -> Access {
        let group = |ops: Ops| {
            if users {
                Grants::users(ops)
            } else {
                Grants::anyone(ops)
            }
        };
        let folders: Vec<(PathBuf, Grants)> = folders
            .iter()
            .map(|(folder, ops)| (folder.clone(), group(*ops)))
            .collect();
        Access::from_flag_grants(group(Ops::READ.union(everywhere)), &folders)
    }

    /// Builds the rules from flag grants. `root` is what the root rule starts with. `folders`
    /// holds what each `=DIR` flag grants, with canonical root-relative paths; the same folder
    /// twice merges, and the empty path merges into the root rule.
    ///
    /// Each folder gets a rule, shallowest first, that starts as a copy of the closest rule
    /// above it and adds its own grants.
    pub fn from_flag_grants(root: Grants, folders: &[(PathBuf, Grants)]) -> Access {
        let mut root = root;
        let mut merged: Vec<(PathBuf, Grants)> = Vec::new();
        for (folder, grants) in folders {
            if folder.as_os_str().is_empty() {
                root = root.union(grants);
            } else if let Some(entry) = merged.iter_mut().find(|(f, _)| f == folder) {
                entry.1 = entry.1.union(grants);
            } else {
                merged.push((folder.clone(), grants.clone()));
            }
        }
        merged.sort_by_key(|(f, _)| f.components().count());

        let mut rules = vec![Rule {
            folder: PathBuf::new(),
            grants: root,
        }];
        for (folder, grants) in merged {
            let parent = rules
                .iter()
                .filter(|r| folder.starts_with(&r.folder))
                .max_by_key(|r| r.folder.components().count())
                .map(|r| r.grants.clone())
                .unwrap_or_default();
            rules.push(Rule {
                grants: parent.union(&grants),
                folder,
            });
        }
        rules.sort_by_key(|r| std::cmp::Reverse(r.folder.components().count()));
        Access { rules }
    }

    /// Builds the table from whole rules (the config file's `[[access]]`). Nothing is copied
    /// from a rule above. The caller guarantees one rule has the empty folder (the root).
    pub fn from_rules(mut rules: Vec<Rule>) -> Access {
        debug_assert!(
            rules.iter().any(|r| r.folder.as_os_str().is_empty()),
            "a rule table needs a rule for the root"
        );
        rules.sort_by_key(|r| std::cmp::Reverse(r.folder.components().count()));
        Access { rules }
    }

    /// The closest rule at or above `path` (root-relative).
    pub fn rule_for(&self, path: &Path) -> &Rule {
        self.rules
            .iter()
            .find(|r| path.starts_with(&r.folder))
            .expect("the root rule covers every path")
    }

    /// The operations `caller` holds at `path`. An anonymous caller holds none when users exist.
    pub fn ops(&self, caller: &Caller, path: &Path) -> Ops {
        self.rule_for(path).grants.for_caller(caller)
    }

    /// Whether `caller` may do `op` at `path`.
    pub fn can(&self, caller: &Caller, path: &Path, op: Op) -> bool {
        self.ops(caller, path).contains(op)
    }

    /// The operations that hold both at the folder as asked and at its real location. With no
    /// real location (it is outside the root), only the folder as asked counts.
    pub fn ops_at(&self, caller: &Caller, asked: &Path, real: Option<&Path>) -> Ops {
        let at_asked = self.ops(caller, asked);
        match real {
            Some(real) => at_asked.intersect(self.ops(caller, real)),
            None => at_asked,
        }
    }

    /// Every operation `caller` holds in some rule.
    pub fn ops_anywhere(&self, caller: &Caller) -> Ops {
        self.rules
            .iter()
            .fold(Ops::NONE, |all, r| all.union(r.grants.for_caller(caller)))
    }

    /// Whether some rule's folder is `path` or below it.
    pub fn has_rule_within(&self, path: &Path) -> bool {
        self.rules.iter().any(|r| r.folder.starts_with(path))
    }

    /// Whether some rule grants a write operation to anyone, to users or to a named user
    /// (guard 1 counts every kind of grant).
    pub fn any_write(&self) -> bool {
        self.rules.iter().any(|r| r.grants.any_write())
    }

    /// Whether some rule grants `upload` to anyone, to users or to a named user.
    pub fn any_upload(&self) -> bool {
        self.rules.iter().any(|r| r.grants.any_holds(Op::Upload))
    }

    /// Whether a caller who isn't signed in holds a write operation in some rule.
    pub fn open_write(&self) -> bool {
        self.rules.iter().any(|r| r.grants.anyone.any_write())
    }

    /// Whether some rule grants anyone (a caller who isn't signed in) something.
    pub fn open_to_anyone(&self) -> bool {
        self.rules.iter().any(|r| !r.grants.anyone.is_empty())
    }

    /// What `caller` may read, as a value that answers per path without allocating.
    pub fn read_filter(&self, caller: &Caller) -> ReadFilter {
        ReadFilter::new(self.rules.iter().map(|r| {
            (
                r.folder.clone(),
                r.grants.for_caller(caller).contains(Op::Read),
            )
        }))
    }

    /// Whether nobody can tell an anonymous caller from a signed-in one by their rights, and no
    /// signed-in user differs from another: no rule names a user, and either every rule has an
    /// empty `anyone` (the gate is closed to anonymous callers) or in every rule `users` adds
    /// nothing to `anyone`. A mix of the two (one rule with only `users`, another with
    /// `anyone`) is not uniform: the two groups differ between those rules.
    pub fn uniform_rights(&self) -> bool {
        self.rules.iter().all(|r| r.grants.names.is_empty())
            && (self.rules.iter().all(|r| r.grants.anyone.is_empty())
                || self
                    .rules
                    .iter()
                    .all(|r| r.grants.users.union(r.grants.anyone) == r.grants.anyone))
    }

    /// The kinds of caller the table can tell apart: an anonymous one, a signed-in one no rule
    /// names, and each user a rule names.
    fn caller_kinds(&self) -> Vec<Caller> {
        let mut kinds = vec![Caller::Anonymous, Caller::User("".into())];
        for (name, _) in self.rules.iter().flat_map(|r| &r.grants.names) {
            if !kinds.iter().any(|k| k.name() == Some(name)) {
                kinds.push(Caller::User(name.as_str().into()));
            }
        }
        kinds
    }

    /// Whether raw files at `path` (root-relative) are sent with `Content-Security-Policy:
    /// sandbox`: a page planted there would run with the credentials of whoever opens it. It
    /// is true when some caller who can upload at `path` holds fewer than all six operations
    /// there, or holds fewer, in some rule, than a caller who can read at `path` and so could
    /// open the page (holding everything here gains nothing when the viewer holds more
    /// elsewhere). With uniform rights nobody could gain by planting a page, so it is false.
    pub fn sandboxed(&self, path: &Path) -> bool {
        if self.uniform_rights() {
            return false;
        }
        let kinds = self.caller_kinds();
        let uploaders = kinds.iter().filter(|c| {
            self.can(c, path, Op::Upload)
                || self.can(c, path, Op::Edit)
                || self.can(c, path, Op::Rename)
        });
        let viewers = kinds
            .iter()
            .filter(|c| self.can(c, path, Op::Read))
            .collect::<Vec<_>>();
        uploaders.into_iter().any(|u| {
            self.ops(u, path) != Ops::ALL
                || viewers.iter().any(|v| {
                    self.rules.iter().any(|r| {
                        let held = r.grants.for_caller(u);
                        r.grants.for_caller(v).union(held) != held
                    })
                })
        })
    }

    /// How many rules there are, the root's included.
    pub fn rule_count(&self) -> usize {
        self.rules.len()
    }

    /// The rules, shallowest first.
    pub fn rules(&self) -> impl Iterator<Item = &Rule> {
        self.rules.iter().rev()
    }
}

/// Why a user definition was refused. Messages name the user and never show a password.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum UserError {
    /// The `USER:PASS` value has no `:`. The value is not echoed: it may be a mistyped secret.
    #[error("expected USER:PASS, with a ':' between the name and the password")]
    MissingColon,
    #[error("a username cannot be empty")]
    EmptyName,
    /// The name is not echoed: with `--username alice:s3cret` it would print a password.
    #[error("a username cannot contain ':', which separates the name from the password")]
    ColonInName,
    /// The name is not echoed: control characters would forge lines in the log or the terminal.
    #[error("a username cannot contain control characters, such as a newline")]
    ControlInName,
    /// `--auth sha256:<hex>` has no `USER:` part, so it would read as the user `sha256`.
    #[error(
        "{0:?} is a hash scheme, not a username: the USER: part is missing (write USER:{0}:<hex>)"
    )]
    HashSchemeName(String),
    #[error("{0:?} is a reserved name and cannot be a username")]
    Reserved(String),
    #[error("the username {0:?} is defined more than once")]
    Duplicate(String),
    /// A malformed password hash. The value is not echoed.
    #[error(transparent)]
    Password(#[from] PasswordError),
    /// The user's Argon2id hash requires more memory than the server can reserve.
    #[error(
        "the Argon2id hash for {0:?} requires {1} KiB, exceeding the server's {ARGON2_MEMORY_KIB} KiB budget"
    )]
    Argon2MemoryBudget(String, u32),
    /// The combined work of the configured Argon2id profiles exceeds the per-request limit.
    #[error(
        "the Argon2id profile for {0:?} brings the combined cost to {1} KiB-passes, exceeding the server's {ARGON2_WORK_KIB_PASSES} KiB-pass budget"
    )]
    Argon2WorkBudget(String, u32),
}

/// Checks that `name` can be a username: not empty, no `:`, no control characters, not
/// reserved, not `sha256` or `sha512` in any case (a mistyped `--auth sha256:<hex>` has no name).
/// The name goes into the request log, so a newline would forge a line there.
///
/// Spaces are allowed. Reserved names match exactly, so `Anyone` is allowed.
pub fn check_name(name: &str) -> Result<(), UserError> {
    if name.is_empty() {
        return Err(UserError::EmptyName);
    }
    if name.contains(':') {
        return Err(UserError::ColonInName);
    }
    if name.chars().any(char::is_control) {
        return Err(UserError::ControlInName);
    }
    if Scheme::SHA_SCHEMES
        .iter()
        .any(|scheme| scheme.name().eq_ignore_ascii_case(name))
    {
        return Err(UserError::HashSchemeName(name.to_string()));
    }
    if RESERVED_NAMES.contains(&name) {
        return Err(UserError::Reserved(name.to_string()));
    }
    Ok(())
}

/// A user: a name and, when they can sign in with one, a password.
///
/// `password` is as written: plain text, a SHA digest, or an Argon2id PHC string. [`Users::new`]
/// parses it.
#[derive(Clone, PartialEq, Eq)]
pub struct User {
    pub name: String,
    /// `None` for a user only the proxy header can name. An empty password is `Some`.
    pub password: Option<String>,
}

impl User {
    /// Parses `USER:PASS`, splitting at the first `:` so the password may hold more. A value
    /// with no `:` is an error: whether a bare name is allowed is the caller's decision.
    ///
    /// The name is not checked here: [`Users::new`] does that.
    pub fn parse(spec: &str) -> Result<User, UserError> {
        let (name, password) = spec.split_once(':').ok_or(UserError::MissingColon)?;
        Ok(User {
            name: name.to_string(),
            password: Some(password.to_string()),
        })
    }

    /// A user with no password, whom no `Authorization` can sign in.
    pub fn passwordless(name: &str) -> User {
        User {
            name: name.to_string(),
            password: None,
        }
    }
}

impl fmt::Debug for User {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("User")
            .field("name", &self.name)
            .field("password", &"<hidden>")
            .finish()
    }
}

/// A user with a parsed password hash, if they have a password.
#[derive(Clone)]
struct Entry {
    name: String,
    password: Option<Password>,
    argon2_profile: Option<usize>,
}

/// Every user serv knows, with names checked and unique.
#[derive(Clone, Default)]
pub struct Users {
    users: Vec<Entry>,
    argon2: Option<Arc<Argon2Users>>,
}

/// Maximum concurrent Argon2id verifications across all HTTP servers in the process.
const ARGON2_CONCURRENCY: usize = 4;
static ARGON2_PERMITS: Semaphore = Semaphore::const_new(ARGON2_CONCURRENCY);

/// Total Argon2id working memory in KiB across all HTTP servers in the process.
const ARGON2_MEMORY_KIB: u32 = 512 * 1024;
static ARGON2_MEMORY_PERMITS: Semaphore = Semaphore::const_new(ARGON2_MEMORY_KIB as usize);

/// Maximum sum of memory in KiB times passes across distinct Argon2id profiles.
const ARGON2_WORK_KIB_PASSES: u32 = 512 * 1024;

/// Lifetime of a successful Argon2id credential cache entry.
const CREDENTIAL_TTL: Duration = Duration::from_secs(10 * 60);
/// Maximum number of successful credentials retained for a user list.
const CREDENTIAL_CAPACITY: usize = 1024;
/// Length in bytes of the random process key for the credential cache.
const PROCESS_KEY_BYTES: usize = 32;
static PROCESS_KEY: LazyLock<[u8; PROCESS_KEY_BYTES]> = LazyLock::new(rand::random);

type CredentialKey = [u8; 32];

struct Argon2Users {
    dummy_hashes: Vec<Arc<str>>,
    max_memory_kib: u32,
    cache: Mutex<HashMap<CredentialKey, (Arc<str>, Instant)>>,
}

impl Argon2Users {
    async fn acquire(&self) -> Option<(SemaphorePermit<'static>, SemaphorePermit<'static>)> {
        // Failed cache misses run profiles in sequence, peaking at the largest profile.
        // Reserve that amount for every cache miss so admission is independent of the username.
        let memory = ARGON2_MEMORY_PERMITS
            .acquire_many(self.max_memory_kib)
            .await
            .ok()?;
        let job = ARGON2_PERMITS.acquire().await.ok()?;
        Some((memory, job))
    }

    fn credential_key(name: &[u8], password: &[u8]) -> CredentialKey {
        let mut digest = Sha256::new();
        digest.update(*PROCESS_KEY);
        digest.update(name);
        digest.update([0]);
        digest.update(password);
        digest.finalize().into()
    }

    fn cached(&self, key: &CredentialKey) -> Option<Caller> {
        let cache = self.cache.lock().unwrap();
        let (user, verified_at) = cache.get(key)?;
        (verified_at.elapsed() < CREDENTIAL_TTL).then(|| Caller::User(user.clone()))
    }

    fn remember(&self, key: CredentialKey, user: Arc<str>) {
        let mut cache = self.cache.lock().unwrap();
        let now = Instant::now();
        if cache.len() == CREDENTIAL_CAPACITY && !cache.contains_key(&key) {
            cache.retain(|_, (_, verified_at)| now.duration_since(*verified_at) < CREDENTIAL_TTL);
            if cache.len() == CREDENTIAL_CAPACITY
                && let Some(oldest) = cache
                    .iter()
                    .min_by_key(|(_, (_, verified_at))| *verified_at)
                    .map(|(key, _)| *key)
            {
                cache.remove(&oldest);
            }
        }
        cache.insert(key, (user, now));
    }
}

enum Verification<'a> {
    Ready(Option<Caller>),
    Argon2 {
        state: &'a Arc<Argon2Users>,
        credential: Option<Argon2Credential>,
    },
}

struct Argon2Credential {
    profile: usize,
    hash: Arc<str>,
    key: CredentialKey,
    user: Arc<str>,
}

fn finish_argon2(
    state: &Argon2Users,
    credential: Option<Argon2Credential>,
    password: &[u8],
    mut verify: impl FnMut(&str, &[u8]) -> bool,
) -> Option<Caller> {
    let attempted_profile = match credential {
        Some(real) if verify(&real.hash, password) => {
            state.remember(real.key, real.user.clone());
            return Some(Caller::User(real.user));
        }
        Some(real) => Some(real.profile),
        None => None,
    };

    // Every failed sign-in pays for each configured profile once. If we already
    // verified a real credential, its verification takes the place of that dummy.
    for (profile, dummy_hash) in state.dummy_hashes.iter().enumerate() {
        if Some(profile) != attempted_profile {
            verify(dummy_hash, password);
        }
    }
    None
}

impl Users {
    /// Builds the list, checking names, password hashes and the combined Argon2id work budget.
    pub fn new(users: Vec<User>) -> Result<Users, UserError> {
        for (i, user) in users.iter().enumerate() {
            check_name(&user.name)?;
            if users[..i].iter().any(|u| u.name == user.name) {
                return Err(UserError::Duplicate(user.name.clone()));
            }
        }
        let mut profiles = HashMap::new();
        let mut dummy_hashes = Vec::new();
        let mut max_memory_kib = 0;
        let mut work_kib_passes = 0;
        let users = users
            .into_iter()
            .map(|user| {
                let password = user.password.as_deref().map(Password::parse).transpose()?;
                let argon2id = password.as_ref().and_then(Password::argon2id);
                let argon2_profile = if let Some(hash) = argon2id {
                    let phc = argon2::PasswordHash::new(hash)
                        .expect("stored Argon2id hash was validated");
                    let params = argon2::Params::try_from(&phc)
                        .expect("stored Argon2id parameters were validated");
                    let memory_kib = params.m_cost();
                    if memory_kib > ARGON2_MEMORY_KIB {
                        return Err(UserError::Argon2MemoryBudget(user.name, memory_kib));
                    }
                    max_memory_kib = max_memory_kib.max(memory_kib);
                    let costs = (
                        memory_kib,
                        params.t_cost(),
                        params.p_cost(),
                        params.output_len(),
                    );
                    Some(match profiles.entry(costs) {
                        hash_map::Entry::Occupied(profile) => *profile.get(),
                        hash_map::Entry::Vacant(profile) => {
                            work_kib_passes += memory_kib * params.t_cost();
                            if work_kib_passes > ARGON2_WORK_KIB_PASSES {
                                return Err(UserError::Argon2WorkBudget(
                                    user.name,
                                    work_kib_passes,
                                ));
                            }
                            let index = dummy_hashes.len();
                            dummy_hashes.push(hash.clone());
                            profile.insert(index);
                            index
                        }
                    })
                } else {
                    None
                };
                Ok(Entry {
                    name: user.name,
                    password,
                    argon2_profile,
                })
            })
            .collect::<Result<Vec<_>, UserError>>()?;
        let argon2 = (!dummy_hashes.is_empty()).then(|| {
            LazyLock::force(&PROCESS_KEY);
            Arc::new(Argon2Users {
                dummy_hashes,
                max_memory_kib,
                cache: Mutex::default(),
            })
        });
        Ok(Users { users, argon2 })
    }

    pub fn is_empty(&self) -> bool {
        self.users.is_empty()
    }

    pub fn len(&self) -> usize {
        self.users.len()
    }

    /// Whether some user has a password, so that somebody can sign in with one.
    pub fn has_passwords(&self) -> bool {
        self.users.iter().any(|u| u.password.is_some())
    }

    /// The declared user named exactly `name` (case-sensitive), with or without a password.
    pub fn find(&self, name: &str) -> Option<Arc<str>> {
        self.users
            .iter()
            .find(|u| u.name == name)
            .map(|u| Arc::from(u.name.as_str()))
    }

    /// The usernames, in definition order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.users.iter().map(|u| u.name.as_str())
    }

    /// Returns the matching caller. This synchronous API blocks for an Argon2id cache miss.
    pub fn verify(&self, name: &[u8], password: &[u8]) -> Option<Caller> {
        match self.prepare_verification(name, password) {
            Verification::Ready(caller) => caller,
            Verification::Argon2 { state, credential } => {
                finish_argon2(state, credential, password, password::verify_argon2id)
            }
        }
    }

    pub(crate) fn has_argon2(&self) -> bool {
        self.argon2.is_some()
    }

    /// Verifies credentials for an HTTP request, bounding and offloading Argon2id work.
    pub(crate) async fn verify_async(&self, name: &[u8], password: &[u8]) -> Option<Caller> {
        match self.prepare_verification(name, password) {
            Verification::Ready(caller) => caller,
            Verification::Argon2 { state, credential } => {
                let permits = state.acquire().await?;
                let state = state.clone();
                let password = password.to_vec();
                tokio::task::spawn_blocking(move || {
                    let _permits = permits;
                    finish_argon2(&state, credential, &password, password::verify_argon2id)
                })
                .await
                .ok()
                .flatten()
            }
        }
    }

    fn prepare_verification(&self, name: &[u8], password: &[u8]) -> Verification<'_> {
        let presented = Presented::new(password);
        let mut sha_match = Choice::from(0);
        let mut index = 0u64;
        let mut argon2_index = 0u64;
        let mut argon2_match = Choice::from(0);
        for (i, user) in self.users.iter().enumerate() {
            let name_matches = name.ct_eq(user.name.as_bytes());
            if user.argon2_profile.is_some() {
                argon2_index.conditional_assign(&(i as u64), name_matches);
                argon2_match |= name_matches;
            } else {
                // A user without a password never matches, so their name takes the same
                // path as a wrong password, dummy Argon2id work included.
                let password_matches = user
                    .password
                    .as_ref()
                    .map_or(Choice::from(0), |p| p.matches(&presented));
                let ok = name_matches & password_matches;
                index.conditional_assign(&(i as u64), ok);
                sha_match |= ok;
            }
        }
        if bool::from(sha_match) {
            return Verification::Ready(Some(Caller::User(Arc::from(
                self.users[index as usize].name.as_str(),
            ))));
        }
        if let Some(state) = &self.argon2 {
            let key = Argon2Users::credential_key(name, password);
            let matched = bool::from(argon2_match);
            if let Some(caller) = state.cached(&key)
                && matched
            {
                return Verification::Ready(Some(caller));
            }
            let credential = matched.then(|| {
                let entry = &self.users[argon2_index as usize];
                Argon2Credential {
                    profile: entry.argon2_profile.expect("matched an Argon2id user"),
                    hash: entry
                        .password
                        .as_ref()
                        .and_then(Password::argon2id)
                        .expect("matched an Argon2id user")
                        .clone(),
                    key,
                    user: Arc::from(entry.name.as_str()),
                }
            });
            return Verification::Argon2 { state, credential };
        }
        Verification::Ready(None)
    }
}

impl fmt::Debug for Users {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.names()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use argon2::PasswordHasher;

    fn users_with_argon2_memory(memory_kib: u32) -> Result<Users, UserError> {
        Users::new(vec![User {
            name: "alice".into(),
            password: Some(format!(
                "$argon2id$v=19$m={memory_kib},t=1,p=1$dGVzdCBzYWx0$AAAAAAAAAAAAAAAAAAAAAA"
            )),
        }])
    }

    #[tokio::test]
    async fn concurrent_argon2_verifications_share_a_memory_budget() {
        // Exercise admission without allocating the working memory declared in the hash.
        let first = users_with_argon2_memory(512 * 1024)
            .unwrap()
            .argon2
            .unwrap();
        let second = users_with_argon2_memory(512 * 1024)
            .unwrap()
            .argon2
            .unwrap();
        let first_permit = first.acquire().await.unwrap();

        let mut second_permit = std::pin::pin!(second.acquire());
        assert!(futures_util::poll!(&mut second_permit).is_pending());
        drop(first_permit);
        assert!(second_permit.await.is_some());
    }

    #[test]
    fn startup_rejects_argon2_hashes_larger_than_the_memory_budget() {
        assert!(users_with_argon2_memory(512 * 1024 + 1).is_err());
    }

    #[test]
    fn startup_bounds_combined_argon2_profile_work() {
        let users = |second_passes| {
            Users::new(
                [("alice", 1), ("bob", second_passes), ("carol", 1)]
                    .into_iter()
                    .map(|(name, passes)| User {
                        name: name.into(),
                        password: Some(format!(
                            "$argon2id$v=19$m=131072,t={passes},p=1$dGVzdCBzYWx0$AAAAAAAAAAAAAAAAAAAAAA"
                        )),
                    })
                    .collect(),
            )
        };
        assert!(users(3).is_ok(), "repeated profiles only count once");
        assert!(
            users(4).is_err(),
            "distinct profiles exceed the work budget"
        );
    }

    #[test]
    fn successful_argon2_cache_miss_only_verifies_the_users_profile() {
        let alice = Scheme::Argon2id.hash(b"right");
        let users = Users::new(vec![
            User {
                name: "bob".into(),
                password: Some(
                    "$argon2id$v=19$m=131072,t=3,p=1$dGVzdCBzYWx0$AAAAAAAAAAAAAAAAAAAAAA".into(),
                ),
            },
            User {
                name: "alice".into(),
                password: Some(alice.clone()),
            },
        ])
        .unwrap();
        let Verification::Argon2 { state, credential } =
            users.prepare_verification(b"alice", b"right")
        else {
            panic!("first sign-in should miss the cache");
        };
        let mut checked = Vec::new();
        let caller = finish_argon2(state, credential, b"right", |hash, password| {
            assert_eq!(
                hash, alice,
                "checked an unrelated profile on a successful sign-in"
            );
            checked.push(hash.to_owned());
            password::verify_argon2id(hash, password)
        });
        assert_eq!(caller, Some(Caller::User(Arc::from("alice"))));
        assert_eq!(checked, [alice]);
        assert!(matches!(
            users.prepare_verification(b"alice", b"right"),
            Verification::Ready(Some(_))
        ));
    }

    #[test]
    fn failed_sign_ins_verify_all_argon2_cost_profiles() {
        let hash = |passes, password: &[u8]| {
            let params = argon2::Params::new(32, passes, 1, None).unwrap();
            argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params)
                .hash_password_with_salt(password, b"test salt")
                .unwrap()
                .to_string()
        };
        let alice = hash(1, b"alice password");
        let bob = hash(2, b"bob password");
        let carol = hash(1, b"carol password");
        let users = Users::new(vec![
            User {
                name: "legacy".into(),
                password: Some(Scheme::Sha256.hash(b"right")),
            },
            User {
                name: "alice".into(),
                password: Some(alice.clone()),
            },
            User {
                name: "bob".into(),
                password: Some(bob.clone()),
            },
            User {
                name: "carol".into(),
                password: Some(carol.clone()),
            },
        ])
        .unwrap();

        for name in ["legacy", "unknown", "alice", "bob", "carol"] {
            let Verification::Argon2 { state, credential } =
                users.prepare_verification(name.as_bytes(), b"wrong")
            else {
                panic!("failed sign-in for {name} skipped Argon2id work");
            };
            let mut checked = Vec::new();
            let caller = finish_argon2(state, credential, b"wrong", |hash, password| {
                checked.push(hash.to_owned());
                password::verify_argon2id(hash, password)
            });
            assert_eq!(caller, None, "{name}");
            let first = if name == "carol" { &carol } else { &alice };
            let mut expected = [first, &bob].map(String::as_str);
            expected.sort_unstable();
            checked.sort_unstable();
            assert_eq!(checked, expected, "{name}");
        }
        assert!(users.verify(b"unknown", b"alice password").is_none());
        assert!(users.verify(b"bob", b"alice password").is_none());
        assert_eq!(
            users.verify(b"bob", b"bob password"),
            Some(Caller::User(Arc::from("bob")))
        );
    }

    #[tokio::test]
    async fn successful_argon2_credentials_are_cached() {
        let users = Users::new(vec![User {
            name: "alice".into(),
            password: Some(Scheme::Argon2id.hash(b"right")),
        }])
        .unwrap();

        assert!(matches!(
            users.prepare_verification(b"alice", b"right"),
            Verification::Argon2 { .. }
        ));
        let caller = users.verify_async(b"alice", b"right").await.unwrap();
        let Verification::Ready(Some(cached)) = users.prepare_verification(b"alice", b"right")
        else {
            panic!("the second sign-in should hit the cache");
        };
        assert_eq!(cached, caller);
        assert_eq!(users.verify_async(b"alice", b"right").await, Some(caller));

        assert!(users.verify_async(b"alice", b"wrong").await.is_none());
        assert!(matches!(
            users.prepare_verification(b"alice", b"wrong"),
            Verification::Argon2 { .. }
        ));
        assert!(matches!(
            users.prepare_verification(b"unknown", b"right"),
            Verification::Argon2 {
                credential: None,
                ..
            }
        ));
    }

    #[test]
    fn a_passwordless_user_is_never_verified() {
        let users = Users::new(vec![
            User {
                name: "alice".into(),
                password: Some(Scheme::Sha256.hash(b"right")),
            },
            User::passwordless("bob"),
        ])
        .unwrap();
        for password in ["", "x", "bob", "right"] {
            assert_eq!(
                users.verify(b"bob", password.as_bytes()),
                None,
                "{password:?}"
            );
        }
        assert!(users.verify(b"alice", b"right").is_some());
    }

    #[test]
    fn a_passwordless_sign_in_still_pays_for_argon2() {
        let params = argon2::Params::new(32, 1, 1, None).unwrap();
        let alice =
            argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params)
                .hash_password_with_salt(b"right", b"test salt")
                .unwrap()
                .to_string();
        let users = Users::new(vec![
            User::passwordless("bob"),
            User {
                name: "alice".into(),
                password: Some(alice.clone()),
            },
        ])
        .unwrap();

        for password in ["", "x", "bob", "right"] {
            let Verification::Argon2 { state, credential } =
                users.prepare_verification(b"bob", password.as_bytes())
            else {
                panic!("the sign-in with {password:?} skipped Argon2id work");
            };
            assert!(credential.is_none());
            let mut checked = Vec::new();
            let caller = finish_argon2(state, credential, password.as_bytes(), |hash, password| {
                checked.push(hash.to_owned());
                password::verify_argon2id(hash, password)
            });
            assert_eq!(caller, None, "{password:?}");
            assert_eq!(checked, [alice.as_str()], "{password:?}");
        }
    }

    #[test]
    fn only_passwordless_users_means_nobody_can_sign_in_with_a_password() {
        let users =
            Users::new(vec![User::passwordless("alice"), User::passwordless("bob")]).unwrap();
        assert!(!users.has_passwords());
        assert!(!users.is_empty());
        for (name, password) in [("alice", ""), ("bob", "bob"), ("carol", ""), ("", "")] {
            assert_eq!(users.verify(name.as_bytes(), password.as_bytes()), None);
        }
    }

    #[test]
    fn one_password_is_enough_for_has_passwords() {
        let users = Users::new(vec![
            User::passwordless("alice"),
            User {
                name: "bob".into(),
                password: Some(String::new()),
            },
        ])
        .unwrap();
        assert!(users.has_passwords());
        assert!(!Users::default().has_passwords());
    }

    #[test]
    fn find_matches_a_declared_name_exactly() {
        let users = Users::new(vec![
            User::passwordless("bob"),
            User {
                name: "Alice Smith".into(),
                password: Some("pw".into()),
            },
        ])
        .unwrap();
        assert_eq!(users.find("bob").as_deref(), Some("bob"));
        assert_eq!(users.find("Alice Smith").as_deref(), Some("Alice Smith"));
        for miss in ["Bob", "bob ", " bob", "", "alice smith", "anyone", "users"] {
            assert_eq!(users.find(miss), None, "{miss:?}");
        }
    }

    #[test]
    fn a_header_identity_holds_what_the_same_name_holds_by_password() {
        let grants = Grants {
            anyone: Ops::READ,
            users: Ops::of(Op::Upload),
            names: vec![("alice".into(), Ops::of(Op::Delete))],
        };
        let by_password = grants.for_caller(&Caller::User("alice".into()));
        assert_eq!(
            grants.for_caller(&Caller::Proxied("alice".into())),
            by_password
        );
        assert_eq!(by_password, Ops::READ.with(Op::Upload).with(Op::Delete));
        assert_eq!(
            grants.for_caller(&Caller::Proxied("mallory".into())),
            Ops::READ.with(Op::Upload)
        );
    }

    #[test]
    fn only_a_password_sign_in_is_by_password() {
        let user = Caller::User("alice".into());
        let proxied = Caller::Proxied("alice".into());
        assert!(user.by_password());
        assert!(!proxied.by_password());
        assert!(!Caller::Anonymous.by_password());

        assert_eq!(user.name(), Some("alice"));
        assert_eq!(proxied.name(), Some("alice"));
        assert_eq!(Caller::Anonymous.name(), None);
        assert_ne!(proxied, user);
    }

    #[test]
    fn debug_of_a_user_shows_no_password() {
        let with = User {
            name: "alice".into(),
            password: Some("hunter2".into()),
        };
        assert!(!format!("{with:?}").contains("hunter2"));
        let without = format!("{:?}", User::passwordless("bob"));
        assert!(without.contains("bob"), "{without}");
    }
}
