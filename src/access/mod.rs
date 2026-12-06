//! Who is asking: the caller of a request, and the users serv knows.
//!
//! A [`Caller`] is either anonymous or a signed-in [`User`]. The [`Users`] list holds every
//! login defined with `--auth` (or `--username` and `--password`), and [`Users::verify`]
//! checks a set of credentials against all of them in constant time.
//!
//! Rules (`Op`, `Rule`, `Access`) and the per-folder or per-user rights built on them arrive
//! with #14 to #16. Until then every user has the same rights.

use std::fmt;
use std::sync::Arc;

use subtle::{Choice, ConditionallySelectable, ConstantTimeEq};
use thiserror::Error;

/// Names that stand for a group of callers in rules, so no user may take them.
pub const RESERVED_NAMES: [&str; 2] = ["anyone", "users"];

/// The party that sent a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Caller {
    /// Nobody signed in.
    Anonymous,
    /// A signed-in user, by name.
    User(Arc<str>),
}

impl Caller {
    /// The user's name, or `None` for an anonymous caller.
    pub fn name(&self) -> Option<&str> {
        match self {
            Caller::Anonymous => None,
            Caller::User(name) => Some(name),
        }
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
    #[error("{0:?} is a reserved name and cannot be a username")]
    Reserved(String),
    #[error("the username {0:?} is defined more than once")]
    Duplicate(String),
}

/// Checks that `name` can be a username: not empty, no `:`, no control characters, not
/// reserved. The name goes into the request log, so a newline would forge a line there.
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
    if RESERVED_NAMES.contains(&name) {
        return Err(UserError::Reserved(name.to_string()));
    }
    Ok(())
}

/// A login: a name and its password.
#[derive(Clone, PartialEq, Eq)]
pub struct User {
    pub name: String,
    pub password: String,
}

impl User {
    /// Parses `USER:PASS`, splitting at the first `:` so the password may hold more.
    ///
    /// The name is not checked here: [`Users::new`] does that.
    pub fn parse(spec: &str) -> Result<User, UserError> {
        let (name, password) = spec.split_once(':').ok_or(UserError::MissingColon)?;
        Ok(User {
            name: name.to_string(),
            password: password.to_string(),
        })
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

/// Every user serv knows, with names checked and unique.
#[derive(Clone, Default)]
pub struct Users {
    users: Vec<User>,
}

impl Users {
    /// Builds the list, refusing a bad name or a name defined twice.
    pub fn new(users: Vec<User>) -> Result<Users, UserError> {
        for (i, user) in users.iter().enumerate() {
            check_name(&user.name)?;
            if users[..i].iter().any(|u| u.name == user.name) {
                return Err(UserError::Duplicate(user.name.clone()));
            }
        }
        Ok(Users { users })
    }

    pub fn is_empty(&self) -> bool {
        self.users.is_empty()
    }

    pub fn len(&self) -> usize {
        self.users.len()
    }

    /// The usernames, in definition order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.users.iter().map(|u| u.name.as_str())
    }

    /// Returns the user whose name and password both match.
    ///
    /// Every user is compared in constant time, with no early return, and the result is read
    /// once after the loop. `ct_eq` on slices of different lengths returns early, so the timing
    /// still shows whether a name or password has the right length (#12 removes this for
    /// passwords). An empty list returns `None`.
    pub fn verify(&self, name: &[u8], password: &[u8]) -> Option<Caller> {
        let mut found = Choice::from(0);
        let mut index = 0u64;
        for (i, user) in self.users.iter().enumerate() {
            let ok = name.ct_eq(user.name.as_bytes()) & password.ct_eq(user.password.as_bytes());
            index.conditional_assign(&(i as u64), ok);
            found |= ok;
        }
        if bool::from(found) {
            Some(Caller::User(Arc::from(
                self.users[index as usize].name.as_str(),
            )))
        } else {
            None
        }
    }
}

impl fmt::Debug for Users {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.names()).finish()
    }
}
