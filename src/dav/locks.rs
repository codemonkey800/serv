//! The WebDAV lock table: exclusive write locks, in memory, lost on restart.
//!
//! Pure bookkeeping, no I/O. Locks are keyed by the path as the client asked for it (decoded,
//! root-relative, no trailing slash; the mount root is the empty path), so two spellings of one
//! file through a symlink are two keys. Every method takes `now` and drops expired locks first,
//! so nothing leaks and the tests can move the clock.
//!
//! A token only counts for the caller that took the lock: another user's `UNLOCK` is refused
//! and another user's write stays blocked even when they hold the token.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::access::Caller;

/// How long a lock lives when the client names no timeout.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(600);
/// The longest lock a client may ask for (`Infinite` gets this too).
pub const MAX_TIMEOUT: Duration = Duration::from_secs(3600);
/// Live locks at most; past this `LOCK` answers 507.
pub const MAX_LOCKS: usize = 4096;
/// Live locks per caller at most, with one shared count for anonymous callers.
const MAX_LOCKS_PER_CALLER: usize = 256;
/// The most bytes of owner text kept.
pub const MAX_OWNER: usize = 1024;

pub use super::xml::Owner;

/// One live exclusive write lock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lock {
    /// `opaquelocktoken:<uuid>`.
    pub token: String,
    pub path: PathBuf,
    /// What the lock was taken on is a folder, so its root's URL ends in `/`.
    pub is_dir: bool,
    /// `Depth: infinity`: also covers everything below `path`.
    pub deep: bool,
    pub owner: Option<Owner>,
    /// Who took it. Only this caller can use, refresh or release it.
    pub caller: Caller,
    /// The granted timeout, as reported to the client.
    pub timeout: Duration,
    pub expires: Instant,
}

/// What a lock is taken on.
#[derive(Debug, Clone, Copy)]
pub struct Spot<'a> {
    pub path: &'a Path,
    /// It is a folder, so the lock root's URL ends in `/`.
    pub is_dir: bool,
    /// `Depth: infinity`.
    pub deep: bool,
}

impl Lock {
    /// Whether this lock covers `path`: its own path, or anything below it when `deep`.
    fn covers(&self, path: &Path) -> bool {
        if self.deep {
            path.starts_with(&self.path)
        } else {
            path == self.path
        }
    }

    /// Seconds left, for a `Timeout: Second-N` answer.
    pub fn remaining_secs(&self, now: Instant) -> u64 {
        self.expires.saturating_duration_since(now).as_secs()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockError {
    /// A live lock covers the path, or sits below a deep request.
    Locked,
    /// The server or the caller has reached its live lock limit.
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnlockError {
    /// No live lock with that token covers the path.
    NoSuchLock,
    /// The lock belongs to another caller.
    NotOwner,
}

/// What a verb touches, which decides the locks it must satisfy (RFC 4918 7.4, 7.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// An existing resource's content: locks covering the path.
    Path,
    /// Creating or removing a member: the path's locks, plus any lock on its parent folder.
    Member,
    /// Removing or moving a folder: as `Member`, plus every lock below the path.
    Tree,
}

/// The lock table. Cheap to share behind an `Arc`.
#[derive(Debug, Default)]
pub struct Locks {
    table: Mutex<HashMap<PathBuf, Lock>>,
}

fn guard<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// An absent or zero timeout gets `DEFAULT_TIMEOUT`. The maximum is `MAX_TIMEOUT`.
pub fn clamp(requested: Option<Duration>) -> Duration {
    requested
        .filter(|t| !t.is_zero())
        .map_or(DEFAULT_TIMEOUT, |t| t.min(MAX_TIMEOUT))
}

/// Reads a `Timeout` header: the first `Second-N` or `Infinite` entry wins, anything unreadable
/// counts as absent. The result is already clamped.
pub fn parse_timeout(header: Option<&str>) -> Duration {
    let asked = header.and_then(|h| {
        h.split(',').find_map(|part| {
            let part = part.trim();
            if part.eq_ignore_ascii_case("infinite") {
                return Some(MAX_TIMEOUT);
            }
            let (head, n) = part.split_once('-')?;
            if !head.eq_ignore_ascii_case("second") {
                return None;
            }
            n.trim().parse::<u64>().ok().map(Duration::from_secs)
        })
    });
    clamp(asked)
}

/// A fresh `opaquelocktoken:` URN holding a random v4 UUID.
fn new_token() -> String {
    let mut n = rand::random::<u128>();
    // Version 4, RFC 4122 variant.
    n = (n & !(0xf000u128 << 64)) | (0x4000u128 << 64);
    n = (n & !(0xc000_0000_0000_0000u128)) | 0x8000_0000_0000_0000u128;
    let s = format!("{n:032x}");
    format!(
        "opaquelocktoken:{}-{}-{}-{}-{}",
        &s[0..8],
        &s[8..12],
        &s[12..16],
        &s[16..20],
        &s[20..32]
    )
}

fn prune(table: &mut HashMap<PathBuf, Lock>, now: Instant) {
    table.retain(|_, l| l.expires > now);
}

impl Locks {
    pub fn new() -> Locks {
        Locks::default()
    }

    /// Takes an exclusive lock on `path`. Refused when a live lock covers `path`, or, for a deep
    /// lock, when one sits anywhere below it.
    pub fn lock(
        &self,
        at: Spot<'_>,
        owner: Option<Owner>,
        caller: &Caller,
        timeout: Duration,
        now: Instant,
    ) -> Result<Lock, LockError> {
        let Spot { path, is_dir, deep } = at;
        let mut table = guard(&self.table);
        prune(&mut table, now);
        let covered = path
            .ancestors()
            .any(|a| table.get(a).is_some_and(|l| a == path || l.deep));
        let below = deep && table.keys().any(|k| k != path && k.starts_with(path));
        if covered || below {
            return Err(LockError::Locked);
        }
        if table.len() >= MAX_LOCKS
            || table.values().filter(|l| l.caller == *caller).count() >= MAX_LOCKS_PER_CALLER
        {
            return Err(LockError::Full);
        }
        let timeout = timeout.min(MAX_TIMEOUT);
        let lock = Lock {
            token: new_token(),
            path: path.to_path_buf(),
            is_dir,
            deep,
            owner,
            caller: caller.clone(),
            timeout,
            expires: now + timeout,
        };
        table.insert(path.to_path_buf(), lock.clone());
        Ok(lock)
    }

    /// Restarts the clock on the caller's own live lock `token` that covers `path`.
    pub fn refresh(
        &self,
        token: &str,
        path: &Path,
        caller: &Caller,
        timeout: Duration,
        now: Instant,
    ) -> Option<Lock> {
        let mut table = guard(&self.table);
        prune(&mut table, now);
        let timeout = timeout.min(MAX_TIMEOUT);
        let lock = table
            .values_mut()
            .find(|l| l.token == token && l.caller == *caller && l.covers(path))?;
        lock.timeout = timeout;
        lock.expires = now + timeout;
        Some(lock.clone())
    }

    /// Releases the lock `token`, which must cover `path` and belong to `caller`.
    pub fn unlock(
        &self,
        token: &str,
        path: &Path,
        caller: &Caller,
        now: Instant,
    ) -> Result<(), UnlockError> {
        let mut table = guard(&self.table);
        prune(&mut table, now);
        let key = table
            .iter()
            .find(|(_, l)| l.token == token && l.covers(path))
            .map(|(k, l)| (k.clone(), l.caller == *caller));
        match key {
            None => Err(UnlockError::NoSuchLock),
            Some((_, false)) => Err(UnlockError::NotOwner),
            Some((k, true)) => {
                table.remove(&k);
                Ok(())
            }
        }
    }

    /// The live locks covering `path`: its own, then deep locks on its ancestors, nearest first.
    pub fn covering(&self, path: &Path, now: Instant) -> Vec<Lock> {
        let mut table = guard(&self.table);
        prune(&mut table, now);
        covering_in(&table, path)
    }

    /// The live locks strictly below `path`, at any depth. One call gives a `PROPFIND` listing its
    /// snapshot, so the walk never touches the table.
    pub fn below(&self, path: &Path, now: Instant) -> Vec<Lock> {
        let mut table = guard(&self.table);
        prune(&mut table, now);
        table
            .iter()
            .filter(|(k, _)| k.as_path() != path && k.starts_with(path))
            .map(|(_, l)| l.clone())
            .collect()
    }

    /// Whether some live lock stands in the way of a verb of `scope` at `path`: a lock that
    /// the caller has not proven with its own token (D23: the token alone is not enough).
    pub fn blocked(
        &self,
        scope: Scope,
        path: &Path,
        caller: &Caller,
        tokens: &[String],
        now: Instant,
    ) -> bool {
        let mut table = guard(&self.table);
        prune(&mut table, now);
        let mut relevant = covering_in(&table, path);
        if scope != Scope::Path
            && let Some(parent) = path.parent()
            && path != parent
            && let Some(l) = table.get(parent)
        {
            relevant.push(l.clone());
        }
        if scope == Scope::Tree {
            relevant.extend(
                table
                    .iter()
                    .filter(|(k, _)| k.as_path() != path && k.starts_with(path))
                    .map(|(_, l)| l.clone()),
            );
        }
        relevant
            .iter()
            .any(|l| !(l.caller == *caller && tokens.contains(&l.token)))
    }

    /// Whether `token` names a live lock of `caller` that covers `path` (for `If` conditions).
    pub fn holds(&self, token: &str, path: &Path, caller: &Caller, now: Instant) -> bool {
        let mut table = guard(&self.table);
        prune(&mut table, now);
        table
            .values()
            .any(|l| l.token == token && l.caller == *caller && l.covers(path))
    }

    /// Drops every lock at or below `path`, after a `DELETE` or `MOVE` removed it.
    pub fn forget_tree(&self, path: &Path) {
        guard(&self.table).retain(|k, _| !k.starts_with(path));
    }

    /// How many locks are stored, expired ones included until the next call prunes them.
    pub fn len(&self) -> usize {
        guard(&self.table).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

fn covering_in(table: &HashMap<PathBuf, Lock>, path: &Path) -> Vec<Lock> {
    path.ancestors()
        .filter_map(|a| table.get(a).filter(|l| a == path || l.deep).cloned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(name: &str) -> Caller {
        Caller::User(name.into())
    }

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    fn take(
        l: &Locks,
        path: &str,
        deep: bool,
        who: &Caller,
        now: Instant,
    ) -> Result<Lock, LockError> {
        l.lock(
            Spot {
                path: &p(path),
                is_dir: deep,
                deep,
            },
            None,
            who,
            secs(60),
            now,
        )
    }

    #[test]
    fn below_lists_locks_under_a_path_but_not_the_path_itself() {
        let l = Locks::new();
        let now = Instant::now();
        take(&l, "a", false, &user("amy"), now).unwrap();
        take(&l, "a/b", false, &user("amy"), now).unwrap();
        take(&l, "a/c/d", true, &user("amy"), now).unwrap();
        take(&l, "x", false, &user("amy"), now).unwrap();
        let mut below: Vec<_> = l.below(&p("a"), now).into_iter().map(|l| l.path).collect();
        below.sort();
        assert_eq!(below, vec![p("a/b"), p("a/c/d")]);
        assert_eq!(l.below(&p(""), now).len(), 4);
        assert!(l.below(&p("a"), now + secs(61)).is_empty());
    }

    #[test]
    fn a_lock_is_granted_with_a_uuid_token() {
        let l = Locks::new();
        let now = Instant::now();
        let lock = take(&l, "a/b.txt", false, &user("amy"), now).unwrap();
        let uuid = lock.token.strip_prefix("opaquelocktoken:").unwrap();
        let parts: Vec<&str> = uuid.split('-').collect();
        assert_eq!(
            parts.iter().map(|s| s.len()).collect::<Vec<_>>(),
            [8, 4, 4, 4, 12]
        );
        assert!(parts[2].starts_with('4'), "version 4: {uuid}");
        assert!(
            matches!(parts[3].as_bytes()[0], b'8' | b'9' | b'a' | b'b'),
            "{uuid}"
        );
        assert_eq!(lock.path, p("a/b.txt"));
        assert_eq!(lock.timeout, secs(60));
        assert_eq!(lock.expires, now + secs(60));
        let other = take(&l, "a/c.txt", false, &user("amy"), now).unwrap();
        assert_ne!(lock.token, other.token);
    }

    #[test]
    fn an_exclusive_lock_refuses_a_second_on_the_same_path() {
        let l = Locks::new();
        let now = Instant::now();
        take(&l, "f", false, &user("amy"), now).unwrap();
        assert_eq!(
            take(&l, "f", false, &user("amy"), now),
            Err(LockError::Locked)
        );
        assert_eq!(
            take(&l, "f", true, &user("bob"), now),
            Err(LockError::Locked)
        );
    }

    #[test]
    fn a_deep_lock_covers_descendants() {
        let l = Locks::new();
        let now = Instant::now();
        take(&l, "d", true, &user("amy"), now).unwrap();
        assert_eq!(
            take(&l, "d/x/y", false, &user("bob"), now),
            Err(LockError::Locked)
        );
        assert!(take(&l, "other", false, &user("bob"), now).is_ok());
        assert!(
            take(&l, "dd", false, &user("bob"), now).is_ok(),
            "a sibling with a shared prefix"
        );
    }

    #[test]
    fn a_shallow_lock_does_not_cover_descendants() {
        let l = Locks::new();
        let now = Instant::now();
        take(&l, "d", false, &user("amy"), now).unwrap();
        assert!(take(&l, "d/x", false, &user("bob"), now).is_ok());
        assert!(l.covering(&p("d/x/y"), now).is_empty());
    }

    #[test]
    fn a_deep_request_is_refused_over_a_lock_below_it() {
        let l = Locks::new();
        let now = Instant::now();
        take(&l, "d/x", false, &user("amy"), now).unwrap();
        assert_eq!(
            take(&l, "d", true, &user("bob"), now),
            Err(LockError::Locked)
        );
        assert!(
            take(&l, "d", false, &user("bob"), now).is_ok(),
            "a shallow lock doesn't reach down"
        );
    }

    #[test]
    fn the_root_can_be_locked() {
        let l = Locks::new();
        let now = Instant::now();
        take(&l, "", true, &user("amy"), now).unwrap();
        assert_eq!(
            take(&l, "a/b", false, &user("bob"), now),
            Err(LockError::Locked)
        );
        assert_eq!(l.covering(&p("a/b"), now).len(), 1);
    }

    #[test]
    fn locks_expire_and_free_the_path() {
        let l = Locks::new();
        let now = Instant::now();
        let lock = take(&l, "f", false, &user("amy"), now).unwrap();
        assert!(l.holds(&lock.token, &p("f"), &user("amy"), now + secs(59)));
        let later = now + secs(60);
        assert!(!l.holds(&lock.token, &p("f"), &user("amy"), later));
        assert!(l.covering(&p("f"), later).is_empty());
        assert!(take(&l, "f", false, &user("bob"), later).is_ok());
    }

    #[test]
    fn expired_locks_are_dropped_on_access() {
        let l = Locks::new();
        let now = Instant::now();
        take(&l, "a", false, &user("amy"), now).unwrap();
        take(&l, "b", false, &user("amy"), now).unwrap();
        assert_eq!(l.len(), 2);
        assert!(l.covering(&p("zzz"), now + secs(61)).is_empty());
        assert!(l.is_empty());
    }

    #[test]
    fn refresh_restarts_the_clock() {
        let l = Locks::new();
        let now = Instant::now();
        let amy = user("amy");
        let lock = take(&l, "f", false, &amy, now).unwrap();
        let t1 = now + secs(50);
        let fresh = l
            .refresh(&lock.token, &p("f"), &amy, secs(120), t1)
            .unwrap();
        assert_eq!(fresh.timeout, secs(120));
        assert_eq!(fresh.expires, t1 + secs(120));
        assert_eq!(fresh.token, lock.token);
        assert!(
            l.holds(&lock.token, &p("f"), &amy, now + secs(100)),
            "outlives the first term"
        );
    }

    #[test]
    fn refresh_is_for_the_owner_and_a_live_lock_that_covers_the_path() {
        let l = Locks::new();
        let now = Instant::now();
        let amy = user("amy");
        let lock = take(&l, "d", true, &amy, now).unwrap();
        assert!(
            l.refresh(&lock.token, &p("d/x"), &amy, secs(5), now)
                .is_some(),
            "deep covers below"
        );
        assert!(
            l.refresh(&lock.token, &p("d"), &user("bob"), secs(5), now)
                .is_none()
        );
        assert!(
            l.refresh(&lock.token, &p("elsewhere"), &amy, secs(5), now)
                .is_none()
        );
        assert!(
            l.refresh("opaquelocktoken:nope", &p("d"), &amy, secs(5), now)
                .is_none()
        );
        assert!(
            l.refresh(&lock.token, &p("d"), &amy, secs(5), now + secs(3600))
                .is_none(),
            "expired"
        );
    }

    #[test]
    fn a_timeout_is_capped() {
        let l = Locks::new();
        let now = Instant::now();
        let lock = l
            .lock(
                Spot {
                    path: &p("f"),
                    is_dir: false,
                    deep: false,
                },
                None,
                &user("amy"),
                secs(999_999),
                now,
            )
            .unwrap();
        assert_eq!(lock.timeout, MAX_TIMEOUT);
        let fresh = l
            .refresh(&lock.token, &p("f"), &user("amy"), secs(999_999), now)
            .unwrap();
        assert_eq!(fresh.timeout, MAX_TIMEOUT);
    }

    #[test]
    fn unlock_checks_token_path_and_owner() {
        let l = Locks::new();
        let now = Instant::now();
        let amy = user("amy");
        let lock = take(&l, "d", true, &amy, now).unwrap();
        assert_eq!(
            l.unlock("opaquelocktoken:nope", &p("d"), &amy, now),
            Err(UnlockError::NoSuchLock)
        );
        assert_eq!(
            l.unlock(&lock.token, &p("elsewhere"), &amy, now),
            Err(UnlockError::NoSuchLock)
        );
        assert_eq!(
            l.unlock(&lock.token, &p("d"), &user("bob"), now),
            Err(UnlockError::NotOwner)
        );
        assert_eq!(l.len(), 1, "a refused unlock leaves the lock");
        assert_eq!(l.unlock(&lock.token, &p("d/inside"), &amy, now), Ok(()));
        assert!(l.is_empty());
        assert_eq!(
            l.unlock(&lock.token, &p("d"), &amy, now),
            Err(UnlockError::NoSuchLock)
        );
    }

    #[test]
    fn covering_lists_deep_ancestor_locks_and_the_path_itself() {
        let l = Locks::new();
        let now = Instant::now();
        take(&l, "a", true, &user("bob"), now).unwrap();
        let got: Vec<PathBuf> = l
            .covering(&p("a/b"), now)
            .into_iter()
            .map(|x| x.path)
            .collect();
        assert_eq!(got, [p("a")]);
        assert_eq!(l.covering(&p("a"), now).len(), 1);
        assert!(l.covering(&p("b"), now).is_empty());
        take(&l, "c", false, &user("bob"), now).unwrap();
        assert_eq!(l.covering(&p("c"), now)[0].path, p("c"));
    }

    #[test]
    fn caller_binding_holds_and_blocks() {
        let l = Locks::new();
        let now = Instant::now();
        let (amy, bob) = (user("amy"), user("bob"));
        let lock = take(&l, "f", false, &amy, now).unwrap();
        let tokens = vec![lock.token.clone()];
        assert!(l.holds(&lock.token, &p("f"), &amy, now));
        assert!(
            !l.holds(&lock.token, &p("f"), &bob, now),
            "another caller's token doesn't count"
        );
        assert!(!l.blocked(Scope::Path, &p("f"), &amy, &tokens, now));
        assert!(
            l.blocked(Scope::Path, &p("f"), &bob, &tokens, now),
            "bob has the token but isn't amy"
        );
        assert!(
            l.blocked(Scope::Path, &p("f"), &amy, &[], now),
            "no token submitted"
        );
        assert!(l.blocked(
            Scope::Path,
            &p("f"),
            &amy,
            &["opaquelocktoken:x".into()],
            now
        ));
        assert!(!l.blocked(Scope::Path, &p("free"), &bob, &[], now));
    }

    #[test]
    fn scope_path_sees_own_and_ancestor_locks_only() {
        let l = Locks::new();
        let now = Instant::now();
        let amy = user("amy");
        take(&l, "d", false, &amy, now).unwrap(); // shallow: protects the folder and its member set
        take(&l, "d/sub", true, &amy, now).unwrap();
        assert!(l.blocked(Scope::Path, &p("d"), &amy, &[], now));
        assert!(
            !l.blocked(Scope::Path, &p("d/new.txt"), &amy, &[], now),
            "a shallow lock doesn't cover content below"
        );
        assert!(
            l.blocked(Scope::Path, &p("d/sub/x"), &amy, &[], now),
            "a deep lock does"
        );
    }

    #[test]
    fn scope_member_adds_the_parent_folder_lock() {
        let l = Locks::new();
        let now = Instant::now();
        let amy = user("amy");
        let lock = take(&l, "d", false, &amy, now).unwrap();
        let tokens = vec![lock.token.clone()];
        assert!(
            l.blocked(Scope::Member, &p("d/new.txt"), &amy, &[], now),
            "creating in a locked folder"
        );
        assert!(!l.blocked(Scope::Member, &p("d/new.txt"), &amy, &tokens, now));
        assert!(
            !l.blocked(Scope::Member, &p("d/a/b.txt"), &amy, &[], now),
            "only the direct parent"
        );
        assert!(
            l.blocked(Scope::Member, &p("d"), &amy, &[], now),
            "its own lock too"
        );
        assert!(!l.blocked(Scope::Member, &p("other"), &amy, &[], now));
    }

    #[test]
    fn scope_member_at_the_root_has_no_parent() {
        let l = Locks::new();
        let now = Instant::now();
        assert!(!l.blocked(Scope::Member, &p(""), &user("amy"), &[], now));
        assert!(!l.blocked(Scope::Member, &p("top.txt"), &user("amy"), &[], now));
        take(&l, "", false, &user("bob"), now).unwrap();
        assert!(
            l.blocked(Scope::Member, &p("top.txt"), &user("amy"), &[], now),
            "the root folder's own lock"
        );
    }

    #[test]
    fn scope_tree_adds_every_lock_below() {
        let l = Locks::new();
        let now = Instant::now();
        let (amy, bob) = (user("amy"), user("bob"));
        let deep = take(&l, "d/x/y.txt", false, &bob, now).unwrap();
        assert!(
            !l.blocked(Scope::Member, &p("d"), &amy, &[], now),
            "a member verb ignores locks below"
        );
        assert!(l.blocked(Scope::Tree, &p("d"), &amy, &[], now));
        assert!(
            l.blocked(Scope::Tree, &p("d"), &bob, &[], now),
            "bob didn't submit the token"
        );
        assert!(!l.blocked(
            Scope::Tree,
            &p("d"),
            &bob,
            std::slice::from_ref(&deep.token),
            now
        ));
        assert!(!l.blocked(Scope::Tree, &p("e"), &amy, &[], now));
    }

    #[test]
    fn scope_tree_needs_every_token() {
        let l = Locks::new();
        let now = Instant::now();
        let amy = user("amy");
        let a = take(&l, "d/a", false, &amy, now).unwrap();
        let b = take(&l, "d/b", false, &amy, now).unwrap();
        assert!(l.blocked(
            Scope::Tree,
            &p("d"),
            &amy,
            std::slice::from_ref(&a.token),
            now
        ));
        assert!(!l.blocked(Scope::Tree, &p("d"), &amy, &[a.token, b.token], now));
    }

    #[test]
    fn forget_tree_drops_the_path_and_everything_below() {
        let l = Locks::new();
        let now = Instant::now();
        let amy = user("amy");
        take(&l, "d", false, &amy, now).unwrap();
        take(&l, "d/a", false, &amy, now).unwrap();
        take(&l, "d/a/b", false, &amy, now).unwrap();
        take(&l, "dd", false, &amy, now).unwrap();
        take(&l, "e", false, &amy, now).unwrap();
        l.forget_tree(&p("d"));
        assert_eq!(l.len(), 2);
        assert!(
            !l.covering(&p("dd"), now).is_empty(),
            "a name sharing a prefix survives"
        );
        assert!(!l.covering(&p("e"), now).is_empty());
        l.forget_tree(&p(""));
        assert!(l.is_empty());
    }

    fn full_table(now: Instant) -> Locks {
        let l = Locks::new();
        for i in 0..MAX_LOCKS {
            let caller = user(&format!("user-{}", i / MAX_LOCKS_PER_CALLER));
            take(&l, &format!("f{i}"), false, &caller, now).unwrap();
        }
        l
    }

    #[test]
    fn the_table_is_bounded() {
        let now = Instant::now();
        let l = full_table(now);
        let amy = user("amy");
        assert_eq!(take(&l, "one-more", false, &amy, now), Err(LockError::Full));
        assert_eq!(l.len(), MAX_LOCKS);
        // Expiry frees room.
        assert!(take(&l, "one-more", false, &amy, now + secs(61)).is_ok());
    }

    #[test]
    fn a_conflict_beats_full() {
        let now = Instant::now();
        let l = full_table(now);
        assert_eq!(
            take(&l, "f0", false, &user("amy"), now),
            Err(LockError::Locked)
        );
    }

    #[test]
    fn owner_is_stored_as_given() {
        let l = Locks::new();
        let now = Instant::now();
        let lock = l
            .lock(
                Spot {
                    path: &p("f"),
                    is_dir: false,
                    deep: false,
                },
                Some(Owner::Href("https://amy".into())),
                &user("amy"),
                secs(5),
                now,
            )
            .unwrap();
        assert_eq!(lock.owner, Some(Owner::Href("https://amy".into())));
        assert_eq!(l.covering(&p("f"), now)[0].owner, lock.owner);
    }

    #[test]
    fn remaining_secs_counts_down() {
        let l = Locks::new();
        let now = Instant::now();
        let lock = take(&l, "f", false, &user("amy"), now).unwrap();
        assert_eq!(lock.remaining_secs(now), 60);
        assert_eq!(lock.remaining_secs(now + secs(45)), 15);
        assert_eq!(lock.remaining_secs(now + secs(90)), 0);
    }

    #[test]
    fn timeout_headers() {
        assert_eq!(parse_timeout(None), DEFAULT_TIMEOUT);
        assert_eq!(parse_timeout(Some("Second-30")), secs(30));
        assert_eq!(parse_timeout(Some("second-30")), secs(30));
        assert_eq!(parse_timeout(Some("Second-99999999")), MAX_TIMEOUT);
        assert_eq!(parse_timeout(Some("Infinite")), MAX_TIMEOUT);
        assert_eq!(
            parse_timeout(Some("Infinite, Second-4100000000")),
            MAX_TIMEOUT
        );
        assert_eq!(
            parse_timeout(Some("Second-120, Infinite")),
            secs(120),
            "the first usable entry wins"
        );
        assert_eq!(parse_timeout(Some("Minute-3")), DEFAULT_TIMEOUT);
        assert_eq!(parse_timeout(Some("Second-")), DEFAULT_TIMEOUT);
        assert_eq!(parse_timeout(Some("Second--5")), DEFAULT_TIMEOUT);
        assert_eq!(parse_timeout(Some("")), DEFAULT_TIMEOUT);
        assert_eq!(
            parse_timeout(Some("Second-99999999999999999999999")),
            DEFAULT_TIMEOUT
        );
    }
}
