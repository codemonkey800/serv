//! The startup checks of `--auth-header`, `--trusted-proxy` and users without a password.

use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

use serv::access::{AuthFile, FileRule, User};
use serv::config::Config;
use serv::state::AppState;
use serv::trusted_proxy::TrustedProxy;
use tempfile::TempDir;

fn proxy(s: &str) -> TrustedProxy {
    s.parse().unwrap()
}

/// A folder with no user and the feature off.
fn plain(tmp: &TempDir) -> Config {
    Config::for_root(tmp.path())
}

/// The feature on, complete: the header, a trusted proxy and one user without a password.
fn header_on(tmp: &TempDir) -> Config {
    let mut c = plain(tmp);
    c.auth_header = Some("X-Forwarded-User".into());
    c.trusted_proxy = vec![proxy("127.0.0.1")];
    c.auth = vec!["bob".into()];
    c
}

fn accepted(c: &Config) {
    if let Err(e) = c.validate() {
        panic!("expected a good config, got: {e}");
    }
}

/// The message `validate` refuses `c` with, which must hold each of `parts`.
fn refused(c: &Config, parts: &[&str]) -> String {
    let message = match c.validate() {
        Ok(()) => panic!("expected a refusal holding {parts:?}"),
        Err(e) => e.to_string(),
    };
    for part in parts {
        assert!(message.contains(part), "{part:?} missing from: {message}");
    }
    message
}

fn auth_file(text: &str) -> Option<AuthFile> {
    // Outside every served folder, and never read from disk.
    Some(AuthFile::parse(Path::new("/nonexistent/users.txt"), text))
}

/// As if the config file, and not a flag, had set each of `ids`.
fn from_file(c: &mut Config, ids: &[&'static str]) {
    c.config_file = Some(PathBuf::from("/nonexistent/serv.toml"));
    c.file_keys = ids.to_vec();
}

#[test]
fn the_complete_setup_passes_and_reaches_the_state() {
    let tmp = TempDir::new().unwrap();
    let c = header_on(&tmp);
    accepted(&c);
    let state = AppState::new(c, None).unwrap();
    let header = state.auth_header.expect("the feature is on");
    assert_eq!(header.name().as_str(), "x-forwarded-user");
    assert_eq!(header.trusted(), [proxy("127.0.0.1")]);
    assert!(!state.users.has_passwords());

    let off = AppState::new(plain(&tmp), None).unwrap();
    assert!(off.auth_header.is_none());
}

#[test]
fn the_header_needs_a_trusted_proxy() {
    let tmp = TempDir::new().unwrap();
    let mut c = header_on(&tmp);
    c.trusted_proxy.clear();
    refused(
        &c,
        &[
            "--auth-header (or SERV_AUTH_HEADER) needs --trusted-proxy (or SERV_TRUSTED_PROXY)",
            "unix",
            "any client could send the header",
        ],
    );
    from_file(&mut c, &["auth_header"]);
    refused(&c, &["`auth-header` in serv.toml needs --trusted-proxy"]);
}

#[test]
fn a_trusted_proxy_needs_the_header() {
    let tmp = TempDir::new().unwrap();
    let mut c = plain(&tmp);
    c.trusted_proxy = vec![proxy("127.0.0.1")];
    refused(
        &c,
        &[
            "--trusted-proxy (or SERV_TRUSTED_PROXY) does nothing without --auth-header",
            "drop it",
        ],
    );
    from_file(&mut c, &["trusted_proxy"]);
    refused(&c, &["`trusted-proxy` in serv.toml does nothing"]);
}

#[test]
fn the_header_name_is_checked() {
    let tmp = TempDir::new().unwrap();
    let mut c = header_on(&tmp);
    c.auth_header = Some("x user".into());
    refused(
        &c,
        &["--auth-header (or SERV_AUTH_HEADER): ", "not a header name"],
    );
    c.auth_header = Some("Cookie".into());
    refused(
        &c,
        &["--auth-header (or SERV_AUTH_HEADER): ", "already uses"],
    );
    from_file(&mut c, &["auth_header"]);
    refused(&c, &["`auth-header` in serv.toml: \"Cookie\""]);
    assert!(AppState::new(c, None).is_err());
}

#[test]
fn the_header_needs_a_user() {
    let tmp = TempDir::new().unwrap();
    let mut c = header_on(&tmp);
    c.auth.clear();
    refused(
        &c,
        &[
            "--auth-header (or SERV_AUTH_HEADER) needs at least one user",
            "undeclared name is refused",
        ],
    );
    // An open rule lets everyone in, but still leaves nobody to name.
    c.file_access = vec![FileRule::new("/", &[("anyone", "read")])];
    refused(&c, &["needs at least one user"]);
}

#[test]
fn a_bare_user_needs_the_header() {
    let tmp = TempDir::new().unwrap();
    let mut c = header_on(&tmp);
    accepted(&c);
    c.auth_header = None;
    c.trusted_proxy.clear();
    c.auth = vec!["alice:pw".into(), "hunter2".into()];
    let message = refused(
        &c,
        &[
            "--auth value 2: expected USER:PASS",
            "A user with no password needs --auth-header",
        ],
    );
    assert!(!message.contains("hunter2"), "{message}");

    from_file(&mut c, &["auth"]);
    let message = refused(&c, &["`auth` value 2 in serv.toml", "needs `auth-header`"]);
    assert!(!message.contains("--auth"), "{message}");
}

#[test]
fn a_bare_auth_file_line_needs_the_header() {
    let tmp = TempDir::new().unwrap();
    let mut c = header_on(&tmp);
    c.auth.clear();
    c.auth_file = auth_file("# proxy users\nbob\n");
    accepted(&c);
    assert!(c.has_auth());
    assert!(!c.has_passwords());

    // The carriage return is still found first, header or not.
    c.auth_file = auth_file("bob\rcarol\n");
    refused(&c, &["users.txt:1", "carriage return"]);

    c.auth_header = None;
    c.trusted_proxy.clear();
    c.auth_file = auth_file("# proxy users\nhunter2\n");
    let message = refused(
        &c,
        &["users.txt:2: expected USER:PASS", "needs --auth-header"],
    );
    assert!(!message.contains("hunter2"), "{message}");
}

#[test]
fn a_config_file_user_without_a_password_needs_the_header() {
    let tmp = TempDir::new().unwrap();
    let mut c = header_on(&tmp);
    c.auth.clear();
    c.file_users = vec![User::passwordless("bob")];
    from_file(&mut c, &[]);
    accepted(&c);
    assert!(c.has_auth());
    assert!(!c.has_passwords());

    c.auth_header = None;
    c.trusted_proxy.clear();
    refused(
        &c,
        &[
            "[[user]] entry 1 in serv.toml: `password` is missing",
            "needs `auth-header`",
        ],
    );
}

#[test]
fn the_names_of_users_without_a_password_are_checked() {
    let tmp = TempDir::new().unwrap();
    let mut c = header_on(&tmp);
    c.auth = vec!["sha256".into()];
    refused(&c, &["--auth value 1", "is a hash scheme"]);
    c.auth = vec!["anyone".into()];
    refused(&c, &["--auth value 1", "reserved name"]);
    c.auth = vec![String::new()];
    refused(&c, &["--auth value 1", "cannot be empty"]);
}

#[test]
fn a_name_is_defined_once_with_or_without_a_password() {
    let tmp = TempDir::new().unwrap();
    let mut c = header_on(&tmp);
    c.auth = vec!["bob:pw".into(), "bob".into()];
    refused(&c, &["\"bob\" is defined more than once"]);
}

#[test]
fn has_passwords_counts_only_users_who_have_one() {
    let tmp = TempDir::new().unwrap();
    let none = plain(&tmp);
    assert!(!none.has_auth() && !none.has_passwords());

    let only_header = header_on(&tmp);
    assert!(only_header.has_auth() && !only_header.has_passwords());

    let mut mixed = header_on(&tmp);
    mixed.auth.push("alice:pw".into());
    accepted(&mixed);
    assert!(mixed.has_passwords());
    assert!(mixed.users().unwrap().has_passwords());

    // An empty password is a password.
    let mut c = header_on(&tmp);
    c.auth = vec!["alice:".into()];
    assert!(c.has_passwords());

    let mut c = header_on(&tmp);
    c.username = Some("alice".into());
    c.password = Some("pw".into());
    assert!(c.has_passwords());

    let mut c = header_on(&tmp);
    c.auth_file = auth_file("alice:pw\n");
    assert!(c.has_passwords());

    let mut c = header_on(&tmp);
    c.file_users = vec![User::parse("alice:pw").unwrap()];
    assert!(c.has_passwords());
}

#[test]
fn users_without_a_password_count_as_logins() {
    let tmp = TempDir::new().unwrap();
    // The write grant goes to `users`, so this is not an open write.
    let mut c = header_on(&tmp);
    c.address = vec![Ipv4Addr::UNSPECIFIED.into()];
    c.write = true;
    accepted(&c);
    assert!(!c.access().unwrap().open_write());

    let mut c = header_on(&tmp);
    c.anonymous = true;
    accepted(&c);
}

#[test]
fn a_rule_may_name_a_user_without_a_password() {
    let tmp = TempDir::new().unwrap();
    let mut c = header_on(&tmp);
    c.file_access = vec![FileRule::new("/", &[("bob", "all")])];
    accepted(&c);
    c.file_access = vec![FileRule::new("/", &[("carol", "all")])];
    refused(&c, &["\"carol\" is not a defined user"]);
}

#[cfg(unix)]
mod sockets {
    use serv::bind::BindAddr;

    use super::*;

    fn socket() -> BindAddr {
        BindAddr::Unix(PathBuf::from("/nonexistent/serv.sock"))
    }

    #[test]
    fn trusting_the_socket_needs_one() {
        let tmp = TempDir::new().unwrap();
        let mut c = header_on(&tmp);
        c.trusted_proxy = vec![proxy("127.0.0.1"), TrustedProxy::Unix];
        refused(
            &c,
            &[
                "--trusted-proxy (or SERV_TRUSTED_PROXY) lists unix",
                "no unix: address",
                "nothing to trust",
            ],
        );
        from_file(&mut c, &["trusted_proxy"]);
        refused(&c, &["`trusted-proxy` in serv.toml lists unix"]);
        c.address.push(socket());
        accepted(&c);
    }

    #[test]
    fn a_socket_only_server_must_trust_the_socket() {
        let tmp = TempDir::new().unwrap();
        let mut c = header_on(&tmp);
        c.address = vec![socket()];
        refused(
            &c,
            &[
                "--auth-header (or SERV_AUTH_HEADER) is set",
                "doesn't list unix",
                "listen on an IP address",
            ],
        );
        c.trusted_proxy = vec![TrustedProxy::Unix];
        accepted(&c);
        // With an IP listener too, an IP proxy is enough.
        c.trusted_proxy = vec![proxy("127.0.0.1")];
        c.address.push(Ipv4Addr::LOCALHOST.into());
        accepted(&c);
    }
}
